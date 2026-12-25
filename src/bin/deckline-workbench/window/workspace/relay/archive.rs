//! 派单记录只存项目内的栏、单调递增的会话号和当次正文。历史记录本身不授予自动发送权限。
use super::*;

pub(super) struct Answer {
    pub side:usize,
    pub number:u32,
    pub agent:String,
    pub text:String,
}

impl Answer {
    fn label(&self)->String {
        use crate::language::tr;
        format!("{} · {} #{} · {}",tr("协作","Team"),self.agent,self.number,tr("打开会话 ›","Open chat ›"))
    }
}

pub(super) struct Record {
    pub scope:Option<u64>,
    pub id:String,
    pub task:String,
    // 前两项为当前成员，之后只保留被替换成员的入口，不作为答卷或回执。
    pub answers:Vec<Answer>,
    pub delivered:bool,
    pub parallel:bool,
    pub ended:u64,
    pub summary:String,
    /// 并行协作里真正回传给发起人的分支序号。None 为旧记录，按是否有回复判断。
    pub handed:Option<Vec<usize>>,
    /// 拉群讨论每一轮两位的原话。
    pub rounds:Vec<[String;2]>,
}

pub(super) type Entry=Rc<RefCell<Record>>;

impl Record {
    /// 第 peer 位成员的回复是否真正交给了发起人。并行时只有被合并或被选中、且发起会话确认接收的才算；超过 128 KB 的一律不算。
    /// 旧的并行存档没有交接名单，无法确定交出的是哪一份，返回 None，不按长度猜测。
    pub(super) fn handed(&self,peer:usize)->Option<bool> {
        let Some(a)=self.answers.get(peer) else { return Some(false) };
        if a.text.is_empty() || a.text.len()>MAX_REPLY { return Some(false) }
        if !self.parallel { return Some(true) }
        self.handed.as_ref().map(|list|list.contains(&peer))
    }

    pub(super) fn context(&self,answer:&Answer)->String {
        // 给下一次提问留空间，长答复保留开头结论和结尾待办。
        fn excerpt(text:&str)->String {
            if text.chars().count()<=900 { return text.into() }
            let head=text.chars().take(450).collect::<String>();
            let tail=text.chars().rev().take(450).collect::<Vec<_>>().into_iter().rev().collect::<String>();
            format!("{head}…{tail}")
        }
        let (task,reply,summary)=(excerpt(&self.task),excerpt(&answer.text),excerpt(&self.summary));
        if crate::language::is_en() { return format!("Last task: {task}\nOriginal reply: {reply}\nSummary and open questions: {summary}") }
        format!("上次任务：{task}\n原答复：{reply}\n汇总与未决问题：{summary}")
    }
    pub(super) fn load(v:&Json)->Option<Entry> {
        let mut answers=vec![];
        for a in v.get("answers").arr() {
            let [side,n,agent,text]=a.arr() else { return None };
            if side.u64()>1 { return None }
            answers.push(Answer { side:side.u64() as usize,number:n.u64().try_into().ok()?,agent:agent.str()?.into(),text:text.str()?.into() });
        }
        Some(Rc::new(RefCell::new(Self { scope:v.get("scope").str().and_then(|s|s.parse().ok()),id:v.get("id").str()?.into(),task:v.get("task").str()?.into(),answers,
            ended:v.get("ended").u64(),parallel:v.get("parallel").bool(),delivered:v.get("delivered").bool(),summary:v.get("summary").str().unwrap_or_default().into(),
            handed:matches!(v.get("handed"),Json::Arr(_)).then(||v.get("handed").arr().iter().map(|n|n.u64() as usize).collect()),
            rounds:v.get("rounds").arr().iter().filter_map(|r|if let [a,b]=r.arr() { Some([a.str()?.into(),b.str()?.into()]) } else { None }).collect() })))
    }

