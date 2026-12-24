//! 每条派单按目录、栏位、编号、代理、服务会话及轮次独立接回。磁盘不恢复本地写文件权限。
use super::*;
use questions::recovery::{number,step};

pub(in crate::window::workspace) fn writing()->bool {
    DESKS.with_borrow(|ds|ds.iter().flat_map(|d|&d.apps).any(|cell|{
        let a=cell.borrow();
        std::iter::once(&a.chat).chain(&a.sessions.others).any(|c|c.relay.job.as_ref().is_some_and(|job|job.borrow().state==State::Writing))
    }))
}

impl Ticket {
    /// 正文派单这一步的一次性投递凭据。
    pub(in crate::window) fn order_tag(&self,key:u64)->Option<String> {
        let j=self.job.as_ref()?.borrow();
        if !j.ordered || j.state==State::Ended { return None }
        let role=j.people.iter().position(|p|p.key==key)?;
        if role==0 && j.step!=Step::Report { return None }
        let base=format!("{}-{}-{}-{}",j.id,j.token,number(j.step),role);
        // 讨论的每一轮都是单独的一步。
        let base=match &j.debate { Some(d) if role>0 && !d.rounds.is_empty()=>format!("{base}-d{}",d.rounds.len()+1),_=>base };
        // 确认中断后的改发用新的一次性凭据。
        Some(match j.redo { Some((s,r,n)) if s==j.step && r==role=>format!("{base}-{n:x}"),_=>base })
    }

}

#[cfg(not(test))]
impl Ticket {
    pub(in crate::window) fn interrupted(&self) {
        if let Some(job)=&self.job && self.live() {
            let reason=crate::language::tr("未核实本轮完整答复，已停发","Final reply unverified. Delivery stopped.");
            let mut j=job.borrow_mut();
            j.failure=Some(reason);
            j.end(reason);
            drop(j);
            repaint(job);
        }
    }
}

fn permission(c:&chat::Chat)->u64 {
    match c.access { Permission::Read=>0,Permission::Review=>1,Permission::Full=>2 }
}

/// 发起时交给 Host 的服务编号，Host 运行中用它和后台保存的成员编号比对。
/// Gemini 用自己的服务会话编号，与 `service` 保存的一致。
pub(in crate::window) fn start_id(c:&chat::Chat)->String {
    if let Some(g)=&c.gemini { return g.id().into() }
    c.project().map_or_else(||c.id.clone(),|p|p.id.clone())
}

pub(super) fn service(c:&chat::Chat)->&str {
    if let Some(g)=&c.gemini { return g.id() }
    if let Some(p)=c.project() { return if p.resume || c.turn!=0 { &p.id } else { "" } }
    &c.id
}

#[cfg(not(test))]
fn subscription(c:&chat::Chat)->u64 { c.client.as_ref().filter(|s|s.turn!=0 && s.turn==c.turn && (c.busy || c.remote.awaiting_replay)).map_or(0,|s|s.id) }
#[cfg(test)]
fn subscription(_: &chat::Chat)->u64 { 0 }

thread_local! { static SAVED:RefCell<String>=const {RefCell::new(String::new())}; }
pub(in crate::window::workspace) fn remember(state:&str) { SAVED.set(state.to_owned()); }
pub(in crate::window::workspace) fn park()->String { encode(false) }
pub(in crate::window::workspace) fn disk()->String {
    SAVED.with_borrow(|s|if s.is_empty() { encode(true) } else { s.clone() })
}

