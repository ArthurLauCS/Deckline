//! 后台共享一条 stdio 连接。请求编号在整个服务上递增，通知按 threadId 分发，
//! 每个会话再检查 turnId 和审批对象。后台读取历史文件不占用协议循环。
use super::*;
use crate::language::tr;
use std::{collections::VecDeque,sync::atomic::{AtomicUsize,Ordering},time::Instant};

fn server_command(launcher:PathBuf)->Result<Command,String> {
    let error=crate::language::tr("无法创建 Codex 运行目录","Cannot create the Codex runtime directory");
    let dir=env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).ok_or(error)?.join("Deckline/Workbench/Runtime/Codex");
    std::fs::create_dir_all(&dir).map_err(|e|format!("{error} · {e}"))?;
    let mut cmd=Command::new(launcher);
    crate::dispatch::Endpoint::configure(&mut cmd,None);
    cmd.args(["app-server","--stdio"]).current_dir(dir)
        .env_remove("CODEX_THREAD_ID").env_remove("CODEX_SESSION_ID").env_remove("CODEX_TOOL_CALL_ID")
        .creation_flags(0x08000000).stdin(Stdio::piped()).stdout(Stdio::piped());
    Ok(cmd)
}

enum Message {
    Attach(usize,Sender<Event>,PathBuf),
    Input(usize,Input),
    Line(Result<String,&'static str>),
    Detach(usize),
    Eof,
    Shutdown,
}

// 完整权限与受守卫的会话分属两个独立的服务进程。
// 完整权限进程启动时不装 Git 守卫入口；受守卫进程的每条高危 Git 命令都确认。
// 权限是进程属性，不靠共享标记文件或命令继承的线程编号区分，换权限即换进程，没有残留授权。
struct Service {
    tx:Sender<Message>,
    // 进程层级。None 只用于测试里的本地队列替身，不代表任何真实进程。
    full:Option<bool>,
    worker:std::sync::Mutex<Option<thread::JoinHandle<()>>>,
    pub pid:Arc<std::sync::atomic::AtomicU32>,
}

impl Drop for Service {
    fn drop(&mut self) { let _=self.tx.send(Message::Shutdown); }
}

// 同一次启动派生的会话共用一个池：按层级各至多一个服务进程，会话编号在池内唯一。
#[derive(Default)]
struct Pool {
    next:AtomicUsize,
    services:std::sync::Mutex<[std::sync::Weak<Service>;2]>,
}

impl Pool {
    fn key(&self)->usize { self.next.fetch_add(1,Ordering::Relaxed) }
    fn spawn(self:&Arc<Self>,full:bool,directory:Option<PathBuf>,first:Option<(usize,Sender<Event>)>)->Arc<Service> {
        let (tx,rx)=mpsc::channel();
        let pipe=tx.clone();
        let pid=Arc::new(std::sync::atomic::AtomicU32::new(0));
        let child=pid.clone();
        let worker=thread::spawn(move || {
            let mut hub=Hub { full,..Hub::default() };
            if let Some((key,events))=first { hub.attach(key,events); }
            let result=hub.run(pipe,&rx,directory,&child);
            child.store(0,Ordering::Release);
            if let Err(e)=result {
                for lane in hub.lanes.values() { lane.emit(Event::Closed(e.clone())); }
            }
        });
        let service=Arc::new(Service { tx,full:Some(full),worker:std::sync::Mutex::new(Some(worker)),pid });
        self.services.lock().unwrap()[usize::from(full)]=Arc::downgrade(&service);
        service
    }
}

pub struct Client {
    key:usize,
    service:Arc<Service>,
    pool:Arc<Pool>,
    pub events:Receiver<Event>,
}

impl Client {
    #[cfg(test)]
    pub(crate) fn local_queue() -> (Self,Sender<Event>,impl Fn()->Option<String>) {
        let (tx,rx)=mpsc::channel();
        let (emit,events)=mpsc::channel();
        let service=Arc::new(Service { tx,full:None,worker:Default::default(),pid:Default::default() });
        (Self { key:1,service,pool:Default::default(),events },emit,move ||match rx.try_recv().ok()? {
            Message::Input(1,Input::Prompt(prompt,..))=>Some(prompt.text),
            _=>None,
        })
    }

