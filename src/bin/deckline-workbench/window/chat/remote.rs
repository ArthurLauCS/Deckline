use super::*;
use crate::{bridge,language::tr,wire::{Start,Data},json::{Json,quote}};

#[derive(Default)]
pub struct Resume {
    base:usize,history:Option<Receiver<Option<History>>>,reset:bool,receipt:u64,session:u64,
    recovery:Option<Receiver<Option<Vec<Data>>>>,replay:VecDeque<Data>,checked:bool,
    pub awaiting_replay:bool,pub lost:bool,deadlines:HashMap<u64,u64>,
}

impl Resume {
    /// 还有待核对的恢复帧或本地重放队列没取完。
    pub(super) fn backlog(&self)->bool { self.recovery.is_some() || !self.replay.is_empty() }
}

impl Chat {
    pub(in crate::window) fn subscription(&self)->String {
        let Some(c)=self.client.as_ref().filter(|c|self.busy && c.turn==self.turn) else { return "null".into() };
        // 仅存本轮派单限制。客户端没确认的追加不会写进重放正文，不能只靠正文还原。
        let targets=self.tasks.order_targets.map_or_else(||"null".into(),|m|m.to_string());
        format!(r#"{{"host":{},"session":{},"turn":{},"base":{},"temp":{},"stopping":{},"orderTargets":{},"readOnlyOrder":{}}}"#,
            quote(&c.host()),c.id,c.turn,self.remote.base,self.temporary,self.stopping,targets,self.tasks.read_only_order)
    }
    pub(in crate::window) fn subscribe(&mut self,v:&Json,dir:&std::path::Path,pane:HWND) {
        let (id,turn)=(v.get("session").u64(),v.get("turn").u64());
        let Some(host)=v.get("host").str().filter(|s|!s.is_empty() && id!=0 && turn!=0) else { return };
        self.temporary=v.get("temp").bool();
        self.client=Some(Client::resume(id,turn,pane.0 as u64,host.into()));
        self.turn=turn;
        let mask=|key,invalid|match v.get(key) {
            Json::Null=>None,
            Json::Num(n) if (0. ..=7.).contains(n) && n.fract()==0.=>Some(*n as u8),
            _=>Some(invalid),
        };
        self.tasks.order_targets=mask("orderTargets",0);
        self.tasks.read_only_order=mask("readOnlyOrder",7).unwrap_or_default();
        self.remote.awaiting_replay=true;
        if let Some(s)=&mut self.claude { s.hosted=true; }
        self.busy=true;
        self.stopping=v.get("stopping").bool();
        self.started=Some(Instant::now());
        self.begin_replay(Instant::now());
        self.remote.base=v.get("base").u64() as usize;
        if self.cold && !self.temporary { self.remote.history=Some(workspace::restore::local_history(self,dir,None)); }
        self.cold=false;
        self.last_reply=Some(String::new());
        self.status=tr("正在接回后台任务…","Reconnecting to task…").into();
        unsafe { SetTimer(Some(pane),POLL,16,None); }
    }
}

