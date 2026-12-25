//! 问题停在底部，上方对话保留自己的搜索和滚动位置。长审批和计划使用整块阅读区。
use super::*;
use crate::language::tr;
use crate::history::operation::State;
use crate::{codex::{Plan,Reply,Request,RequestKind},history::Kind};
use std::collections::VecDeque;

pub(super) const BAR: f32 = 40.;

// 左边给选项和原生输入框留空间，右边绘制及命中都用同一列宽。
pub(super) fn action_width(w:f32)->f32 { (w-224.).clamp(132.,242.) }
fn field_width(w:f32)->f32 { (w-action_width(w)-28.).max(28.) }
#[derive(Default)]
struct BarLayout {
    request:std::ops::Range<f32>,
    plan:std::ops::Range<f32>,
    next:std::ops::Range<f32>,
    back:std::ops::Range<f32>,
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
    request: Request,
    answers: Vec<Answer>,
    index: usize,
    reader: Reader,
    sending: bool,
}

impl Pending {
    fn new(request: Request,history: History) -> Self {
        let count=match &request.kind {
            RequestKind::Ask { questions,.. } => questions.len(),
            _=>1,
        };
        let unopened=matches!(request.kind,RequestKind::Ask {..}|RequestKind::Relay {..});
        let mut pending=Self { unopened,cancel_until:None,key:request.id,request,answers:(0..count).map(|_|Answer::default()).collect(),index:0,reader:Reader::new(history),sending:false };
        pending.show_question();
        pending
    }

    // 审批选项固定在输入区，长差异只滚动正文。没有单次许可的请求只显示拒绝。
    fn approval_choices(&self)->Option<[Option<&'static str>;2]> {
        let allow=match self.request.kind {
            RequestKind::RelayEdit {..}=>Some(crate::language::tr("仅写入本次修改","Write once")),
            RequestKind::Approval {once:true,..}=>Some(crate::language::tr("仅允许这一次","Allow once")),
            RequestKind::Approval {once:false,..}|RequestKind::Permissions=>None,
            _=>return None,
        };
        Some([allow,Some(crate::language::tr("拒绝本次请求","Deny request"))])
    }

