use super::*;
use crate::dispatch::{Endpoint,Proposal,Turn};
pub(super) struct Offer {
    source:Address,
    tree:PathBuf,
    epoch:u64,
    channel:Turn,
}

impl Ticket {
    pub(in crate::window) fn order_owner(&self,key:u64)->bool {
        self.job.as_ref().is_some_and(|shared|{
            let j=shared.borrow();
            j.ordered && j.people[0].key==key && j.state!=State::Ended
        })
    }
    pub(in crate::window) fn clear_dispatch(&mut self) { self.offer=None; }
}

impl App {
    pub(in crate::window) fn dispatch_prompt(&mut self,text:&mut String)->Option<Turn> {
        let c=&mut self.chat;
        if c.temporary || c.relay.live() { return None }
        let endpoint=if c.access==Permission::Read { None }
            else if let Some(s)=&mut c.claude {
                if s.dispatch.is_none() && !s.started() { s.dispatch=Endpoint::new(); }
                s.dispatch.as_ref()
            } else if let Some(s)=&mut c.gemini {
                if s.dispatch.is_none() { s.dispatch=Endpoint::new(); }
                s.dispatch.as_ref()
            } else { None };
        let turn=Turn::begin(text,&self.directory,endpoint)?;
        if turn.continuation && let Some(last)=c.relay.history.last() {
            text.push_str(&format!("\n上次任务号 {}，同任务续问时可用 follow。",last.borrow().id));
        }
        Some(turn)
    }

    pub(in crate::window) fn bind_dispatch(&mut self,channel:Option<Turn>) {
        self.chat.relay.offer=channel.map(|channel|Offer {
            source:Address::at(self,&self.chat),tree:self.directory.clone(),epoch:POWER_EPOCH.get(),channel,
        });
    }

    pub(in crate::window) fn poll_dispatch(&mut self,finished:bool)->bool {
        let Some(offer)=self.chat.relay.offer.as_ref() else { return false };
        if offer.epoch!=POWER_EPOCH.get() || self.chat.disconnected || self.chat.stopping || self.chat.relay.live() ||
            offer.source!=Address::at(self,&self.chat) || offer.tree!=self.directory ||
            finished && (!self.chat.complete || !self.chat.tasks.can_continue()) {
            self.chat.relay.clear_dispatch();
            return false
        }
        let proposal=offer.channel.receive().or_else(||if finished { offer.channel.reply(self.chat.last_reply.as_deref()?) } else { None });
        let Some(proposal)=proposal else {
            if finished { self.chat.relay.clear_dispatch(); }
            return false
        };
        let offer=self.chat.relay.offer.take().unwrap();
        if let Err(reason)=self.order(offer,proposal) {
            self.info=reason.into();
            self.chat.status=reason.into();
            record(self.hwnd,&self.chat,Change::Failed,reason);
        }
        true
    }

    fn order(&mut self,offer:Offer,proposal:Proposal)->Check<()> {
        let (desk,side)=owner(self.hwnd).ok_or("原项目已关闭")?;
        if offer.source!=Address::at(self,&self.chat) || offer.epoch!=POWER_EPOCH.get() || offer.tree!=desk.dir || self.directory!=desk.dir ||
            !self.directory.is_dir() || self.chat.relay.live() || !self.chat.tasks.can_continue() ||
            self.chat.temporary || self.chat.marks.archived || self.chat.tasks.pending().is_some() { return Err("派单已过期，未发送，请核对原会话") }
        let mut dst=desk.apps[1-side].try_borrow_mut().map_err(|_|"目标栏正在切换，未发送")?;
        let mut people=vec![offer.source];
        let mut fresh=Vec::new();
        let mut carry=Vec::new();
        let mut renewal=None;
        let follow=proposal.follow && offer.channel.continuation && !crate::dispatch::independent(&proposal.body);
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
        j.direct=true;
        j.carry=carry;
        j.renewal=renewal;
        j.ordered=true;
        j.step=Step::Work;
        j.log.push(format!("已派单 · {route}"));
        if proposal.parallel { j.parallel=Some([Branch::Ready,Branch::Ready]); j.state=State::Parallel; }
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
        self.info.clear();
        repaint(&job);
        Ok(())
    }
}