    /// 测试用：读回发出的一轮随消息显式带上的模型与推理档位。
    #[cfg(test)]
    pub(crate) fn local_settings() -> (Self,impl Fn()->Option<Option<Settings>>) {
        let (tx,rx)=mpsc::channel();
        let (_emit,events)=mpsc::channel();
        let service=Arc::new(Service { tx,full:None,worker:Default::default(),pid:Default::default() });
        (Self { key:1,service,pool:Default::default(),events },move ||loop {
            if let Message::Input(1,Input::Prompt(_,_,_,settings))=rx.try_recv().ok()? { return Some(settings) }
        })
    }

    /// 测试用：读回发出的一轮的文字、是否临时线程与权限。
    #[cfg(test)]
    pub(crate) fn local_probe() -> (Self,impl Fn()->Option<(String,bool,Access)>) {
        let (tx,rx)=mpsc::channel();
        let (_emit,events)=mpsc::channel();
        let service=Arc::new(Service { tx,full:None,worker:Default::default(),pid:Default::default() });
        (Self { key:1,service,pool:Default::default(),events },move ||match rx.try_recv().ok()? {
            Message::Input(1,Input::Prompt(prompt,temporary,access,_))=>Some((prompt.text,temporary,access)),
            _=>None,
        })
    }

    #[cfg(test)]
    pub(crate) fn local_rollout(path:PathBuf)->Self {
        let (tx,rx)=mpsc::channel();
        let (emit,events)=mpsc::channel();
        let entry=Entry { id:"saved".into(),title:String::new(),updated:0,path,model:"test-model".into(),effort:"high".into() };
        emit.send(Event::ReadRollout(entry.clone())).unwrap();
        let worker=thread::spawn(move ||{
            if let Ok(Message::Input(1,Input::Read(selected,result)))=rx.recv() {
                assert_eq!(entry,selected);
                emit.send(match result { Ok(())=>Event::Restored(entry),Err(e)=>Event::NotLoaded(e) }).unwrap();
            }
        });
        let service=Arc::new(Service { tx,full:None,worker:std::sync::Mutex::new(Some(worker)),pid:Default::default() });
        Self { key:1,service,pool:Default::default(),events }
    }

    #[cfg(test)]
    pub fn start() -> Self { Self::launch(None) }

    // 首个会话进受守卫进程。完整权限进程等真正发出完整权限的一轮时才启动。
    pub(crate) fn launch(directory:Option<PathBuf>) -> Self {
        let pool=Arc::new(Pool { next:AtomicUsize::new(2),..Default::default() });
        let (first,events)=mpsc::channel();
        let service=pool.spawn(false,directory,Some((1,first)));
        Self { key:1,service,pool,events }
    }

    #[cfg(test)]
    pub fn fork(&self) -> Option<Self> { self.fork_at(&workspace().ok()?) }

    pub fn fork_at(&self,dir:&std::path::Path) -> Option<Self> { Self::attach(self.service.clone(),self.pool.clone(),dir) }

    fn attach(service:Arc<Service>,pool:Arc<Pool>,dir:&std::path::Path) -> Option<Self> {
        let key=pool.key();
        let (tx,events)=mpsc::channel();
        service.tx.send(Message::Attach(key,tx,dir.to_owned())).ok()?;
        Some(Self { key,service,pool,events })
    }

    pub fn full(&self)->bool { self.service.full==Some(true) }

