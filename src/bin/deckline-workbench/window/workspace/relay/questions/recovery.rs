//! 只恢复停在本地等用户作答或选择回传的接力。每个参与者在同一份加密现场中单独标明身份和角色。
//! 不保存窗口句柄或服务请求，不重新执行已结束的步骤。缺少任何成员就只保留日志。
use super::*;

fn session(c:&chat::Chat)->&str {
    if let Some(g)=&c.gemini { return g.id() }
    if let Some(p)=c.project() { return if p.resume { &p.id } else { "" } }
    &c.id
}

fn permissions_match(c:&chat::Chat,row:&Json)->bool {
    if row.get("native").bool()!=c.native_gemini() { return false }
    let Json::Obj(fields)=row else { return false };
    match fields.get("permission") {
        Some(Json::Str(key))=>c.gemini.as_ref().and_then(|s|s.permission_key()).as_ref()==Some(key),
        None=>!c.native_gemini(),
        _=>false,
    }
}

#[cfg(test)]
#[test]
fn a_saved_recipient_must_keep_the_same_permissions_and_scope() {
    use crate::gemini::{Session,Access};
    let mut c=chat::Chat::new(Path::new("."));
    let old=Json::parse(r#"{"native":true}"#).unwrap();
    let v=Json::parse(r#"{"transport":"acp","access":"read","scope":"10000000-0000-0000-0000-000000000001"}"#).unwrap();
    c.gemini=Session::load(&v);
    let saved=Json::parse(r#"{"native":true,"permission":"read/10000000-0000-0000-0000-000000000001"}"#).unwrap();
    assert!(permissions_match(&c,&saved));
    assert!(!permissions_match(&c,&old));
    for mode in [Access::Read,Access::Review,Access::Full] {
        c.gemini=Some(Session::with_access(mode));
        assert!(!permissions_match(&c,&saved));
        assert!(!permissions_match(&c,&old));
    }
    c.gemini=Some(Session::default());
    assert!(!permissions_match(&c,&old) && !permissions_match(&c,&saved));
}

pub(in crate::window::workspace::relay) fn number(step:Step)->u64 {
    match step { Step::Plan=>1,Step::Work=>2,Step::Review=>3,Step::Revise=>4,Step::Report=>5,Step::Clarify=>6 }
}

pub(in crate::window::workspace::relay) fn step(n:u64)->Option<Step> {
    [Step::Plan,Step::Work,Step::Review,Step::Revise,Step::Report,Step::Clarify].into_iter().find(|&s|number(s)==n)
}

/// 写入者按「栏位、编号」保存。本栏直接查；另一栏正被占用时查不到，记为 null。
fn writer_seat(a:&App,key:u64)->String {
    if let Some(i)=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==key) { return format!("[{},{}]",a.side,a.slot(i).number) }
    DESKS.with_borrow(|ds|ds.iter().flat_map(|d|d.apps.iter().enumerate()).find_map(|(side,cell)|{
        let other=cell.try_borrow().ok()?;
        (0..=other.sessions.others.len()).find(|&i|other.slot(i).key==key).map(|i|format!("[{side},{}]",other.slot(i).number))
    })).unwrap_or_else(||"null".into())
}

/// 手动协作停在本地等回答或选择回传时，未交接的补充随发起人那一行保存；
/// 已附在已发出步骤上、还没确认接收的补充，以及待退回的原文，单独保存，恢复后退回写入者，不重新投递。
fn held_notes(a:&App,j:&Job)->String {
    let writer=|k:u64|writer_seat(a,k);
    let notes=j.notes.iter().map(|n|parked::encode_note(n,&writer)).collect::<Vec<_>>().join(",");
    let mut held=Vec::new();
    for n in j.attached.iter().filter(|_|!j.attached_received) { held.push((n.from,n.text.as_str())); }
    for (i,list) in j.branch_notes.iter().enumerate() { if !j.branch_received[i] { for n in list { held.push((n.from,n.text.as_str())); } } }
    if let Some((_,_,text,from))=&j.redirect { held.push((*from,text.as_str())); }
    if let Some((text,from))=&j.resend { held.push((*from,text.as_str())); }
    for (from,text) in &j.returned { held.push((*from,text.as_str())); }
    let held=held.iter().map(|(from,text)|format!("[{},{}]",writer(*from),quote(text))).collect::<Vec<_>>().join(",");
    format!(r#","notes":[{notes}],"held":[{held}]"#)
}

/// 恢复保存的补充：写入者找不到时原文记进协作记录待核对，不冒充发起人；绑定的接收会话已不在时退回写入者。
fn restore_notes(d:&Desk,j:&mut Job,data:&Json)->Option<()> {
    let find=|w:&Json|->Option<u64> {
        let [side,n]=w.arr() else { return None };
        let a=d.apps.get(side.u64() as usize)?.try_borrow().ok()?;
        (0..=a.sessions.others.len()).find(|&i|a.slot(i).number as u64==n.u64()).map(|i|a.slot(i).key)
    };
    let mut orphans=Vec::new();
    for v in data.get("notes").arr() {
        let [to,role,st,sends,from,text,rest @ ..]=v.arr() else { return None };
        let text:String=text.str()?.into();
        let Some(from)=find(from) else { orphans.push(text); continue };
        let role=role.u64() as usize;
        let key=match rest.first() { Some(t @ Json::Arr(_))=>find(t),_=>j.people.get(role).map(|p|p.key) };
        let Some(key)=key else { j.returned.push((from,text)); continue };
        j.notes.push(Note { to:match to.u64() { 0=>Target::Owner,1=>Target::Current,_=>Target::Next },role,key,step:step(st.u64())?,sends:sends.u64() as usize,from,text });
    }
    for pair in data.get("held").arr() {
        let [from,text]=pair.arr() else { return None };
        let text:String=text.str()?.into();
        match find(from) { Some(from)=>j.returned.push((from,text)),None=>orphans.push(text) }
    }
    for text in orphans {
        let at=j.log.len().saturating_sub(1);
        j.log.insert(at,format!("{}{text}",crate::language::tr("待核对 · 未送达：","Check · not delivered: ")));
    }
    Some(())
}

pub(in crate::window::workspace) fn waiting(a:&App,c:&chat::Chat)->String {
    let Some(job)=&c.relay.job else { return "null".into() };
    let j=job.borrow();
    if !matches!(j.state,State::Waiting(_)|State::Partial) { return "null".into() }
    // 文件范围和审批只在这次运行中有效，重开需要重新选文件。
    if j.development.is_some() || j.ordered { return "null".into() }
    let Some(role)=j.people.iter().position(|p|p.key==c.key && p.turn==c.turn) else { return "null".into() };
    let mut data=format!(r#"{{"group":{},"role":{role},"agent":{},"session":{}"#,j.people[0].key,quote(c.agent()),quote(session(c)));
    data.push_str(&format!(r#","native":{}"#,c.native_gemini()));
    if let Some(key)=c.gemini.as_ref().and_then(|s|s.permission_key()) {
        data.push_str(&format!(r#","permission":{}"#,quote(&key)));
    }
    if j.state==State::Partial {
        data.push_str(r#","choice":true"#);
        if role==0 {
            let log=j.log.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
            let expanded=j.expanded.as_ref().map_or_else(||"null".into(),|p|format!("[{},{}]",quote(&p.0),quote(&p.1)));
            data.push_str(&format!(r#","id":{},"task":{},"expanded":{expanded},"log":[{log}]"#,quote(&j.id),quote(&j.question)));
            data.push_str(&held_notes(a,&j));
        } else if let Some(Branch::Done(text))=j.branch(c.key) {
            data.push_str(&format!(r#","reply":{}"#,quote(text)));
        }
        data.push('}');
        return data
    }
    if role==j.step.role() {
        let editor=c.active.then_some(&a.answer);
        let draft=c.tasks.relay_draft(editor);
        data.push_str(&format!(r#","draft":{}"#,quote(&draft)));
    }
    if role==0 {
        let answers=j.answers.iter().map(|(s,t)|format!("[{},{}]",quote(s),quote(t))).collect::<Vec<_>>().join(",");
        let log=j.log.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
        data.push_str(&format!(concat!(r#","id":{},"count":{},"step":{},"resume":{},"asked":{},"paused":{},"task":{},"question":{},"answers":[{}],"log":[{}]"#),
            quote(&j.id),j.people.len(),number(j.step),number(j.resumable()),j.questions.owner_asked.map_or(0,number),
            !j.awake(),quote(&j.question),quote(&j.questions.question),answers,log));
        data.push_str(&held_notes(a,&j));
    }
    data.push('}');
    data
}

struct Member<'a> { row:&'a Json, side:usize, slot:usize, address:Address }

pub(in crate::window::workspace) fn recover(d:&Desk,panes:&[Json]) {
    let mut jobs=std::collections::BTreeMap::<u64,Vec<Member>>::new();
    for (side,rows) in panes.iter().take(2).enumerate() {
        let a=d.apps[side].borrow();
        for (slot,v) in rows.arr().iter().enumerate() {
            let row=v.get("waiting");
            let group=row.get("group").u64();
            if group==0 { continue }
            let c=a.slot(slot);
            jobs.entry(group).or_default().push(Member {row,side,slot,address:Address::at(&a,c)});
        }
    }
    for (_,mut members) in jobs {
        members.sort_by_key(|m|m.row.get("role").u64());
        if bind(d,&members).is_none() { sidebar::error(crate::language::tr("接力成员或记录不匹配，已保留原对话，未恢复派单","The relay members or records do not match. The chats are kept, the relay was not restored.")); }
    }
}

fn bind(d:&Desk,members:&[Member])->Option<()> {
    let first=members.first()?;
    let data=first.row;
    if data.get("choice").bool() { return restore_choice(d,members) }
    if !matches!(members.len(),2|3) || members.len() as u64!=data.get("count").u64() { return None }
    let current=step(data.get("step").u64())?;
    let resume=step(data.get("resume").u64())?;
    if current!=resume && (current!=Step::Clarify || resume.role()==0) { return None }
    if resume.role()>=members.len() || resume==Step::Clarify { return None }
    for (role,m) in members.iter().enumerate() {
        let a=d.apps[m.side].borrow();
        let c=a.slot(m.slot);
        if m.row.get("role").num()!=Some(role as f64) || (m.side==first.side)!=(role==0) ||
            m.row.get("agent").str()!=Some(c.agent()) || m.row.get("session").str()!=Some(session(c)) ||
            !permissions_match(c,m.row) ||
            c.access!=Permission::Read || c.temporary || c.disconnected || c.unread || c.marks.archived { return None }
        if role==2 && c.agent()!="Claude" { return None }
        if session(c).is_empty() && (role==0 || role==1 && resume!=Step::Plan || role==2 && !matches!(resume,Step::Plan|Step::Work)) {
            return None
        }
    }
    let key=next_key();
    let mut j=Job::new(data.get("id").str()?.into(),members.iter().map(|m|m.address).collect(),data.get("task").str()?.into());
    j.step=current;
    j.state=State::Waiting(key);
    j.paused=data.get("paused").bool();
    j.questions=Round { resume:(resume!=current).then_some(resume),owner_asked:step(data.get("asked").u64()),user_asked:Some(resume),
        question:data.get("question").str()?.into() };
    j.log=data.get("log").arr().iter().map(|v|Some(v.str()?.to_owned())).collect::<Option<_>>()?;
    if j.log.is_empty() || j.questions.question.trim().is_empty() { return None }
    for entry in data.get("answers").arr() {
        let [label,answer]=entry.arr() else { return None };
        j.answers.push((label.str()?.into(),answer.str()?.into()));
    }
    restore_notes(d,&mut j,data)?;
    let (title,question)=j.pending_text();
    let actor=&members[current.role()];
    let draft=actor.row.get("draft").str()?;
    let job=Rc::new(RefCell::new(j));
    for m in members {
        let mut a=d.apps[m.side].borrow_mut();
        let c=a.slot_mut(m.slot);
        c.relay.job=Some(job.clone());
        if c.key==actor.address.key {
            use crate::language::tr;
            c.tasks.ask_relay(key,format!("{} · {title}",tr("重启后恢复","Restored after restart")),question.clone());
            c.tasks.restore_relay_draft(draft);
            c.status=tr("请核对恢复的问题，确认回答后继续","Check the restored question and confirm your answer to continue.").into();
        }
    }
    Some(())
}

// 并行回复可以来自任一栏，甚至来自同名的两个会话。缺少身份时保留原文，不再绑定。
fn restore_choice(d:&Desk,members:&[Member])->Option<()> {
    let [owner,one,two]=members else { return None };
    let mut ids=std::collections::HashSet::new();
    for (role,m) in members.iter().enumerate() {
        let a=d.apps[m.side].borrow();
        let c=a.slot(m.slot);
        let id=session(c);
        if id.is_empty() || !ids.insert((c.agent(),id.to_owned())) || !m.row.get("choice").bool() ||
            m.row.get("role").num()!=Some(role as f64) || m.row.get("agent").str()!=Some(c.agent()) ||
            !permissions_match(c,m.row) || m.row.get("session").str()!=Some(id) ||
            c.access!=Permission::Read || c.temporary || c.disconnected || c.marks.archived || c.busy { return None }
    }
    let data=owner.row;
    let mut j=Job::new(data.get("id").str()?.into(),members.iter().map(|m|m.address).collect(),data.get("task").str()?.into());
    if j.question.trim().is_empty() || j.question.len()>chat::MAX_HANDOFF { return None }
    j.expanded=match data.get("expanded") {
        Json::Null=>None,
        v=>{
            let [prompt,summary]=v.arr() else { return None };
            Some(Rc::new((prompt.str()?.into(),summary.str()?.into())))
        }
    };
    j.log=data.get("log").arr().iter().map(|v|Some(v.str()?.to_owned())).collect::<Option<_>>()?;
    if j.log.is_empty() { return None }
    j.log.push("已恢复收到的回复，等待你选择回传内容，未重新派发".into());
    j.direct=true;
    j.state=State::Partial;
    j.step=Step::Work;
    j.parallel=Some([one,two].map(|m|match m.row.get("reply").str() {
        Some(s) if !s.trim().is_empty()=>Branch::Done(s.into()),
        _=>Branch::Failed("未收到完整回复"),
    }));
    if !j.parallel.as_ref()?.iter().any(|b|matches!(b,Branch::Done(_))) { return None }
    j.handed=Some(Vec::new());
    restore_notes(d,&mut j,data)?;
    // Report 固定跳过发起人的初始回复，重开后无需再保存一遍正文。
    j.answers.push((owner.address.seat(),String::new()));
    let job=Rc::new(RefCell::new(j));
    for m in members {
        let mut a=d.apps[m.side].borrow_mut();
        let c=a.slot_mut(m.slot);
        c.relay.job=Some(job.clone());
        if c.key==owner.address.key { c.status=crate::language::tr("已恢复协作回复，请选择回传内容","Replies restored. Choose what to return.").into(); }
    }
    Some(())
}