fn encode(disk:bool)->String {
    let mut jobs=Vec::new();
    DESKS.with_borrow(|ds|for d in ds {
        for cell in &d.apps {
            let a=cell.borrow();
            for c in std::iter::once(&a.chat).chain(&a.sessions.others) {
                let Some(job)=&c.relay.job else { continue };
                let j=job.borrow();
                if j.people[0].key!=c.key || j.state==State::Ended { continue }
                // 旧版已支持的本地等回答和选择回传继续由加密现场恢复。
                if !j.ordered && j.development.is_none() && matches!(j.state,State::Waiting(_)|State::Partial) { continue }
                // 手动协作与修改协作不能从磁盘接回，但未送达的补充与调整不能丢：
                // 只保存这些原文与写入者，重启后按写入者退回暂存草稿，不重新派单。
                if disk && (!j.ordered || !j.direct || j.development.is_some()) {
                    if let Some(record)=held_only(&j,d) { jobs.push(record); }
                    continue
                }
                let state=match j.state {
                    State::Ready=>0,State::Sent=>1,State::Received=>2,State::Parallel=>3,State::Partial=>4,State::Waiting(_)=>5,
                    State::Writing|State::Ended=>continue,
                };
                let members=j.people.iter().enumerate().map(|(role,p)|{
                    let a=d.apps[p.side].borrow();
                    let Some(n)=p.locate(&a) else { return "null".into() };
                    let member=a.slot(n);
                    format!("[{},{},{},{},{},{},{},{}]",p.side,role,p.number,quote(p.agent),p.turn,quote(service(member)),subscription(member),permission(member))
                }).collect::<Vec<_>>().join(",");
                let log=j.log.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
                let answers=j.answers.iter().map(|(l,s)|format!("[{},{}]",quote(l),quote(s))).collect::<Vec<_>>().join(",");
                let carry=j.carry.iter().filter_map(|(k,s)|{
                    let role=j.people.iter().position(|p|p.key==*k)?;
                    Some(format!("[{role},{}]",quote(s)))
                }).collect::<Vec<_>>().join(",");
                let branches=j.parallel.as_ref().map_or("null".into(),|pair|{
                    let encode=|b:&Branch|match b {
                        Branch::Ready=>"0".into(),Branch::Pending{accepted,..}=>if *accepted {"2".into()} else {"1".into()},
                        Branch::Done(s)=>quote(s),Branch::Failed(_)=>"3".into(),
                    };
                    format!("[{},{}]",encode(&pair[0]),encode(&pair[1]))
                });
                // 未交接的补充、已附上待接收的补充、待确认停止的中断改发与待改发的调整，连同写入者一起保存，
                // 重启或接回后不丢、不重发。写入者按「栏位、编号」保存，接回时再找回会话。
                let writer=|from:u64|d.apps.iter().enumerate().find_map(|(side,cell)|{
                    let a=cell.try_borrow().ok()?;
                    (0..=a.sessions.others.len()).find(|&i|a.slot(i).key==from).map(|i|format!("[{side},{}]",a.slot(i).number))
                }).unwrap_or_else(||"null".into());
                let note=|n:&Note|encode_note(n,&writer);
                let notes=j.notes.iter().map(note).collect::<Vec<_>>().join(",");
                let attached=j.attached.iter().map(note).collect::<Vec<_>>().join(",");
                let branch_notes=j.branch_notes.iter().map(|list|format!("[{}]",list.iter().map(note).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(",");
                let redirect=j.redirect.as_ref().and_then(|(k,t,text,from)|{
                    let role=j.people.iter().position(|p|p.key==*k)?;
                    Some(format!("[{role},{t},{},{}]",quote(text),writer(*from)))
                }).unwrap_or_else(||"null".into());
                let resend=j.resend.as_ref().map_or("null".into(),|(text,from)|format!("[{},{}]",quote(text),writer(*from)));
                let redo=j.redo.map_or("null".into(),|(st,r,n)|format!("[{},{r},{n}]",number(st)));
                let returned=j.returned.iter().map(|(from,text)|format!("[{},{}]",writer(*from),quote(text))).collect::<Vec<_>>().join(",");
                let dev=j.development.as_ref().map_or("null".into(),|dev|dev.park());
                let expanded=j.expanded.as_ref().map_or("null".into(),|p|format!("[{},{}]",quote(&p.0),quote(&p.1)));
                // dir 是实际工作目录，space 是稳定工作区身份。
                jobs.push(format!(concat!(r#"{{"scope":"{}","token":{},"git":{},"dir":{},"space":{},"members":[{}],"id":{},"task":{},"step":{},"state":{},"ordered":{},"direct":{},"follow":{},"paused":{},"#,
                    r#""answers":[{}],"log":[{}],"carry":[{}],"branches":{},"handed":{},"dev":{},"expanded":{},"round":{},"renewal":{},"started":{},"#,
                    r#""ask":{},"cli":{},"watch":{},"files":[{}],"partial":[{}],"debate":{},"notes":[{}],"attached":[{}],"attachedReceived":{},"sends":{},"prepared":{},"redirect":{},"resend":{},"redo":{},"returned":[{}],"branchNotes":[{}],"branchReceived":[{},{}]}}"#),
                    j.scope,j.token,j.git_pause.is_some(),quote(&key(crate::projects::real(&d.dir))),quote(&key(&d.dir)),members,quote(&j.id),quote(&j.question),number(j.step),state,j.ordered,j.direct,j.followup,!j.awake(),answers,log,carry,
                    branches,j.handed.as_ref().map_or("null".into(),|l|format!("[{}]",l.iter().map(usize::to_string).collect::<Vec<_>>().join(","))),dev,expanded,j.questions.park(),quote(j.renewal.as_deref().unwrap_or("")),j.started.unwrap_or(0),
                    j.ask,j.cli,j.watch,j.files.iter().map(|s|quote(s)).collect::<Vec<_>>().join(","),
                    j.partial.iter().map(|p|p.as_ref().map_or("null".into(),|(why,said)|format!("[{},{}]",quote(why),quote(said)))).collect::<Vec<_>>().join(","),
                    j.debate.as_ref().map_or("null".into(),|d|d.park()),notes,attached,j.attached_received,j.sends,j.prepared.map_or("null".into(),|n|n.to_string()),redirect,resend,redo,returned,
                    branch_notes,j.branch_received[0],j.branch_received[1]));
            }
        }
    });
    format!("[\n{}\n]",jobs.join(",\n"))
}

/// 写入者或接收会话按「栏位、编号」保存，接回时再找回会话；找不到时为 null。
fn seat_of(d:&Desk,key:u64)->String {
    d.apps.iter().enumerate().find_map(|(side,cell)|{
        let a=cell.try_borrow().ok()?;
        (0..=a.sessions.others.len()).find(|&i|a.slot(i).key==key).map(|i|format!("[{side},{}]",a.slot(i).number))
    }).unwrap_or_else(||"null".into())
}

/// 一条补充：[对象, 角色, 步骤, 派单序号, 写入者, 原文, 选定时绑定的接收会话]。最后一项是新增的，旧记录没有。
pub(in crate::window::workspace::relay) fn encode_note(n:&Note,writer:&dyn Fn(u64)->String)->String {
    format!("[{},{},{},{},{},{},{}]",match n.to { Target::Owner=>0,Target::Current=>1,Target::Next=>2 },n.role,number(n.step),n.sends,writer(n.from),quote(&n.text),writer(n.key))
}

/// 手动协作只把未送达的补充与调整连同写入者写进磁盘记录，供重启后退回；没有时不写。
fn held_only(j:&Job,d:&Desk)->Option<String> {
    let writer=|k:u64|seat_of(d,k);
    let mut held=Vec::new();
    for n in j.notes.iter().chain(j.attached.iter().filter(|_|!j.attached_received)) { held.push((n.from,n.text.clone())); }
    for (i,list) in j.branch_notes.iter().enumerate() { if !j.branch_received[i] { for n in list { held.push((n.from,n.text.clone())); } } }
    if let Some((_,_,text,from))=&j.redirect { held.push((*from,text.clone())); }
    if let Some((text,from))=&j.resend { held.push((*from,text.clone())); }
    held.extend(j.returned.iter().cloned());
    if held.is_empty() { return None }
    let returned=held.iter().map(|(from,text)|format!("[{},{}]",writer(*from),quote(text))).collect::<Vec<_>>().join(",");
    Some(format!(r#"{{"token":{},"dir":{},"space":{},"id":{},"held":true,"owner":{},"returned":[{returned}]}}"#,
        j.token,quote(&key(crate::projects::real(&d.dir))),quote(&key(&d.dir)),quote(&j.id),writer(j.people[0].key)))
}

/// 接回失败时，把记录里未送达的补充、已附上待接收的补充、待改发的调整
/// 退回写下它们的会话的暂存草稿，不自动再投。找不到写入者时不冒充发起人：在发起会话暂存里留一份标明「待核对」的原文；
/// 连发起会话也找不到时只能提示。返回退回的条数。
pub(in crate::window::workspace) fn return_held(v:&Json)->usize {
    let Some(d)=desk_of(v) else { return 0 };
    let locate=|w:&Json|->Option<(usize,usize)> {
        let [side,n]=w.arr() else { return None };
        let side=side.u64() as usize;
        let a=d.apps.get(side)?.try_borrow().ok()?;
        (0..=a.sessions.others.len()).find(|&i|a.slot(i).number as u64==n.u64()).map(|i|(side,i))
    };
    let mut held:Vec<(&Json,String)>=Vec::new();
    let text=|v:&Json,i:usize|v.arr().get(i).and_then(|t|t.str()).map(str::to_owned);
    let received=v.get("attachedReceived").bool();
    for n in v.get("notes").arr().iter().chain(v.get("attached").arr().iter().filter(|_|!received)) {
        if let (Some(from),Some(t))=(n.arr().get(4),text(n,5)) { held.push((from,t)); }
    }
    for (i,list) in v.get("branchNotes").arr().iter().enumerate() {
        if v.get("branchReceived").arr().get(i).is_some_and(Json::bool) { continue }
        for n in list.arr() { if let (Some(from),Some(t))=(n.arr().get(4),text(n,5)) { held.push((from,t)); } }
    }
    if let [_,_,t,from]=v.get("redirect").arr() && let Some(t)=t.str() { held.push((from,t.into())); }
    if let [t,from]=v.get("resend").arr() && let Some(t)=t.str() { held.push((from,t.into())); }
    for pair in v.get("returned").arr() { if let [from,t]=pair.arr() && let Some(t)=t.str() { held.push((from,t.into())); } }
    // 发起会话：只存补充的记录写在 owner，完整记录取成员第一位的 [栏位, 角色, 编号, …]。
    let owner_seat=match v.get("owner") {
        Json::Arr(_)=>v.get("owner").clone(),
        _=>match v.get("members").arr().first().map(Json::arr) { Some([side,_,n,..])=>Json::Arr(vec![side.clone(),n.clone()]),_=>Json::Null },
    };
    let owner=locate(&owner_seat);
    let mut count=0;
    for (from,t) in held {
        if t.trim().is_empty() { continue }
        let (slot,text)=match locate(from) {
            Some(slot)=>(slot,t),
            None=>match owner {
                Some(slot)=>(slot,format!("{}\n{t}",crate::language::tr("〔待核对 · 协作补充，写下它的会话已不在，不是发起人所写〕","[Check · team note whose writer is gone; not written by the owner]"))),
                None=>continue,
            },
        };
        let Ok(mut a)=d.apps[slot.0].try_borrow_mut() else { continue };
        let c=a.slot_mut(slot.1);
        c.spare.push_back((text,Default::default()));
        c.status=crate::language::tr("协作未能接回，未送达的补充或调整已放回暂存草稿，未自动重发","The team task could not be resumed. Undelivered notes or adjustments are back in saved drafts; nothing was resent.").into();
        count+=1;
    }
    if count>0 { restore::changed(); }
    count
}

/// 按稳定工作区身份找回所在的一组窗口，并核对实际目录与之相符。旧记录没有 space 时 dir 即身份。
pub(in crate::window::workspace) fn desk_of(v:&Json)->Option<Rc<Desk>> {
    let dir=v.get("dir").str()?;
    let space=v.get("space").str().unwrap_or(dir);
    let d=DESKS.with_borrow(|ds|ds.iter().find(|d|key(&d.dir)==space).cloned())?;
    (key(crate::projects::real(&d.dir))==dir || v.get("space")==&Json::Null && key(&d.dir)==dir).then_some(d)
}

fn same_job(a:&Json,b:&Json)->bool {
    let space=|v:&Json|v.get("space").str().or(v.get("dir").str()).map(str::to_owned);
    a.get("token")==b.get("token") && space(a)==space(b)
}

pub(in crate::window::workspace) fn resume_parked(state:&str) {
    let saved=SAVED.take();
    let live=Json::parse(state).unwrap_or(Json::Null);
    let disk=Json::parse(&saved).unwrap_or(Json::Null);
    let fallback=disk.arr().iter().filter(|v|!live.arr().iter().any(|l|same_job(l,v)));
    for (v,from_disk) in live.arr().iter().map(|v|(v,false)).chain(fallback.map(|v|(v,true))) {
        // 只保存了待退回原文的手动协作：不接回、不派单，原文退回写入者。
        if v.get("held").bool() {
            if return_held(v)>0 { sidebar::error(crate::language::tr("上次的协作未能接回，未送达的补充已放回写下它的会话，未重新派单","The last team task was not resumed. Undelivered notes are back with their writers; nothing was resent.")); }
            continue
        }
        if bind(v,from_disk).is_none() {
            // 接回失败：旧补充、已附上待接收的补充与待改发的调整都退回写入者，不自动再投。
            let returned=return_held(v);
            mark_invalid(v);
            // 已停下、等待改发的第一执行步与从未派出的首棒不同：前者的任务已送达过，只是改发的调整没发出，明确告诉用户已退回。
            let stopped=from_disk && v.get("state").u64()==0 && step(v.get("step").u64())==Some(Step::Work) && matches!(v.get("resend"),Json::Arr(_));
            sidebar::error(if stopped { crate::language::tr("重启前已确认停止、待改发的调整未自动重发，已退回写下它的会话","The adjustment waiting to be resent before the restart was not resent; it is back with its writer.") }
                else if returned>0 { crate::language::tr("接力成员或文件已变化，未重新派单；未送达的补充已退回写下它的会话","Participants or file changed. No task resent; undelivered notes are back with their writers.") }
                else { crate::language::tr("接力成员或文件已变化，请核对原会话，未重新派单","Participants or file changed. Check the original chat. No task resent.") });
        }
    }
}

// 若下游记录损坏，只在仍持有原任务的发起栏显示失败卡。禁止把替换后的会话绑进来。
fn mark_invalid(v:&Json)->Option<()> {
    let id=v.get("id").str()?;
    let d=desk_of(v)?;
    let [side,_,n,agent,_,..]=v.get("members").arr().first()?.arr() else { return None };
    let mut a=d.apps.get(side.u64() as usize)?.borrow_mut();
    let index=(0..=a.sessions.others.len()).find(|&i|a.slot(i).number as u64==n.u64())?;
    let c=a.slot(index);
    if c.relay.live() || c.agent()!=agent.str()? { return None }
    let entry=c.relay.history.iter().find(|e|e.borrow().id==id && e.borrow().ended==0)?.clone();
    let origin=Address::at(&a,c);
    let mut people=vec![origin];
    for answer in &entry.borrow().answers {
        let peer=d.apps.get(answer.side)?.try_borrow().ok()?;
        if let Some(i)=(0..=peer.sessions.others.len()).find(|&i|peer.slot(i).number==answer.number && peer.slot(i).agent()==answer.agent) {
            people.push(Address::at(&peer,peer.slot(i)));
        }
    }
    let reason=crate::language::tr("成员或轮次已变，已停发","Session or turn changed. Delivery stopped.");
    let mut j=Job::new(id.into(),people,String::new());
    j.direct=true;
    j.ordered=true;
    j.failure=Some(reason);
    j.entry=Some(entry);
    j.end(reason);
    let c=a.slot_mut(index);
    c.status=reason.into();
    c.outcome=Some(Change::Failed);
    let job=Rc::new(RefCell::new(j));
    c.relay.job=Some(job.clone());
    repaint(&job);
    Some(())
}

fn bind(v:&Json,from_disk:bool)->Option<()> {
    let d=desk_of(v)?;
    let mut people=Vec::new();
    let mut slots=Vec::new();
    for m in v.get("members").arr() {
        let [side,role,n,agent,turn,identity,session,mode]=m.arr() else { return None };
        let side=side.u64() as usize;
        let a=d.apps.get(side)?.borrow();
        let index=(0..=a.sessions.others.len()).find(|&i|a.slot(i).number as u64==n.u64())?;
        let c=a.slot(index);
        if c.agent()!=agent.str()? || c.temporary || c.relay.live() || c.turn!=turn.u64()
            || service(c)!=identity.str()? || subscription(c)!=session.u64() || permission(c)!=mode.u64()
            || slots.contains(&(side,index)) || role.u64()!=people.len() as u64 { return None }
        people.push(Address::at(&a,c));
        slots.push((side,index));
    }
    if !matches!(people.len(),2|3) { return None }
    let mut j=Job::new(v.get("id").str()?.into(),people,v.get("task").str()?.into());
    if v.get("scope").str().is_some_and(|s|s.parse::<u64>().ok()!=Some(j.scope)) { return None }
    j.token=v.get("token").u64();
    if j.token==0 { return None }
    if v.get("git").bool() { j.git_pause=Some("Git 操作未通过，已暂停"); }
    j.step=step(v.get("step").u64())?;
    if j.step.role()>=j.people.len() { return None }
    j.direct=v.get("direct").bool();
    j.ordered=v.get("ordered").bool();
    j.followup=v.get("follow").bool();
    j.paused=v.get("paused").bool();
    j.renewal=v.get("renewal").str().filter(|s|!s.is_empty()).map(Into::into);
    // 延续派单时的真实开始时间；旧记录没有这一项时只记为未知，交付时不报精确总用时。
    j.started=Some(v.get("started").u64()).filter(|&t|t>0);
    if let Some(started)=j.started {
        let passed=std::time::Duration::from_millis(now_ms().saturating_sub(started));
        match Instant::now().checked_sub(passed) { Some(t)=>j.begun=t, None=>j.started=None }
    }
    j.questions=questions::Round::resume(v.get("round"))?;
    j.log=v.get("log").arr().iter().map(|s|Some(s.str()?.to_owned())).collect::<Option<_>>()?;
    for pair in v.get("answers").arr() {
        let [label,answer]=pair.arr() else { return None };
        // 旧现场的名字前面还带着「左栏 」「右栏 」。
        j.answers.push((label.str()?.trim_start_matches("左栏 ").trim_start_matches("右栏 ").into(),answer.str()?.into()));
    }
    for pair in v.get("carry").arr() {
        let [k,s]=pair.arr() else { return None };
        j.carry.push((j.people.get(k.u64() as usize)?.key,s.str()?.into()));
    }
    if let [prompt,summary]=v.get("expanded").arr() { j.expanded=Some(Rc::new((prompt.str()?.into(),summary.str()?.into()))); }
    if let [a,b]=v.get("branches").arr() {
        if j.people.len()!=3 { return None }
        j.parallel=Some([a,b].map(|value|if let Some(s)=value.str() { Branch::Done(s.into()) } else { match value.u64() {
            0=>Branch::Ready,1|2=>Branch::Pending {since:Instant::now(),accepted:value.u64()==2,warned:false},
            _=>Branch::Failed(crate::language::tr("上次未交付","Not delivered")),
        }}));
    }
    j.ask=v.get("ask").bool();
    j.cli=v.get("cli").bool();
    j.watch=v.get("watch").u64() as u8;
    j.files=v.get("files").arr().iter().filter_map(|s|s.str().map(str::to_owned)).collect();
    for (slot,p) in j.partial.iter_mut().zip(v.get("partial").arr()) {
        if let [why,said]=p.arr() { *slot=Some((why.str()?.into(),said.str()?.into())); }
    }
    if v.get("debate")!=&Json::Null { j.parallel.as_ref()?; j.debate=Some(debate::Debate::resume(v.get("debate"))?); }
    // 交接名单随现场保存；旧现场没有这一项时为 None，按旧规则推断。
    if j.parallel.is_some() && matches!(v.get("handed"),Json::Arr(_)) {
        j.handed=Some(v.get("handed").arr().iter().map(|n|n.u64() as usize).filter(|&n|n<2).collect());
    }
    if v.get("dev")!=&Json::Null { j.development=Some(development::Development::resume(crate::projects::real(&d.dir),v.get("dev"))?); }
    // 补充与中断改发状态。旧现场没有这些字段时为空。
    // 写入者找不到时不冒充发起人：原文作为「待核对」记进协作记录，不再投递。
    let find=|w:&Json|->Option<u64> {
        let [side,n]=w.arr() else { return None };
        d.apps.get(side.u64() as usize).and_then(|cell|{
            let a=cell.try_borrow().ok()?;
            (0..=a.sessions.others.len()).find(|&i|a.slot(i).number as u64==n.u64()).map(|i|a.slot(i).key)
        })
    };
    let keys=j.people.iter().map(|p|p.key).collect::<Vec<_>>();
    let mut orphans:Vec<String>=Vec::new();
    let mut gone:Vec<(u64,String)>=Vec::new();
    let mut load_notes=|list:&Json|->Option<Vec<Note>> {
        let mut out=Vec::new();
        for v in list.arr() {
            let [to,role,st,sends,from,text,rest @ ..]=v.arr() else { return None };
            let text:String=text.str()?.into();
            let Some(from)=find(from) else { orphans.push(text); continue };
            let role=role.u64() as usize;
            // 选定时绑定的接收会话；旧记录没有时按当时的角色。绑定的会话已不在：不改投他人，退回写入者。
            let key=match rest.first() { Some(t @ Json::Arr(_))=>find(t),_=>keys.get(role).copied() };
            let Some(key)=key else { gone.push((from,text)); continue };
            out.push(Note { to:match to.u64() { 0=>Target::Owner,1=>Target::Current,_=>Target::Next },role,key,step:step(st.u64())?,
                sends:sends.u64() as usize,from,text });
        }
        Some(out)
    };
    j.notes=load_notes(v.get("notes"))?;
    j.attached=load_notes(v.get("attached"))?;
    if let [a,b]=v.get("branchNotes").arr() { j.branch_notes=[load_notes(a)?,load_notes(b)?]; }
    if let [a,b]=v.get("branchReceived").arr() { j.branch_received=[a.bool(),b.bool()]; }
    j.attached_received=v.get("attachedReceived").bool();
    j.sends=v.get("sends").u64() as usize;
    j.prepared=matches!(v.get("prepared"),Json::Num(_)).then(||v.get("prepared").u64() as usize);
    if let [role,t,text,from]=v.get("redirect").arr() {
        match find(from) {
            Some(from)=>j.redirect=Some((j.people.get(role.u64() as usize)?.key,t.u64(),text.str()?.into(),from)),
            None=>orphans.push(text.str()?.into()),
        }
    }
    if let [text,from]=v.get("resend").arr() {
        match find(from) { Some(from)=>j.resend=Some((text.str()?.into(),from)),None=>orphans.push(text.str()?.into()) }
    }
    if let [st,role,n]=v.get("redo").arr() { j.redo=Some((step(st.u64())?,role.u64() as usize,n.u64() as u32)); }
    for pair in v.get("returned").arr() {
        let [from,text]=pair.arr() else { return None };
        match find(from) { Some(from)=>j.returned.push((from,text.str()?.into())),None=>orphans.push(text.str()?.into()) }
    }
    j.returned.extend(gone);
    for text in orphans {
        let at=j.log.len().saturating_sub(1);
        j.log.insert(at,format!("{}{text}",crate::language::tr("待核对 · 未送达：","Check · not delivered: ")));
    }
    j.state=match v.get("state").u64() {
        0=>State::Ready,1=>State::Sent,2=>State::Received,3=>State::Parallel,4=>State::Partial,5=>State::Waiting(next_key()),_=>return None,
    };
    for (role,&(side,n)) in slots.iter().enumerate() {
        let a=d.apps[side].borrow();
        let c=a.slot(n);
        let expected=matches!(j.state,State::Sent|State::Received) && role==j.step.role() || matches!(j.branch(c.key),Some(Branch::Pending{..}));
        // 订阅的是尚未消费的轮次。无窗期间后台已经 Done 也必须交给窗口收尾。
        if expected && !c.busy && subscription(c)==0 { return None }
        if role==0 {
            j.entry=c.relay.history.iter().find(|e|{
                let e=e.borrow();
                e.id==j.id && !e.delivered && e.ended==0 && e.task==j.question &&
                    (e.answers.len()==slots.len()-1 || e.parallel && slots.len()==3 && e.answers.len()>2 && e.answers[2..].iter().all(|a|a.text.is_empty())) &&
                    e.answers.iter().zip(&j.people[1..]).all(|(a,p)|a.side==p.side && a.number==p.number && a.agent==p.agent)
            }).cloned();
            if j.ordered && (j.entry.is_none() || !j.direct || j.development.is_some()) { return None }
        }
    }
    // 从旧快照只能收取已提交的轮次和汇总。不能借恢复启动尚未提交的首棒。
    if from_disk && (!j.ordered || j.state==State::Ready && j.step==Step::Work ||
        j.parallel.as_ref().is_some_and(|pair|pair.iter().any(|b|matches!(b,Branch::Ready)))) { return None }
    arm(j.people[0].pane).ok()?;
    let job=Rc::new(RefCell::new(j));
    let j=job.borrow();
    for (side,n) in slots {
        let mut a=d.apps[side].borrow_mut();
        let c=a.slot_mut(n);
        #[cfg(not(test))]
        if c.remote.awaiting_replay { c.busy=true; }
        c.task=j.task.clone();
        c.relay.job=Some(job.clone());
        if let State::Waiting(k)=j.state && c.key==j.current().key {
            if let Some(dev)=&j.development {
                dev.pending.as_ref()?;
                c.tasks.ask_edit(k,dev.target.name().into(),dev.preview(&j));
            } else {
                let (title,question)=j.pending_text();
                c.tasks.ask_relay(k,title,question);
            }
        }
    }
    drop(j);
    repaint(&job);
    Some(())
}
