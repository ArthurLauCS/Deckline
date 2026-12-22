use super::*;
use crate::dispatch::{Proposal,Turn,Reply,Failure};

#[derive(Default)]
pub(super) struct Dispatch {
    offer:Option<Turn>,
    incoming:Option<Proposal>,
    scope:Option<Offer>,
    failure:Option<&'static str>,
    retry:Option<Proposal>,
    recent:bool,
    consumed:bool,
}

#[derive(Clone)]
pub(super) struct Offer {
    repo:u64,
    source:Address,
    tree:PathBuf,
    epoch:u64,
    continuation:bool,
    targets:u8,
}

impl Ticket {
    pub(in crate::window) fn order_owner(&self,key:u64)->bool {
        self.job.as_ref().is_some_and(|shared|{
            let j=shared.borrow();
            j.ordered && j.people[0].key==key && j.state!=State::Ended
        })
    }
    pub(in crate::window) fn clear_dispatch(&mut self) { self.dispatch=Dispatch::default(); }
    pub(in crate::window) fn dispatch_error(&self)->Option<&'static str> { self.dispatch.failure }
    pub(in crate::window) fn can_resend(&self)->bool { self.dispatch.retry.is_some() && !self.live() }
}

impl App {
    /// 队友开工时出现在队友栏。`front` 为假说明派单的主对话不在前面，只添标签；
    /// 用户正在这一栏写话时也不换走他看的那条。
    pub(super) fn preview_orders(&mut self,peers:&[Address],front:bool) {
        for addr in peers { self.sessions.previews.insert(addr.key); }
        restore::changed();
        settle_soon();
        if !front || self.slot_draft(&self.chat) || self.chat.tasks.answering() { return }
        if let Some(n)=peers[0].locate(self) {
            self.switch_quietly();
            self.select_slot_quietly(n);
            self.reveal_tabs(peers[0].key,peers.last().unwrap().key);
            screens::reveal_peer(self.hwnd);
        }
    }

    /// 新一轮派单时收起这位主对话上一轮已经做完的队友，队友栏只留本轮的。有草稿、改过名、置顶或等处理的留着。
    fn fold_previous(&mut self,owner:&Ticket,peers:&[Address]) {
        let done=(0..=self.sessions.others.len()).map(|i|self.slot(i)).filter(|c|c.relay.background() && owner.leads(c) && !peers.iter().any(|p|p.key==c.key)
            && !c.busy && !c.stopping && !c.queued() && !c.relay.live() && c.terminal.is_none() && c.tasks.pending().is_none() && !self.has_unsent(c)
            && !c.reviews.pending() && !c.marks.pinned && c.marks.name.is_empty()).map(|c|c.key).collect::<Vec<_>>();
        for key in done { self.sessions.previews.remove(&key); }
    }

    #[cfg(not(test))]
    pub(in crate::window) fn previous_order(&self)->String {
        self.chat.relay.history.last().map(|r|r.borrow().id.clone()).unwrap_or_default()
    }
    #[cfg(not(test))]
    pub(in crate::window) fn incoming_order(&mut self,raw:&str) {
        self.chat.relay.dispatch.incoming=Proposal::parse(raw);
    }
    #[cfg(test)]
    pub(in crate::window) fn dispatch_prompt(&mut self,text:&mut String)->Option<Turn> {
        let c=&mut self.chat;
        if c.temporary || c.relay.live() || c.flow.is_none() { return None }
        let endpoint=if c.access==Permission::Read { None }
            else if let Some(s)=&mut c.claude {
                s.dispatch_endpoint()
            } else if let Some(s)=&mut c.gemini {
                s.dispatch_endpoint()
            } else { None };
        let turn=Turn::begin(text,&self.directory,endpoint,"")?;
        if (turn.continuation || c.relay.dispatch.recent) && let Some(last)=c.relay.history.last() {
            text.push_str(&format!("\n上次任务号 {}，同任务续问时可用 follow。",last.borrow().id));
        }
        Some(turn)
    }

    pub(in crate::window) fn bind_dispatch(&mut self,channel:Option<Turn>,targets:u8) {
        let scope=(!self.chat.temporary && !self.chat.relay.live()).then(||Offer {
            repo:crate::guard::Scope::stamp(&self.directory),
            source:Address::at(self,&self.chat),tree:self.directory.clone(),epoch:POWER_EPOCH.get(),targets,
            continuation:channel.as_ref().is_some_and(|t|t.continuation),
        });
        self.chat.relay.dispatch=Dispatch { offer:channel,scope,recent:self.chat.relay.order_owner(self.chat.key),..Default::default() };
    }

