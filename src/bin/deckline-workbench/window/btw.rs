//! 顺便问跟随主会话。Claude 发问前核对零工具，Codex 和 Gemini 独立只读，遇工具或审批立即中止。
//! - 最终发给通道的整段文字统一核算，总长不超过 12 KB。
//! - 不写主对话历史与快照、不经派单与守卫、不改主会话的运行、轮次、排队与草稿；记录只在内存里按会话保存。
use super::*;
use crate::codex::{Event,usage::Settings};
#[cfg(test)]
use std::collections::VecDeque;

/// 最终合包的总上限。
pub(super) const LIMIT:usize=12*1024;
const SELECTION_LIMIT:usize=4*1024;
const QUESTION_LIMIT:usize=600;
const ANSWER_LIMIT:usize=1800;
const TURNS:usize=3;
/// 通道重开时补回的旧 BTW 问答上限。
const CARRY_LIMIT:usize=4*1024;
pub(super) const TIMER:usize=183;
/// 合包被截断时的说明，始终放在问题之前，便于辨认。
pub(super) fn pack_cut()->&'static str { crate::language::tr("〔以上上下文已按 12 KB 总上限截断〕\n","〔The context above was cut to fit the 12 KB limit〕\n") }

pub(super) fn unavailable(agent:&str)->Option<&'static str> {
    use crate::language::tr;
    #[cfg(not(test))]
    match agent {
        "Codex" if crate::codex::executable().is_none()=>return Some(tr("未找到 Codex，问题已保留","Codex not found. Question kept.")),
        "Gemini" if crate::gemini::acp::executable().is_none()=>return Some(tr("未找到 Gemini，问题已保留","Gemini not found. Question kept.")),
        "Claude" if crate::claude_exe::find().is_none()=>return Some(tr("未找到 Claude Code，问题已保留","Claude Code not found. Question kept.")),
        _=>{}
    }
    #[cfg(test)]
    if agent=="Claude" && NO_CLAUDE.get() { return Some(tr("本机未找到 Claude Code，问题已保留","Claude Code not found. Question kept.")) }
    None
}

#[cfg(test)]
thread_local! { pub(super) static NO_CLAUDE:std::cell::Cell<bool>=const { std::cell::Cell::new(false) }; }

/// 顶栏的只读说明。只有当前通道确实报告核对通过后才写「已确认」；新开或重连的通道在核对完成前写「发问前核对」。
pub(super) fn note(verified:bool)->&'static str {
    if verified { crate::language::tr("Claude · 不用工具","Claude · No tools") }
    else { crate::language::tr("Claude · 不用工具 · 待确认","Claude · No tools · Not confirmed yet") }
}

#[derive(Clone,PartialEq,Debug)]
pub(super) enum State { Asking, Answering, Done, Failed(String), Blocked(String) }

#[derive(Clone,Debug)]
pub(super) struct Exchange { pub question:String, pub answer:String, pub state:State }

/// 只读通道。测试中用替身记录发出的文字，事件由测试注入。
#[cfg_attr(test,allow(dead_code))]
enum Channel {
    Codex(crate::codex::Client),
    Gemini(crate::gemini::Session,PathBuf),
    Claude(crate::claude::Session),
    #[cfg(test)]
    Fake(std::rc::Rc<RefCell<Fake>>),
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct Fake { pub sent:Vec<String>, pub events:VecDeque<Event>, pub refused:usize, pub closed:bool }

#[cfg(test)]
thread_local! { pub(super) static FAKES:RefCell<Vec<std::rc::Rc<RefCell<Fake>>>>=Default::default(); }

impl Channel {
    fn open(agent:&'static str,dir:&std::path::Path,settings:&Settings)->std::result::Result<Self,String> {
        if let Some(reason)=unavailable(agent) { return Err(reason.into()) }
        #[cfg(test)]
        {
            let _=(dir,settings);
            let fake=std::rc::Rc::new(RefCell::new(Fake::default()));
            FAKES.with_borrow_mut(|f|f.push(fake.clone()));
            Ok(Self::Fake(fake))
        }
        #[cfg(not(test))]
        Self::connect(agent,dir,settings)
    }

