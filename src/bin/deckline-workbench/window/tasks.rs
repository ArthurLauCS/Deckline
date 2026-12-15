//! 问题停在底部，上方对话保留自己的搜索和滚动位置。长审批和计划使用整块阅读区。
use super::*;
use crate::history::operation::State;
use crate::{codex::{Plan,Reply,Request,RequestKind},history::Kind};
use std::{collections::VecDeque,sync::Arc};

pub(super) const BAR: f32 = 40.;
// 右端始终给「返回对话」留出独立点击区域。
fn next_button(w:f32) -> std::ops::Range<f32> {
    if w<536. { (w-194.).clamp(174.,266.) ..(w-126.).max(174.) } else { 304. ..408. }
}
#[cfg(test)]
mod tests;

#[derive(Default,PartialEq,Eq,Clone,Copy)]
enum View {
    #[default]
    Conversation,
    Request,
    Plan,
}

#[derive(Default)]
struct Answer {
    choice: Option<usize>,
    text: String,
}

struct Pending {
    unopened:bool,
    cancel_until:Option<Instant>,
    key:u64,
    request: Arc<Request>,
    answers: Vec<Answer>,
    index: usize,
    reader: Reader,
    sending: bool,
}

impl Pending {
    fn new(request: Arc<Request>,history: History) -> Self {
        let count=match &request.kind {
            RequestKind::Ask { questions,.. } => questions.len(),
            _=>1,
        };
        let unopened=matches!(request.kind,RequestKind::Ask {..}|RequestKind::Relay {..});
        let mut pending=Self { unopened,cancel_until:None,key:next_key(),request,answers:(0..count).map(|_|Answer::default()).collect(),index:0,reader:Reader::new(history),sending:false };
        pending.show_question();
        pending
    }

    // 审批选项固定在输入区，长差异只滚动正文。没有单次许可的请求只显示拒绝。
    fn approval_choices(&self)->Option<[Option<&'static str>;2]> {
        let allow=match self.request.kind {
            RequestKind::RelayEdit {..}=>Some("仅写入本次修改"),
            RequestKind::Approval {once:true,..}=>Some("仅允许这一次"),
            RequestKind::Approval {once:false,..}|RequestKind::Permissions=>None,
            _=>return None,
        };
        Some([allow,Some("拒绝本次请求")])
    }

    fn show_question(&mut self) {
        let RequestKind::Ask { questions,.. }=&self.request.kind else { return };
        let q=&questions[self.index];
        let mut h=History::default();
        h.line(Kind::Label,&format!("问题  {} / {}    {}",self.index+1,questions.len(),q.title));
        h.line(Kind::Heading,&q.text);
        for (i,(label,desc)) in q.options.iter().enumerate() {
            let title=label.replace("(Recommended)","（推荐）");
            let body=if desc.is_empty() { title } else { format!("{title}\n      {desc}") };
            h.line(Kind::Choice(i,false),&format!("○    {body}"));
        }
        self.reader=Reader::new(h);
        self.reader.mark_choice(self.answers[self.index].choice);
    }

    fn custom(&self) -> bool {
        self.relay() || matches!(&self.request.kind,RequestKind::Ask { questions,.. } if questions[self.index].custom)
    }

    fn relay(&self)->bool { matches!(self.request.kind,RequestKind::Relay {..}) }

    fn reply(&self) -> Option<Reply> {
        match &self.request.kind {
            RequestKind::Ask { questions,.. } => {
                let mut values=Vec::new();
                for (answer,q) in self.answers.iter().zip(questions) {
                    if q.custom && !answer.text.trim().is_empty() { values.push(answer.text.clone()); }
                    else { values.push(q.options.get(answer.choice?)?.0.clone()); }
                }
                Some(Reply::Answer(values))
            }
            _ => match self.answers[0].choice {
                Some(0) if matches!(self.request.kind,RequestKind::Approval { once:true,.. }) => Some(Reply::Accept),
                Some(1) => Some(Reply::Decline),
                _ => None,
            }
        }
    }

