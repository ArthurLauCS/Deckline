//! 只有这个线程改变会话和审批状态。读写管道、模型和目录查询各自等待，不占用窗口线程。
use crate::{codex::{self,Access,Event},claude,dispatch,gemini,guard,journal::{Frame,Journal,packet},json::Json,language::tr,transport::Pipe,wire::*};
use std::{collections::HashMap,sync::{Arc,mpsc,atomic::Ordering},time::{Instant,Duration},thread,path::Path};

pub(crate) fn host_caps()->u64 {
    caps::ALL|caps::STEER|caps::FILES|caps::BUILD|(caps::current_build()<<caps::BUILD_SHIFT)
}

type Out=mpsc::SyncSender<Frame>;
enum Input { Online(Out,u32),Command(Command),Offline,Models(u64,Event) }

fn listen(pipe:Arc<Pipe>,instance:String,tx:mpsc::SyncSender<Input>) {
    while pipe.accept() {
        let serve=||->Option<thread::JoinHandle<()>> {
            let pid=pipe.peer(true)?;
            let hello=Hello {protocol_version:VERSION,host_instance_id:instance.clone(),pid:std::process::id()};
            pipe.write(&hello.encode())?;
            let ui=pipe.read::<Hello>(5000)?;
            if ui.pid!=pid || ui.protocol_version!=VERSION || ui.host_instance_id!=instance { return None }
            let (out,writer)=pipe.writer();
            tx.send(Input::Online(out,pid)).ok()?;
            while let Some(cmd)=pipe.receive::<Command>() {
                if cmd.instance!=instance || tx.send(Input::Command(cmd)).is_err() { break }
            }
            tx.send(Input::Offline).ok()?;
            Some(writer)
        };
        let writer=serve();
        // 先解除旧读写，再复用监听句柄。旧写线程不能跨到下一次连接。
        pipe.disconnect();
        if let Some(w)=writer { let _=w.join(); }
    }
}

enum Model { Codex(codex::Client),Claude(claude::Session),Gemini(gemini::Session) }
impl Model {
    fn stop(&self) { match self { Self::Codex(c)=>c.stop(),Self::Claude(c)=>c.stop(),Self::Gemini(c)=>c.stop() } }
    fn next(&mut self)->Result<Event,mpsc::TryRecvError> {
        match self { Self::Codex(c)=>c.events.try_recv(),Self::Claude(c)=>c.next(),Self::Gemini(c)=>c.next() }
    }
}

#[derive(Default)]
struct Lane {
    approvals:HashMap<u64,guard::Scope>,
    proof:Option<crate::receipt::Proof>,service:String,agent:String,
    receipts:HashMap<u64,Journal>,turns:std::collections::HashSet<u64>,
    log:Journal,model:Option<Model>,guard:Option<guard::Session>,dispatch:Option<dispatch::Turn>,
    started:Option<Instant>,steering:Option<codex::Prompt>,
    /// 最近一次真实进度事件的时刻。接回时据此告诉窗口真实的静默时长。
    heard:Option<Instant>,
    pane:u64,title:String,dir:std::path::PathBuf,pid:u32,reading:bool,inspecting:bool,
    /// 发起这一轮的稳定工作区身份。旧工作台不带时为空，只按实际目录核对。
    space:String,
    /// 最近一次完整交给队长的分工说明和此后的轮数。每十轮重新给一次，压缩上下文后也不会丢。
    guide:(String,usize),
}
impl Lane {
    fn busy(&self)->bool {
        !self.receipts.is_empty() || self.log.busy() || self.reading || self.inspecting || self.dispatch.is_some() || self.guard.as_ref().is_some_and(|g|g.pending_handle().is_some())
    }
    fn locate(&self,frame:u64) {
        if let Some(g)=&self.guard { g.locate(frame as isize,if frame==0 {0} else {self.pane as isize}); }
    }
    fn publish(&mut self,frame:u64,agent:&str,key:&str)->Option<Data> {
        if key.is_empty() { return None }
        self.guard=guard::Session::publish(agent,key,&self.title,&self.dir,frame as isize,self.pane as isize);
        self.guard.as_ref().map(|_|Data::Guard(key.into()))
    }
    fn stop(&mut self) {
        if let Some(m)=&self.model { m.stop(); }
        self.dispatch=None;
    }
    fn close(&mut self,deadline:Instant) {
        if self.log.running { self.stop(); }
        match &mut self.model {
            Some(Model::Claude(c))=>{ c.begin_shutdown(); c.finish_shutdown(deadline); }
            Some(Model::Gemini(c))=>c.shutdown(deadline),
            _=>{}
        }
    }
}