    fn connect(agent:&'static str,dir:&std::path::Path,settings:&Settings)->std::result::Result<Self,String> {
        // 不调用 dispatch_endpoint：临时会话没有派单通道。项目为空即临时零工具会话，发问前由通道自己核对无工具与无 MCP。
        match agent {
            "Codex"=>Ok(Self::Codex(crate::codex::Client::launch(Some(dir.into())))),
            "Gemini"=>Ok(Self::Gemini(crate::gemini::Session::btw(),dir.into())),
            "Claude"=>{
                let mut s=crate::claude::Session::new(Default::default());
                s.settings=settings.clone();
                Ok(Self::Claude(s))
            }
            _=>Err(crate::language::tr("当前会话不支持顺便问","BTW unavailable in this chat").into())
        }
    }

    fn send(&mut self,text:String,settings:&Settings)->std::result::Result<(),String> {
        match self {
            Self::Codex(c)=>c.send(crate::codex::Prompt { text,images:vec![] },true,Permission::Read,Some(settings.clone()))
                .then_some(()).ok_or_else(||crate::language::tr("Codex 未连接，问题已保留","Codex unavailable. Question kept.").into()),
            Self::Gemini(s,dir)=>s.submit_message(dir,text,"BTW",Some(settings.clone()),vec![]).map_err(str::to_owned),
            Self::Claude(s)=>s.submit_with_settings(text,"BTW",None),
            #[cfg(test)]
            Self::Fake(f)=>{ f.borrow_mut().sent.push(text); Ok(()) }
        }
    }

    fn next(&mut self)->Option<Event> {
        use std::sync::mpsc::TryRecvError;
        let result=match self {
            Self::Claude(s)=>s.next(),
            Self::Codex(c)=>c.events.try_recv(),
            Self::Gemini(s,_)=>s.next(),
            #[cfg(test)]
            Self::Fake(f)=>f.borrow_mut().events.pop_front().ok_or(TryRecvError::Empty),
        };
        match result {
            Ok(e)=>Some(e),
            Err(TryRecvError::Empty)=>None,
            Err(TryRecvError::Disconnected)=>Some(Event::Closed(crate::language::tr("只读通道已断开","Read-only channel closed").into())),
        }
    }

    /// 审批请求一律拒绝，不执行。
    fn refuse(&self,request:&crate::codex::Request) {
        let key=request.key();
        match self {
            Self::Codex(c)=>{ c.reply(key,crate::codex::Reply::Decline); }
            Self::Gemini(s,_)=>{ s.reply(key,crate::codex::Reply::Decline); }
            Self::Claude(s)=>{ s.reply(key,crate::codex::Reply::Decline); }
            #[cfg(test)]
            Self::Fake(f)=>f.borrow_mut().refused+=1,
        }
    }

    /// 关闭通道：结束临时进程，不阻塞界面。
    fn close(self) {
        match self {
            Self::Claude(mut s)=>s.begin_shutdown(),
            Self::Codex(c)=>c.stop(),
            Self::Gemini(s,_)=>s.stop(),
            #[cfg(test)]
            Self::Fake(f)=>f.borrow_mut().closed=true,
        }
    }
}

/// 一个会话的 BTW 记录。只在内存里，不写主历史和快照。
pub(super) struct Log {
    pub agent:&'static str,
    pub choice:Option<Settings>,
    pub settings:Settings,
    dir:PathBuf,
    pub exchanges:Vec<Exchange>,
    /// 下一问要带上的正文选区。
    pub selection:Option<String>,
    /// 收起时保留的 BTW 输入框文字。
    pub draft:String,
    /// 内容版本，抽屉据此重建。
    pub version:u64,
    channel:Option<Channel>,
    /// 当前通道是否已收到上下文快照。
    primed:bool,
    /// 当前通道是否已报告零工具、零 MCP 核对通过。每次新开或重连都从未确认开始。
    pub verified:bool,
    pub unavailable:Option<&'static str>,
}

impl Log {
    pub(super) fn new()->Self {
        Self { unavailable:None,agent:"Claude",choice:None,settings:Default::default(),dir:PathBuf::new(),exchanges:Vec::new(),selection:None,draft:String::new(),version:1,channel:None,primed:false,verified:false }
    }

