//! 两个会话各自确认接收，只把最终回答按选择顺序交回原会话。
use super::*;

pub(super) fn partial_notice()->&'static str {
    crate::language::tr("\n\n〔工作台〕并行任务只交接了 1/2 份回复。请说明本次汇总仅依据下方这一份，不推断另一份的结论。",
        "\n\n〔Workbench〕Only 1 of the 2 parallel replies was handed over. Say that this summary rests on the one below only, and do not guess what the other one concluded.")
}

pub(super) enum Branch {
    Ready,
    Pending { since:Instant,accepted:bool,warned:bool },
    Done(String),
    Failed(&'static str),
}

impl Branch {
    pub(super) fn label(&self)->&'static str {
        match self {
            Self::Ready=>"待发送",
            Self::Pending { warned:true,.. }=>"等待响应",
            Self::Pending { accepted:true,.. }=>"处理中",
            Self::Pending { .. }=>"待接收",
            Self::Done(text) if text.len()>MAX_REPLY=>"回复超过 128 KB",
            Self::Done(_)=>"已回复",
            Self::Failed(EMPTY_REPLY)=>"回复为空",
            Self::Failed(_)=>"未交付",
        }
    }

    pub(super) fn accept(&mut self) {
        if matches!(self,Self::Pending { accepted:false,.. }) {
            *self=Self::Pending { since:Instant::now(),accepted:true,warned:false };
        }
    }

    pub(super) fn finish(&mut self,success:bool,reply:Option<&str>)->bool {
        if !matches!(self,Self::Pending { .. }) { return false }
        // 分支只按已确认结束的轮次和最终正文交付，不再用过程中的命令退出码判定。
        if success && let Some(text)=reply.filter(|s|!s.trim().is_empty()) {
            // 超过 128 KB 的回复留着可查，但没有交接，不能算本步已交接。
            *self=Self::Done(text.into());
            text.len()<=MAX_REPLY
        } else {
            *self=Self::Failed(if success || reply.is_some_and(|s|s.trim().is_empty()) { EMPTY_REPLY } else { "本轮未完成" });
            false
        }
    }

    pub(super) fn release(&mut self) {
        if let Self::Done(text)=self { *text=String::new(); }
    }
}

impl Job {
    pub(super) fn branch(&self,key:u64)->Option<&Branch> {
        if !matches!(self.state,State::Parallel|State::Partial) { return None }
        let i=self.people[1..].iter().position(|a|a.key==key)?;
        self.parallel.as_ref()?.get(i)
    }

    /// 第 i 位并行成员的回复已经合并或被选中，排进了发给发起人的汇总，但不一定已实际发出。
    pub(super) fn collected(&self,i:usize)->bool {
        self.answers.iter().any(|(seat,_)|from(seat,self.people[i],i-1))
    }

    /// 第 i 位并行成员的回复已实际发到发起会话。只在汇总真正发出后登记，暂停、取消或发送失败都不算。
    pub(super) fn handed(&self,i:usize)->bool {
        if i==0 || self.parallel.is_none() { return false }
        // 任务自己的交接名单是唯一事实，从已有会话发起、没有协作记录时也一样。
        if let Some(list)=&self.handed { return list.contains(&(i-1)) }
        // 旧现场没有交接名单时，只在发起会话已确认接收汇总后推断；仅入队不算。
        if let Some(list)=self.entry.as_ref().and_then(|e|e.borrow().handed.clone()) { return list.contains(&(i-1)) }
        self.collected(i) && (self.step==Step::Report && self.state==State::Received || self.state==State::Ended && self.delivered)
    }

    /// 汇总已被发起会话的模型真正接收：把已选择的分支登记为已交接，
    /// 并排队把成员正文改成「已交接」。本地入队、Host 拒收、暂停、取消和发送失败都不会走到这里。
    pub(super) fn hand_over(&mut self) {
        if self.parallel.is_none() || self.step!=Step::Report || !(self.state==State::Received || self.delivered) { return }
        let fresh=(1..self.people.len()).filter(|&i|self.collected(i) && !self.handed(i)).collect::<Vec<_>>();
        self.handed.get_or_insert_default().extend(fresh.iter().map(|i|i-1));
        if let Some(entry)=&self.entry { entry.borrow_mut().handed.get_or_insert_default().extend(fresh.iter().map(|i|i-1)); }
        self.unsettled.extend(fresh.into_iter().map(|i|(i,chat::Retag::Handed)));
    }

