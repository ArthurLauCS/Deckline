//! 一个窗口一条 stdio 连接。请求编号在整个服务上递增，通知按 threadId 分发，
//! 每个会话再检查 turnId 和审批对象。后台读取历史文件不占用协议循环。
use super::*;
use std::{collections::VecDeque,sync::atomic::{AtomicUsize,Ordering},time::Instant};

enum Message {
    Attach(usize,Sender<Event>,PathBuf),
    Input(usize,Input),
    Line(String),
    Detach(usize),
    Eof,
    Shutdown,
}

struct Service {
    tx:Sender<Message>,
    next:AtomicUsize,
    worker:Option<thread::JoinHandle<()>>,
    pub pid:Arc<std::sync::atomic::AtomicU32>,
}

impl Drop for Service {
    fn drop(&mut self) { let _=self.tx.send(Message::Shutdown); }
}

pub struct Client {
    key:usize,
    service:Arc<Service>,
    pub events:Receiver<Event>,
}

impl Client {
    #[cfg(test)]
    pub(crate) fn local_queue() -> (Self,Sender<Event>,impl Fn()->Option<String>) {
        let (tx,rx)=mpsc::channel();
        let (emit,events)=mpsc::channel();
        let service=Arc::new(Service { tx,next:AtomicUsize::new(2),worker:None,pid:Default::default() });
        (Self { key:1,service,events },emit,move ||match rx.try_recv().ok()? {
            Message::Input(1,Input::Prompt(prompt,..))=>Some(prompt.text),
            _=>None,
        })
    }

    #[cfg(test)]
    pub fn start() -> Self { Self::launch(None) }

    pub(crate) fn launch(directory:Option<PathBuf>) -> Self {
        let (tx,rx)=mpsc::channel();
        let pipe=tx.clone();
        let pid=Arc::new(std::sync::atomic::AtomicU32::new(0));
        let child=pid.clone();
        let (first,events)=mpsc::channel();
        let worker=thread::spawn(move || {
            let mut hub=Hub::default();
            hub.attach(1,first);
            let result=hub.run(pipe,&rx,directory,&child);
            child.store(0,Ordering::Release);
            if let Err(e)=result {
                for lane in hub.lanes.values() { lane.emit(Event::Closed(e.clone())); }
            }
        });
        let service=Arc::new(Service { tx,next:AtomicUsize::new(2),worker:Some(worker),pid });
        Self { key:1,service,events }
    }

    #[cfg(test)]
    pub fn fork(&self) -> Option<Self> { self.fork_at(&workspace().ok()?) }

    pub fn fork_at(&self,dir:&std::path::Path) -> Option<Self> {
        let key=self.service.next.fetch_add(1,Ordering::Relaxed);
        let (tx,events)=mpsc::channel();
        self.service.tx.send(Message::Attach(key,tx,dir.to_owned())).ok()?;
        Some(Self { key,service:self.service.clone(),events })
    }

    pub fn process(&self) -> Arc<std::sync::atomic::AtomicU32> { self.service.pid.clone() }
    #[cfg(test)]
    pub fn pid(&self) -> u32 { self.service.pid.load(Ordering::Acquire) }

    fn post(&self,input:Input) -> bool { self.service.tx.send(Message::Input(self.key,input)).is_ok() }

    pub fn send(&self,text:Prompt,temporary:bool,access:Access,settings:Option<Settings>) -> bool {
        self.post(Input::Prompt(text,temporary,access,settings))
    }
    pub fn inspect(&self) -> bool { self.post(Input::Inspect) }
    pub fn steer(&self,token:u64,prompt:Prompt)->bool { self.post(Input::Steer(token,prompt)) }
    pub fn reply(&self,request:Arc<Request>,reply:Reply) -> bool { self.post(Input::Reply(request,reply)) }
    pub fn list(&self) -> bool { self.post(Input::List) }
    // Entry 的记录路径只能来自已核对工作目录和来源的列表。
    pub fn open(&self,entry:Entry) -> bool { self.post(Input::Resume(entry)) }
    pub fn reopen(&self,id:&str)->bool { self.post(Input::Reopen(id.into())) }
    pub fn new_thread(&self) { self.post(Input::New); }
    pub fn stop(&self) { self.post(Input::Stop); }

    // 仅退出窗口时等待最后一个服务。关闭单条会话不会等待其他回复。
    pub fn shutdown(mut self) {
        if let Some(service)=Arc::get_mut(&mut self.service) {
            let _=service.tx.send(Message::Shutdown);
            if let Some(worker)=service.worker.take() { let _=worker.join(); }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) { let _=self.service.tx.send(Message::Detach(self.key)); }
}

struct Lane {
    // 首条会话继承服务启动目录，后续会话在接入时绑定各自的工作树。
    directory:Option<String>,
    events:Sender<Event>,
    state:Session,
}

impl Lane {
    fn emit(&self,event:Event) { let _=self.events.send(event); }
}

#[derive(Default)]
struct Hub {
    lanes:HashMap<usize,Lane>,
    owners:HashMap<usize,usize>,
    seq:usize,
}

impl Hub {
    fn attach(&mut self,key:usize,events:Sender<Event>) {
        self.lanes.insert(key,Lane { directory:None,events,state:Session::default() });
    }