    fn configure(&mut self,agent:&'static str,dir:&std::path::Path,base:Settings) {
        if self.busy() { return }
        if agent!=self.agent || dir!=self.dir {
            if !self.dir.as_os_str().is_empty() {
                self.exchanges.clear();
                self.selection=None;
                self.version+=1;
            }
            self.drop_channel();
            self.agent=agent;
            self.unavailable=unavailable(agent);
            self.dir=dir.to_owned();
            self.choice=None;
        }
        let settings=self.choice.clone().unwrap_or(base);
        if self.settings!=settings { self.drop_channel(); self.settings=settings; }
    }

    pub(super) fn busy(&self)->bool { self.exchanges.last().is_some_and(|e|matches!(e.state,State::Asking|State::Answering)) }

    fn drop_channel(&mut self) {
        if let Some(c)=self.channel.take() { c.close(); }
        self.primed=false;
        self.verified=false;
    }

    /// 已有 BTW 问答的摘要，通道重开后补给新通道。
    fn carried(&self)->String {
        let mut out=String::new();
        for e in self.exchanges.iter().filter(|e|e.state==State::Done) { out.push_str(&pair(&e.question,&e.answer)); }
        let mut cut=false;
        let tail=clip_tail(&out,CARRY_LIMIT,&mut cut);
        neutralize(&if cut { format!("{}\n{tail}",crate::language::tr("（较早的问答已截断）","(Earlier questions and answers were cut)")) } else { tail })
    }

    /// 发出一问。首问带上只读说明与上下文快照，整段统一核算 12 KB 总上限。
    /// 发不出时问题不进记录，由调用方保留在输入框里。
    pub(super) fn ask(&mut self,question:String,snapshot:impl FnOnce()->String)->std::result::Result<(),String> {
        use crate::language::tr;
        if self.busy() { return Err(tr("上一问还在回答","The previous question is still being answered").into()) }
        self.unavailable=unavailable(self.agent);
        if let Some(reason)=self.unavailable { self.drop_channel(); return Err(reason.into()) }
        let selection=self.selection.clone();
        let text=if self.primed && self.channel.is_some() {
            pack(None,"",selection.as_deref(),"",&question)?
        } else {
            pack(Some(preamble()),&snapshot(),selection.as_deref(),&self.carried(),&question)?
        };
        if self.channel.is_none() { self.channel=Some(Channel::open(self.agent,&self.dir,&self.settings)?); self.primed=false; self.verified=false; }
        if let Err(e)=self.channel.as_mut().unwrap().send(text,&self.settings) {
            self.drop_channel();
            return Err(e)
        }
        self.selection=None;
        self.primed=true;
        self.exchanges.push(Exchange { question,answer:String::new(),state:State::Asking });
        self.version+=1;
        Ok(())
    }