    // 本轮权限与所在进程不符时，在同一池里换到对应层级的进程，原线程在新进程里恢复。
    // 旧连接随之断开并卸载线程。调用方只在空闲时调用。
    pub fn bind(&mut self,access:Access,dir:&std::path::Path,thread:&str)->bool {
        let full=access==Access::Full;
        if self.service.full.is_none_or(|f|f==full) { return true }
        let live=self.pool.services.lock().unwrap()[usize::from(full)].upgrade();
        let next=live.and_then(|s|Self::attach(s,self.pool.clone(),dir)).or_else(||{
            let service=self.pool.spawn(full,Some(dir.to_owned()),None);
            Self::attach(service,self.pool.clone(),dir)
        });
        let Some(next)=next else { return false };
        if !thread.is_empty() && !next.reopen(thread) { return false }
        *self=next;
        true
    }

    pub fn process(&self) -> Arc<std::sync::atomic::AtomicU32> { self.service.pid.clone() }
    #[cfg(test)]
    pub fn pid(&self) -> u32 { self.service.pid.load(Ordering::Acquire) }

    fn post(&self,input:Input) -> bool { self.service.tx.send(Message::Input(self.key,input)).is_ok() }

    pub fn send(&self,text:Prompt,temporary:bool,access:Access,settings:Option<Settings>) -> bool {
        self.post(Input::Prompt(text,temporary,access,settings))
    }
    /// 发送前告诉服务这条会话要隐藏哪些技能。名单没变时什么都不做。
    pub fn hide_skills(&self,skills:String)->bool { self.post(Input::Skills(skills)) }
    pub fn inspect(&self) -> bool { self.post(Input::Inspect) }
    pub fn steer(&self,token:TurnId,prompt:Prompt)->bool { self.post(Input::Steer(token,prompt)) }
    pub fn reply(&self,request:RequestKey,reply:Reply) -> bool { self.post(Input::Reply(request,reply)) }
    pub fn list(&self) -> bool { self.post(Input::List) }
    // Entry 的记录路径只能来自已核对工作目录和来源的列表。
    pub fn open(&self,entry:Entry) -> bool { self.post(Input::Resume(entry)) }
    // 只传读取结果。记录内容和异步展开所需的索引归读取方所有。
    pub fn read_receipt(&self,entry:Entry)->impl FnOnce(Result<(),String>)+use<> {
        let tx=self.service.tx.clone();
        let key=self.key;
        move |result|{ let _=tx.send(Message::Input(key,Input::Read(entry,result))); }
    }

    pub fn reopen(&self,id:&str)->bool { self.post(Input::Reopen(id.into())) }
    pub fn new_thread(&self) { self.post(Input::New); }
    pub fn stop(&self) { self.post(Input::Stop); }

    // 仅退出窗口时等待最后一个服务。关闭单条会话不会等待其他回复。
    #[cfg(test)]
    pub fn shutdown(self) {
        if Arc::strong_count(&self.service)==1 { self.shutdown_workspace(); }
    }