    fn reject_dispatch(&mut self,reason:&'static str,retry:Option<Proposal>) {
        self.chat.relay.dispatch.failure=Some(reason);
        self.chat.relay.dispatch.retry=retry;
        self.chat.status=reason.into();
        if self.chat.active {
            self.info=reason.into();
            self.show_header_info();
        }
        record(self.hwnd,&self.chat,Change::Failed,reason);
    }

    pub(in crate::window) fn resend_dispatch(&mut self) {
        if !self.chat.relay.can_resend() || self.chat.busy { return }
        let d=&mut self.chat.relay.dispatch;
        if let (Some(scope),Some(proposal))=(d.scope.clone(),d.retry.take()) {
            d.failure=None;
            match self.order(scope,proposal.clone()) {
                Ok(())=>{ self.chat.outcome=None; self.header_info=None; }
                Err(reason)=>self.reject_dispatch(reason,Some(proposal)),
            }
        }
    }

    pub(in crate::window) fn poll_dispatch(&mut self,finished:bool)->bool {
        if !finished && self.chat.steering() { return false }
        let d=&self.chat.relay.dispatch;
        if d.failure.is_some() { return false }
        let valid=d.scope.as_ref().is_some_and(|s|s.epoch==POWER_EPOCH.get() && s.source==Address::at(self,&self.chat) && s.tree==self.directory)
            && !self.chat.disconnected && !self.chat.stopping && !self.chat.temporary && !self.chat.relay.live()
            && (!finished || self.chat.complete && self.chat.tasks.can_continue());
        if !finished && (!valid || d.offer.is_none()) { return false }
        let d=&mut self.chat.relay.dispatch;
        let text=self.chat.last_reply.as_deref().unwrap_or_default();
        let reply=if valid && let Some(t)=&d.offer && let Some(p)=d.incoming.take().or_else(||t.receive_final(finished)) {
            Reply::Accepted(p)
        } else if !finished { return false }
        else if let Some(t)=d.offer.as_ref().filter(|_|valid) { t.reply(text) }
        else {
            let reason=if d.consumed { Failure::Consumed } else if d.offer.is_some() { Failure::Expired } else { Failure::NoToken };
            Turn::parse_reply(text,d.scope.as_ref().map_or(0,|s|s.targets),Err(reason))
        };
        self.chat.relay.dispatch.offer=None;
        match reply {
            Reply::None=>return false,
            Reply::Rejected(reason,p)=>{
                let retry=p.filter(|_|valid);
                if let Some(p)=&retry && let Err(reason)=self.check_adjustment(p) { self.reject_dispatch(reason,None); }
                else { self.reject_dispatch(reason.message(),retry); }
            }
            Reply::Accepted(p)=>{
                let d=&mut self.chat.relay.dispatch;
                d.consumed=true;
                let scope=d.scope.clone().unwrap();
                if let Err(reason)=self.order(scope,p) { self.reject_dispatch(reason,None); }
            }
        }
        true
    }

    fn check_adjustment(&self,proposal:&Proposal)->Check<()> {
        if let Some(mask)=self.chat.tasks.order_targets {
            if mask==0 { return Err(crate::language::tr("追加要求已取消本轮派单，未发送","Dispatch cancelled by your follow-up. Nothing sent.")) }
            if !crate::dispatch::matches_targets(mask,proposal) { return Err(Failure::Target.message()) }
        }
        Ok(())
    }

