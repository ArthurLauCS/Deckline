//! 派单记录只存项目内的栏、单调递增的会话号和当次正文。重启不会重建任务或自动发送。
use super::*;

pub(super) struct Answer {
    pub side:usize,
    pub number:u32,
    pub agent:String,
    pub text:String,
}

pub(super) struct Record {
    pub id:String,
    pub task:String,
    pub answers:Vec<Answer>,
    pub delivered:bool,
    pub parallel:bool,
    pub ended:u64,
    pub summary:String,
}

pub(super) type Entry=Rc<RefCell<Record>>;

impl Record {
    pub(super) fn context(&self,answer:&Answer)->String {
        // 给下一次提问留空间，长答复保留开头结论和结尾待办。
        fn excerpt(text:&str)->String {
            if text.chars().count()<=900 { return text.into() }
            let head=text.chars().take(450).collect::<String>();
            let tail=text.chars().rev().take(450).collect::<Vec<_>>().into_iter().rev().collect::<String>();
            format!("{head}…{tail}")
        }
        format!("上次任务：{}\n原答复：{}\n汇总与未决问题：{}",excerpt(&self.task),excerpt(&answer.text),excerpt(&self.summary))
    }
    pub(super) fn load(v:&Json)->Option<Entry> {
        let mut answers=vec![];
        for a in v.get("answers").arr() {
            let [side,n,agent,text]=a.arr() else { return None };
            if side.u64()>1 { return None }
            answers.push(Answer { side:side.u64() as usize,number:n.u64().try_into().ok()?,agent:agent.str()?.into(),text:text.str()?.into() });
        }
        Some(Rc::new(RefCell::new(Self { id:v.get("id").str()?.into(),task:v.get("task").str()?.into(),answers,
            ended:v.get("ended").u64(),parallel:v.get("parallel").bool(),delivered:v.get("delivered").bool(),summary:v.get("summary").str().unwrap_or_default().into() })))
    }

    pub(super) fn save(&self)->String {
        let answers=self.answers.iter().map(|a|format!("[{},{},{},{}]",a.side,a.number,quote(&a.agent),quote(&a.text))).collect::<Vec<_>>().join(",");
        format!(r#"{{"id":{},"task":{},"answers":[{answers}],"ended":{},"parallel":{},"delivered":{},"summary":{}}}"#,quote(&self.id),quote(&self.task),self.ended,self.parallel,self.delivered,quote(&self.summary))
    }
}

impl Ticket {
    pub(super) fn track(&mut self,job:&Shared) {
        let mut j=job.borrow_mut();
        let answers=j.people[1..].iter().map(|a|Answer {side:a.side,number:a.number,agent:a.agent.into(),text:String::new()}).collect();
        let entry=Rc::new(RefCell::new(Record { id:j.id.clone(),task:j.question.clone(),answers,summary:String::new(),ended:0,parallel:j.parallel.is_some(),delivered:false }));
        j.entry=Some(entry.clone());
        self.history.push(entry);
    }
    pub(in crate::window) fn markers(&self,r:&mut Reader,follow:bool) {
        let start=r.receipts.last_key_value().map_or(0,|(_,v)|v.0+1);
        for (index,entry) in self.history.iter().enumerate().skip(start) {
            let h=entry.borrow();
            for (i,a) in h.answers.iter().enumerate() {
                r.turn_info(&format!("协作 {}   ·   {} #{}   ·   打开会话 ›",h.id,a.agent,a.number),follow);
                r.receipts.insert(r.history.rows.len()-1,(index,i));
            }
        }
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
    pub(super) fn previous(&self,task:Option<&str>,agent:&str)->Option<(String,u32,String)> {
        let entry=match task {
            Some(id)=>self.history.iter().rev().find(|e|e.borrow().id.eq_ignore_ascii_case(id))?,
            None=>self.history.last()?,
        }.borrow();
        if !entry.delivered { return None }
        let a=entry.answers.iter().find(|a|a.agent==agent && !a.text.is_empty())?;
        let context=entry.context(a);
        Some((entry.id.clone(),a.number,context))
    }
}

pub(in crate::window) fn visit_history(from:HWND,key:u64,index:usize,peer:usize) {
    let Some((desk,_))=owner(from) else { return };
    let Some(entry)=with_app(from,|a|if a.chat.key==key { a.chat.relay.history.get(index).cloned() } else { None }).flatten() else { return };
    let h=entry.borrow();
    let Some(ans)=h.answers.get(peer) else { return };
    let pane=desk.panes[ans.side].hwnd;
    let addr=with_app(pane,|a|std::iter::once(&a.chat).chain(&a.sessions.others).find(|c|c.number==ans.number && c.agent()==ans.agent)
        .map(|c|Address::at(a,c))).flatten();
    if let Some(a)=addr && sidebar::visit_step(pane,a.key,a.turn).is_ok() {
        with_app(pane,|app|{
            let c=&mut app.chat;
            if c.relay.dedicated && !c.relay.live() { c.marks.archived=true; restore::changed(); }
        });
    } else {
        with_app(from,|a|a.reader.show_reply(&ans.agent,if ans.text.is_empty() { &h.task } else { &ans.text }));
    }
}

pub(super) fn rollover(context:Option<(u64,u64,u64)>,count:u8,prompt:usize)->Option<String> {
    match context {
        Some((used,size,pct)) if pct>=65 || used.saturating_add(prompt as u64)>=size=>Some(format!("已换新会话（原占用 {pct}%）")),
        None if count>=3=>Some("已换新会话".into()),
        _=>None,
    }
}

pub(super) fn reusable(a:&App,c:&chat::Chat,id:&str)->bool {
    c.relay.dedicated && c.relay.latest==id && c.access==Permission::Full && !c.temporary && !c.disconnected &&
        !c.busy && !c.stopping && !c.queued() && !c.relay.live() && !c.loading && !c.unread && c.tasks.pending().is_none() &&
        !a.slot_draft(c) && !c.has_notes() && !c.has_spare() && !c.reviews.pending() && !c.marks.pinned && c.marks.name.is_empty()
}

#[test]
fn unknown_context_only_allows_three_followups() {
    for i in 0..3 { assert!(rollover(None,i,1).is_none()); }
    assert!(rollover(None,3,1).is_some());
    assert!(rollover(Some((640,1000,64)),3,10).is_none());
    assert!(rollover(Some((650,1000,65)),0,10).unwrap().contains("65%"));
    assert!(rollover(Some((640,1000,64)),1,360).is_some());
}