    /// 合并通道事件。任何工具或审批都按越界处理：拒绝、中止并关闭通道。
    pub(super) fn poll(&mut self)->bool {
        use crate::language::tr;
        let mut changed=false;
        for _ in 0..256 {
            let Some(event)=self.channel.as_mut().and_then(Channel::next) else { break };
            if matches!(event,Event::Inspected) { self.verified=self.agent=="Claude"; changed=true; continue }
            let mut close=matches!(event,Event::Closed(_)|Event::Failed(_));
            if let Event::Request(request,_)=&event && let Some(c)=&self.channel { c.refuse(request); }
            if let Some(e)=self.exchanges.last_mut().filter(|e|matches!(e.state,State::Asking|State::Answering)) {
                changed=true;
                match event {
                    Event::Text(chunk)=>{ e.answer.push_str(&chunk); e.state=State::Answering; }
                    Event::FinalText(answer)=>{ if !answer.is_empty() { e.answer=answer; } e.state=State::Answering; }
                    Event::Done=>{ e.state=State::Done; if self.agent=="Gemini" { break } }
                    Event::Stopped=>e.state=State::Failed(tr("已停止","Stopped").into()),
                    Event::Failed(error)|Event::Closed(error)=>e.state=State::Failed(error),
                    Event::Request(..)=>{
                        e.state=State::Blocked(tr("回答请求执行操作，已拒绝并中止本轮，只读通道已关闭","The reply asked to run an action. Declined and stopped; channel closed").into());
                        close=true;
                    }
                    Event::Tool(_)|Event::ToolOutput{..}|Event::Patch(_)|Event::Denied(_)|Event::Image(_)=>{
                        e.state=State::Blocked(tr("回答尝试调用工具，已中止本轮并关闭只读通道","The reply tried to use a tool. Stopped and channel closed").into());
                        close=true;
                    }
                    _=>{}
                }
            } else if matches!(event,Event::Request(..)|Event::Tool(_)|Event::Patch(_)) { close=true; }
            if close { self.drop_channel(); }
        }
        if changed { self.version+=1; }
        changed
    }
}

impl Drop for Log {
    fn drop(&mut self) { self.drop_channel(); }
}

const PREAMBLE:&str="〔顺便问 BTW · 只读旁聊〕这是用户在主任务之外的临时提问。只根据下面的只读上下文和问题作答：不要调用任何工具，不要执行命令，不要读取或修改文件，不要派单或输出协作协议，也不要改变主任务的方向。先给结论，简洁作答。\n";
const PREAMBLE_EN:&str="〔BTW · read-only side question〕The user is asking this on the side, outside the main task. Answer only from the read-only context and the question below: call no tools, run no commands, read or change no files, dispatch nothing, print no team protocol, and do not steer the main task. Start with the conclusion and keep it short.\n";
fn preamble()->&'static str { crate::language::tr(PREAMBLE,PREAMBLE_EN) }

fn pair(question:&str,answer:&str)->String {
    use crate::language::tr;
    format!("{}{question}\n{}{answer}\n",tr("问：","Q: "),tr("答：","A: "))
}

fn clip(s:&str,limit:usize,cut:&mut bool)->String {
    let s=s.trim();
    if s.len()<=limit { return s.into() }
    *cut=true;
    format!("{}…",&s[..s.floor_char_boundary(limit)])
}

fn clip_tail(s:&str,limit:usize,cut:&mut bool)->String {
    if s.len()<=limit { return s.into() }
    *cut=true;
    s[s.ceil_char_boundary(s.len()-limit)..].into()
}

/// 只读上下文快照：任务主题、选中文字由 ask 另行附上，这里是主题与最近几轮问答摘要。超过上限时截断并注明。
pub(super) fn snapshot(subject:&str,history:&mut History)->String {
    use crate::{history::Kind,language::tr};
    let mut cut=false;
    let mut out=format!("{}{}\n",tr("当前任务：","Current task: "),clip(if subject.trim().is_empty() { tr("（未命名）","(untitled)") } else { subject },QUESTION_LIMIT,&mut cut));
    let questions=history.questions.iter().map(|q|q.0).collect::<Vec<_>>();
    let start=questions.len().saturating_sub(TURNS);
    if start>0 { cut=true; }
    let mut turns=Vec::new();
    for (n,&row) in questions.iter().enumerate().skip(start) {
        let end=questions.get(n+1).copied().unwrap_or(history.rows.len());
        let mut question=String::new();
        let mut answer=String::new();
        for i in row..end.min(history.rows.len()) {
            let continued=history.rows[i].continued;
            let user=matches!(history.rows[i].kind,Kind::User);
            let body=matches!(history.rows[i].kind,Kind::Text|Kind::Markdown(_)|Kind::Heading|Kind::Table|Kind::Code);
            if user {
                if !question.is_empty() && !continued { question.push('\n'); }
                question.push_str(history.text(i));
            } else if body && answer.len()<=ANSWER_LIMIT*2 {
                if !answer.is_empty() && !continued { answer.push('\n'); }
                answer.push_str(history.text(i));
            }
        }
        turns.push(pair(&clip(&question,QUESTION_LIMIT,&mut cut),&clip(&answer,ANSWER_LIMIT,&mut cut)));
    }
    if !turns.is_empty() { out+=tr("最近问答摘要：\n","Latest questions and answers:\n"); }
    for t in turns { out.push_str(&t); }
    // 回答里的协作协议行只是文字，不能被读成派单。
    let out=neutralize(&out);
    if out.len()>LIMIT {
        return format!("{}\n{}\n",&out[..out.floor_char_boundary(LIMIT-64)],tr("〔上下文已截断，只保留前 12 KB〕","〔Context cut to the first 12 KB〕"))
    }
    if cut { out+tr("〔部分较早或较长的内容已截断〕\n","〔Some earlier or longer content was cut〕\n") } else { out }
}

/// 把派单协议标记改写成普通文字：BTW 的上下文和回答都不会被当作派单。
pub(super) fn neutralize(text:&str)->String { text.replace("DECKLINE_DISPATCH",crate::language::tr("DECKLINE·DISPATCH（顺便问不派单）","DECKLINE·DISPATCH (BTW does not dispatch)")) }

/// 选区上限，防止一次带入整篇长文。
pub(super) fn selection(text:&str)->String {
    let mut cut=false;
    let s=clip(text,SELECTION_LIMIT,&mut cut);
    if cut { s+crate::language::tr("\n〔选中文字已截断〕","\n〔Selected text was cut〕") } else { s }
}

/// 最终发给通道的整段文字统一核算总上限。问题本身完整保留；上下文按「选区 → 任务摘要 → 此前旁聊」的优先级
/// 分配剩余额度，放不下的部分截断，并在问题前写明「已按 12 KB 总上限截断」。问题自身太长时不发出，交给用户精简。
pub(super) fn pack(preamble:Option<&str>,snapshot:&str,selection:Option<&str>,carried:&str,question:&str)->std::result::Result<String,String> {
    use crate::language::tr;
    let preamble=preamble.unwrap_or("");
    let question_part=format!("\n{}{question}",tr("问题：","Question: "));
    let fixed=preamble.len()+question_part.len()+pack_cut().len()+1;
    if fixed>=LIMIT-256 {
        return Err(tr("问题太长，最多约 11 KB，请精简后再问","The question is too long. Keep it under about 11 KB.").into())
    }
    let mut budget=LIMIT-fixed;
    let mut cut=false;
    let mut take=|header:&str,body:&str,tail:bool|->String {
        let body=body.trim();
        if body.is_empty() { return String::new() }
        let whole=format!("{header}{body}\n");
        if whole.len()<=budget { budget-=whole.len(); return whole }
        cut=true;
        if budget<=header.len()+8 { budget=0; return String::new() }
        let room=budget-header.len()-4;
        let part=if tail { format!("…{}",&body[body.ceil_char_boundary(body.len()-room.min(body.len()))..]) } else { format!("{}…",&body[..body.floor_char_boundary(room)]) };
        let out=format!("{header}{part}\n");
        budget=budget.saturating_sub(out.len());
        out
    };
    let selection=selection.map(|s|take(tr("\n选中文字：\n","\nSelected text:\n"),s,false)).unwrap_or_default();
    let snapshot=take("",snapshot,false);
    let carried=take(tr("\n此前的顺便问：\n","\nEarlier side questions:\n"),carried,true);
    let mut text=String::with_capacity(LIMIT);
    text.push_str(preamble);
    text.push_str(&snapshot);
    text.push_str(&selection);
    text.push_str(&carried);
    if cut { text.push('\n'); text.push_str(pack_cut()); }
    text.push_str(&question_part);
    debug_assert!(text.len()<=LIMIT);
    Ok(if preamble.is_empty() && selection.is_empty() { question.to_string() } else { text })
}

/// 抽屉里的 BTW 记录：每问一段，回答完成后附「带回主对话草稿 ›」。返回可点行与问答序号。
pub(super) fn transcript(log:&Log)->(History,Vec<(usize,usize)>) {
    use crate::language::tr;
    use crate::history::Kind;
    let mut h=History::default();
    let mut actions=Vec::new();
    if log.exchanges.is_empty() {
        h.line(Kind::Label,tr("回答只留在这里，不进入会话","Answers stay here, not in the chat"));
        if let Some(s)=&log.selection {
            h.line(Kind::Label,tr("选中的文字：","Selected text:"));
            for line in s.lines().take(6) { h.line(Kind::Text,line); }
        }
        return (h,actions)
    }
    for (i,e) in log.exchanges.iter().enumerate() {
        h.begin(&e.question,&format!("{} · {}",log.agent,tr("只读","read-only")));
        if !e.answer.is_empty() { h.append(&neutralize(&e.answer)); }
        h.finish(false);
        match &e.state {
            State::Asking=>h.line(Kind::Label,tr("正在回答…","Answering…")),
            State::Answering=>{}
            State::Done=>{
                if !e.answer.trim().is_empty() {
                    actions.push((h.rows.len(),i));
                    h.line(Kind::Label,tr("放进草稿 ›","Add to draft ›"));
                }
            }
            State::Failed(m)=>h.line(Kind::Label,&format!("{} · {m}",tr("未完成","Not finished"))),
            State::Blocked(m)=>h.line(Kind::Label,m),
        }
    }
    if let Some(s)=&log.selection {
        h.line(Kind::Label,tr("下一问带上：","Next question includes:"));
        for line in s.lines().take(4) { h.line(Kind::Text,line); }
    }
    (h,actions)
}

impl App {
    fn btw_base(&self)->Settings {
        let m=&self.chat.meter;
        if self.chat.busy && !m.last.settings.model.is_empty() {
            return m.effective(&m.last.settings)
        }
        self.send_settings()
    }

