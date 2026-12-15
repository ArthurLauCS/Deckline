//! 两个会话各自确认接收，只把最终回答按选择顺序交回原会话。
use super::*;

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
            Self::Done(text) if text.len()>chat::MAX_HANDOFF=>"回复超过 64 KB",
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
            *self=Self::Done(text.into());
            true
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

    pub(super) fn branch_mut(&mut self,key:u64,turn:u64)->Option<&mut Branch> {
        if self.state!=State::Parallel { return None }
        let i=self.people[1..].iter().position(|a|(a.key,a.turn)==(key,turn))?;
        self.parallel.as_mut()?.get_mut(i)
    }

    pub(super) fn parallel_status(&self)->Option<String> {
        if self.state==State::Partial { return Some(self.decision_hint().into()) }
        if self.state!=State::Parallel { return None }
        let [first,second]=self.parallel.as_ref()?;
        let prefix=if self.awake() { "" } else { "已暂停 · " };
        Some(format!("{prefix}{} {} · {} {}",self.people[1].seat(),first.label(),self.people[2].seat(),second.label()))
    }

    pub(super) fn decision_hint(&self)->&'static str {
        use crate::language::tr;
        if self.parallel.as_ref().is_some_and(|pair|pair.iter().any(|b|matches!(b,Branch::Done(s) if s.len()>chat::MAX_HANDOFF))) {
            return tr("有回复超过 64 KB，请查看原文或选择可回传的回复","Reply over 64 KB. View or select replies")
        }
        if self.parallel.as_ref().is_some_and(|pair|pair.iter().all(|b|matches!(b,Branch::Done(_)))) {
            tr("合并后过长 · 点协作进度选择回传内容","Combined replies too long. Choose a reply")
        } else { tr("仅收到 1 份回复 · 点协作进度核对","One reply received. Check progress") }
    }

    // 按发起方的实际限制核对，包括展开后的技能和每份回复的来源。
    pub(super) fn fits(&self,only:Option<usize>)->bool {
        let Some(pair)=&self.parallel else { return false };
        let mut text=self.expanded.as_ref().map_or(&self.question,|p|&p.0).clone();
        let mut included=false;
        for (i,branch) in pair.iter().enumerate() {
            if only.is_some_and(|n|n!=i) { continue }
            let Branch::Done(reply)=branch else { return false };
            append_reply(&mut text,&source_label(self.people[i+1],i),reply);
            included=true;
        }
        if self.ordered { text.push_str(super::REPORT_RULE); }
        included && !too_long(self.people[0],&text)
    }

    fn collect_replies(&mut self,only:Option<usize>) {
        let Some(pair)=&mut self.parallel else { return };
        for (i,branch) in pair.iter_mut().enumerate() {
            if let Branch::Done(text)=branch && only.is_none_or(|index|index==i) {
                self.answers.push((source_label(self.people[i+1],i),std::mem::take(text)));
            }
        }
        self.step=Step::Report;
        self.state=State::Ready;
        self.warned=false;
    }
}

impl Ticket {
    pub(in crate::window) fn peers(&self,key:u64)->Option<[(String,&'static str,u64);2]> {
        let j=self.job.as_ref()?.borrow();
        if j.state!=State::Parallel || !j.awake() || j.people[0].key!=key { return None }
        let peers=j.parallel.as_ref()?;
        Some([0,1].map(|i|{
            let addr=j.people[i+1];
            (format!("{}{} #{}",if addr.side==0 { "左" } else { "右" },addr.agent,addr.number),peers[i].label(),addr.key)
        }))
    }
}

pub(super) fn source_label(addr:Address,i:usize)->String { format!("{} · 第 {} 份",addr.seat(),i+1) }

pub(super) fn use_one(job:&Shared,index:usize)->Check<()> {
    let mut j=job.borrow_mut();
    if j.state!=State::Partial { return Err("进度已变化，请重新查看") }
    if j.ordered && j.epoch!=POWER_EPOCH.get() { return Err("系统已休眠，请查看原文，未继续派单") }
    if !j.fits(Some(index)) { return Err("这份回复无法单独回传，请查看原文") }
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

fn delayed(job:&Shared,addr:Address,accepted:bool) {
    with_app(addr.pane,|a|{
        let Some(n)=addr.locate(a) else { return };
        let c=a.slot(n);
        if c.tasks.pending().is_some() { return }
        if let Some(Branch::Pending { warned,.. })=job.borrow_mut().branch_mut(addr.key,addr.turn) { *warned=true; }
        record(addr.pane,c,Change::Delayed,if accepted { "已接收，仍在等回复" } else { "还未确认接收，未重复发送" });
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
        let result=send_step(job,addr);
        let mut j=job.borrow_mut();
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
    let count=pair.iter().filter(|b|matches!(b,Branch::Done(_))).count();
    for index in 1..=2 {
        let addr=j.people[index];
        let status=match j.branch(addr.key).unwrap() { Branch::Failed(reason)=>*reason,b=>b.label() };
        j.log.push(format!("{}   {} · {status}",index,addr.seat()));
    }
    match count {
        2 if j.fits(None)=>j.collect_replies(None),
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