struct Host {
    instance:String,root:Option<codex::Client>,lanes:HashMap<u64,Lane>,out:Option<Out>,frame:u64,
    peer:u32,parked:String,attached:bool,hold:bool,last_req:u64,queries:usize,tx:mpsc::SyncSender<Input>,shutdown:bool,
}
impl Host {
    fn busy(&self)->bool { self.hold || self.queries!=0 || self.lanes.values().any(Lane::busy) }
    fn send(&mut self,frame:Frame) {
        if self.out.as_ref().is_some_and(|out|out.send(frame).is_err()) { self.out=None; }
    }
    fn notify(&mut self,id:u64,turn:u64,data:Data) { self.send(packet(&self.instance,id,turn,0,data)); }
    fn emit(&mut self,id:u64,data:Data) {
        let lane=self.lanes.get_mut(&id).unwrap();
        if matches!(&data,Data::Event(e) if e.progress()) || matches!(data,Data::Begin(..)|Data::Steering(..)) { lane.heard=Some(Instant::now()); }
        if lane.log.running {
            if let Data::Event(Event::Ready{id,..})=&data { lane.service=id.clone(); }
            let done=matches!(data,Data::Event(Event::Done));
            let frame=lane.log.push(&self.instance,id,data);
            if done && let Some(proof)=lane.proof.take() && lane.guard.as_ref().is_none_or(|g|g.blocked().is_none()) {
                lane.log.seal(&proof,&lane.service);
            }
            if self.attached { self.send(frame); }
        } else if self.attached { let turn=lane.log.turn; self.notify(id,turn,data); }
    }
    fn connect(&mut self,id:u64,dir:&Path) {
        if self.root.as_ref().is_some_and(|r|matches!(r.events.try_recv(),Ok(Event::Closed(_))|Err(mpsc::TryRecvError::Disconnected))) { self.root=None; }
        let root=self.root.get_or_insert_with(||codex::Client::launch(Some(dir.to_owned())));
        let lane=self.lanes.entry(id).or_default();
        if lane.model.is_none() {
            lane.dir=dir.into();
            lane.model=root.fork_at(dir).map(Model::Codex);
        }
    }
    /// 先登记本轮身份，再做任何可能失败的检查：拒收时的失败回报必须带着本轮轮次，工作台才能认领并保留原稿。
    fn open_turn(&mut self,id:u64,turn:u64) {
        let lane=self.lanes.entry(id).or_default();
        if lane.log.turn==turn && lane.log.running { return }
        lane.guard=None;
        if lane.log.terminal.is_some() { lane.receipts.insert(lane.log.turn,std::mem::take(&mut lane.log)); }
        lane.log=Journal::default();
        lane.turns.insert(turn);
        lane.log.turn=turn;
        lane.log.running=true;
    }
    fn start(&mut self,id:u64,turn:u64,mut s:Start)->Result<(),String> {
        // 本机 Codex 规则放行的常规命令照常发送，界面另行提示；高危 Git 仍由受守卫进程逐条确认。
        self.open_turn(id,turn);
        if self.lanes.get(&id).is_some_and(|l|l.model.is_some() && !l.dir.as_os_str().is_empty()
            && crate::projects::key(&l.dir)!=crate::projects::key(&s.dir)) {
            return Err(tr("会话工作目录已变化，未发送，请重新打开目标工作树","Session directory changed. Open the target worktree again.").into())
        }
        if s.agent=="Codex" { self.connect(id,&s.dir); }
        let lane=self.lanes.get_mut(&id).unwrap();
        lane.approvals.clear();
        lane.started=Some(Instant::now());
        lane.steering=None;
        lane.dir=s.dir.clone();
        lane.pane=s.pane;
        lane.title=s.title;
        lane.proof=None;
        lane.service=s.id.clone();
        lane.space=std::mem::take(&mut s.space);
        lane.agent=s.agent.clone();
        if !s.dispatch && !s.temporary && let Some(tag)=s.previous.strip_prefix("order/") {
            crate::receipt::claim(tag).map_err(|_|tr("已提交过这一步或无法保存派单记录，未重复发送","Step already submitted or record unavailable. Nothing resent."))?;
            lane.proof=Some(crate::receipt::Proof {host:self.instance.clone(),session:id,turn,dir:s.dir.clone(),agent:s.agent.clone(),tag:tag.into()});
        }
        let mut guard_id=s.id.clone();
        match s.agent.as_str() {
            "Claude"=>{
                let same=matches!(&lane.model,Some(Model::Claude(c)) if c.project.as_ref().map_or(s.temporary,|p|p.id==s.id && p.dir==s.dir && p.access==s.access && p.profile.hide==s.profile.hide));
                if !same {
                    let mut session=claude::Session::new(Default::default());
                    if !s.temporary {
                        let mut p=claude::project::Project::reopen(&s.dir,&s.id,s.access).ok_or(tr("无法接回 Claude 项目会话","Cannot reopen the Claude project session"))?;
                        p.resume=s.resume;
                        p.profile=s.profile.clone();
                        session.project=Some(p);
                    }
                    lane.model=Some(Model::Claude(session));
                }
            }
            "Gemini"=>{
                let mut g=Json::parse(&s.archive).and_then(|v|gemini::Session::load(&v)).ok_or(tr("无法读取 Gemini 会话记录","Cannot load the Gemini session"))?;
                // 启动帧给出的编号与存档里的 Gemini 编号必须一致，不一致就不接手，防止接错会话。
                // 带工作区身份的新启动记录必须双向一致：启动编号为空而内层已有编号，同样拒收，不当通配。
                let access=match g.access() { gemini::Access::Read=>Access::Read,gemini::Access::Review=>Access::Review,gemini::Access::Full=>Access::Full };
                if access!=s.access {
                    return Err(tr("Gemini 权限与存档不一致，未发送","Gemini access does not match its archive. Not sent.").into())
                }
                if !gemini_ids_agree(&s.id,g.id(),!lane.space.is_empty()) {
                    return Err(tr("Gemini 会话编号与存档不一致，未发送","The Gemini session id does not match its archive. Not sent.").into())
                }
                guard_id=g.prepare_guard().into();
                g.profile=s.profile.clone();
                g.files=std::mem::take(&mut s.files);
                // 运行中就用 Gemini 自己的服务编号，接回时与后台保存的成员编号一致；新会话为空，按通配处理。
                lane.service=g.id().to_owned();
                lane.model=Some(Model::Gemini(g));
            }
            // 完整权限与受守卫的轮次在不同进程里跑。换层级时在对应进程恢复原线程，旧连接断开。
            "Codex"=>if let Some(Model::Codex(c))=&mut lane.model && !c.bind(s.access,&s.dir,if s.temporary { "" } else { &s.id }) {
                lane.model=None;
            },
            _=>return Err(tr("无法识别模型服务","Unknown model provider").into()),
        }
        // 客户端自带的指令原样送出，后面不能跟任何说明。
        if s.dispatch && s.profile.team && !s.temporary && !crate::profile::native_command(&s.prompt.text) {
            let same=lane.guide.0==s.profile.guide;
            let guide=if same && !lane.guide.1.is_multiple_of(10) { crate::language::tr("沿用这条会话已给出的团队约定和流程。","Keep following the team rules and the flow already given in this chat.") } else { &s.profile.guide };
            lane.guide.1=if same { lane.guide.1+1 } else { 1 };
            let endpoint=if s.access==Access::Read { None } else { match &mut lane.model {
                Some(Model::Claude(c))=>c.dispatch_endpoint(),Some(Model::Gemini(g))=>g.dispatch_endpoint(),_=>None
            }};
            lane.dispatch=dispatch::Turn::begin(&mut s.prompt.text,&s.dir,endpoint,guide);
            lane.guide.0=std::mem::take(&mut s.profile.guide);
            if lane.dispatch.as_ref().is_some_and(|t|t.continuation) && !s.previous.is_empty() {
                s.prompt.text.push_str(&crate::language::tr("\n上次任务号 {}，同任务续问时可用 follow。","\nThe last task number is {}. Use follow to continue the same task.").replace("{}",&s.previous));
            }
        }
        let guard=lane.publish(self.frame,&s.agent,&guard_id);
        let offer=lane.dispatch.as_ref().map(dispatch::Turn::identity);
        // 只有模型队列真正接收了消息，重连回放才可以用 Begin 确认它。
        let images=s.prompt.images.clone();
        match lane.model.as_mut() {
            Some(Model::Claude(c))=>c.submit_with_settings(s.prompt.text,&s.summary,s.settings)?,
            Some(Model::Gemini(g))=>g.submit_message(&s.dir,s.prompt.text,&s.summary,s.settings,s.prompt.images).map_err(String::from)?,
            Some(Model::Codex(c)) if c.hide_skills(s.profile.codex_skills()) && c.send(s.prompt,s.temporary,s.access,s.settings)=>{},
            _=>return Err(tr("后台连接已断开","Backend disconnected").into()),
        }
        self.emit(id,Data::Begin(s.summary,images));
        if let Some(data)=guard { self.emit(id,data); }
        if let Some((n,t,c))=offer { self.emit(id,Data::Dispatch(n,t,c)); }
        Ok(())
    }
    fn attach(&mut self,previous:String,frame:u64,cursors:Vec<Cursor>) {
        self.frame=frame;
        self.attached=true;
        self.hold=false;
        let same=previous==self.instance;
        let parked=std::mem::take(&mut self.parked);
        // 每行是一个完整的 JSON 任务，正文中的换行均已转义。只核对这条任务自己的活跃订阅。
        let mut jobs=Vec::new();
        if same {
            for line in parked.lines().map(|s|s.trim_end_matches(',')) {
                let Some(j)=Json::parse(line) else { continue };
                let members=j.get("members").arr();
                if !matches!(members.len(),2|3) { continue }
                // dir 是实际目录；带 space时它必须落在同一实际目录上，防止跨目录误投。
                let dir=j.get("dir").str().unwrap_or_default();
                // 同一实际目录上的主工作树与通用对话靠稳定身份区分：成员这一轮带了身份时必须与任务的一致。
                let space=j.get("space").str().unwrap_or(dir);
                // 带稳定身份的新记录里，成员服务编号必须与本轮实际编号完全一致；
                // 只有不带身份的旧记录才保留「空编号通配」的兼容。
                let legacy=j.get("space").str().is_none();
                let valid=crate::projects::same_root(j.get("space").str(),dir) && members.iter().all(|m|{
                    let [_,_,_,agent,turn,service,session,_]=m.arr() else { return false };
                    let (id,t)=(session.u64(),turn.u64());
                    id==0 || cursors.iter().any(|c|c.session_id==id && c.turn_id==t) &&
                        self.lanes.get(&id).is_some_and(|l|l.log.turn==t && dir==crate::projects::key(&l.dir) && (l.space.is_empty() || l.space==space)
                            && Some(l.agent.as_str())==agent.str() && (legacy && service.str()==Some("") || service.str()==Some(l.service.as_str())))
                });
                if valid { jobs.push(line); }
            }
        }
        // 先报能力位再报接回结果：工作台据此识别新旧后台，旧后台不发这一帧。
        self.notify(0,0,Data::Caps(host_caps()));
        self.notify(0,0,Data::Attached(format!("[{}]",jobs.join(","))));
        for cursor in cursors {
            let Cursor {session_id:id,turn_id:turn,last_seq,pane}=cursor;
            let Some(lane)=self.lanes.get_mut(&id).filter(|l|same && l.log.turn==turn) else {
                self.notify(id,turn,Data::Missing);
                continue
            };
            lane.pane=pane;
            lane.locate(frame);
            if let Some(tx)=&self.out {
                if lane.pid!=0 { let _=tx.send(packet(&self.instance,id,turn,0,Data::Process(lane.pid))); }
                if let Some(started)=lane.started { let _=tx.send(packet(&self.instance,id,turn,0,Data::Elapsed(started.elapsed().as_millis() as u64))); }
                lane.log.replay(&self.instance,id,last_seq,|f|{ let _=tx.send(f); });
                // 报最近真实事件的绝对时刻，工作台按自己的时钟换算，排队和传输的耗时不丢。
                if lane.log.running { let _=tx.send(packet(&self.instance,id,turn,0,Data::Quiet(quiet_stamp(lane.heard.or(lane.started))))); }
            }
        }
    }
    fn command(&mut self,c:Command) {
        if c.instance!=self.instance || c.req_id<=self.last_req { return }
        self.last_req=c.req_id;
        let (id,turn)=(c.session_id,c.turn_id);
        match c.action {
            Action::Attach {previous,frame,cursors} if !self.attached=>self.attach(previous,frame,cursors),
            _ if !self.attached=>return,
            Action::Detach(jobs)=>{
                self.parked=jobs;
                self.attached=false;
                // 交接数据已接收，先确认窗口可退出，再回收空闲连接。
                self.notify(0,0,Data::Shutdown);
                self.lanes.retain(|_,lane|lane.busy());
            }
            Action::ShutdownAll=>{ self.shutdown=true; }
            Action::Window(frame)=>{ self.frame=frame; for l in self.lanes.values() { l.locate(frame); } }
            Action::Language(en)=>crate::language::set(en),
            Action::Status=>self.notify(0,0,Data::Busy(self.busy())),
            Action::Hold(hold)=>self.hold=hold,
            Action::Models(refresh)=>{
                let tx=self.tx.clone();
                self.queries+=1;
                thread::spawn(move ||{
                    let event=gemini::acp::models(refresh).map_or_else(|e|Event::Failed(e.into()),Event::Models);
                    let _=tx.send(Input::Models(id,event));
                });
            }
            Action::Connect(dir) if !self.lanes.contains_key(&id)=>self.connect(id,&dir),
            Action::Start(s)=>{
                if turn==0 || self.lanes.get(&id).is_some_and(|l|l.turns.contains(&turn) || l.log.running) { return }
                if let Err(reason)=self.start(id,turn,s) {
                    // 失败回报带本轮轮次，工作台按这一轮认领，原稿保留。
                    self.open_turn(id,turn);
                    self.event(id,Event::Failed(reason));
                }
            }
            action=>{
                let Some(l)=self.lanes.get_mut(&id) else { return };
                if l.log.turn!=turn {
                    if let Action::AckTurn(seq)=action && l.receipts.get(&turn).is_some_and(|j|j.terminal==Some(seq)) {
                        l.receipts.remove(&turn);
                        if let Ok(file)=crate::receipt::file(id,turn) { let _=std::fs::remove_file(file); }
                    }
                    return
                }
                match action {
                    Action::Close=>{
                        let mut lane=self.lanes.remove(&id).unwrap();
                        lane.close(Instant::now());
                    }
                    Action::AckTurn(seq)=>{
                        if l.log.terminal==Some(seq) && let Ok(file)=crate::receipt::file(id,turn) { let _=std::fs::remove_file(file); }
                        l.log.ack(seq);
                        if !l.log.busy() && l.guard.as_ref().is_none_or(|g|g.pending_handle().is_none()) { l.guard=None; }
                    }
                    Action::Stop if l.log.running && !l.log.stopping=>{ l.stop(); self.emit(id,Data::Stopping); }
                    Action::Decide(key,reply)=>{
                        if !l.log.decide(&key,&reply) { return }
                        let scope=l.approvals.remove(&key.id);
                        let changed=matches!(reply,codex::Reply::Accept) && scope.as_ref()!=Some(&guard::Scope::capture(&l.dir));
                        let reply=if changed { codex::Reply::Decline } else { reply };
                        let sent=match &l.model {
                            Some(Model::Claude(c))=>c.reply(key.clone(),reply),Some(Model::Gemini(c))=>c.reply(key.clone(),reply),
                            Some(Model::Codex(c))=>c.reply(key.clone(),reply),None=>false,
                        };
                        if !sent { l.stop(); self.emit(id,Data::Stopping); return }
                        if changed { self.emit(id,Data::Event(Event::Activity(crate::language::tr("未执行。仓库、分支或远端配置已变化，请重新核对目标","Not run. The repository, branch or remote settings changed. Check the target again").into()))); }
                        self.emit(id,Data::Event(Event::Resolved(key)));
                    }
                    // Claude 在运行中追加不中断，回执由 Claude 回显后报回，与 Codex 共用同一套确认。
                    Action::Steer(p) if l.log.running && l.steering.is_none() && matches!(l.model,Some(Model::Claude(_)))=>{
                        let Some(Model::Claude(c))=&l.model else { return };
                        let copy=codex::Prompt {text:p.text.clone(),images:p.images.clone()};
                        if p.images.is_empty() && c.steer(turn,p.text) { l.steering=Some(copy); }
                        else { self.emit(id,Data::Event(Event::Steered(turn,false))); }
                    }
                    action=>if let Some(Model::Codex(client))=&l.model {
                        match action {
                            Action::Steer(p) if l.log.running && l.steering.is_none()=>{
                                let copy=codex::Prompt {text:p.text.clone(),images:p.images.clone()};
                                if client.steer(turn,p) { l.steering=Some(copy); }
                                else { self.emit(id,Data::Event(Event::Steered(turn,false))); }
                            }
                            Action::Inspect=>l.inspecting=client.inspect(),
                            Action::Open(e)=>l.reading=client.open(e),
                            Action::List=>l.reading=client.list(),
                            Action::Read(e,err)=>client.read_receipt(e)(err.map_or(Ok(()),Err)),
                            Action::Reopen(key)=>{ client.reopen(&key); }
                            Action::New=>client.new_thread(),
                            _=>{}
                        }
                    }
                }
            }
        }
    }
    fn proposal(&mut self,id:u64,end:bool) {
        let l=self.lanes.get_mut(&id).unwrap();
        let p=l.dispatch.as_ref().and_then(|t|t.receive_final(end));
        if end || p.is_some() { l.dispatch=None; }
        if let Some(p)=p { self.emit(id,Data::Proposal(p.encode())); }
    }
    fn event(&mut self,id:u64,event:Event) {
        let l=self.lanes.get_mut(&id).unwrap();
        match &event {
            Event::Closed(_)=>{ l.reading=false; l.inspecting=false; }
            Event::Listed(_)|Event::Restored(_)|Event::NotLoaded(_)=>l.reading=false,
            Event::Inspected=>l.inspecting=false,
            // 模型自带的耗时优先，其他模型以后台实际收到终态的时间为准。
            Event::Duration(_)=>l.started=None,
            Event::Ready{id:key,..} if l.guard.is_none()=>if let Some(g)=l.publish(self.frame,"Codex",key) { self.emit(id,g); },
            Event::Resolved(k)=>{ l.approvals.remove(&k.id); }
            Event::Steered(turn,ok) if *turn==l.log.turn=>{
                if let Some(prompt)=l.steering.take() && *ok { self.emit(id,Data::Steering(prompt.text,prompt.images)); }
            }
            Event::Request(r,_)=>{
                if matches!(r.kind,codex::RequestKind::Approval { .. }) { l.approvals.insert(r.id,guard::Scope::capture(&l.dir)); }
                let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                self.emit(id,Data::Deadline(r.id,now+3600));
            }
            _=>{}
        }
        let end=matches!(event,Event::Done|Event::Failed(_)|Event::Stopped|Event::Closed(_));
        if end {
            if let Some(start)=self.lanes.get_mut(&id).unwrap().started.take() {
                self.emit(id,Data::Event(Event::Duration(start.elapsed().as_millis() as u64)));
            }
            self.proposal(id,true);
            let l=self.lanes.get_mut(&id).unwrap();
            if let Some(Model::Gemini(g))=&l.model {
                let service=g.id().to_owned();
                let state=g.save_with_budget(&mut [12*1024*1024;2]);
                l.service=service;
                self.emit(id,Data::Archive(state));
            }
            let l=self.lanes.get_mut(&id).unwrap();
            if matches!(event,Event::Closed(_)) { l.model=None; }
            if !l.log.running { l.guard=None; }
        }
        self.emit(id,Data::Event(event));
    }
    fn pump(&mut self) {
        for id in self.lanes.keys().copied().collect::<Vec<_>>() {
            let l=self.lanes.get_mut(&id).unwrap();
            if l.log.running && !l.log.stopping && (l.log.expired() || l.log.full()) {
                l.stop();
                self.emit(id,Data::Stopping);
            }
            let l=self.lanes.get_mut(&id).unwrap();
            if let Some(Model::Codex(c))=&l.model {
                let pid=c.process().load(Ordering::Acquire);
                if l.pid!=pid { l.pid=pid; let t=l.log.turn; self.notify(id,t,Data::Process(pid)); }
            }
            self.proposal(id,false);
            // 只合并同一工具的相邻片段，先合并再编号。控制帧和终态绝不越过正文。
            let mut pending:Option<Event>=None;
            for _ in 0..128 {
                let l=self.lanes.get_mut(&id).unwrap();
                let Some(m)=&mut l.model else { break };
                if !l.log.running && matches!(m,Model::Gemini(_)) { break }
                let e=match m.next() {
                    Ok(e)=>e,Err(mpsc::TryRecvError::Empty)=>break,
                    Err(_)=>Event::Closed(tr("模型连接已断开","Model disconnected").into()),
                };
                match (&mut pending,&e) {
                    (Some(Event::Text(s)),Event::Text(delta)) if s.len()+delta.len()<=1024*1024=>{ s.push_str(delta); continue }
                    (Some(Event::ToolOutput{item,delta}),Event::ToolOutput{item:i,delta:d}) if item==i && delta.len()+d.len()<=256*1024=>{ delta.push_str(d); continue }
                    _=>{}
                }
                if let Some(part)=pending.take() { self.event(id,part); }
                if matches!(e,Event::Text(_)|Event::ToolOutput{..}) { pending=Some(e); continue }
                let closed=matches!(e,Event::Closed(_));
                self.event(id,e);
                if closed || self.lanes[&id].log.full() { break }
            }
            if let Some(part)=pending { self.event(id,part); }
        }
    }
}