    fn label(&self)->&'static str {
        chat::waiting(!matches!(self.request.kind,RequestKind::Ask {..}|RequestKind::Relay {..}))
    }

    fn show_question(&mut self) {
        let RequestKind::Ask { questions,.. }=&self.request.kind else { return };
        let q=&questions[self.index];
        let mut h=History::default();
        let mut label=format!("{} {} / {}",crate::language::tr("问题","Question"),self.index+1,questions.len());
        if !q.title.trim().is_empty() { label+=" · "; label+=q.title.trim(); }
        h.line(Kind::Label,&label);
        h.line(Kind::Heading,&q.text);
        for (i,(label,desc)) in q.options.iter().enumerate() {
            let title=label.replace("(Recommended)",crate::language::tr("（推荐）","(Recommended)"));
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

    fn action_label(&self,hit:composer::Input,width:f32)->Option<&'static str> {
        use composer::Input::*;
        use crate::language::tr;
        Some(match hit {
            Answer if self.relay() && !self.sending && width<124.=>tr("确认回答","Send reply"),
            Answer=>self.submit_label(),
            Previous=>tr("上一题","Back"),
            Cancel if self.relay() && self.cancel_until.is_some_and(|t|Instant::now()<t)=>if width<124. { tr("确认取消","Cancel now") } else { tr("再次确认取消","Confirm cancel") },
            Cancel if self.relay()=>tr("取消接力","Cancel"),
            Cancel if width<72.=>tr("停止","Stop"),
            Cancel=>tr("停止本轮","Stop"),_=>return None,
        })
    }

    fn submit_label(&self) -> &'static str {
        if self.sending { return crate::language::tr("提交中…","Sending…") }
        if self.index+1<self.answers.len() { return crate::language::tr("下一题","Next") }
        match self.request.kind {
            RequestKind::Relay {..} => crate::language::tr("确认回答","Confirm answer"),
            RequestKind::RelayEdit {..} if self.answers[0].choice==Some(0) => crate::language::tr("确认写入","Confirm write"),
            RequestKind::Ask { .. } => crate::language::tr("确认并回复","Send reply"),
            _ => match self.answers[0].choice {
                Some(0) => crate::language::tr("确认允许","Allow"),
                Some(1) => crate::language::tr("确认拒绝","Decline"),
                _ => crate::language::tr("请先选择","Choose first"),
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Tasks {
    failed: usize,
    running:std::collections::HashSet<String>,
    pub(super) final_received:bool,
    // 仅记本轮用户可见的提问，供中断后手动接手。附件、工具输出和派单指令不进草稿。
    pub(super) brief:Option<String>,
    pub(super) read_only_order:u8,
    pub(super) order_targets:Option<u8>,
    test_failures:usize,
    uncertain:bool,
    declined: usize,
    /// 第一项被拒绝的操作。
    refused:Option<String>,
    queue: VecDeque<Pending>,
    plan: Option<(String,Reader)>,
    progress:Option<(usize,usize,String)>,
    view: View,
}

impl Tasks {
    pub(super) fn replay(&mut self) {
        // 同一轮重放时仅重建展示和工具状态，新的一轮由发送入口重新构造 Tasks。
        *self=Self { order_targets:self.order_targets,read_only_order:self.read_only_order,..Default::default() };
    }

    // 用户已按下立即调整。即使客户端来不及接收，也不能按旧范围发出仍在本地等待的派单。
    pub(super) fn restrict_order(&mut self,text:&str) {
        if let Some(mask)=crate::dispatch::adjusted_targets(text) {
            self.order_targets=Some(self.order_targets.map_or(mask,|old|old & mask));
        }
        self.read_only_order|=crate::dispatch::read_only(text);
    }

    pub(super) fn remember_input(&mut self,text:&str,append:bool) {
        if append { self.restrict_order(text); }
        else { self.read_only_order|=crate::dispatch::read_only(text); }
        let mut body=if append {
            let Some(mut original)=self.brief.take() else { return };
            original.push_str(crate::language::tr("\n\n〔追加要求〕\n","\n\n〔Added later〕\n"));
            original
        } else { String::new() };
        self.brief=None;
        if body.len()+text.len()>chat::MAX_HANDOFF || text.trim().is_empty() || text.contains('\0') ||
            attachments::pasted(text) || text.contains("〔Deckline 本轮派单约定〕") || text.contains("DECKLINE_DISPATCH") { return }
        body.push_str(text);
        self.brief=Some(body);
    }

    // 工具退出码只计入过程摘要，交付还须由客户端确认结束并给出正文。
    pub(super) fn denied(&self)->bool { self.declined>0 }
    pub fn can_continue(&self) -> bool { self.declined==0 && !self.uncertain }
    /// 没算完成的具体原因，随正文一起交给派单的人。
    pub(super) fn shortfall(&self)->String {
        match &self.refused {
            Some(op)=>format!("{}{op}",crate::language::tr("有操作被拒绝：","an action was declined: ")),
            None if self.declined>0=>tr("有操作被拒绝","an action was declined").into(),
            None=>tr("有操作没有确认结果","an action has no confirmed result").into(),
        }
    }
    pub(super) fn refuse(&mut self,what:&str) {
        self.record(State::Declined);
        let line=what.lines().next().unwrap_or("").trim_start_matches("已拒绝 · ").trim_start_matches("Declined · ");
        if self.refused.is_none() && !line.is_empty() { self.refused=Some(line.chars().take(160).collect()); }
    }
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
        if op.test_failed && op.state==State::Failed { self.test_failures+=1; }
        else if op.state==State::Declined { self.refuse(&op.title); }
        else { self.record(op.state); }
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
        let mut status=crate::language::tr("本轮已结束","Turn ended").to_owned();
        if self.failed>0 { status+=&format!(" · {} {}",self.failed,crate::language::tr("项失败","failed")); }
        if self.test_failures>0 { status+=&format!(" · {} {}",self.test_failures,crate::language::tr("次测试失败","failed tests")); }
        if self.declined>0 { status+=&format!(" · {} {}",self.declined,crate::language::tr("项已拒绝","declined")); }
        if !self.running.is_empty() { status+=&format!(" · {} {}",self.running.len(),crate::language::tr("项工具结果未知","unknown tool results")); }
        status
    }

    pub fn push(&mut self,request: Request,history: History) {
        if self.queue.iter().any(|p|p.request.id==request.id) { return }
        self.queue.push_back(Pending::new(request,history));
    }

    pub fn ask_relay(&mut self,key:u64,title:String,question:String) {
        let mut h=History::default();
        for line in title.lines() { h.line(Kind::Label,line); }
        for line in question.lines() { h.line(Kind::Heading,line); }
        h.line(Kind::Text,crate::language::tr("只提交下方的回答。原草稿保持不变，回答会随本次接力传给后续参与者。","Only the answer below is sent. Your draft stays as is; the answer goes to the next participants."));
        h.line(Kind::Label,crate::language::tr("这里的回答不会批准任何工具操作。请勿输入密钥或密码。","This answer approves no tool action. Do not enter keys or passwords."));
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
                RequestKind::Approval { file:true,.. }=>crate::language::tr("核对文件路径和改动","Review file path and changes"),
                RequestKind::Approval { file:false,.. }=>crate::language::tr("核对命令、工作目录和理由","Review command, directory and reason"),
                RequestKind::Permissions=>crate::language::tr("查看申请的权限","Review permissions"),
            };
            (p.key,p.label(),detail)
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
                detail+=&format!("\n\n{}　{}",i+1,label.replace("(Recommended)",crate::language::tr("（推荐）","(Recommended)")).chars().take(100).collect::<String>());
            }
            Some(detail)
        } else {
            let mut detail=pending.reader.history.rows.iter().take(6).map(|r|r.text.as_str()).collect::<Vec<_>>().join("\n");
            if detail.trim().is_empty() { detail=crate::language::tr("前往原会话查看完整申请。","Open the original chat to see the full request.").into(); }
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

    pub fn request_label(&self,key:&crate::codex::RequestKey)->Option<&'static str> {
        self.queue.iter().find(|p|p.request.matches(key)).map(|p|p.request.label())
    }

    pub fn resolve(&mut self,key:&crate::codex::RequestKey) -> bool {
        let Some(index)=self.queue.iter().position(|p|p.request.matches(key)) else { return false };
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
        let progress=format!("{} {completed} / {}",crate::language::tr("任务","Tasks"),plan.steps.len());
        let mut history=History::default();
        history.line(Kind::Heading,&progress);
        if !plan.explanation.is_empty() { history.line(Kind::Text,&plan.explanation); }
        for (step,status) in plan.steps {
            let (kind,label)=match status.as_str() {
                "completed" => (Kind::Add,crate::language::tr("✓ 已完成","✓ Done")),
                "inProgress" => (Kind::User,crate::language::tr("› 进行中","› In progress")),
                _ => (Kind::Label,crate::language::tr("待处理","Pending")),
            };
            history.line(kind,&format!("{label} · {step}"));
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
                    if let Some((_,step))=row.text.split_once(" · ") { row.text=format!("{} · {step}",crate::language::tr("未确认完成","Not confirmed")); }
                    row.kind=Kind::Label;
                }
            }
            let h=std::mem::take(&mut reader.history);
            *reader=Reader::new(h);
        }
    }

    pub fn pending(&self) -> Option<&'static str> { self.queue.front().map(Pending::label) }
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

    pub fn question_height(&self)->f32 {
        if self.inline() { self.queue[0].reader.viewport_height() } else { 0. }
    }

    pub fn fit_question(&mut self,fonts:&Fonts,w:f32,h:f32)->Result<f32> {
        if !self.inline() { return Ok(0.) }
        let limit=((h-HEADER-FOOT-BAR-COMPOSER)*0.48).clamp(1.,252.).floor();
        self.queue[0].reader.fit_rows(fonts,w,limit)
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

    pub fn question_reader(&mut self)->Option<(u64,usize,&mut Reader)> {
        if !self.inline() { return None }
        let p=self.queue.front_mut()?;
        Some((p.key,p.index,&mut p.reader))
    }

    pub fn scroll_question(&mut self,dy:f32) {
        if let Some(p)=self.queue.front_mut() { p.reader.scroll(dy); }
    }
    pub fn available(&self) -> bool { !self.queue.is_empty() || self.plan.is_some() }

    pub fn shown(&self) -> Option<&Reader> {
        if self.inline() { return None }
        match self.view { View::Request=>Some(&self.queue.front()?.reader),View::Plan=>Some(&self.plan.as_ref()?.1),View::Conversation=>None }
    }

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

    // 先给右侧操作留位置，再排待办和计划。绘制、悬停和点击共用同一组边界。
    fn bar_layout(&self,w:f32)->BarLayout {
        let mut bar=BarLayout::default();
        let compact=w<456.;
        let left=if compact { 8. } else { 16. };
        let mut end=w-left;
        if self.open() {
            bar.back=end-if compact { 60. } else { 103. }..end;
            end=bar.back.start-8.;
        }
        if self.answering() && self.queue.len()>1 {
            let width=if w<536. { 64. } else { 104. };
            let start=(end-width).min(304.);
            bar.next=start..start+width;
            end=start-8.;
        }
        if self.plan.is_some() {
            let start=if self.queue.is_empty() && end<268. { left } else { (end-if compact { 60. } else { 88. }).min(174.) };
            bar.plan=start..end.min(start+122.);
            end=start-8.;
        }
        if !self.queue.is_empty() { bar.request=left..end.min(left+280.); }
        bar
    }

    fn pending_label(&self,width:f32)->Option<String> {
        let label=self.pending()?;
        if width<120. && self.queue.len()>1 { return Some(format!("{} {}",crate::language::tr("待办","Tasks"),self.queue.len())) }
        let label=if width<120. || crate::language::is_en() && width<198. { crate::language::tr("待办","Pending") } else { label };
        Some(if self.queue.len()>1 { format!("{label} · {}",self.queue.len()) } else { label.into() })
    }

    pub fn bar(&self,p:&Paint,y:f32,w:f32) {
        p.fill(0.,y,w,BAR,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        let bar=self.bar_layout(w);
        let width=bar.request.end-bar.request.start;
        if let Some(text)=self.pending_label(width) {
            p.round(bar.request.start,y+5.,width,30.,5.,PAL.hover);
            p.paragraph(rect(bar.request.start,y+5.,width,30.),&text,&p.fonts.caption,PAL.text);
        }
        if let Some((progress,_))=&self.plan && let Some((done,total,current))=self.progress() {
            let x=bar.plan.start;
            let span=bar.plan.end-x;
            let label=if mono_width(progress,p.fonts.metrics.action)+6.>span { crate::language::tr("计划","Plan") } else { progress };
            Self::button(p,x,y+5.,span,label,self.view==View::Plan);
            p.fill(x,y+33.,span,2.,PAL.line);
            p.fill(x,y+33.,span*(done as f32/total as f32),2.,PAL.pos);
            if self.queue.is_empty() {
                if x>=174. {
                    p.line(16.,y+8.,152.,if done==total { crate::language::tr("计划已完成","Plan complete") } else if current.is_empty() { crate::language::tr("任务计划","Plan") } else { crate::language::tr("正在执行","Running") },&p.fonts.single_bold,if done==total { PAL.pos } else { PAL.link });
                }
                let width=if self.open() { bar.back.start } else { w }-bar.plan.end-20.;
                if width>36. { p.line(bar.plan.end+12.,y+8.,width,current,&p.fonts.single,PAL.muted); }
            }
        }
        if !bar.next.is_empty() { Self::button(p,bar.next.start,y+5.,bar.next.end-bar.next.start,if w<536. { crate::language::tr("下一项","Next") } else { crate::language::tr("下一项待办","Next task") },false); }
        if self.open() {
            let label=match (self.inline(),w<456.) {
                (true,true)=>crate::language::tr("收起","Hide"), (false,true)=>crate::language::tr("返回","Back"),
                (true,false)=>crate::language::tr("收起问题","Hide"), (false,false)=>crate::language::tr("返回对话","Back"),
            };
            Self::button(p,bar.back.start,y+5.,bar.back.end-bar.back.start,label,false);
        }
    }

    pub fn bar_controls(&self,w:f32)->Vec<[f32;4]> {
        let bar=self.bar_layout(w);
        [bar.request,bar.plan,bar.next,bar.back].into_iter().filter(|r|!r.is_empty()).map(|r|[r.start,5.,r.end-r.start,30.]).collect()
    }

    pub fn input(&self,answer:&mut edit::Edit,dpi:u32,w:f32,y:f32) -> Result<()> {
        let Some(p)=self.queue.front() else { return Ok(()) };
        if p.custom() && !p.sending {
            answer.place(dpi,28.,y+17.,field_width(w)-26.,53.)?;
        } else { answer.hide(); }
        Ok(())
    }

    pub fn approvals(&self,w:f32,y:f32)->impl Iterator<Item=(usize,&'static str,tabs::Area)> {
        self.queue.front().filter(|p|!p.sending).and_then(|p|p.approval_choices()).unwrap_or([None;2])
            .into_iter().enumerate().filter_map(move |(i,label)|{
                let label=label?;
                let label=if i==0 && self.relay_edit() && field_width(w)<158. { crate::language::tr("仅写入一次","Write once") } else { label };
                Some((i,label,[16.,y+8.+38.*i as f32,field_width(w),30.]))
            })
    }

    pub fn pick_approval(&mut self,x:f32,dy:f32,w:f32) {
        let choice=self.approvals(w,0.).find(|v|tabs::inside(v.2,x,dy));
        if let Some((i,_,_))=choice { self.queue[0].answers[0].choice=Some(i); }
    }

    pub fn previous(&self)->bool { self.queue.front().is_some_and(|p|p.index>0) }

    pub fn controls(&self,p:&Paint,w:f32,y:f32,layout:&composer::Layout) {
        let Some(active)=self.queue.front() else { return };
        if !active.sending && active.approval_choices().is_some() {
            // 允许用绿色、拒绝用红色，选中后整块换成对应的浅底。
            for (i,label,[left,top,width,_]) in self.approvals(w,y) {
                let selected=active.answers[0].choice==Some(i);
                let tone=if i==0 { PAL.pos } else { PAL.neg };
                let (bg,fg)=approval_option(i,selected);
                p.round(left,top,width,30.,5.,bg);
                if selected { p.round(left,top+6.,3.,18.,1.5,tone); }
                p.round(left+12.,top+11.,8.,8.,4.,tone);
                if !selected { p.round(left+14.,top+13.,4.,4.,2.,bg); }
                p.paragraph(rect(left+28.,top,width-34.,30.),label,&p.fonts.single_bold,fg);
            }
        } else if active.custom() && !active.sending {
            p.field(16.,y+8.,field_width(w),70.,true);
        } else {
            let hint=if active.sending { crate::language::tr("正在提交…","Sending…") } else { "" };
            p.label(20.,y+17.,field_width(w)-4.,hint,&p.fonts.body,PAL.muted);
        }
        // 确认区和普通发送区始终错开，避免连点发出草稿。
        for (hit,[x,y,width,h]) in layout.buttons() {
            let Some(label)=active.action_label(hit,width) else { continue };
            let (bg,fg)=if hit==composer::Input::Answer {
                let choice=active.answers[active.index].choice;
                let approval=if active.approval_choices().is_some() { Some(choice) } else if !active.custom() && choice.is_none() { Some(None) } else { None };
                confirm_colors(active.sending,approval)
            } else { (PAL.surface,PAL.text) };
            p.round(x,y,width,h,5.,bg);
            p.paragraph(rect(x,y,width,h),label,&p.fonts.action,fg);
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

/// 审批选项的底色与文字色：未选中弱化，允许选中为绿底，拒绝选中为红底。
pub(super) fn approval_option(i:usize,selected:bool)->(u32,u32) {
    match (i,selected) {
        (_,false)=>(PAL.surface,PAL.text),
        (0,true)=>(PAL.plus,PAL.pos),
        _=>(PAL.minus,PAL.neg),
    }
}

/// 确认按钮：未选择时禁用弱色；选了拒绝转红色警示；其余为主色。choice 为 None 表示不是审批卡。
pub(super) fn confirm_colors(sending:bool,choice:Option<Option<usize>>)->(u32,u32) {
    match choice {
        _ if sending=>(PAL.surface,PAL.muted),
        Some(None)=>(PAL.surface,PAL.track),
        Some(Some(1))=>(PAL.danger,0xffffff),
        _=>(PAL.accent,PAL.panel),
    }
}

#[test]
fn approval_confirm_is_disabled_until_chosen_and_red_for_deny() {
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        PAL.set(theme);
        assert_eq!(confirm_colors(false,Some(None)).0,PAL.surface);
        assert_ne!(confirm_colors(false,Some(None)).0,PAL.accent);
        assert_eq!(confirm_colors(false,Some(Some(0))).0,PAL.accent);
        assert_eq!(confirm_colors(false,Some(Some(1))).0,PAL.danger);
        assert_eq!(confirm_colors(false,None).0,PAL.accent);
        assert_ne!(approval_option(0,true),approval_option(1,true));
        assert_eq!(approval_option(0,false),approval_option(1,false));
    }
    PAL.set(Theme::Warm);
}

impl App {
    pub(super) fn cancel_relay_request(&mut self) {
        let Some(p)=self.chat.tasks.queue.front_mut().filter(|p|p.relay()) else { return };
        let now=Instant::now();
        if !p.cancel_until.is_some_and(|t|now<t) {
            p.cancel_until=Some(now+std::time::Duration::from_secs(3));
            self.info=tr("将取消接力并放弃回答","This cancels the relay and drops the answer").into();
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
        let bar=tasks.bar_layout(w);
        if bar.next.contains(&x) {
            tasks.queue.rotate_left(1);
            tasks.queue[0].unopened=false;
            let p=&tasks.queue[0];
            self.answer.replace(&p.answers[p.index].text);
            workspace::relay::sync_request(&self.chat);
            return
        }
        if bar.request.contains(&x) && let Some(p)=tasks.queue.front_mut() {
            p.unopened=false;
            tasks.view=View::Request;
            self.answer.replace(&p.answers[p.index].text);
        } else if bar.plan.contains(&x) {
            tasks.view=View::Plan;
        } else if bar.back.contains(&x) { tasks.close(); }
    }

    pub(super) fn answer_key(&mut self,key:usize) {
        if !self.chat.tasks.inline() || self.chat.stopping { return }
        let Some(p)=self.chat.tasks.queue.front_mut().filter(|p|!p.sending) else { return };
        if key==13 {
            if p.relay() && self.answer.text().trim().is_empty() { self.info=tr("请先输入回答","Type an answer first").into(); return }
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
            let Some(choice)=p.answers[0].choice else { self.info=crate::language::tr("请先选择允许或拒绝","Choose Allow or Deny first").into(); return };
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
            self.info=crate::language::tr("请先选择或输入回答","Choose or enter an answer").into();
            return
        }
        if back || p.index+1<p.answers.len() {
            p.index=if back { p.index.saturating_sub(1) } else { p.index+1 };
            p.show_question();
            self.answer.replace(&p.answers[p.index].text);
            workspace::notify();
            return
        }
        let Some(reply)=p.reply() else { self.info=crate::language::tr("请补全回答","Complete the answers first").into(); return };
        let sent=if let Some(client)=&self.chat.client { client.reply(p.request.key(),reply) }
            else if let Some(session)=&self.chat.claude { session.reply(p.request.key(),reply) }
            else if let Some(session)=&self.chat.gemini { session.reply(p.request.key(),reply) }
            else { false };
        if sent {
            p.sending=true;
            workspace::relay::sync_request(&self.chat);
        } else { self.info=crate::language::tr("连接已断开，未提交","Disconnected. Answer not sent.").into(); }
    }
}