impl App {
    pub(super) fn remote_start(&mut self,turn:u64,prompt:crate::codex::Prompt,summary:&str,before:Option<bridge::BeforeSend>)->bool {
        if !bridge::online() {
            self.info=bridge::unavailable().into();
            self.show_header_info();
            return false
        }
        // 新旧后台混用：旧后台的执行权限和接回核对不符合新规则，新消息不发，运行中的旧任务不动。
        if let Some(reason)=bridge::legacy() {
            self.info=reason.into();
            self.show_header_info();
            return false
        }
        // 首轮显式带上底栏显示的同一份模型与具体档位，显示与实发一致。
        let first=self.first_turn().then(||self.first_settings().ok()).flatten();
        let c=&self.chat;
        let start=Start {
            agent:c.agent().into(),dir:self.directory.clone(),id:workspace::relay::start_id(c),space:crate::projects::key(&self.space),profile:c.profile(),
            resume:c.project().is_some_and(|p|p.resume),temporary:c.temporary,access:c.access,
            settings:first.clone().or_else(||c.meter.next.clone()).or_else(||c.claude.as_ref().map(|s|s.settings.clone()).filter(|s|!s.model.is_empty())),
            archive:c.gemini.as_ref().map_or_else(String::new,|g|g.save_with_budget(&mut [12*1024*1024;2])),
            title:c.guard_title.clone(),pane:self.hwnd.0 as u64,prompt,summary:summary.into(),dispatch:!c.relay.live(),previous:c.relay.order_tag(c.key).map_or_else(||self.previous_order(),|tag|format!("order/{tag}")),
            files:c.relay.files(c.key),
        };
        let c=&mut self.chat;
        let base=if c.active { self.reader.history.questions.len() } else { c.parked.history.questions.len() };
        if !c.client.get_or_insert_with(||Client::launch(None)).begin(turn,start,before) {
            self.info=tr("没有发出，请检查后台连接","Message not sent. Check the host.").into();
            return false
        }
        if let Some(s)=&mut c.claude {
            s.hosted=true;
            if let Some(chosen)=first.as_ref().or(c.meter.next.as_ref()) { s.settings=chosen.clone(); }
        }
        c.remote=Resume {base,..Default::default()};
        true
    }
    pub(super) fn remote_history(&mut self)->bool {
        let c=&mut self.chat;
        if c.busy && !bridge::ready() { return false }
        let Some(rx)=&c.remote.history else { return true };
        match rx.try_recv() {
            Err(TryRecvError::Empty)=>return false,
            Ok(Some(h))=>{
                let reader=if c.active { &mut self.reader } else { &mut c.parked };
                *reader=Reader::new(h);
            }
            _=>{}
        }
        c.remote.history=None;
        true
    }
    pub(super) fn remote_event(&mut self,buffered:bool)->std::result::Result<Option<Event>,TryRecvError> {
        let c=&mut self.chat;
        let Some(client)=&c.client else { return Err(TryRecvError::Empty) };
        if let Some(rx)=&c.remote.recovery {
            let frames=match rx.try_recv() {
                Err(TryRecvError::Empty)=>return Err(TryRecvError::Empty),
                Ok(Some(frames)) if c.relay.live() && !c.stopping=>frames,
                _=>vec![Data::Missing],
            };
            c.remote.recovery=None;
            c.remote.replay=frames.into();
        }
        let data=if let Some(data)=c.remote.replay.pop_front() { data } else { client.next()? };
        // 先把本批已读的正文和差异交给界面，再处理重置或失联。失联路径会直接结束本次轮询。
        if buffered && matches!(data,Data::Missing|Data::Reset) {
            c.remote.replay.push_front(data);
            return Err(TryRecvError::Empty)
        }
        match data {
            Data::Replay=>if c.busy { c.replay_again(); },
            Data::Reset=>{
                if c.busy {
                    c.replay_again();
                    c.remote.reset=true;
                    c.remote.deadlines.clear();
                    c.last_reply=Some(String::new());
                    c.earlier.clear();
                    c.tasks.replay();
                    c.patch=Default::default();
                    c.patch_large=false;
                    c.outcome=None;
                    c.meter.begin_at(c.started.unwrap_or_else(Instant::now));
                }
            }
            Data::Begin(summary,images) if c.remote.reset=>{
                // 重放确认 Host 已接手。首次发送仍等模型的 Running，初始化失败时能退回原稿。
                c.accepted();
                c.remote.reset=false;
                let agent=c.agent();
                c.set_subject(&summary);
                if !c.temporary { c.relay.remember_task(&mut c.tasks,&summary); }
                // 重接回放的若是工作台派来的这一步，按现场一样折叠任务与上游答复。
                let receipt=images.is_empty().then(||c.relay.replay_receipt(c.key,&summary)).flatten();
                let reader=if c.active { &mut self.reader } else { &mut c.parked };
                let mut history=std::mem::take(&mut reader.history);
                history.before_turn(c.remote.base);
                if c.remote.base==0 && agent=="Codex" && !c.temporary {
                    if c.access==Permission::Review { history=History::review(); }
                    if c.access==Permission::Full { history=History::full(); }
                }
                *reader=Reader::new(history);
                if let Some((task,replies))=receipt { reader.received(task.as_deref(),agent,&replies,true); }
                else { reader.begin_with_images(&summary,agent,images); }
                reader.tail();
                c.follow=true;
                if c.active { self.follow=true; }
            }
            Data::Elapsed(ms)=>c.started=Instant::now().checked_sub(std::time::Duration::from_millis(ms)),
            // 重放结束后才到：把静默计时校正为后台记录的真实最近事件时刻，重放的旧事件不算新进度。
            Data::Quiet(ms)=>c.quiet_since(ms,Instant::now()),
            Data::Steering(text,images) if c.steering.is_none()=>{
                let agent=c.agent();
                let reader=if c.active { &mut self.reader } else { &mut c.parked };
                // 重放的是实际发送的追加，可能含展开后的附件正文。无法还原用户可见原文时不跨会话复制。
                if attachments::attached(&text) { c.tasks.brief=None; }
                // 即使不能交接附件原文，也要保留用户写在附件前面的权限限制和撤回要求。
                c.tasks.remember_input(&text,true);
                reader.steered_with_images(&text,agent,images);
                c.last_reply=Some(String::new());
                c.tasks.final_received=false;
                c.set_subject(&text);
            }
            Data::Archive(state)=>{
                if let Some(g)=Json::parse(&state).and_then(|v|crate::gemini::Session::load(&v)) { c.gemini=Some(g); }
            }
            Data::Dispatch(n,t,f)=>if !c.relay.live() { self.bind_dispatch(Some(crate::dispatch::Turn::mirror(n,t,f)),t); }
            Data::Proposal(p)=>if !c.relay.live() { self.incoming_order(&p); },
            Data::Guard(id)=>c.guard_label=crate::guard::Session::observe(c.agent(),&id),
            Data::Stopping=>{ c.stopping=true; c.tasks.finish(); c.status=tr("正在停止…","Stopping…").into(); }
            Data::Receipt(seq)=>{ c.remote.receipt=seq; c.remote.session=client.id; }
            Data::Deadline(id,expires)=>{ c.remote.deadlines.insert(id,expires); }
            Data::Missing=>{
                if c.busy && !c.stopping && !c.remote.checked && let Some(tag)=c.relay.order_tag(c.key) {
                    c.remote.checked=true;
                    let proof=crate::receipt::Proof {host:client.host(),session:client.id,turn:c.turn,dir:self.directory.clone(),agent:c.agent().into(),tag};
                    let service=c.gemini.as_ref().map_or_else(||c.project().map_or_else(||c.id.clone(),|p|p.id.clone()),|g|g.id().into());
                    let (tx,rx)=std::sync::mpsc::channel();
                    c.remote.recovery=Some(rx);
                    std::thread::spawn(move ||{ let _=tx.send(proof.load(&service)); });
                    return Err(TryRecvError::Empty)
                }
                if c.busy && !c.task.poll_end() {
                    c.remote.replay.push_front(Data::Missing);
                    return Err(TryRecvError::Empty)
                }
                c.remote.awaiting_replay=false;
                c.replaying=false;
                c.client=None;
                if let Some(s)=&mut c.claude { s.hosted=false; }
                c.loading=false;
                c.listing=false;
                c.meter.cancel_inspection();
                c.woken=false;
                if c.busy {
                    c.remote.lost=true;
                    if c.agent()=="Codex" && !c.temporary {
                        let reader=if c.active { &mut self.reader } else { &mut c.parked };
                        if reader.history.questions.is_empty() && c.access==Permission::Review { *reader=Reader::new(History::review()); }
                        if reader.history.questions.is_empty() && c.access==Permission::Full { *reader=Reader::new(History::full()); }
                    }
                    let said=workspace::relay::written(c,false);
                    c.relay.keep_partial(c.key,c.turn,tr("后台断开，没有收到结束确认","The background process disconnected before the turn was confirmed as finished"),said);
                    c.relay.interrupted();
                    self.missing_turn();
                    workspace::restore::changed();
                }
            }
            Data::Event(event)=>{
                // 后台比较工作区期间保留终帧，下一次轮询再收尾，不能提前确认或发出排队消息。
                if c.busy && matches!(event,Event::Done|Event::Stopped|Event::Failed(_)|Event::Closed(_))
                    && (!c.relay.live() || c.relay.final_step(c.key)) && !c.task.poll_end() {
                    c.remote.replay.push_front(Data::Event(event));
                    return Err(TryRecvError::Empty)
                }
                if c.remote.checked && matches!(event,Event::Done) {
                    bridge::consumed(client.id,c.turn,workspace::restore::next_write());
                    workspace::restore::completed();
                    c.client=None;
                    c.woken=false;
                }
                match &event {
                    Event::Rerouted(m)=>if let Some(s)=&mut c.claude { s.model=m.clone(); },
                    Event::Settings(s)=>if let Some(session)=&mut c.claude { session.settings=s.clone(); },
                    Event::Resolved(k)=>{ c.remote.deadlines.remove(&k.id); }
                    _=>{}
                }
                return Ok(Some(event))
            }
            _=>{}
        }
        Ok(None)
    }
    pub(super) fn remote_finish(&mut self) {
        let c=&mut self.chat;
        c.remote.awaiting_replay=false;
        c.replaying=false;
        if c.remote.receipt!=0 {
            bridge::receipt(c.remote.session,c.turn,c.remote.receipt,workspace::restore::next_write());
            workspace::restore::completed();
        }
    }
}
