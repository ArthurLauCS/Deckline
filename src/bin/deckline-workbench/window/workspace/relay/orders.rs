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
    pub(super) fn preview_orders(&mut self,peers:&[Address]) {
        for addr in peers { self.sessions.previews.insert(addr.key); }
        if let Some(n)=peers[0].locate(self) {
            self.switch_quietly();
            self.select_slot_quietly(n);
            self.reveal_tabs(peers[0].key,peers.last().unwrap().key);
            screens::reveal_peer(self.hwnd);
            restore::changed();
        }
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
        if c.temporary || c.relay.live() { return None }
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
            Reply::Rejected(reason,p)=>self.reject_dispatch(reason.message(),p.filter(|_|valid)),
            Reply::Accepted(p)=>{
                let d=&mut self.chat.relay.dispatch;
                d.consumed=true;
                let scope=d.scope.clone().unwrap();
                if let Err(reason)=self.order(scope,p) { self.reject_dispatch(reason,None); }
            }
        }
        true
    }

    fn order(&mut self,offer:Offer,proposal:Proposal)->Check<()> {
        let (desk,side)=owner(self.hwnd).ok_or("原项目已关闭")?;
        if offer.source!=Address::at(self,&self.chat) || offer.epoch!=POWER_EPOCH.get() || offer.tree!=crate::projects::real(&desk.dir) || self.directory!=crate::projects::real(&desk.dir) ||
            !self.directory.is_dir() || self.chat.relay.live() || !self.chat.tasks.can_continue() ||
            self.chat.disconnected || self.chat.stopping || self.chat.temporary || self.chat.marks.archived || self.chat.tasks.pending().is_some() { return Err("派单已过期，未发送，请核对原会话") }
        let mut dst=desk.apps[1-side].try_borrow_mut().map_err(|_|"目标栏正在切换，未发送")?;
        let mut people=vec![offer.source];
        let mut fresh=Vec::new();
        let mut carry=Vec::new();
        let mut renewal=None;
        let follow=proposal.follow && offer.continuation && !crate::dispatch::independent(&proposal.body);
        for agent in [Some(proposal.first),proposal.second].into_iter().flatten() {
            let prior=if follow { self.chat.relay.previous(proposal.task.as_deref(),agent) } else { None };
            let mut context=None;
            if let Some((id,number,previous))=prior &&
                let Some(c)=std::iter::once(&dst.chat).chain(&dst.sessions.others).find(|c|c.number==number && c.agent()==agent)
                && archive::reusable(&dst,c,&id) {
                let reason=archive::rollover(c.meter.context(),c.relay.followups,proposal.body.len()+REPORT_RULE.len()+512);
                if reason.is_none() && !(c.cold && proposal.parallel) {
                    people.push(Address::at(&dst,c));
                    continue
                }
                renewal=Some(reason.unwrap_or_else(||"已换新会话".into()));
                context=Some(previous);
            }
            let c=menu::prepare(&mut dst,agent,Permission::Full)?;
            if c.access!=Permission::Full || c.temporary { return Err("未能建立完整权限会话") }
            if let Some(context)=context { carry.push((c.key,context)); }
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
        dst.preview_orders(&peers[1..if proposal.parallel { 3 } else { 2 }]);
        self.info.clear();
        repaint(&job);
        Ok(())
    }
}
