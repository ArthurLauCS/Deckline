//! 发起栏只保存待办的定位信息。真正的审批对象和答案始终留在执行会话。
use super::*;

#[derive(Clone,Copy)]
pub(in crate::window) struct Attention {
    pub pane:HWND,
    pub session:u64,
    pub turn:u64,
    pub request:u64,
    pub label:&'static str,
    pub count:usize,
    addr:Address,
}

impl Attention {
    pub(in crate::window) fn compact(self)->String { format!("{} · {}",self.addr.seat(),self.label) }

    pub(in crate::window) fn text(self)->String {
        let more=if self.count>1 { format!(" +{}",self.count-1) } else { String::new() };
        format!("{} · {}{more}",self.addr.seat(),self.label)
    }
}

impl Job {
    pub(super) fn both_failed(&self)->bool {
        self.parallel.as_ref().is_some_and(|pair|pair.iter().all(|b|matches!(b,Branch::Failed(_))))
    }
    pub(super) fn request_at(&self,i:usize)->Option<(u64,&'static str)> {
        match self.state {
            State::Waiting(key) if self.step.role()==i=>Some((key,self.wait_label())),
            State::Parallel|State::Sent|State::Received=>self.pending[i],
            _=>None,
        }
    }

    pub(super) fn attention(&self)->Option<Attention> {
        let mut items=self.people.iter().enumerate().skip(1).filter_map(|(i,&p)|{
            let (request,label)=self.request_at(i)?;
            Some(Attention {pane:p.pane,session:p.key,turn:p.turn,request,label,count:1,addr:p})
        });
        let mut first=items.next()?;
        first.count+=items.count();
        Some(first)
    }
}

impl Ticket {
    pub(in crate::window) fn problem(&self,owner:u64)->Option<&'static str> {
        let job=self.job.as_ref()?.borrow();
        if job.people[0].key!=owner || self.title().is_none() { return None }
        job.git_pause.or(job.failure).map(shown)
    }

    pub(in crate::window) fn interruption(&self,owner:u64)->Option<(u64,String)> {
        let j=self.job.as_ref()?.borrow();
        if self.title().is_none() || j.failure.is_none() || j.people[0].key!=owner || j.current().key==owner || j.both_failed() { return None }
        use crate::language::tr;
        let label=match j.failure {
            Some(LONG_REPLY)=>tr("回复超过 128 KB，查看原文","Reply over 128 KB. View it"),
            Some(EMPTY_REPLY)=>tr("最终回复为空","Final reply was empty"),
            _=>tr("未交付","Not delivered"),
        };
        Some((j.current().key,format!("{} · {label}",j.current().seat())))
    }

    pub(in crate::window) fn attention(&self,owner:u64)->Option<Attention> {
        let j=self.job.as_ref()?.borrow();
        if j.people[0].key!=owner { return None }
        j.attention()
    }
}

// 同一会话可能连续收到几个请求。首个可操作项变更时才重画，避免持续刷新跨栏内容。
pub(in crate::window) fn sync_request(c:&chat::Chat) {
    let Some(job)=&c.relay.job else { return };
    let mut j=job.borrow_mut();
    if !matches!(j.state,State::Parallel|State::Sent|State::Received) { return }
    let Some(i)=j.people.iter().position(|a|(a.key,a.turn)==(c.key,c.turn)) else { return };
    if i==0 { return }
    let item=c.local_request().or_else(||c.cli_request());
    if j.pending[i]==item { return }
    j.pending[i]=item;
    // 用户阅读审批内容所花的时间不计入客户端无响应时长。
    if let Some(Branch::Pending {since,warned,..})=j.branch_mut(c.key,c.turn) {
        *since=Instant::now();
        *warned=false;
    } else {
        j.since=Instant::now();
        j.warned=false;
    }
    drop(j);
    repaint(job);
}