    pub fn shutdown_workspace(&self) {
        let services=self.pool.services.lock().unwrap().iter().filter_map(std::sync::Weak::upgrade).chain([self.service.clone()]).collect::<Vec<_>>();
        for service in &services { let _=service.tx.send(Message::Shutdown); }
        for service in services {
            let worker=service.worker.lock().unwrap().take();
            if let Some(worker)=worker { let _=worker.join(); }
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
    // 本进程的层级。完整权限进程只接完整权限的轮次，受守卫进程只接只读和审批。
    full:bool,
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

    fn admits(&self,input:&Input)->bool { !matches!(input,Input::Prompt(_,_,access,_) if (*access==Access::Full)!=self.full) }

    fn taken(&self,key:usize,id:&str) -> bool {
        !id.is_empty() && self.lanes.iter().any(|(&k,l)|k!=key &&
            (l.state.thread_id==id || l.state.resume==id || l.state.reading==id))
    }

    fn run(&mut self,pipe:Sender<Message>,inbox:&Receiver<Message>,directory:Option<PathBuf>,pid:&std::sync::atomic::AtomicU32) -> Result<(),String> {
        let launcher=super::executable().ok_or(tr("未找到 Codex，请安装命令行工具并加入 PATH","Codex not found. Install the CLI and add it to PATH"))?;
        let cwd = match directory { Some(path)=>path, None=>workspace()? };
        // 共享进程只占用自管目录。首个会话及后续会话的项目路径分别交给协议层。
        let mut cmd=server_command(launcher)?;
        // 完整权限进程不装守卫入口，命令直接找到真实的 git/gh/glab。受守卫进程的入口随进程存亡。
        let _commands=if self.full { crate::guard::plain(&mut cmd)?; None } else { Some(crate::guard::codex(&mut cmd)?) };
        let (mut child,mut job) = crate::process::launch(&mut cmd,"Codex").map_err(|e| format!("{} · {e}",tr("无法启动 Codex","Could not start Codex")))?;
        pid.store(child.id(),Ordering::Release);
        let stream=pipe;
        let stdout = child.stdout.take().unwrap();
        let mut stdin = ChildStdin::new(child.stdin.take().unwrap());
        thread::spawn(move || {
            for line in crate::process::lines(stdout) {
                if stream.send(Message::Line(line)).is_err() { return }
            }
            let _ = stream.send(Message::Eof);
        });
        let result = self.serve(&mut stdin,inbox,&cwd.to_string_lossy());
        drop(stdin);
        // 先让 stdio 服务通过 EOF 正常退出。超时只回收本次启动的子进程。
        for _ in 0..40 {
            if child.try_wait().ok().flatten().is_some() { break }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        job.finish(result.is_err());
        result
    }

    fn serve(&mut self,out:&mut ChildStdin,inbox:&Receiver<Message>,cwd:&str) -> Result<(),String> {
        self.seq=1;
        request(out,1,"initialize",r#"{"clientInfo":{"name":"deckline_workbench","title":"Deckline Workbench","version":"0.3.0"},"capabilities":{"experimentalApi":false}}"#)?;
        let init=Instant::now()+Duration::from_secs(45);
        let mut ready=false;
        let mut queue=VecDeque::new();
        loop {
            let now=Instant::now();
            if !ready && now>=init { return Err(tr("Codex 初始化超时，请检查登录和网络","Codex took too long to start. Check your sign-in and network").into()) }
            let expired=self.lanes.iter().filter(|(_,l)|l.state.deadline.is_some_and(|d|now>=d)).map(|(&k,_)|k).collect::<Vec<_>>();
            for k in expired {
                self.lanes[&k].emit(Event::Closed(tr("Codex 无响应，已断开当前会话，请核对执行结果","Codex stopped responding and this chat was disconnected. Check what already ran").into()));
                self.detach(k,out)?;
            }
            let next=self.lanes.values().flat_map(|l|[l.state.inspect.deadline,l.state.deadline]).flatten().chain((!ready).then_some(init)).min();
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
                Message::Eof=>return Err(tr("Codex 服务已退出，请重新连接","Codex exited. Reconnect to continue").into()),
                Message::Input(key,Input::Stop) if !ready=>{
                    queue.retain(|m|!matches!(m,Message::Input(k,Input::Prompt(..)) if *k==key));
                    if let Some(l)=self.lanes.get(&key) { l.emit(Event::Stopped); }
                    continue
                }
                Message::Input(..) if !ready=>{ queue.push_back(message); continue }
                Message::Input(key,input)=>(key,input),
                Message::Line(line)=>{
                    let line=line?;
                    let Some(j)=Json::parse(&line) else { continue };
                    let method=field(&j,"method");
                    if !ready && method.is_empty() && j.get("id").num()==Some(1.) {
                        if !matches!(j.get("error"),Json::Null) {
                            return Err(format!("{} · {}",tr("Codex 初始化失败","Codex failed to start up"),field(j.get("error"),"message")))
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
                        return Err(tr("服务返回了其他会话的编号，已停止连接","Codex returned another chat's ID. Disconnected").into())
                    }
                    (key,Input::Line(line,j))
                }
            };
            if let Input::Reopen(id)=&input && self.taken(key,id) {
                if let Some(lane)=self.lanes.remove(&key) { lane.emit(Event::Closed(tr("会话已在其他位置打开，消息未发送","This chat is open somewhere else. Message not sent").into())); }
                continue
            }
            // 进程层级与本轮权限不符时拒收，绝不在受守卫进程里跑完整权限，也不在免守卫进程里跑审批或只读。
            if !self.admits(&input) {
                if let Some(lane)=self.lanes.get(&key) { lane.emit(Event::Closed(crate::language::tr("会话权限与服务进程不符，消息未发送","Access does not match the service. Message not sent.").into())); }
                self.detach(key,out)?;
                continue
            }
            if let Input::Resume(entry)=&input && self.taken(key,&entry.id) {
                if let Some(lane)=self.lanes.get(&key) { lane.emit(Event::NotLoaded(tr("会话已在其他位置打开","This chat is open somewhere else").into())); }
                continue
            }
            let Some(lane)=self.lanes.get_mut(&key) else { continue };
            let prev=self.seq;
            let directory=lane.directory.as_deref().unwrap_or(cwd);
            let stop=matches!(input,Input::Stop);
            let result=lane.state.handle(out,&mut self.seq,input,&lane.events,directory);
            if let Err(e)=result {
                lane.emit(Event::Closed(e));
                self.detach(key,out)?;
                continue
            }
            lane.state.timeout(stop && (lane.state.starting.is_some() || !lane.state.turn.id.is_empty() || lane.state.opening.is_some()));
            for n in prev+1..=self.seq { self.owners.insert(n,key); }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 完整权限与受守卫的轮次分属两个进程。进程只收同层级的轮次；换权限时换到对应进程并恢复原线程，旧连接断开。
    #[test]
    fn full_and_guarded_turns_never_share_a_service_process() {
        let prompt=|access|Input::Prompt("hi".into(),false,access,None);
        let guarded=Hub::default();
        let full=Hub { full:true,..Hub::default() };
        assert!(guarded.admits(&prompt(Access::Read)) && guarded.admits(&prompt(Access::Review)) && !guarded.admits(&prompt(Access::Full)));
        assert!(full.admits(&prompt(Access::Full)) && !full.admits(&prompt(Access::Review)) && !full.admits(&prompt(Access::Read)));
        assert!(guarded.admits(&Input::List) && full.admits(&Input::Stop));

        // 用两个本地队列代替两个进程，核对换层级的路由。
        let pool=Arc::new(Pool { next:AtomicUsize::new(2),..Default::default() });
        let fake=|full:bool|{
            let (tx,rx)=mpsc::channel();
            (Arc::new(Service { tx,full:Some(full),worker:Default::default(),pid:Default::default() }),rx)
        };
        let (low,low_rx)=fake(false);
        let (high,high_rx)=fake(true);
        *pool.services.lock().unwrap()=[Arc::downgrade(&low),Arc::downgrade(&high)];
        let dir=std::path::Path::new("C:/repo");
        let mut client=Client::attach(low.clone(),pool.clone(),dir).unwrap();
        let first=client.key;
        assert!(!client.full() && client.bind(Access::Review,dir,"t-1") && client.key==first);
        assert!(client.bind(Access::Full,dir,"t-1") && client.full());
        let moved=client.key;
        assert_ne!(moved,first);
        let got=high_rx.try_iter().collect::<Vec<_>>();
        assert!(matches!(&got[0],Message::Attach(k,_,d) if *k==moved && d==dir));
        assert!(matches!(&got[1],Message::Input(k,Input::Reopen(id)) if *k==moved && id=="t-1"));
        // 旧连接断开，原进程卸载线程。
        let old=low_rx.try_iter().collect::<Vec<_>>();
        assert!(old.iter().any(|m|matches!(m,Message::Detach(k) if *k==first)));
        // 改回审批：回到受守卫进程，新会话没有线程时不恢复。
        assert!(client.bind(Access::Read,dir,"") && !client.full());
        assert!(high_rx.try_iter().any(|m|matches!(m,Message::Detach(k) if k==moved)));
        assert!(low_rx.try_iter().all(|m|!matches!(m,Message::Input(_,Input::Reopen(_)))));
        // 对应层级进程已退出时另起一个，不借用另一层级。
        drop(high);
        drop(high_rx);
        assert!(pool.services.lock().unwrap()[1].upgrade().is_none());
    }

    #[test]
    fn shared_runtime_is_outside_the_session_directory() {
        let cmd=server_command("codex".into()).unwrap();
        let runtime=cmd.get_current_dir().unwrap();
        assert!(runtime.is_absolute() && runtime.ends_with("Deckline/Workbench/Runtime/Codex"));
        assert!(!cmd.get_envs().any(|(name,_)|name=="CODEX_HOME"));
    }

    #[test]
    #[ignore="需要本机 Codex，使用独立 CODEX_HOME 与两个项目配置"]
    fn live_shared_project_configs() {
        let tmp=crate::config::TempDir(crate::config::temp_path());
        let home=tmp.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut global=String::from("model_reasoning_effort = 'high'\n");
        let paths=[tmp.0.join("A"),tmp.0.join("B")];
        for (dir,name) in paths.iter().zip(["project-a","project-b"]) {
            std::fs::create_dir_all(dir.join(".codex")).unwrap();
            std::fs::write(dir.join(".codex/config.toml"),format!("model = '{name}'\n")).unwrap();
            global+=&format!("[projects.'{}']\ntrust_level = 'trusted'\n",dir.display());
        }
        std::fs::write(home.join("config.toml"),global).unwrap();
        let mut cmd=server_command(super::super::executable().unwrap()).unwrap();
        let (mut child,mut job)=crate::process::launch(cmd.env("CODEX_HOME",&home),"Codex").unwrap();
        let mut pipe=ChildStdin::new(child.stdin.take().unwrap());
        let mut lines=crate::process::lines(child.stdout.take().unwrap());
        let mut response=|id:usize|loop {
            let line=lines.next().unwrap().unwrap();
            if let Some(v)=Json::parse(&line) && v.get("id").num()==Some(id as f64) { break v }
        };
        request(&mut pipe,1,"initialize",r#"{"clientInfo":{"name":"deckline_workbench","version":"0.3.0"}}"#).unwrap();
        response(1);
        write(&mut pipe,r#"{"method":"initialized"}"#).unwrap();
        for (i,expected) in [(0,"project-a"),(1,"project-b"),(0,"project-a")] {
            let cwd=quote(&paths[i].to_string_lossy());
            request(&mut pipe,2,"config/read",&format!(r#"{{"cwd":{cwd},"includeLayers":false}}"#)).unwrap();
            let reply=response(2);
            let cfg=reply.get("result").get("config");
            assert_eq!(field(cfg,"model_reasoning_effort"),"high");
            assert_eq!(field(cfg,"model"),expected);
        }
        drop(pipe);
        child.wait().unwrap();
        job.finish(false);
    }

    #[test]
    #[ignore="需要本机 Codex，只读取两个空目录的会话列表"]
    fn live_shared_service_releases_first_directory() {
        let tmp=crate::config::TempDir(crate::config::temp_path());
        let (a,b)=(tmp.0.join("A"),tmp.0.join("B"));
        for dir in [&a,&b] { std::fs::create_dir_all(dir).unwrap(); }
        let first=Client::launch(Some(a.clone()));
        let second=first.fork_at(&b).unwrap();
        let list=|client:&Client|{
            assert!(client.list());
            loop {
                match client.events.recv_timeout(Duration::from_secs(50)).unwrap() {
                    Event::Listed(rows)=>{ assert!(rows.is_empty()); break }
                    Event::Closed(e)=>panic!("{e}"),
                    _=>{}
                }
            }
        };
        list(&first);
        list(&second);
        let pid=first.pid();
        assert_ne!(pid,0);
        drop(first);
        list(&second);
        std::fs::remove_dir(&a).unwrap();
        list(&second);
        assert_eq!(second.pid(),pid);
        eprintln!("shared Codex pid {pid}, A removed, B still responding");
        second.shutdown();
    }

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