    fn btw_log(&mut self)->&mut Log {
        self.btw.entry(self.chat.key).or_insert_with(Log::new)
    }

    /// 页签确实移除或改绑会话后立即释放通道。只退回未发送的文字，不复用旧通道或回答。
    pub(super) fn release_btw(&mut self,key:u64)->String {
        if self.drawer.as_ref().is_some_and(|d|d.owner==key) { self.close_drawer(); }
        let log=self.btw.remove(&key);
        if self.btw_bound==key {
            let draft=self.btw_edit.text();
            self.btw_bound=0;
            self.btw_edit.clear();
            draft
        } else { log.map(|mut l|std::mem::take(&mut l.draft)).unwrap_or_default() }
    }

    #[cfg(test)]
    pub(super) fn side_question_for_test(&mut self,question:&str,answer:&str) {
        let key=self.chat.key;
        self.btw.entry(key).or_insert_with(Log::new).exchanges.push(Exchange { question:question.into(),answer:answer.into(),state:State::Done });
    }

    /// 关掉已不存在会话的 BTW 通道。
    fn prune_btw(&mut self) {
        let keys=(0..=self.sessions.others.len()).map(|i|self.slot(i).key).collect::<Vec<_>>();
        self.btw.retain(|k,_|keys.contains(k));
    }