    fn detach(&mut self,key:usize,out:&mut ChildStdin) -> Result<(),String> {
        self.owners.retain(|_,v|*v!=key);
        if let Some(lane)=self.lanes.remove(&key) {
            release(out,&mut self.seq,&lane.state.thread_id)?;
        }
        Ok(())
    }

    fn owner(&mut self,j:&Json) -> Option<usize> {
        if field(j,"method").is_empty() {
            let id=j.get("id").num()?;
            if id<1. || id.fract()!=0. { return None }
            return self.owners.remove(&(id as usize))
        }
        let thread=field(j.get("params"),"threadId");
        if thread.is_empty() { return None }
        self.lanes.iter().find(|(_,lane)|lane.state.thread_id==thread).map(|(k,_)|*k)
    }

    fn taken(&self,key:usize,id:&str) -> bool {
        !id.is_empty() && self.lanes.iter().any(|(&k,l)|k!=key &&
            (l.state.thread_id==id || l.state.resume==id || l.state.reading==id))
    }

    fn run(&mut self,pipe:Sender<Message>,inbox:&Receiver<Message>,directory:Option<PathBuf>,pid:&std::sync::atomic::AtomicU32) -> Result<(),String> {
        let launcher=super::executable().ok_or("未找到 Codex，请安装命令行工具并加入 PATH")?;
        let cwd = match directory { Some(path)=>path, None=>workspace()? };
        let mut cmd=Command::new(&launcher);
        let _commands=crate::guard::codex(&mut cmd)?;
        let mut child = cmd.args(["app-server","--stdio"]).current_dir(&cwd)
            .env_remove("CODEX_THREAD_ID").env_remove("CODEX_SESSION_ID").env_remove("CODEX_TOOL_CALL_ID")
            .creation_flags(0x08000000).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().map_err(|e| format!("无法启动 Codex · {e}"))?;
        pid.store(child.id(),Ordering::Release);
        let stream=pipe.clone();
        let stdout = child.stdout.take().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if stream.send(Message::Line(line)).is_err() { return }
            }
            let _ = stream.send(Message::Eof);
        });
        let result = self.serve(&mut stdin,inbox,&pipe,&cwd.to_string_lossy());
        drop(stdin);
        // 先让 stdio 服务通过 EOF 正常退出。超时只回收本次启动的子进程。
        for _ in 0..40 {
            if child.try_wait().ok().flatten().is_some() { return result }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        result
    }

    fn serve(&mut self,out:&mut ChildStdin,inbox:&Receiver<Message>,pipe:&Sender<Message>,cwd:&str) -> Result<(),String> {
        self.seq=1;
        request(out,1,"initialize",r#"{"clientInfo":{"name":"deckline_workbench","title":"Deckline Workbench","version":"0.3.0"},"capabilities":{"experimentalApi":false}}"#)?;
        let mut ready=false;
        let mut queue=VecDeque::new();
        loop {
            let next=self.lanes.values().filter_map(|l|l.state.inspect.deadline).min();
            let message=if ready && !queue.is_empty() { queue.pop_front().unwrap() }
            else if let Some(deadline)=next {
                let wait=deadline.saturating_duration_since(Instant::now());
                if wait.is_zero() {
                    for lane in self.lanes.values_mut() {
                        if lane.state.inspect.deadline==Some(deadline) {
                            lane.state.inspect.expire(&|e|{ let _=lane.events.send(e); });
                        }
                    }
                    continue
                }
                match inbox.recv_timeout(wait) {
                    Ok(m)=>m,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(_)=>break,
                }
            } else if let Ok(m)=inbox.recv() { m } else { break };
            let (key,input)=match message {
                Message::Attach(key,events,dir)=>{
                    self.lanes.insert(key,Lane { directory:Some(dir.to_string_lossy().into_owned()),events,state:Session::default() });
                    continue
                }
                Message::Shutdown=>break,
                Message::Detach(key)=>{ self.detach(key,out)?; continue }
                Message::Eof=>return Err("Codex 服务已退出，请重新连接".into()),
                Message::Input(..) if !ready=>{ queue.push_back(message); continue }
                Message::Input(key,input)=>(key,input),
                Message::Line(line)=>{
                    let Some(j)=Json::parse(&line) else { continue };
                    let method=field(&j,"method");
                    if !ready && method.is_empty() && j.get("id").num()==Some(1.) {
                        if !matches!(j.get("error"),Json::Null) {
                            return Err(format!("Codex 初始化失败 · {}",field(j.get("error"),"message")))
                        }
                        write(out,r#"{"method":"initialized"}"#)?;
                        ready=true;
                        continue
                    }
                    if method=="account/rateLimits/updated" && matches!(j.get("id"),Json::Null) {
                        if let Some(limits)=Limits::parse(j.get("params")) {
                            // 闲置会话没有轮询，不能持续向它们的消息队列追加快照。
                            for lane in self.lanes.values().filter(|l|!l.state.turn.id.is_empty()) {
                                lane.emit(Event::Rolling(limits.clone()));
                            }
                        }
                        continue
                    }
                    let Some(key)=self.owner(&j) else {
                        if !method.is_empty() && let Some(tag)=requests::tag(j.get("id")) {
                            write(out,&format!(r#"{{"id":{tag},"error":{{"code":-32601,"message":"Inactive session"}}}}"#))?;
                        }
                        continue
                    };
                    if self.taken(key,field(j.get("result").get("thread"),"id")) {
                        return Err("服务返回了其他会话的编号，已停止连接".into())
                    }
                    (key,Input::Line(line,j))
                }
            };
            if let Input::Reopen(id)=&input && self.taken(key,id) {
                if let Some(lane)=self.lanes.remove(&key) { lane.emit(Event::Closed("会话已在其他位置打开，消息未发送".into())); }
                continue
            }
            if let Input::Resume(entry)=&input && self.taken(key,&entry.id) {
                if let Some(lane)=self.lanes.get(&key) { lane.emit(Event::NotLoaded("会话已在其他位置打开".into())); }
                continue
            }
            let Some(lane)=self.lanes.get_mut(&key) else { continue };
            let prev=self.seq;
            let directory=lane.directory.as_deref().unwrap_or(cwd);
            let result=lane.state.handle(out,&mut self.seq,input,&lane.events,directory,&|entry| {
                let tx=pipe.clone();
                thread::spawn(move || {
                    let result=History::from_rollout(&entry.path).map(Box::new);
                    let _=tx.send(Message::Input(key,Input::Read(entry,result)));
                });
            });
            if let Err(e)=result {
                lane.emit(Event::Closed(e));
                self.detach(key,out)?;
                continue
            }
            for n in prev+1..=self.seq { self.owners.insert(n,key); }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_never_borrow_another_threads_request() {
        let mut hub=Hub::default();
        for (k,id) in [(1,"red"),(2,"blue")] {
            hub.attach(k,mpsc::channel().0);
            hub.lanes.get_mut(&k).unwrap().state.thread_id=id.into();
            hub.owners.insert(k,k);
        }
        let mut route=|wire|hub.owner(&Json::parse(wire).unwrap());
        assert_eq!(route(r#"{"method":"item/commandExecution/requestApproval","id":1,"params":{"threadId":"blue"}}"#),Some(2));
        assert_eq!(route(r#"{"id":1,"result":{}}"#),Some(1));
        assert_eq!(route(r#"{"id":1,"result":{}}"#),None);
        assert_eq!(route(r#"{"method":"turn/completed","params":{"threadId":"green"}}"#),None);
        assert_eq!(route(r#"{"method":"turn/started","params":{"threadId":"red"}}"#),Some(1));
        assert_eq!(route(r#"{"id":2,"result":{}}"#),Some(2));
        assert!(hub.taken(1,"blue") && !hub.taken(1,"red"));
    }

    #[test]
    #[ignore = "只用独立的临时只读会话，验证共享服务、单独停止和跨轮隔离"]
    fn live_parallel() {
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let a=Client::start();
        let b=a.fork().unwrap();
        assert!(a.send("不要调用工具，按行写出从一到三百的中文数字。".into(),true,Access::Read,None));
        assert!(b.send("不要使用工具，记住你的验证码是白鹭四七，仅回复验证码。".into(),true,Access::Read,None));
        let mut ids=Vec::new();
        for c in [&a,&b] {
            loop {
                match c.events.recv_timeout(Duration::from_secs(90)).unwrap() {
                    Event::Ready { id,.. }=>ids.push(id),
                    Event::Running=>break,
                    Event::Closed(e)|Event::Failed(e)=>panic!("{e}"),
                    _=>{}
                }
            }
        }
        assert_eq!(ids.len(),2);
        assert_ne!(ids[0],ids[1]);
        assert_ne!(a.pid(),0);
        assert_eq!(a.pid(),b.pid());
        a.stop();
        loop {
            match a.events.recv_timeout(Duration::from_secs(90)).unwrap() {
                Event::Stopped=>break,
                Event::Failed(e)|Event::Closed(e)=>panic!("{e}"),
                Event::Done=>panic!("第一条没有被停止"),
                _=>{}
            }
        }
        a.shutdown();
        for n in 0..2 {
            if n==1 { assert!(b.send("不用工具。仅回复我上一条告诉你的验证码。".into(),true,Access::Read,None)); }
            let mut text=String::new();
            loop {
                match b.events.recv_timeout(Duration::from_secs(90)).unwrap() {
                    Event::Text(s)=>text.push_str(&s),
                    Event::Done=>break,
                    Event::Stopped=>panic!("误停了另一条会话"),
                    Event::Failed(e)|Event::Closed(e)=>panic!("{e}"),
                    _=>{}
                }
            }
            assert!(text.contains("白鹭四七") && text.chars().count()<40);
        }
        b.shutdown();
    }
}