    /// 并行成员已回复但还没实际交到发起会话：等另一位、合并超限待选择、已选择待发出，或最终未选中、未交接。
    pub(super) fn held(&self,i:usize)->Option<&'static str> {
        if i==0 || self.parallel.is_none() { return None }
        let text=self.reply_at(i)?;
        if text.len()>MAX_REPLY || self.handed(i) { return None }
        let picked=self.collected(i);
        Some(match self.state {
            State::Parallel=>"已收到",
            State::Partial=>"已收到 · 待选择",
            State::Ended=>if picked || !(1..self.people.len()).any(|n|self.collected(n)) { "未交接" } else { "未选中" },
            _=>if picked { "已选择" } else { "未选中" },
        })
    }

    pub(super) fn branch_mut(&mut self,key:u64,turn:u64)->Option<&mut Branch> {
        if self.state!=State::Parallel { return None }
        let i=self.people[1..].iter().position(|a|(a.key,a.turn)==(key,turn))?;
        self.parallel.as_mut()?.get_mut(i)
    }

    pub(super) fn parallel_status(&self)->Option<String> {
        if self.state==State::Partial { return Some(self.decision_hint().into()) }
        if self.state!=State::Parallel { return None }
        let [first,second]=self.parallel.as_ref()?;
        let prefix=if self.awake() { "" } else { crate::language::tr("已暂停 · ","Paused · ") };
        Some(format!("{prefix}{}{} {} · {} {}",self.debate_label(),self.people[1].seat(),first.display_label(),self.people[2].seat(),second.display_label()))
    }

    pub(super) fn replaceable(&self,source:Address,old:Address)->bool {
        // 旧手动协作快照只保存回传用的答卷，没有发起人的第一份原文，不能拼出原任务。
        self.state==State::Partial && self.direct && self.people[0]==source && self.awake()
            && (self.ordered || self.answers.first().is_some_and(|(_,reply)|!reply.is_empty()))
            && matches!(self.branch(old.key),Some(Branch::Failed(_)))
    }

    pub(super) fn decision_hint(&self)->&'static str {
        use crate::language::tr;
        if self.parallel.as_ref().is_some_and(|pair|pair.iter().any(|b|matches!(b,Branch::Done(s) if s.len()>MAX_REPLY))) {
            return tr("有回复超过 128 KB，请查看原文或选择可回传的回复","Reply over 128 KB. View or select replies")
        }
        if self.parallel.as_ref().is_some_and(|pair|pair.iter().all(|b|matches!(b,Branch::Done(_)))) {
            tr("已收到 2 份 · 合并后过长，请查看原文或选择一份回传","Both received · Too long to combine. View or select one")
        } else { tr("仅收到 1 份回复 · 点协作进度核对","One reply received. Check progress") }
    }

    // 按发起方的实际限制核对，包括展开后的技能和每份回复的来源。
    pub(super) fn fits(&self,only:Option<usize>)->bool {
        let Some(pair)=&self.parallel else { return false };
        let mut text=self.expanded.as_ref().map_or(&self.question,|p|&p.0).clone();
        if only.is_some() { text.push_str(partial_notice()); }
        let mut included=false;
        for (i,branch) in pair.iter().enumerate() {
            if only.is_some_and(|n|n!=i) { continue }
            let Branch::Done(reply)=branch else { return false };
            if reply.len()>MAX_REPLY { return false }
            append_reply(&mut text,&source_label(self.people[i+1],i),reply);
            included=true;
        }
        // 汇总带上排队给发起人的补充，和真正发送时使用同一份格式。
        for note in &self.notes {
            if note.applies(Step::Report,self.people[0].key,self.sends) { text.push_str(&note.section()); }
        }
        text.push_str(&self.debate_extra());
        if self.debate.is_some() { text.push_str(&self.debate_rule("")); }
        text.push_str(report_rule());
        included && text.len()<=MAX_REPORT
    }

    fn collect_replies(&mut self,only:Option<usize>) {
        let Some(pair)=&mut self.parallel else { return };
        for (i,branch) in pair.iter_mut().enumerate() {
            if let Branch::Done(text)=branch && only.is_none_or(|index|index==i) {
                // 合并或被选中只算「已选择」。实际发到发起会话后才由 hand_over 登记为已交接。
                self.handed.get_or_insert_default();
                if let Some(entry)=&self.entry { entry.borrow_mut().handed.get_or_insert_default(); }
                self.answers.push((source_label(self.people[i+1],i),std::mem::take(text)));
            }
        }
        self.step=Step::Report;
        self.state=State::Ready;
        self.warned=false;
    }
}

