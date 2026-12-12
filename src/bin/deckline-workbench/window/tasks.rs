//! 对话、问题和计划使用各自的阅读器。收到问题只亮起入口，不抢输入焦点或滚动位置。
use super::*;
use crate::history::operation::State;
use crate::{codex::{Plan,Reply,Request,RequestKind},history::Kind};
use std::{collections::VecDeque,sync::Arc};

pub(super) const BAR: f32 = 40.;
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
    request: Arc<Request>,
    answers: Vec<Answer>,
    index: usize,
    reader: Reader,
    sending: bool,
}

impl Pending {
    fn new(request: Arc<Request>,mut history: History) -> Self {
        let count=match &request.kind {
            RequestKind::Ask { questions,.. } => questions.len(),
            _ => {
                if matches!(request.kind,RequestKind::Approval { once:true,.. }) {
                    history.line(Kind::Choice(0,false),"○    仅允许这一次");
                }
                history.line(Kind::Choice(1,false),"○    拒绝本次请求");
                1
            }
        };
        let mut pending=Self { request,answers:(0..count).map(|_|Answer::default()).collect(),index:0,reader:Reader::new(history),sending:false };
        pending.show_question();
        pending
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
        if q.custom { h.line(Kind::Label,"也可以直接在下方输入自己的回答。"); }
        self.reader=Reader::new(h);
        self.reader.mark_choice(self.answers[self.index].choice);
    }

    fn custom(&self) -> bool {
        matches!(&self.request.kind,RequestKind::Ask { questions,.. } if questions[self.index].custom)
    }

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
    declined: usize,
    queue: VecDeque<Pending>,
    plan: Option<(String,Reader)>,
    view: View,
}

impl Tasks {
    pub fn record(&mut self,state:State) {
        match state {
            State::Failed => self.failed+=1,
            State::Declined => self.declined+=1,
            _ => {}
        }
    }

    pub fn summary(&self) -> String {
        let mut status="本轮已结束".to_owned();
        if self.failed>0 { status+=&format!("  ·  {} 项失败",self.failed); }
        if self.declined>0 { status+=&format!("  ·  {} 项已拒绝",self.declined); }
        status
    }

    pub fn push(&mut self,request: Arc<Request>,history: History) {
        self.queue.push_back(Pending::new(request,history));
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
            if self.view==View::Plan { self.close(); }
            return
        }
        let completed=plan.steps.iter().filter(|(_,status)|status=="completed").count();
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

    pub fn close(&mut self) { self.view=View::Conversation; }

    pub fn finish(&mut self) {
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
    pub fn available(&self) -> bool { !self.queue.is_empty() || self.plan.is_some() }

    pub fn reader(&mut self) -> Option<&mut Reader> {
        match self.view {
            View::Request => Some(&mut self.queue.front_mut()?.reader),
            View::Plan => Some(&mut self.plan.as_mut()?.1),
            View::Conversation => None,
        }
    }

    fn button(p:&Paint,x:f32,y:f32,w:f32,label:&str,active:bool) {
        p.fill(x,y,w,30.,if active { ACCENT } else { LINE });
        p.fill(x+1.,y+1.,w-2.,28.,if active { QUESTION } else { SURFACE });
        p.label(x+10.,y+5.,w-16.,label,&p.fonts.bold,if active { ACCENT } else { TEXT });
    }

    pub fn bar(&self,p:&Paint,y:f32,w:f32) {
        p.fill(0.,y,w,BAR,PANEL);
        p.fill(0.,y,w,1.,if self.queue.is_empty() { LINE } else { ACCENT });
        if let Some(label)=self.pending() {
            Self::button(p,16.,y+5.,150.,&format!("{label}   ·   {}",self.queue.len()),true);
        }
        if let Some((progress,_))=&self.plan { Self::button(p,174.,y+5.,122.,progress,self.view==View::Plan); }
        if self.answering() && self.queue.len()>1 { Self::button(p,304.,y+5.,104.,"下一项待办",false); }
        if self.open() { Self::button(p,w-119.,y+5.,103.,"返回对话",false); }
        else if !self.queue.is_empty() { p.label(310.,y+10.,w-320.,"点击查看，不会发送当前草稿",&p.fonts.small,MUTED); }
    }

    pub fn input(&self,answer:&mut edit::Edit,dpi:u32,w:f32,y:f32) -> Result<()> {
        let Some(p)=self.queue.front() else { return Ok(()) };
        if p.custom() && !p.sending {
            answer.place(dpi,28.,y+17.,w-296.,53.)?;
        } else { answer.hide(); }
        Ok(())
    }

    pub fn controls(&self,p:&Paint,w:f32,y:f32) {
        let Some(active)=self.queue.front() else { return };
        if active.custom() && !active.sending {
            p.fill(16.,y+8.,w-270.,70.,SURFACE);
            p.fill(16.,y+77.,w-270.,1.,ACCENT);
        } else {
            let hint=if active.sending { "正在提交，请稍候…" } else { "先点选上方选项，再确认" };
            p.label(20.,y+17.,w-274.,hint,&p.fonts.body,MUTED);
        }
        if active.index>0 { Self::button(p,w-242.,y+46.,105.,"上一题",false); }
        // 确认区和普通发送区始终错开，避免确认后第二次点击把草稿发出去。
        Self::button(p,w-242.,y+8.,105.,active.submit_label(),!active.sending);
        Self::button(p,w-129.,y+46.,113.,"停止本轮",false);
    }

    pub fn edit_changed(&mut self) -> bool {
        if self.answering() && let Some(p)=self.queue.front_mut() && p.custom() && !p.sending
            && p.answers[p.index].choice.take().is_some() {
            p.reader.mark_choice(None);
            return true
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
    pub(super) fn task_bar(&self) -> f32 {
        if self.chat.active && !self.chat.menu && !self.chat.stopping && self.chat.tasks.available() { BAR } else { 0. }
    }

    pub(super) fn click_bar(&mut self,x:f32,w:f32) {
        let tasks=&mut self.chat.tasks;
        tasks.save_answer(&self.answer);
        if (304. ..408.).contains(&x) && tasks.answering() && tasks.queue.len()>1 {
            tasks.queue.rotate_left(1);
            let p=&tasks.queue[0];
            self.answer.replace(&p.answers[p.index].text);
            return
        }
        if (16. ..166.).contains(&x) && let Some(p)=tasks.queue.front() {
            tasks.view=View::Request;
            self.answer.replace(&p.answers[p.index].text);
        } else if (174. ..296.).contains(&x) && tasks.plan.is_some() {
            tasks.view=View::Plan;
        } else if x>=w-119. { tasks.close(); }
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
        if p.sending || self.chat.stopping || !self.chat.busy { return }
        if !back && p.answers[p.index].choice.is_none() && p.answers[p.index].text.trim().is_empty() {
            self.info="请先选择或输入回答".into();
            return
        }
        if back || p.index+1<p.answers.len() {
            p.index=if back { p.index.saturating_sub(1) } else { p.index+1 };
            p.show_question();
            self.answer.replace(&p.answers[p.index].text);
            return
        }
        let Some(reply)=p.reply() else { self.info="请补全回答".into(); return };
        if self.chat.client.as_ref().is_some_and(|c|c.reply(p.request.clone(),reply)) {
            p.sending=true;
        } else { self.info="连接已断开，未提交".into(); }
    }
}