    pub(super) fn save(&self)->String {
        let answers=self.answers.iter().map(|a|format!("[{},{},{},{}]",a.side,a.number,quote(&a.agent),quote(&a.text))).collect::<Vec<_>>().join(",");
        let handed=self.handed.as_ref().map_or(String::new(),|list|format!(r#","handed":[{}]"#,list.iter().map(usize::to_string).collect::<Vec<_>>().join(",")));
        let scope=self.scope.map_or(String::new(),|s|format!(r#","scope":"{s}""#));
        let rounds=if self.rounds.is_empty() { String::new() } else { format!(r#","rounds":[{}]"#,self.rounds.iter().map(|[a,b]|format!("[{},{}]",quote(a),quote(b))).collect::<Vec<_>>().join(",")) };
        format!(r#"{{"id":{}{scope},"task":{},"answers":[{answers}],"ended":{},"parallel":{},"delivered":{},"summary":{}{handed}{rounds}}}"#,quote(&self.id),quote(&self.task),self.ended,self.parallel,self.delivered,quote(&self.summary))
    }
}

impl Ticket {
    pub(super) fn track(&mut self,job:&Shared) {
        let mut j=job.borrow_mut();
        let answers=j.people[1..].iter().map(|a|Answer {side:a.side,number:a.number,agent:a.agent.into(),text:String::new()}).collect();
        let entry=Rc::new(RefCell::new(Record { scope:Some(j.scope),id:j.id.clone(),task:j.question.clone(),answers,summary:String::new(),ended:0,parallel:j.parallel.is_some(),delivered:false,handed:j.parallel.is_some().then(Vec::new),rounds:Vec::new() }));
        j.entry=Some(entry.clone());
        self.history.push(entry);
    }
    pub(super) fn refresh_member(&self,r:&mut Reader,entry:&Entry,peer:usize) {
        let Some(index)=self.history.iter().position(|e|Rc::ptr_eq(e,entry)) else { return };
        if let Some((&row,_))=r.receipts.iter().find(|(_,v)|**v==(index,peer)) {
            r.rewrite_label(row,entry.borrow().answers[peer].label());
        } else { self.markers(r,true); }
    }

    pub(in crate::window) fn markers(&self,r:&mut Reader,follow:bool) {
        let start=r.receipts.last_key_value().map_or(0,|(_,v)|v.0+1);
        for (index,entry) in self.history.iter().enumerate().skip(start) {
            let h=entry.borrow();
            // 回执只写成员和入口，不带随机任务号；点回执仍定位到对应会话或原文。
            for (i,a) in h.answers.iter().take(2).enumerate() {
                r.turn_info(&a.label(),follow);
                r.receipts.insert(r.history.rows.len()-1,(index,i));
            }
            r.relay_action_row(index,follow);
        }
    }

    // 成员页已经回收时，主会话仍持有这次协作的原文。
    pub(in crate::window) fn find_answer<T>(&self,mut find:impl FnMut(&str,&str)->Option<T>)->Option<T> {
        for entry in self.history.iter().rev() {
            let h=entry.borrow();
            for a in &h.answers {
                if let Some(hit)=find(&a.agent,&a.text) { return Some(hit) }
            }
        }
        None
    }

    pub(in crate::window) fn background(&self)->bool { self.dedicated }

    // 会话号仅在项目的单个栏位内唯一，任务号用于核对复用过的答复者。
    pub(in crate::window::workspace) fn recorded_peers(&self)->Vec<(usize,u32,String,String)> {
        let mut peers=Vec::new();
        for entry in self.history.iter().rev() {
            let h=entry.borrow();
            for a in &h.answers {
                peers.push((a.side,a.number,a.agent.clone(),h.id.clone()));
            }
        }
        peers
    }
    pub(in crate::window::workspace) fn belongs(&self,id:&str)->bool { self.dedicated && !id.is_empty() && self.latest==id }

    // 只允许最近一轮仍属于原任务的后台答复者。手动选中的普通会话不进入自动匹配。
    pub(super) fn previous(&self,task:Option<&str>,agent:&str)->Option<(String,u32,String,Option<u64>)> {
        let entry=match task {
            Some(id)=>self.history.iter().rev().find(|e|e.borrow().id.eq_ignore_ascii_case(id))?,
            None=>self.history.last()?,
        }.borrow();
        if !entry.delivered { return None }
        let a=entry.answers.iter().find(|a|a.agent==agent && !a.text.is_empty())?;
        let context=entry.context(a);
        Some((entry.id.clone(),a.number,context,entry.scope))
    }
}

pub(in crate::window) fn visit_history(from:HWND,key:u64,index:usize,peer:usize) {
    let Some((desk,_))=owner(from) else { return };
    let Some(entry)=with_app(from,|a|if a.chat.key==key { a.chat.relay.history.get(index).cloned() } else { None }).flatten() else { return };
    // 过去的路上会话可能换栏，这份记录要跟着改，先把要用的取出来。
    let Some((side,number,agent))=entry.borrow().answers.get(peer).map(|a|(a.side,a.number,a.agent.clone())) else { return };
    let pane=desk.panes[side].hwnd;
    let addr=with_app(pane,|a|std::iter::once(&a.chat).chain(&a.sessions.others).find(|c|c.number==number && c.agent()==agent)
        .map(|c|Address::at(a,c))).flatten();
    if !addr.is_some_and(|a|sidebar::visit_step(pane,a.key,a.turn).is_ok()) {
        let h=entry.borrow();
        let Some(ans)=h.answers.get(peer) else { return };
        let home=desk.panes.iter().map(|p|p.hwnd).find(|&p|with_app(p,|a|a.chat.key==key)==Some(true)).unwrap_or(from);
        with_app(home,|a|a.reader.show_reply(&ans.agent,if ans.text.is_empty() { &h.task } else { &ans.text }));
    }
}

pub(super) fn rollover(context:Option<(u64,u64,u64)>,count:u8,prompt:usize)->Option<String> {
    match context {
        Some((used,size,pct)) if pct>=65 || used.saturating_add(prompt as u64)>=size=>Some(crate::language::tr("已换新会话 · 原占用 {}%","New chat · the old one was {}% full").replace("{}",&pct.to_string())),
        None if count>=3=>Some(crate::language::tr("已换新会话","New chat").into()),
        _=>None,
    }
}

pub(super) fn reusable(a:&App,c:&chat::Chat,id:&str)->bool {
    c.relay.dedicated && c.relay.latest==id && !c.temporary && !c.disconnected &&
        !c.busy && !c.stopping && !c.queued() && !c.relay.live() && !c.loading && c.errand.is_none() && c.terminal.as_ref().is_none_or(|t|!t.in_use()) && !c.unread && c.tasks.pending().is_none() &&
        !a.slot_draft(c) && c.cli_unsent().trim().is_empty() && !c.has_notes() && !c.has_spare() && !c.reviews.pending() && !c.marks.pinned && c.marks.name.is_empty()
}

#[test]
fn unknown_context_only_allows_three_followups() {
    for i in 0..3 { assert!(rollover(None,i,1).is_none()); }
    assert!(rollover(None,3,1).is_some());
    assert!(rollover(Some((640,1000,64)),3,10).is_none());
    assert!(rollover(Some((650,1000,65)),0,10).unwrap().contains("65%"));
    assert!(rollover(Some((640,1000,64)),1,360).is_some());
}