impl Job {
    /// 换上来的人用什么权限：不超过原来那位和队长，派单时的限制和他自己的职责也照算。
    pub(super) fn stand_in(&self,source:Address,old:Address,agent:&str)->Permission {
        let access=old.access().capped(source.access());
        if (self.watch|crate::roles::read_only()) & crate::dispatch::agent_bit(agent)!=0 { Permission::Read } else { access }
    }
}

impl Ticket {
    pub(in crate::window) fn peers(&self,key:u64)->Option<[(String,&'static str,u64);2]> {
        let j=self.job.as_ref()?.borrow();
        if j.state!=State::Parallel || !j.awake() || j.people[0].key!=key { return None }
        let peers=j.parallel.as_ref()?;
        Some([0,1].map(|i|{
            let addr=j.people[i+1];
            (addr.seat(),peers[i].display_label(),addr.key)
        }))
    }
}

pub(super) fn source_label(addr:Address,i:usize)->String { if crate::language::is_en() { format!("{} · Reply {}",addr.seat(),i+1) } else { format!("{} · 第 {} 份",addr.seat(),i+1) } }
/// 这份答复是不是第 i 位的。两种写法都认，做到一半换了界面语言也对得上。
pub(super) fn from(seat:&str,addr:Address,i:usize)->bool {
    seat.strip_prefix(&addr.seat()).is_some_and(|s|s.strip_prefix(" · Reply ").or_else(||s.strip_prefix(" · 第 ")?.strip_suffix(" 份")).is_some_and(|n|n==(i+1).to_string()))
}

// 只由发起页确认。旧成员不再持有推进权，成功分支、原始顺序和回传目标保持不变。
pub(super) fn replace(job:&Shared,source:Address,old:Address,agent:&str,epoch:u64)->Check<()> {
    use crate::language::tr;
    let changed=tr("协作或成员已变化，请重新查看","Task or participants changed. Check again.");
    let (desk,side)=owner(source.pane).ok_or(changed)?;
    if epoch!=POWER_EPOCH.get() || !panes::visible().is_some_and(|p|p[side].hwnd==source.pane)
        || !desk.panes.iter().any(|p|p.hwnd==old.pane) || !menu::peers(old.agent).contains(&agent) { return Err(changed) }
    let mut src=desk.apps[side].try_borrow_mut().map_err(|_|changed)?;
    let mut other=desk.apps[1-side].try_borrow_mut().map_err(|_|changed)?;
    let bound=|c:&chat::Chat|c.relay.job.as_ref().is_some_and(|p|Rc::ptr_eq(p,job));
    if Address::at(&src,&src.chat)!=source || !bound(&src.chat) || !src.directory.is_dir() || src.chat.busy || src.chat.disconnected { return Err(changed) }
    let i={
        let j=job.borrow();
        if !j.replaceable(source,old) { return Err(changed) }
        j.people[1..].iter().position(|a|*a==old).ok_or(changed)?
    };
    let dst=if source.pane==old.pane { &mut *src } else { &mut *other };
    let slot=old.locate(dst).ok_or(changed)?;
    let prior=dst.slot(slot);
    if !bound(prior) || prior.busy || prior.awaiting() || prior.temporary || prior.stopping { return Err(changed) }
    if let Some(t)=crate::roles::AGENTS.iter().position(|a|*a==agent).and_then(crate::members::trouble) { return Err(if t==crate::members::Trouble::Paused { tr("这一家已暂停，先在设置的「团队」里恢复","That agent is paused. Resume it under Team in Settings") } else { tr("这一家现在用不了，换一家","That agent is unavailable. Pick another") }) }
    let access=job.borrow().stand_in(source,old,agent);
    if agent=="Claude" && access==Permission::Read && !job.borrow().files.is_empty() { return Err(blind()) }
    let mut fresh=menu::prepare(dst,agent,access)?;
    let addr=Address::at(dst,&fresh);
    if addr.access()!=access { return Err(changed) }
    arm(source.pane)?;
    fresh.relay.bind(job,"协作");
    fresh.relay.dedicated=true;
    fresh.relay.latest=job.borrow().id.clone();
    let prior=dst.slot_mut(slot);
    prior.relay.past=job.borrow().lines();
    prior.relay.job=None;
    prior.relay.ended=now_ms();
    // 原来那位排在队友栏里的，替补也排进去。
    if dst.sessions.previews.contains(&old.key) { dst.sessions.previews.insert(fresh.key); }
    dst.sessions.others.push(fresh);

    let mut j=job.borrow_mut();
    // 绑定原成员的补充不能转交替补，未确认收到的内容退还写入者。
    let notes=std::mem::take(&mut j.branch_notes[i]);
    if !j.branch_received[i] { j.returned.extend(notes.into_iter().map(|n|(n.from,n.text))); }
    j.branch_received[i]=false;
    let (held,rest):(Vec<_>,Vec<_>)=std::mem::take(&mut j.notes).into_iter().partition(|n|n.key==old.key);
    j.notes=rest;
    j.returned.extend(held.into_iter().map(|n|(n.from,n.text)));
    let (mine,rest):(Vec<_>,Vec<_>)=std::mem::take(&mut j.returned).into_iter().partition(|(from,_)|*from==old.key);
    j.returned=rest;
    for (_,text) in mine { dst.slot_mut(slot).spare.push_back((text,Default::default())); }
    drop(j);
    // 已有会话发起的手动讨论可能尚无回执。先登记旧名单，再换掉失败的位置。
    if job.borrow().entry.is_none() { src.chat.relay.track(job); }
    let mut j=job.borrow_mut();
    j.carry.retain(|(key,_)|*key!=old.key);
    j.defaults.retain(|&key|key!=old.key);
    j.pending[i+1]=None;
    j.people[i+1]=addr;
    j.parallel.as_mut().unwrap()[i]=Branch::Ready;
    let n=j.redo.map_or(1,|(_,_,n)|n.saturating_add(1));
    j.redo=Some((j.step,i+1,n));
    j.state=State::Parallel;
    j.since=Instant::now();
    j.warned=false;
    j.log.push(format!("{} → {} · 已确认替换，仅补发失败项",old.seat(),addr.seat()));
    let entry=j.entry.as_ref().unwrap().clone();
    {
        let mut record=entry.borrow_mut();
        let previous=std::mem::replace(&mut record.answers[i],archive::Answer {side:addr.side,number:addr.number,agent:agent.into(),text:String::new()});
        record.answers.push(previous);
        if let Some(Branch::Done(text))=j.branch(j.people[2-i].key) && record.answers[1-i].text.is_empty() {
            record.answers[1-i].text=text.clone();
        }
    }
    drop(j);
    let a=&mut *src;
    a.chat.relay.refresh_member(&mut a.reader,&entry,i);
    drop(src);
    drop(other);
    sidebar::seen(source.key);
    repaint(job);
    Ok(())
}

pub(super) fn use_one(job:&Shared,index:usize)->Check<()> {
    let mut j=job.borrow_mut();
    use crate::language::tr;
    if j.state!=State::Partial { return Err(tr("进度已变化，请重新查看","Progress changed. Check again.")) }
    if j.ordered && j.epoch!=POWER_EPOCH.get() { return Err(tr("系统已休眠，请查看原文，未继续派单","The system slept. Read the replies. Nothing more was sent.")) }
    if !j.fits(Some(index)) { return Err(tr("这份回复无法单独回传，请查看原文","This reply can't be returned on its own. Open it instead.")) }
    arm(j.people[0].pane)?;
    j.epoch=POWER_EPOCH.get();
    j.paused=false;
    j.log.push(format!("已确认只回传第 {} 份，未重新请求",index+1));
    let source=j.people[0];
    j.collect_replies(Some(index));
    drop(j);
    sidebar::seen(source.key);
    repaint(job);
    Ok(())
}

/// 等久了的提示。
pub(super) fn late(accepted:bool)->&'static str {
    use crate::language::tr;
    if accepted { tr("已接收，仍在等回复","Received. Still waiting for the reply.") } else { tr("还未确认接收，未重复发送","Receipt not confirmed yet. Not sent twice.") }
}