    /// 打开 BTW 分区。selection 带入下一问；focus 时把键盘焦点交给 BTW 输入框。
    pub(super) fn open_btw_panel(&mut self,selection:Option<String>,focus:bool) {
        if !self.chat.active || self.chat.menu { self.info=crate::language::tr("请先打开一个会话","Open a chat first").into(); return }
        self.prune_btw();
        let pending=std::mem::take(&mut self.chat.btw_draft);
        let key=self.chat.key;
        let bound=self.btw_bound==key;
        let log=self.btw_log();
        if let Some(s)=selection { log.selection=Some(self::selection(&s)); log.version+=1; }
        // 先前没发出的顺便问草稿移进 BTW 输入框，仍只会发往 BTW。
        if !pending.trim().is_empty() {
            if bound { let now=self.btw_edit.text(); self.btw_edit.replace(&chat::join_btw(&now,&pending)); }
            else { log.draft=chat::join_btw(&log.draft,&pending); }
        }
        match &mut self.drawer {
            Some(d) if d.owner==key=>d.show(drawer::Section::Btw),
            _=>{
                let relay=self.relay_details();
                let has=relay.is_some();
                let content=relay.unwrap_or_else(||drawer::Content { signature:String::new(),title:String::new(),history:History::default(),actions:Vec::new(),task_row:None });
                let mut d=drawer::Drawer::new(key,drawer::Section::Btw,content);
                d.relay=has;
                self.drawer=Some(d);
                self.motion.start(self.hwnd);
            }
        }
        self.sync_btw();
        if focus { self.btw_focus=true; }
    }