    fn submit_label(&self) -> &'static str {
        if self.sending { return "提交中…" }
        if self.index+1<self.answers.len() { return "下一题" }
        match self.request.kind {
            RequestKind::Relay {..} => "确认回答",
            RequestKind::RelayEdit {..} if self.answers[0].choice==Some(0) => "确认写入",
            RequestKind::Ask { .. } => "确认并回复",
            _ => match self.answers[0].choice {
                Some(0) => "确认允许",
                Some(1) => "确认拒绝",
                _ => "请先选择",
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Tasks {
    failed: usize,
    running:std::collections::HashSet<String>,
    pub(super) final_received:bool,
    test_failures:usize,
    uncertain:bool,
    declined: usize,
    queue: VecDeque<Pending>,
    plan: Option<(String,Reader)>,
    progress:Option<(usize,usize,String)>,
    view: View,
}

impl Tasks {
    // 工具退出码只计入过程摘要，交付还须由客户端确认结束并给出正文。
    pub fn can_continue(&self) -> bool { self.declined==0 && !self.uncertain }
    pub fn end_turn(&mut self,stopping:bool,reply:Option<&str>)->bool {
        // 正常结束且已确认最终正文时，未配对的工具仍由 History::finish 标为结果未知。
        if stopping || (!self.final_received && !self.running.is_empty()) || self.pending().is_some() || reply.is_none_or(|s|s.trim().is_empty()) {
            self.uncertain=true;
        }
        self.can_continue()
    }

    pub fn record_operation(&mut self,op:&history::operation::Operation) {
        if op.state==State::Running { self.running.insert(op.id.clone()); return }
        self.running.remove(&op.id);
        if op.test_failed && op.state==State::Failed { self.test_failures+=1; } else { self.record(op.state); }
    }
    pub fn record(&mut self,state:State) {
        match state {
            State::Failed => self.failed+=1,
            State::Declined => self.declined+=1,
            State::Stopped|State::Unknown=>self.uncertain=true,
            _ => {}
        }
    }

    pub fn summary(&self) -> String {
        let mut status="本轮已结束".to_owned();
        if self.failed>0 { status+=&format!("  ·  {} 项失败",self.failed); }
        if self.test_failures>0 { status+=&format!("  ·  {} 次测试失败",self.test_failures); }
        if self.declined>0 { status+=&format!("  ·  {} 项已拒绝",self.declined); }
        if !self.running.is_empty() { status+=&format!("  ·  {} 项工具结果未知",self.running.len()); }
        status
    }

    pub fn push(&mut self,request: Arc<Request>,history: History) {
        self.queue.push_back(Pending::new(request,history));
    }

    pub fn ask_relay(&mut self,key:u64,title:String,question:String) {
        let mut h=History::default();
        for line in title.lines() { h.line(Kind::Label,line); }
        for line in question.lines() { h.line(Kind::Heading,line); }
        h.line(Kind::Text,"只提交下方的回答。原草稿保持不变，回答会随本次接力传给后续参与者。");
        h.line(Kind::Label,"这里的回答不会批准任何工具操作。请勿输入密钥或密码。");
        let mut p=Pending::new(Request::relay(question),h);
        p.key=key;
        self.queue.push_back(p);
    }

    pub fn ask_edit(&mut self,key:u64,path:String,history:History) {
        let mut p=Pending::new(Request::relay_edit(path),history);
        p.key=key;
        self.queue.push_back(p);
    }

    pub fn relay_edit(&self)->bool { self.queue.front().is_some_and(|p|matches!(p.request.kind,RequestKind::RelayEdit {..})) }
    pub fn relay_question(&self)->bool { self.queue.front().is_some_and(Pending::relay) || self.relay_edit() }

    pub fn relay_draft(&self,editor:Option<&edit::Edit>)->String {
        if self.answering() && let Some(input)=editor { return input.text() }
        self.queue.front().filter(|p|p.relay()).map_or_else(String::new,|p|p.answers[0].text.clone())
    }

    pub fn restore_relay_draft(&mut self,text:&str) {
        if let Some(p)=self.queue.front_mut().filter(|p|p.relay()) { p.answers[0].text=text.into(); }
    }

    pub fn items(&self) -> impl Iterator<Item=(u64,&'static str,&str)> {
        self.queue.iter().filter(|p|!p.sending).map(|p| {
            let detail=match &p.request.kind {
                RequestKind::Relay {text}=>text.as_str(),
                RequestKind::RelayEdit {path}=>path.as_str(),
                RequestKind::Ask { questions,.. }=>questions[p.index].text.as_str(),
                RequestKind::Approval { file:true,.. }=>"核对文件路径和改动",
                RequestKind::Approval { file:false,.. }=>"核对命令、工作目录和理由",
                RequestKind::Permissions=>"查看申请的权限",
            };
            (p.key,p.request.label(),detail)
        })
    }

    pub fn current_key(&self) -> Option<u64> {
        self.queue.front().filter(|p|self.answering() && !p.sending).map(|p|p.key)
    }

    pub fn preview(&self,key:u64) -> Option<String> {
        let pending=self.queue.iter().find(|p|p.key==key && !p.sending)?;
        if let RequestKind::Ask { questions,.. }=&pending.request.kind {
            let q=&questions[pending.index];
            let mut detail=q.text.chars().take(700).collect::<String>();
            for (i,(label,_)) in q.options.iter().take(5).enumerate() {
                detail+=&format!("\n\n{}　{}",i+1,label.replace("(Recommended)","（推荐）").chars().take(100).collect::<String>());
            }
            Some(detail)
        } else {
            let mut detail=pending.reader.history.rows.iter().take(6).map(|r|r.text.as_str()).collect::<Vec<_>>().join("\n");
            if detail.trim().is_empty() { detail="前往原会话查看完整申请。".into(); }
            Some(detail.chars().take(700).collect())
        }
    }

    pub fn show(&mut self,key:u64,answer:&edit::Edit) -> bool {
        let Some(index)=self.queue.iter().position(|p|p.key==key && !p.sending) else { return false };
        self.save_answer(answer);
        self.queue.rotate_left(index);
        self.queue[0].unopened=false;
        self.view=View::Request;
        let p=&self.queue[0];
        answer.replace(&p.answers[p.index].text);
        true
    }

    pub fn resolve(&mut self,request:&Arc<Request>) -> bool {
        let Some(index)=self.queue.iter().position(|p|Arc::ptr_eq(&p.request,request)) else { return false };
        self.queue.remove(index);
        if index!=0 { return false }
        if self.view==View::Request { self.close(); }
        true
    }

    pub fn plan(&mut self,plan: Plan) {
        if plan.steps.is_empty() {
            self.plan=None;
            self.progress=None;
            if self.view==View::Plan { self.close(); }
            return
        }
        let completed=plan.steps.iter().filter(|(_,status)|status=="completed").count();
        let current=plan.steps.iter().find(|(_,s)|s=="inProgress").map(|(text,_)|text.chars().take(90).collect()).unwrap_or_default();
        self.progress=Some((completed,plan.steps.len(),current));
        let progress=format!("任务  {completed} / {}",plan.steps.len());
        let mut history=History::default();
        history.line(Kind::Heading,&progress);
        if !plan.explanation.is_empty() { history.line(Kind::Text,&plan.explanation); }
        for (step,status) in plan.steps {
            let (kind,label)=match status.as_str() {
                "completed" => (Kind::Add,"✓ 已完成"),
                "inProgress" => (Kind::User,"› 进行中"),
                _ => (Kind::Label,"待处理"),
            };
            history.line(kind,&format!("{label}     {step}"));
        }
        self.plan=Some((progress,Reader::new(history)));
    }

    pub fn close(&mut self) {
        if let Some(p)=self.queue.front_mut() { p.cancel_until=None; }
        self.view=View::Conversation;
    }

    pub fn progress(&self) -> Option<(usize,usize,&str)> {
        self.progress.as_ref().map(|(n,total,current)|(*n,*total,current.as_str()))
    }

    pub fn finish(&mut self) {
        if let Some((_,_,text))=&mut self.progress { text.clear(); }
        self.queue.clear();
        if self.view==View::Request { self.close(); }
        if let Some((_,reader))=&mut self.plan {
            for row in &mut reader.history.rows {
                if row.kind==Kind::User {
                    row.text=row.text.replacen("› 进行中","未确认完成",1);
                    row.kind=Kind::Label;
                }
            }
            let h=std::mem::take(&mut reader.history);
            *reader=Reader::new(h);
        }
    }

    pub fn pending(&self) -> Option<&'static str> { self.queue.front().map(|p|p.request.label()) }
    pub fn open(&self) -> bool { self.view!=View::Conversation }
    pub fn answering(&self) -> bool { self.view==View::Request }
    pub fn present_question(&mut self,answer:&edit::Edit) {
        if !self.open() && let Some(p)=self.queue.front().filter(|p|p.unopened) {
            self.show(p.key,answer);
        }
    }
    pub fn inline(&self)->bool {
        self.answering() && self.queue.front().is_some_and(|p|matches!(p.request.kind,RequestKind::Ask {..}|RequestKind::Relay {..}))
    }

    pub fn question_height(&self,h:f32)->f32 {
        if !self.inline() { return 0. }
        ((h-HEADER-FOOT-BAR-COMPOSER)*0.48).clamp(1.,252.).floor()
    }

    pub fn draw_question(&mut self,p:&Paint,w:f32,top:f32,height:f32)->Result<()> {
        let reader=&mut self.queue.front_mut().unwrap().reader;
        p.fill(0.,top,w,height,PAL.bg);
        p.fill(0.,top,w,1.,PAL.line);
        unsafe {
            let mut old=windows_numerics::Matrix3x2::identity();
            p.gfx.dc.GetTransform(&mut old);
            let mut offset=old;
            offset.M32+=top-HEADER;
            p.gfx.dc.SetTransform(&offset);
            let result=reader.draw_rows(p,w,height+HEADER+FOOT);
            p.gfx.dc.SetTransform(&old);
            result
        }
    }

    pub fn scroll_question(&mut self,dy:f32) {
        if let Some(p)=self.queue.front_mut() { p.reader.scroll(dy); }
    }
    pub fn available(&self) -> bool { !self.queue.is_empty() || self.plan.is_some() }

    pub fn reader(&mut self) -> Option<&mut Reader> {
        if self.inline() { return None }
        match self.view {
            View::Request => Some(&mut self.queue.front_mut()?.reader),
            View::Plan => Some(&mut self.plan.as_mut()?.1),
            View::Conversation => None,
        }
    }

    fn button(p:&Paint,x:f32,y:f32,w:f32,label:&str,active:bool) {
        p.round(x,y,w,30.,5.,if active { PAL.hover } else { PAL.surface });
        p.paragraph(rect(x,y,w,30.),label,&p.fonts.action,if active { PAL.text } else { PAL.muted });
    }

    pub fn bar(&self,p:&Paint,y:f32,w:f32) {
        p.fill(0.,y,w,BAR,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        if let Some(label)=self.pending() {
            Self::button(p,16.,y+5.,150.,&format!("{label}   ·   {}",self.queue.len()),true);
        }
        let next=next_button(w);
        if let Some((progress,_))=&self.plan && next.start>182. { Self::button(p,174.,y+5.,next.start-182.,progress,self.view==View::Plan); }
        if let Some((done,total,current))=self.progress() {
            let span=(next.start-182.).max(0.);
            p.fill(174.,y+33.,span,2.,PAL.line);
            p.fill(174.,y+33.,span*(done as f32/total as f32),2.,PAL.pos);
            if self.queue.is_empty() {
                p.label(16.,y+10.,152.,if done==total { "计划已完成" } else if current.is_empty() { "任务计划" } else { "正在执行" },&p.fonts.bold,if done==total { PAL.pos } else { PAL.link });
                p.label(next.start+4.,y+10.,w-next.start-if self.open() { 132. } else { 18. },current,&p.fonts.small,PAL.muted);
            }
        }
        if self.answering() && self.queue.len()>1 {
            Self::button(p,next.start,y+5.,next.end-next.start,if w<536. { "下一项" } else { "下一项待办" },false);
        }
        if self.open() { Self::button(p,w-119.,y+5.,103.,if self.inline() { "收起问题" } else { "返回对话" },false); }
    }

    pub fn input(&self,answer:&mut edit::Edit,dpi:u32,w:f32,y:f32) -> Result<()> {
        let Some(p)=self.queue.front() else { return Ok(()) };
        if p.custom() && !p.sending {
            answer.place(dpi,28.,y+17.,w-296.,53.)?;
        } else { answer.hide(); }
        Ok(())
    }

    pub fn approvals(&self,w:f32,y:f32)->impl Iterator<Item=(usize,&'static str,tabs::Area)> {
        self.queue.front().filter(|p|!p.sending).and_then(|p|p.approval_choices()).unwrap_or([None;2])
            .into_iter().enumerate().filter_map(move |(i,label)|Some((i,label?,[16.,y+8.+38.*i as f32,w-270.,30.])))
    }

    pub fn pick_approval(&mut self,x:f32,dy:f32,w:f32) {
        let choice=self.approvals(w,0.).find(|v|tabs::inside(v.2,x,dy));
        if let Some((i,_,_))=choice { self.queue[0].answers[0].choice=Some(i); }
    }

    pub fn previous(&self)->bool { self.queue.front().is_some_and(|p|p.index>0) }

    pub fn controls(&self,p:&Paint,w:f32,y:f32,layout:&composer::Layout) {
        let Some(active)=self.queue.front() else { return };
        if !active.sending && active.approval_choices().is_some() {
            for (i,label,[left,top,width,_]) in self.approvals(w,y) {
                let selected=active.answers[0].choice==Some(i);
                let mark=if selected { "●" } else { "○" };
                Self::button(p,left,top,width,&format!("{mark}  {label}"),selected);
            }
        } else if active.custom() && !active.sending {
            p.field(16.,y+8.,w-270.,70.,true);
        } else {
            let hint=if active.sending { "正在提交…" } else { "" };
            p.label(20.,y+17.,w-274.,hint,&p.fonts.body,PAL.muted);
        }
        // 确认区和普通发送区始终错开，避免连点发出草稿。
        for (hit,[x,y,width,h]) in layout.buttons() {
            use composer::Input::*;
            let label=match hit {
                Answer=>active.submit_label(),Previous=>"上一题",
                Cancel if active.relay()=>if active.cancel_until.is_some_and(|t|Instant::now()<t) { "再次确认取消" } else { "取消接力" },
                Cancel=>"停止本轮",_=>continue,
            };
            let main=hit==Answer && !active.sending;
            p.round(x,y,width,h,5.,if main { PAL.accent } else { PAL.surface });
            p.paragraph(rect(x,y,width,h),label,&p.fonts.action,if main { PAL.panel } else { PAL.text });
        }
    }

    pub fn edit_changed(&mut self) -> bool {
        if self.answering() && let Some(p)=self.queue.front_mut() && p.custom() && !p.sending {
            let disarmed=p.cancel_until.take().is_some();
            if p.answers[p.index].choice.take().is_some() {
                p.reader.mark_choice(None);
                return true
            }
            return disarmed
        }
        false
    }

    pub fn save_answer(&mut self,answer:&edit::Edit) {
        if self.answering() && let Some(p)=self.queue.front_mut() && p.custom() && !p.sending
            && p.answers[p.index].choice.is_none() {
            p.answers[p.index].text=answer.text();
        }
    }
}

impl App {
    pub(super) fn cancel_relay_request(&mut self) {
        let Some(p)=self.chat.tasks.queue.front_mut().filter(|p|p.relay()) else { return };
        let now=Instant::now();
        if !p.cancel_until.is_some_and(|t|now<t) {
            p.cancel_until=Some(now+std::time::Duration::from_secs(3));
            self.info="将取消接力并放弃回答".into();
            return
        }
        let key=p.key;
        if let Err(e)=self.decide_relay(key,None) { self.info=e.into(); }
    }

    pub(super) fn task_bar(&self) -> f32 {
        let t=&self.chat.tasks;
        if self.chat.active && !self.chat.menu && !self.chat.stopping && t.available() && (t.open() || t.plan.is_some() || self.files.open()) { BAR } else { 0. }
    }

    pub(super) fn click_bar(&mut self,x:f32,w:f32) {
        self.files.close();
        self.chat.meter.close();
        let tasks=&mut self.chat.tasks;
        tasks.save_answer(&self.answer);
        let next=next_button(w);
        if next.contains(&x) && tasks.answering() && tasks.queue.len()>1 {
            tasks.queue.rotate_left(1);
            tasks.queue[0].unopened=false;
            let p=&tasks.queue[0];
            self.answer.replace(&p.answers[p.index].text);
            return
        }
        if (16. ..166.).contains(&x) && let Some(p)=tasks.queue.front_mut() {
            p.unopened=false;
            tasks.view=View::Request;
            self.answer.replace(&p.answers[p.index].text);
        } else if (174. ..next.start-8.).contains(&x) && tasks.plan.is_some() {
            tasks.view=View::Plan;
        } else if x>=w-119. { tasks.close(); }
    }

    pub(super) fn answer_key(&mut self,key:usize) {
        if !self.chat.tasks.inline() || self.chat.stopping { return }
        let Some(p)=self.chat.tasks.queue.front_mut().filter(|p|!p.sending) else { return };
        if key==13 {
            if p.relay() && self.answer.text().trim().is_empty() { self.info="请先输入回答".into(); return }
            self.reply(false);
            return
        }
        let RequestKind::Ask { questions,.. }=&p.request.kind else { return };
        let n=questions[p.index].options.len();
        if n==0 || !self.answer.text().is_empty() { return }
        let choice=match (key,p.answers[p.index].choice) {
            (38,Some(i))=>i.saturating_sub(1),(38,None)=>n-1,(_,Some(i))=>(i+1).min(n-1),_=>0,
        };
        p.answers[p.index]=Answer { choice:Some(choice),text:String::new() };
        p.reader.mark_choice(Some(choice));
        if let Some(i)=p.reader.history.rows.iter().position(|r|matches!(r.kind,Kind::Choice(j,_) if j==choice)) { p.reader.jump(i); }
    }

    pub(super) fn choose_answer(&mut self,x:f32,y:f32) -> bool {
        if !self.chat.tasks.answering() { return false }
        let Some(p)=self.chat.tasks.queue.front_mut() else { return false };
        if p.sending { return true }
        if let Some(n)=p.reader.choose(x,y) {
            p.answers[p.index]=Answer { choice:Some(n),text:String::new() };
            self.answer.clear();
            return true
        }
        false
    }

    pub(super) fn reply(&mut self,back:bool) {
        self.chat.tasks.save_answer(&self.answer);
        let Some(p)=self.chat.tasks.queue.front_mut() else { return };
        if matches!(p.request.kind,RequestKind::RelayEdit {..}) {
            if back { return }
            let key=p.key;
            let Some(choice)=p.answers[0].choice else { self.info="请先选择允许或拒绝".into(); return };
            if let Err(e)=self.decide_edit(key,choice==0) { self.info=e.into(); }
            return
        }
        if p.relay() {
            if back { return }
            let key=p.key;
            let text=p.answers[0].text.clone();
            if let Err(e)=self.decide_relay(key,Some(&text)) { self.info=e.into(); }
            return
        }
        if p.sending || self.chat.stopping || !self.chat.busy { return }
        if !back && p.answers[p.index].choice.is_none() && p.answers[p.index].text.trim().is_empty() {
            self.info="请先选择或输入回答".into();
            return
        }
        if back || p.index+1<p.answers.len() {
            p.index=if back { p.index.saturating_sub(1) } else { p.index+1 };
            p.show_question();
            self.answer.replace(&p.answers[p.index].text);
            workspace::notify();
            return
        }
        let Some(reply)=p.reply() else { self.info="请补全回答".into(); return };
        let sent=if let Some(session)=&self.chat.claude { session.reply(p.request.clone(),reply) }
            else if let Some(session)=&self.chat.gemini { session.reply(p.request.clone(),reply) }
            else { self.chat.client.as_ref().is_some_and(|c|c.reply(p.request.clone(),reply)) };
        if sent {
            p.sending=true;
            workspace::relay::sync_request(&self.chat);
        } else { self.info="连接已断开，未提交".into(); }
    }
}