fn delayed(job:&Shared,addr:Address,accepted:bool) {
    with_app(addr.pane,|a|{
        let Some(n)=addr.locate(a) else { return };
        let c=a.slot(n);
        if c.git_request().is_some() || c.tasks.pending().is_some() || c.terminal.as_ref().is_some_and(|t|t.waiting()) { return }
        if let Some(Branch::Pending { warned,.. })=job.borrow_mut().branch_mut(addr.key,addr.turn) { *warned=true; }
        record(addr.pane,c,Change::Delayed,late(accepted));
        repaint(job);
    });
}

pub(super) fn drive(job:&Shared,now:Instant) {
    for index in 1..=2 {
        let addr={
            let j=job.borrow();
            let addr=j.people[index];
            match j.branch(addr.key) {
                Some(Branch::Ready) if j.awake()=>addr,
                Some(&Branch::Pending { since,accepted,warned:false }) if now.saturating_duration_since(since).as_secs()>=if accepted { 120 } else { 30 }=>{
                    drop(j);
                    delayed(job,addr,accepted);
                    continue
                }
                _=>continue,
            }
        };
        // 手动并行先跑发起轮时排给「后续执行人」的补充，随被选定的那位成员自己的任务发出。
        let held=job.borrow_mut().prepare_branch(index-1);
        if let Some(d)=&job.borrow().debate { d.speaker.set(index-1); }
        let result=send_step(job,addr);
        let mut j=job.borrow_mut();
        j.restore_branch(index-1,held);
        if j.state!=State::Parallel { return }
        let next=match result {
            Ok(Some(turn))=>{
                j.people[index].turn=turn;
                Branch::Pending { since:now,accepted:false,warned:false }
            }
            Ok(None)=>Branch::Failed("会话仍在加载，未发送"),
            Err(reason)=>Branch::Failed(reason),
        };
        j.parallel.as_mut().unwrap()[index-1]=next;
        drop(j);
        repaint(job);
    }
    let mut j=job.borrow_mut();
    if j.state!=State::Parallel { return }
    let pair=j.parallel.as_ref().unwrap();
    if pair.iter().any(|b|matches!(b,Branch::Ready|Branch::Pending { .. })) { return }
    if j.debate_next() {
        drop(j);
        repaint(job);
        return
    }
    let pair=j.parallel.as_ref().unwrap();
    let count=pair.iter().filter(|b|matches!(b,Branch::Done(_))).count();
    for index in 1..=2 {
        let addr=j.people[index];
        let status=match j.branch(addr.key).unwrap() { Branch::Failed(reason)=>*reason,b=>b.label() };
        j.log.push(format!("{} · {} · {status}",index,addr.seat()));
    }
    match count {
        2 if j.fits(None)=>j.collect_replies(None),
        // CLI 里的队长正等着：收到几份交几份，太长的分段取，不用用户来选。
        1|2 if j.ask=>j.collect_replies(None),
        1|2=>{
            j.state=State::Partial;
            let source=j.people[0];
            let hint=j.decision_hint();
            drop(j);
            with_app(source.pane,|a|if let Some(i)=source.locate(a) {
                record(source.pane,a.slot(i),Change::RelayDecision,hint);
            });
            repaint(job);
            return
        }
        _=>{
            drop(j);
            failed(job,"两份回复均未交付，已停止回传");
            return
        }
    }
    drop(j);
    repaint(job);
}