    /// Ctrl+B：BTW 分区开着就收起，否则打开并聚焦。
    pub(super) fn toggle_btw(&mut self) {
        if self.drawer.as_ref().is_some_and(|d|d.owner==self.chat.key && d.section==drawer::Section::Btw) { self.close_drawer(); }
        else { self.open_btw_panel(None,true); }
    }

    /// 发出一问。只经 BTW 自己的只读通道，主会话的状态、轮次、排队和历史都不变。
    pub(super) fn btw_ask(&mut self,question:String)->std::result::Result<(),String> {
        let question=question.trim().to_string();
        if question.is_empty() { return Err(crate::language::tr("先写下要问的内容","Write a question first").into()) }
        let subject=self.chat.subject.clone();
        let key=self.chat.key;
        let agent=self.chat.agent();
        let base=self.btw_base();
        let history=&mut self.reader.history;
        let log=self.btw.entry(key).or_insert_with(Log::new);
        log.configure(agent,&self.directory,base);
        #[cfg(not(test))]
        if log.settings.model.is_empty() || agent=="Codex" && log.settings.effort.is_empty() {
            return Err(crate::language::tr("请先选择模型和推理档位，问题已保留","Select a model and effort first. Question kept.").into())
        }
        log.ask(question,||snapshot(&subject,history))?;
        unsafe { SetTimer(Some(self.hwnd),TIMER,40,None); }
        self.sync_btw();
        Ok(())
    }

    /// BTW 输入框按 Enter。
    pub(super) fn btw_submit(&mut self) {
        let text=self.btw_edit.text();
        match self.btw_ask(text) {
            Ok(())=>{
                self.btw_edit.clear();
                self.info.clear();
                if !self.chat.temporary { workspace::restore::changed(); }
            }
            Err(e)=>self.info=e,
        }
    }

    /// 定时合并所有会话的 BTW 回答；都答完后停表。
    pub(super) fn btw_poll(&mut self)->bool {
        let mut changed=false;
        for log in self.btw.values_mut() { changed|=log.poll(); }
        if !self.btw.values().any(Log::busy) { unsafe { let _=KillTimer(Some(self.hwnd),TIMER); } }
        if changed { self.sync_btw(); }
        changed
    }