    fn order(&mut self,offer:Offer,proposal:Proposal)->Check<()> {
        self.check_adjustment(&proposal)?;
        if !crate::dispatch::matches_targets(offer.targets,&proposal) { return Err(Failure::Target.message()) }
        let (desk,side)=owner(self.hwnd).ok_or("原项目已关闭")?;
        if offer.repo!=crate::guard::Scope::stamp(&self.directory) { return Err("仓库、分支或远端配置已变化，请重新核对派单") }
        if offer.source!=Address::at(self,&self.chat) || offer.epoch!=POWER_EPOCH.get() || offer.tree!=crate::projects::real(&desk.dir) || self.directory!=crate::projects::real(&desk.dir) ||
            !self.directory.is_dir() || self.chat.relay.live() || !self.chat.tasks.can_continue() ||
            self.chat.disconnected || self.chat.stopping || self.chat.temporary || self.chat.marks.archived || self.chat.tasks.pending().is_some() { return Err("派单已过期，未发送，请核对原会话") }
        let mut dst=desk.apps[1-side].try_borrow_mut().map_err(|_|"目标栏正在切换，未发送")?;
        let mut people=vec![offer.source];
        let mut fresh=Vec::new();
        let mut carry=Vec::new();
        let mut renewal=None;
        let read_only=self.chat.tasks.read_only_order | crate::dispatch::read_only(&proposal.body);
        let follow=proposal.follow && offer.continuation && !crate::dispatch::independent(&proposal.body);
        for agent in [Some(proposal.first),proposal.second].into_iter().flatten() {
            let limit=if read_only & crate::dispatch::agent_bit(agent)!=0 { Permission::Read } else { offer.source.access() };
            let prior=if follow { self.chat.relay.previous(proposal.task.as_deref(),agent) } else { None };
            if follow && proposal.task.is_some() && prior.is_none() { return Err("未找到该任务的原答复者，未改派新会话") }
            let mut next=None;
            if let Some((id,number,previous,scope))=prior {
                if scope.is_some_and(|s|s!=offer.repo) { return Err("原任务仓库、分支或远端配置已变化，请重新核对任务") }
                let c=std::iter::once(&dst.chat).chain(&dst.sessions.others)
                    .find(|c|c.number==number && c.agent()==agent && archive::reusable(&dst,c,&id))
                    .ok_or(crate::language::tr("原接单会话已变化，请核对后重新派单","The original worker changed. Review before sending."))?;
                let old=Address::at(&dst,c);
                let mode=old.access().capped(limit);
                let reason=archive::rollover(c.meter.context(),c.relay.followups,proposal.body.len()+REPORT_RULE.len()+512);
                if mode==old.access() && reason.is_none() && !(c.cold && proposal.parallel) {
                    people.push(old);
                    continue
                }
                let mut heir=menu::heir(&mut dst,old)?;
                heir.access=mode;
                let c=menu::succeed(&mut dst,heir)?;
                carry.push((c.key,previous));
                renewal=Some(reason.unwrap_or_else(||"已换新会话".into()));
                next=Some(c);
            }
            let c=match next { Some(c)=>c,None=>menu::prepare(&mut dst,agent,limit)? };
            if c.temporary { return Err("无法建立项目会话") }
            people.push(Address::at(&dst,&c));
            fresh.push(c);
        }
        let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|"无法建立派单编号")?);
        arm(self.hwnd)?;
        let route=proposal.route();
        let mut j=Job::new(id[..8].into(),people,proposal.body);
        if self.chat.task.done() { self.chat.task=Default::default(); self.chat.patch_seen=0; }
        j.task=self.chat.task.clone();
        j.direct=true;
        j.carry=carry;
        j.renewal=renewal;
        j.ordered=true;
        j.step=Step::Work;
        j.log.push(format!("已派单 · {route}"));
        if proposal.parallel { j.parallel=Some([Branch::Ready,Branch::Ready]); j.handed=Some(Vec::new()); j.state=State::Parallel; }
        let job=Rc::new(RefCell::new(j));
        self.chat.pause_queue();
        self.chat.relay.bind(&job,"派单");
        self.chat.relay.track(&job);
        let (r,follow)=if self.chat.active { (&mut self.reader,self.follow) } else { (&mut self.chat.parked,self.chat.follow) };
        self.chat.relay.markers(r,follow);
        dst.sessions.others.extend(fresh);
        for addr in &job.borrow().people[1..] {
            let n=addr.locate(&dst).ok_or("会话已变化")?;
            let c=dst.slot_mut(n);
            if c.relay.dedicated { c.relay.followups=c.relay.followups.saturating_add(1); }
            c.marks.archived=false;
            c.relay.bind(&job,"协作");
            c.relay.dedicated=true;
            c.relay.latest=job.borrow().id.clone();
        }
        self.chat.relay.dispatch.recent=true;
        self.chat.relay.dispatch.failure=None;
        self.chat.relay.dispatch.consumed=true;
        self.chat.relay.dispatch.retry=None;
        let peers=job.borrow().people.clone();
        dst.fold_previous(&self.chat.relay,&peers);
        dst.preview_orders(&peers[1..if proposal.parallel { 3 } else { 2 }],self.chat.active);
        self.info.clear();
        repaint(&job);
        Ok(())
    }
}