pub fn run() {
    let Ok(pipe)=Pipe::listen() else { return };
    let Ok(guid)=(unsafe { windows::Win32::System::Com::CoCreateGuid() }) else { return };
    let instance=format!("{guid:?}");
    crate::process::cleanup();
    let (tx,rx)=mpsc::sync_channel(256);
    let mut h=Host {instance:instance.clone(),root:None,lanes:HashMap::new(),out:None,frame:0,peer:0,parked:String::new(),attached:false,hold:false,last_req:0,queries:0,tx:tx.clone(),shutdown:false};
    thread::spawn(move ||listen(pipe,instance,tx));
    let grace=std::env::var("DECKLINE_HOST_IDLE_MS").ok().and_then(|s|s.parse().ok()).unwrap_or(30000);
    let mut idle=None;
    loop {
        match rx.recv_timeout(Duration::from_millis(if h.busy() {12} else {80})) {
            Ok(Input::Online(out,pid))=>{
                h.out=Some(out);
                if h.peer!=pid { h.peer=pid; h.last_req=0; }
            }
            Ok(Input::Offline)=>{
                h.out=None;
                h.attached=false;
                h.frame=0;
                for l in h.lanes.values() { l.locate(0); }
            }
            Ok(Input::Command(c))=>h.command(c),
            Ok(Input::Models(id,e))=>{ h.queries-=1; h.notify(id,0,Data::Event(e)); }
            Err(_)=>{}
        }
        if h.shutdown { break }
        h.pump();
        if h.attached || h.busy() { idle=None; }
        else if idle.get_or_insert_with(Instant::now).elapsed()>=Duration::from_millis(grace) { break }
    }
    let deadline=Instant::now()+Duration::from_secs(8);
    for l in h.lanes.values_mut() { l.close(deadline); }
    if let Some(root)=h.root.take() { root.shutdown_workspace(); }
    h.lanes.clear();
    crate::process::cleanup();
    h.notify(0,0,Data::Shutdown);
    if h.shutdown { thread::sleep(Duration::from_millis(80)); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host()->Host {
        Host { instance:"live".into(),root:None,lanes:HashMap::new(),out:None,frame:0,peer:1,parked:String::new(),attached:true,hold:false,last_req:0,queries:0,tx:mpsc::sync_channel(1).0,shutdown:false }
    }
    fn command(req_id:u64,action:Action)->Command {
        Command { instance:"live".into(),req_id,session_id:4,turn_id:7,action }
    }
    #[test]
    fn attach_validates_each_order_even_with_a_stale_cursor() {
        let mut h=host();
        let (out,rx)=mpsc::sync_channel(16);
        h.out=Some(out);
        let l=h.lanes.entry(4).or_default();
        l.log.turn=7;
        l.agent="Claude".into();
        l.service="service".into();
        l.dir="C:/project".into();
        let valid=r#"{"dir":"c:\\project","members":[[1,0,1,"Gemini",2,"owner",0,2],[0,1,3,"Claude",7,"service",4,2]]}"#;
        let wrong=valid.replace("service","other");
        h.parked=format!("[\n{wrong},\n{valid}\n]");
        let cursor=|session_id,turn_id|Cursor {session_id,turn_id,last_seq:0,pane:0};
        h.attach("live".into(),1,vec![cursor(8,20),cursor(4,7)]);
        // 新后台在接回结果之前报能力位。
        assert!(matches!(Packet::decode(&rx.try_recv().unwrap()).unwrap().data,Data::Caps(c) if c==host_caps()));
        let first=Packet::decode(&rx.try_recv().unwrap()).unwrap();
        assert!(matches!(first.data,Data::Attached(s) if s==format!("[{valid}]")));
        assert!(matches!(Packet::decode(&rx.try_recv().unwrap()).unwrap().data,Data::Missing));
    }

    // 同一实际目录上的通用对话和主工作树靠稳定身份区分。成员这一轮带了身份，就只接回到同一身份的任务；
    // 旧工作台发起时退回只按实际目录核对。
    #[test]
    fn attach_matches_the_workspace_identity_recorded_at_start() {
        let general=r"c:\project\<general>";
        let order=|space:&str|format!(r#"{{"dir":"c:\\project","space":{},"members":[[1,0,1,"Gemini",2,"owner",0,2],[0,1,3,"Claude",7,"service",4,2]]}}"#,crate::json::quote(space));
        for (lane_space,job_space,ok) in [(general,general,true),(general,r"c:\project",false),("",general,true),(r"c:\project",general,false)] {
            let mut h=host();
            let (out,rx)=mpsc::sync_channel(16);
            h.out=Some(out);
            let l=h.lanes.entry(4).or_default();
            l.log.turn=7;
            l.agent="Claude".into();
            l.service="service".into();
            l.dir="C:/project".into();
            l.space=lane_space.into();
            let job=order(job_space);
            h.parked=format!("[\n{job}\n]");
            h.attach("live".into(),1,vec![Cursor {session_id:4,turn_id:7,last_seq:0,pane:0}]);
            let _caps=rx.try_recv().unwrap();
            let Data::Attached(s)=Packet::decode(&rx.try_recv().unwrap()).unwrap().data else { panic!() };
            assert_eq!(s==format!("[{job}]"),ok,"{lane_space} / {job_space}");
        }
    }

    #[test]
    fn detach_acknowledges_parked_state_without_stopping_the_task() {
        let mut h=host();
        let (out,rx)=mpsc::sync_channel(2);
        h.out=Some(out);
        let mut lane=Lane::default();
        lane.log.running=true;
        h.lanes.insert(4,lane);
        h.command(command(1,Action::Detach("checkpoint".into())));
        let ack=Packet::decode(&rx.try_recv().unwrap()).unwrap();
        assert!(matches!(ack.data,Data::Shutdown) && ack.session_id==0);
        assert_eq!(h.parked,"checkpoint");
        assert!(!h.attached && !h.shutdown && h.lanes[&4].log.running);
    }
    #[test]
    fn stale_instance_duplicate_and_wrong_turn_do_not_change_tasks() {
        let mut h=host();
        h.command(command(1,Action::Status));
        h.command(command(1,Action::ShutdownAll));
        h.command(Command {instance:"old".into(),..command(2,Action::ShutdownAll)});
        assert!(!h.shutdown);
        let mut lane=Lane::default();
        lane.log.turn=7;
        lane.log.running=true;
        h.lanes.insert(4,lane);
        h.command(Command { turn_id:6,..command(2,Action::Stop) });
        h.command(Command { session_id:5,..command(3,Action::Stop) });
        assert!(!h.lanes[&4].log.stopping);
        h.command(command(4,Action::Stop));
        assert!(h.lanes[&4].log.stopping && h.busy());
        h.event(4,Event::Stopped);
        assert!(h.busy());
        h.command(command(5,Action::AckTurn(2)));
        assert!(!h.busy());
    }
    #[test]
    fn orphaned_tool_and_pending_handoff_prevent_idle_exit() {
        let mut h=host();
        let lane=h.lanes.entry(4).or_default();
        lane.log.turn=7;
        lane.log.running=true;
        lane.log.tools.insert("tool".into());
        h.event(4,Event::Done);
        h.command(command(1,Action::AckTurn(1)));
        assert!(h.busy());
        h.command(command(2,Action::Close));
        assert!(!h.busy());
        h.command(command(3,Action::Hold(true)));
        assert!(h.busy());
    }
    // 静默时刻按 Unix 毫秒报，工作台据此区分新旧格式；没有记录时按当前时刻。
    #[test]
    fn quiet_reports_the_absolute_time_of_the_last_real_event() {
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let at=Instant::now().checked_sub(Duration::from_secs(40)).unwrap();
        let stamp=quiet_stamp(Some(at));
        assert!(stamp>QUIET_ABSOLUTE && now.abs_diff(stamp+40_000)<2_000,"{now} {stamp}");
        assert!(now.abs_diff(quiet_stamp(None))<2_000);
    }
    // 启动前就被拒收时，失败回报带的是这一轮的轮次，
    // 工作台按这一轮认领并保留原稿；上一轮的记录留作回执，不会因此异常退出。
    #[test]
    fn a_refused_start_reports_failure_on_its_own_turn() {
        let start=|archive:&str,id:&str|Start { agent:"Gemini".into(),dir:std::env::temp_dir(),id:id.into(),resume:false,temporary:false,access:Access::Read,
            settings:None,archive:archive.into(),title:String::new(),pane:0,prompt:codex::Prompt { text:"q".into(),images:Vec::new() },summary:"q".into(),
            dispatch:false,previous:String::new(),space:String::new(),profile:Default::default(),files:Vec::new() };
        let mut h=host();
        let (out,rx)=mpsc::sync_channel(16);
        h.out=Some(out);
        // 没有通道的会话：直接拒收也不会异常退出。
        h.command(command(1,Action::Start(start("",""))));
        let failed=|rx:&mpsc::Receiver<Arc<Vec<u8>>>|{
            let packets=rx.try_iter().map(|b|Packet::decode(&b).unwrap()).collect::<Vec<_>>();
            assert!(packets.iter().all(|p|(p.session_id,p.turn_id)==(4,7)),"所有回报都带本轮轮次");
            packets.into_iter().find_map(|p|match p.data { Data::Event(Event::Failed(r))=>Some(r),_=>None }).expect("有失败回报")
        };
        assert!(failed(&rx).contains("Gemini"));
        // 已有旧轮次的会话：失败回报带新轮次，旧轮次的记录转为回执。
        let mut h=host();
        let (out,rx)=mpsc::sync_channel(16);
        h.out=Some(out);
        let lane=h.lanes.entry(4).or_default();
        lane.log.turn=3;
        lane.log.terminal=Some(1);
        let archive=gemini::Session::with_access(gemini::Access::Read).save_with_budget(&mut [1024*1024;2]);
        h.command(command(2,Action::Start(start(&archive,"other-session"))));
        let r=failed(&rx);
        assert!(r.contains("不一致") || r.contains("does not match"),"{r}");
        assert!(h.lanes[&4].receipts.contains_key(&3));
        let bad=gemini::Session::with_access(gemini::Access::Full).save_with_budget(&mut [1024*1024;2]);
        let mut state=host();
        let mut req=start(&bad,"");
        req.dir=std::env::temp_dir().join("deckline-permission-missing-test-only");
        assert!(state.start(4,5,req).is_err_and(|s|s.contains("权限") || s.contains("access")));
    }
    // 带工作区身份的新启动记录，启动编号与内层存档编号必须双向一致；单边为空不当通配。
    #[test]
    fn gemini_start_ids_must_agree_both_ways_when_the_workspace_is_known() {
        assert!(gemini_ids_agree("","",true),"新会话两边都空");
        assert!(gemini_ids_agree("g1","g1",true));
        assert!(!gemini_ids_agree("","g1",true),"启动为空、内层已有编号");
        assert!(!gemini_ids_agree("g1","",true));
        assert!(!gemini_ids_agree("g1","g2",true));
        assert!(gemini_ids_agree("","g1",false),"旧记录兼容");
        assert!(!gemini_ids_agree("g1","g2",false));
        // 经 start() 走一遍：带身份、启动编号为空、内层有编号时拒收。
        let inner="0123abcd-0123-4567-89ab-0123456789ab";
        let archive=r#"{"id":"ID","tree":"c:\\project","turns":[],"transport":"acp","access":"full","scope":"","inflight":"","receipts":[]}"#.replace("ID",inner);
        assert!(Json::parse(&archive).and_then(|v|gemini::Session::load(&v)).is_some_and(|g|g.id()==inner),"存档本身可读");
        let mut h=host();
        let (out,rx)=mpsc::sync_channel(16);
        h.out=Some(out);
        let start=Start { agent:"Gemini".into(),dir:std::env::temp_dir(),id:String::new(),resume:false,temporary:false,access:Access::Read,
            settings:None,archive,title:String::new(),pane:0,prompt:codex::Prompt { text:"q".into(),images:Vec::new() },summary:"q".into(),
            dispatch:false,previous:String::new(),space:r"c:\project\<general>".into(),profile:Default::default(),files:Vec::new() };
        h.command(command(1,Action::Start(start)));
        let refused=rx.try_iter().map(|b|Packet::decode(&b).unwrap()).any(|p|matches!(p.data,Data::Event(Event::Failed(r)) if r.contains("不一致") || r.contains("does not match")));
        assert!(refused);
    }
}

/// 启动帧编号与 Gemini 内层存档编号是否一致。带工作区身份的新记录要求两边完全相同；
/// 旧记录沿用启动编号为空时按通配处理的兼容口径。
fn gemini_ids_agree(start:&str,inner:&str,space:bool)->bool {
    if space { start==inner } else { start.is_empty() || start==inner }
}

/// 最近真实事件的 Unix 毫秒时间戳。没有记录时按当前时刻，宁可少报静默也不虚报。
/// 本机时钟异常时报 0，工作台按「距今 0 毫秒」读，同样不虚报。
fn quiet_stamp(at:Option<Instant>)->u64 {
    let age=at.map_or(std::time::Duration::ZERO,|t|t.elapsed());
    let stamp=std::time::SystemTime::now().checked_sub(age).and_then(|t|t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0,|d|d.as_millis() as u64);
    if stamp>QUIET_ABSOLUTE { stamp } else { 0 }
}