    /// 把一条 BTW 回答带回主对话草稿：追加到主输入框，不发送。
    pub(super) fn btw_bring_back(&mut self,index:usize) {
        let Some(answer)=self.btw.get(&self.chat.key).and_then(|l|l.exchanges.get(index)).filter(|e|e.state==State::Done).map(|e|e.answer.trim().to_string()) else { return };
        self.append_main_draft(&answer);
        self.info=crate::language::tr("已放进草稿","Added to the draft").into();
    }

    /// 追加到主输入框当前的主发送方式草稿。只改输入框文字，不发送、不动排队。
    pub(super) fn append_main_draft(&mut self,text:&str) {
        if self.chat.compose.btw { self.set_mode(if self.chat.redirect() { steer::Mode::Steer } else { steer::Mode::Later }); }
        let current=self.draft.text();
        let joined=if current.trim().is_empty() { text.to_string() } else { format!("{}\n\n{text}",current.trim_end()) };
        self.draft.replace(&joined);
        let end=joined.encode_utf16().count() as u32;
        self.draft.select(end,end);
        self.sync_draft_badge();
        workspace::restore::changed();
        self.draft.focus(false);
    }

    /// 正文选区右键菜单的三项。
    pub(super) fn text_action(&mut self,action:TextAction,text:String) {
        use crate::language::tr;
        match action {
            TextAction::Btw=>self.open_btw_panel(Some(text),true),
            TextAction::Copy=>self.info=if copy(self.hwnd,&text).is_ok() { tr("已复制","Copied") } else { tr("复制失败，请重试","Copy failed. Try again.") }.into(),
            TextAction::Quote=>{
                let quoted=text.lines().map(|l|format!("> {l}")).collect::<Vec<_>>().join("\n")+"\n";
                self.append_main_draft(&quoted);
                self.info=tr("已引用到草稿","Quoted into the draft").into();
            }
        }
    }

    /// 右键松开处若在正文且有选区，返回会话与选中文字。链接右键已先处理。
    pub(super) fn selection_at(&mut self,x:f32,y:f32)->Option<(u64,String)> {
        let h=self.size.1 as f32/self.scale;
        if !self.chat.active || self.chat.menu || !self.body_visible() || self.chat.tasks.open() { return None }
        if y<self.reader.header || y>=self.drawer_bottom(h) || !self.reader.has_selection() { return None }
        let _=x;
        let text=self.reader.selected();
        (!text.trim().is_empty()).then_some((self.chat.key,text))
    }

    /// 摆放 BTW 输入框：只在当前会话的抽屉停在 BTW 分区时显示。换会话时各自的 BTW 草稿互不串用。
    pub(super) fn place_btw(&mut self,dpi:u32,frame:Option<drawer::Frame>)->Result<()> {
        let shown=frame.filter(|_|self.drawer.as_ref().is_some_and(|d|d.owner==self.chat.key && d.section==drawer::Section::Btw));
        let Some(f)=shown else { self.btw_edit.hide(); return Ok(()) };
        let key=self.chat.key;
        if self.btw_bound!=key {
            let old=self.btw_edit.text();
            if let Some(log)=self.btw.get_mut(&self.btw_bound) { log.draft=old; }
            let text=self.btw.get(&key).map(|l|l.draft.clone()).unwrap_or_default();
            self.btw_edit.replace(&text);
            self.btw_bound=key;
        }
        let [x,y,w,h]=f.btw_input();
        self.btw_edit.place(dpi,x,y,w,h)?;
        if std::mem::take(&mut self.btw_focus) { self.btw_edit.focus(false); }
        Ok(())
    }

    /// 抽屉的 BTW 分区与记录同步。
    pub(super) fn sync_btw(&mut self) {
        let agent=self.chat.agent();
        let base=self.btw_base();
        let key=self.chat.key;
        let Some(d)=&mut self.drawer else { return };
        if d.owner!=key { return }
        let log=self.btw.entry(key).or_insert_with(Log::new);
        log.configure(agent,&self.directory,base);
        d.sync_btw(log);
    }
}

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum TextAction { Btw, Copy, Quote }

#[cfg(test)]
mod tests;
