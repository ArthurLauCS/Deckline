//! 同一栏里的 CLI 视图。聊天和 CLI 是同一条会话的两种看法：切走时 CLI 留着不关，来回都是立刻到。
//! 聊天要接着写这条会话时，才把闲着的 CLI 收回来，两边不会同时写。
use super::*;
use crate::{claude::project::Project,gemini::Access,language::tr};
use workspace::Change;
use std::{sync::mpsc::SyncSender,thread,time::Duration};
mod pty;
mod screen;
mod session;
#[cfg(test)]
pub(super) mod tests;
use screen::{Composed,Screen};
use session::{Said,Input,Out,Output,State,Target,same_question};
pub(super) use session::kept;

pub(super) const OUTPUT:u32=WM_APP+196;
/// 程序声明一帧没画完后，最多等这么久就先显示。
const FRAME:usize=0x5241;
const PRESS:usize=0x5242;
/// CLI 面板四周留出的边，和标签行、底栏、旁边的聊天分得开。
const EDGE:f32=6.;
/// 左右和输入框、底栏按钮对齐。
const SIDE:f32=16.;
/// 派给队友 CLI 的一步，闲着这么多秒还没有动静就如实交回，不让主对话一直等。
const STUCK:u64=60;
/// 切回聊天后，闲着的 CLI 再留这么多秒；停在后台标签里的留得久一些。
const KEEP:[u64;2]=[180,900];
/// 后台任务来了结果时写的话，先中文后英文。它不是用户问的，认的时候两种都看。
const NOTICE:[&str;2]=["后台任务有了结果","A background task finished"];

pub(super) struct Terminal {
    agent:&'static str,
    screen:Screen,
    input:SyncSender<Input>,
    output:Receiver<Output>,
    out:Out,
    state:State,
    pub(super) viewing_chat:bool,
    closing:bool,
    /// CLI 里有聊天还没读到的新问答。
    unseen:bool,
    /// 画面停在一道选择题上，等用户选。Claude 自己会报，另外两家看画面。
    asking:bool,
    /// 打开后已经能输入过。在这之前停住的是信任目录之类的问题，要用户处理。
    ready:bool,
    /// 用户提过问题，还没答完。打开面板、清空会话之类不算。
    asked:bool,
    /// 答完了，但还有任务留在后台跑，收掉 CLI 会打断它们。
    background:bool,
    /// 提醒过收回会打断后台任务，再来一次就照做。
    warned:bool,
    /// 准备好以后替用户输入的命令。
    typed:Option<String>,
    /// 正在替用户输入的命令、看过几次、按没按过回车。
    sent:Option<(String,u8,bool)>,
    /// 打开时的协作方式和聊天里新选的型号，换过就要重开才生效。
    setup:Setup,
    /// 用户最近一次看着它或它最近一次在忙。
    since:Instant,
    /// 用户关了页签：先把会话交还给聊天存好，再关。
    pub(super) then_remove:bool,
    /// 已经在处理的按键，跟在后面的字符消息不再重复发送。
    handled:bool,
    /// 从工作台粘贴进去的原文。CLI 会把长的缩成一个占位，存草稿时要换回来。
    pastes:Vec<String>,
    /// 最近一次看到输入框时里面的字。菜单盖住输入框时就用它。
    seen:Composed,
    /// 要它关时输入框里还没发的字。
    kept:Option<String>,
    /// 重开以后要放回输入框的字、放过几次、上次放是什么时候。
    refill:Option<(String,u8,Instant)>,
    /// 用户最近一次在 CLI 里问的话，里面写的「只读」「只给谁」派单时照办。这次提问派过几次。
    question:String,
    orders:u8,
    /// 已经叫它去取过结果的任务，不重复叫。
    called:String,
    /// 工作台替主对话开的，或正拿来给主对话干活：不算用户自己在用。
    hired:bool,
    /// 放进任务书以后，用户又动过这个输入框。里面的字归他，不替他发，也不清掉。
    touched:bool,
    /// 关掉是为了马上按新的要求重开，里面还有一步等着做。
    again:bool,
    /// 这一次停下来等用户的编号，提醒和跳转靠它认出是不是同一次。
    asks:u64,
}

/// 工作台交给队友 CLI 的一份活：先放进输入框，看到真的在里面才按回车，答完由工作台交回主对话。
pub(super) struct Errand {
    text:String,
    /// 侧栏和提醒里显示的一句话。
    summary:String,
    /// 改文件前先记下现在的样子，记完才开工。
    before:Option<thread::JoinHandle<()>>,
    tries:u8,
    at:Instant,
    /// 上次看到输入框里的字，两次一样才算放稳了。
    seen:String,
    pressed:bool,
    taken:bool,
    said:Option<Said>,
    /// 从什么时候起闲着又没有动静。
    still:Instant,
    /// 做不成的原因，等着交回主对话。
    stuck:Option<&'static str>,
    /// 这一步的一次性凭据，第一次按回车前用掉，读回旧现场也不会再发一遍。
    pass:Option<String>,
}
impl Errand {
    /// CLI 里刚开始的这一问是不是这份活。用户动过输入框的，要看问的就是这份任务书。
    fn is(&self,question:&str,touched:bool)->bool {
        self.tries>0 && (same_question(question,&self.text) || self.pressed && !touched && !NOTICE.contains(&question))
    }
}

/// CLI 关掉以后留在那一面的最后画面和一句说明，不自动翻回聊天。
pub(super) struct Left { agent:&'static str,screen:Screen,note:String }

/// 把 CLI 缩成占位的长粘贴换回原文。换不回来的留着占位，不悄悄丢掉。
fn unfold(text:&str,pastes:&[String])->String {
    let (mut out,mut rest)=(String::new(),text);
    while let Some(at)=rest.find("[Pasted ") {
        let Some(end)=rest[at..].find(']').map(|n|at+n+1) else { break };
        let numbers=rest[at..end].split(|c:char|!c.is_ascii_digit()).filter_map(|n|n.parse::<usize>().ok()).collect::<Vec<_>>();
        // Claude、AGY 写第几份和多几行，Codex 只写多少个字。
        let fits=|s:&&String|{
            let (breaks,chars)=(s.matches('\n').count(),s.chars().count());
            if rest[at..end].contains("Content") { numbers.first()==Some(&chars) } else { match numbers.get(1) { Some(&n)=>n==breaks || n==breaks+1,None=>breaks==0 && chars>200 } }
        };
        out.push_str(&rest[..at]);
        match pastes.iter().rev().find(fits) { Some(s)=>out.push_str(s.trim_end_matches('\n')),None=>out.push_str(&rest[at..end]) }
        rest=&rest[end..];
    }
    out+rest
}

/// 框里装不下、只看得到后半截时，用粘贴的原文把前面接上。
fn whole(seen:&Composed,pastes:&[String])->String {
    let text=unfold(&seen.text,pastes);
    if !seen.part { return text }
    let first=text.lines().next().unwrap_or_default();
    pastes.iter().rev().find_map(|p|{
        let at=p.match_indices(first).map(|v|v.0).find(|&i|(i==0 || p.as_bytes()[i-1]==b'\n') && !first.is_empty() && text.starts_with(p[i..].trim_end_matches('\n')))?;
        Some(format!("{}{text}",&p[..at]))
    }).unwrap_or(text)
}

type Setup=(Option<crate::profile::Flow>,Option<crate::codex::usage::Settings>);

impl Terminal {
    fn send(&mut self,data:Vec<u8>) {
        if !data.is_empty() { let _=self.input.try_send(Input::Write(data)); }
    }

    /// 换了栏或换了页签，后台输出改送到新的地方。
    pub(super) fn rehost(&self,hwnd:HWND,key:u64) {
        use std::sync::atomic::Ordering::*;
        self.out.hwnd.store(hwnd.0 as isize,Relaxed);
        self.out.key.store(key,Relaxed);
        // 已经发往旧地方的那次通知可能落空，补一次。
        self.out.posted.store(false,Release);
        self.out.wake();
    }

    /// 用户自己往里输入。工作台不再替他敲，也不碰框里的字。
    fn by_hand(&mut self) {
        self.sent=None;
        self.touched=true;
        self.screen.bottom();
    }

    pub(super) fn find(&mut self,query:&str,step:i32) { self.screen.find(query,step); }
    pub(super) fn found(&self)->Option<(usize,usize)> { self.screen.found() }

    pub(super) fn close(&mut self) {
        if self.closing { return }
        self.kept=Some(self.draft());
        self.closing=true;
        let _=self.input.try_send(Input::Close);
    }

    /// 输入框里还没发的字，包括正要放回去的。
    pub(super) fn draft(&self)->String {
        if let Some(text)=&self.kept { return text.clone() }
        let now=whole(&self.seen,&self.pastes);
        match &self.refill { Some((text,tries,_)) if *tries==0 || now.is_empty()=>if now.is_empty() { text.clone() } else { format!("{text}\n{now}") },_=>now }
    }

    /// 画面变了，看一眼输入框。有变化才返回真。
    fn look(&mut self)->bool {
        let Some(mut now)=self.screen.composed().filter(|_|!self.closing) else { return false };
        // 工作台替用户敲的命令不算没发的字。
        if self.sent.as_ref().is_some_and(|s|s.0==now.text) { now=Composed::default(); }
        if now==self.seen { return false }
        if now==Composed::default() { self.pastes.clear(); }
        self.seen=now;
        true
    }

    fn paste(&mut self,text:&str) {
        if text.contains('\n') || text.chars().count()>200 { self.pastes.push(text.replace("\r\n","\n")); }
        let data=self.screen.paste(text);
        self.send(data);
    }

    /// 把没发的字放回输入框，不提交。返回还要不要过会儿再看一次。只有认得出输入框、里面又是空的才重放，不会放两遍。
    fn put_back(&mut self)->bool {
        if self.closing || self.state!=State::Idle || self.held() || self.typed.is_some() || self.sent.is_some() || !self.screen.takes_paste() { return false }
        let Some((text,tries,at))=&mut self.refill else { return false };
        // /status 之类的整页盖住了输入框，这时贴进去的字会被当成它的快捷键，等用户关掉再放回。
        if *tries==0 && self.screen.composed().is_none() { return true }
        if *tries>0 {
            if at.elapsed().as_millis()<900 { return true }
            let empty=self.screen.composed().is_some_and(|c|c==Composed::default());
            if !empty || self.agent=="Claude" || *tries>=6 { self.refill=None; return false }
        }
        *tries+=1;
        *at=Instant::now();
        let text=text.clone();
        self.paste(&text);
        true
    }

    /// 停在一道选择题或菜单上。
    fn held(&self)->bool { matches!(self.state,State::Waiting|State::Menu) || self.asking && self.state!=State::Opening }

    /// 用户自己打开的菜单不算等他确认，任务做到一半停下来的才算。
    fn now(&self)->State {
        if !self.held() || self.state==State::Waiting { self.state } else if self.asked || !self.ready { State::Waiting } else { State::Idle }
    }

    pub(super) fn busy(&self)->bool { matches!(self.now(),State::Busy|State::Waiting) }

    /// 停下来等用户选。
    pub(super) fn waiting(&self)->bool { self.now()==State::Waiting }

    /// 开着但没事做，可以接着输入，也可以收回。
    pub(super) fn idle(&self)->bool { !self.closing && !self.busy() }

    /// 用户正在里面做事，聊天这边先别动这条会话。
    pub(super) fn in_use(&self)->bool { !self.viewing_chat && !self.hired || !self.idle() || self.background }

    /// 关掉会打断正在做的事时，返回要告诉用户的话。
    pub(super) fn interrupts(&self)->Option<&'static str> {
        if self.waiting() { Some(tr("CLI 在等你确认，关闭会放弃这一步","The CLI needs your answer. Closing drops this step")) }
        else if self.background && !self.busy() { Some(tr("CLI 里还有后台任务，关闭会中断它们","The CLI still has background tasks. Closing stops them")) }
        else { None }
    }

    fn waiting_note(&self)->&'static str {
        match self.now() {
            State::Waiting=>tr("CLI 在等你确认","The CLI needs your answer"),
            _=>tr("CLI 正在回答","The CLI is working"),
        }
    }

    /// 切回聊天后底栏显示的话。闲着时没有要说的。
    pub(super) fn note(&self)->Option<&'static str> {
        if self.closing { Some(tr("正在从 CLI 接回…","Resuming from the CLI…")) }
        else if self.busy() { Some(self.waiting_note()) }
        else { self.background.then(||tr("CLI 还有后台任务","The CLI has background tasks")) }
    }

    /// 底栏中间放不下整句时用的。
    fn short(&self)->&'static str {
        match self.now() { State::Opening=>tr("打开中","Opening"),State::Busy=>tr("在答","Busy"),State::Waiting=>tr("等你","Waiting"),_=>tr("空闲","Ready") }
    }

    fn label(&self)->&'static str {
        match self.now() {
            State::Opening=>tr("正在打开…","Opening…"),
            State::Busy=>tr("正在回答","Working"),
            State::Waiting=>tr("等你确认","Needs you"),
            State::Idle|State::Menu if self.held()=>tr("菜单开着","Menu open"),
            State::Idle if self.background=>tr("可以输入 · 有后台任务","Ready · background tasks"),
            State::Idle|State::Menu=>tr("可以输入","Ready"),
        }
    }
}

/// CLI 关着时中间那张说明卡的位置。
fn left_card([x,y,w,h]:[f32;4],going:bool)->[f32;4] {
    let width=(w-40.).clamp(1.,460.);
    let height=if going { 40. } else { 64. };
    [x+(w-width)*0.5,y+((h-height)*0.5).max(0.),width,height]
}

/// 标签行上的两档开关：「聊天 | CLI」是同一条会话的两种看法，「单人 | 团队」是要不要带队友。
pub(super) fn draw_switch(p:&Paint,[l,y,width,height]:[f32;4],names:[&str;2],second:bool,tone:u32) {
    let half=width/2.;
    p.button(l,y,width,height,false);
    p.round(l+2.+second as u8 as f32*(half-1.),y+2.,half-3.,height-4.,4.,PAL.hover);
    for (i,name) in names.iter().enumerate() {
        p.paragraph(rect(l+i as f32*half,y,half,height),name,&p.fonts.action,if (i==1)==second { tone } else { PAL.muted });
    }
}

impl chat::Chat {
    /// 正看着聊天时，CLI 一答完就把新问答读进来。Gemini 的问答要关掉 CLI 才读得到。
    fn read_from_cli(&mut self) {
        // 主对话的活还没交回去，先不动它。
        let Some(t)=self.terminal.as_mut().filter(|t|t.viewing_chat && t.unseen && !t.busy() && self.errand.is_none()) else { return };
        if self.gemini.is_some() { t.close(); return }
        t.unseen=false;
        self.read_again();
    }

    fn cli_setup(&self)->Setup { (self.flow,self.meter.next.clone()) }

    /// 打开 CLI 用的型号和档位：聊天里在用的沿用，没有就用 CLI 自己的默认。
    pub(super) fn cli_settings(&self)->crate::codex::usage::Settings {
        if let Some(next)=&self.meter.next { return next.clone() }
        if let Some(s)=&self.claude { return s.settings.clone() }
        if self.gemini.is_some() || self.turn==0 { return Default::default() }
        self.meter.last.settings.clone()
    }

    /// 用户在 CLI 里提了问。里面的一轮和聊天里的一轮一样，记进侧栏、进度和提醒。`seen` 是用户正看着这条会话。
    fn cli_asked(&mut self,hwnd:HWND,seen:bool,question:&str) {
        let touched=self.terminal.as_ref().is_some_and(|t|t.touched);
        let errand=self.errand.as_mut().filter(|e|!e.taken).and_then(|e|{
            e.taken=e.is(question,touched);
            // 是用户自己问的别的事：等它答完，再把任务书放一遍。
            if !e.taken { (e.pressed,e.at)=(false,Instant::now()); }
            e.taken.then(||e.summary.clone())
        });
        if errand.is_some() { self.relay.accept(self.key,self.turn); }
        let question=errand.as_deref().unwrap_or(question);
        // 工作台替用户叫它取结果、后台任务来的通知，都不是新的提问，原来的限制和派单次数照旧。
        let own=!crate::ask::called(question) && !NOTICE.contains(&question);
        if let Some(t)=&mut self.terminal {
            t.asked=true;
            if own { (t.question,t.orders)=(question.into(),0); }
        }
        if own {
            self.set_subject(question);
            // 和在聊天里发消息一样，接着用的会话不再归档。
            if std::mem::take(&mut self.marks.archived) { workspace::restore::changed(); }
        }
        if self.saved_title.is_empty() { self.saved_title=self.subject.clone(); }
        // 问过话，Claude 那边就有了这条会话的记录：第一轮还没答完就退出，重开也接得上。
        if let Some(p)=self.claude.as_mut().and_then(|s|s.project.as_mut()) { p.resume=true; }
        self.started=Some(Instant::now());
        self.outcome=None;
        self.finished=None;
        if seen { self.unread=false; }
        workspace::record(hwnd,self,Change::Running,&self.subject);
        if self.terminal.as_ref().is_some_and(|t|t.waiting()) { workspace::record(hwnd,self,Change::Asking,self.cli_note()); }
        workspace::notify();
    }

    /// CLI 开始回答、停下来等确认或闲下来了。
    fn cli_changed(&mut self,hwnd:HWND,seen:bool,change:impl FnOnce(&mut Terminal)) {
        let Some(t)=&mut self.terminal else { return };
        let was=t.now();
        change(t);
        let now=t.now();
        if now==was { return }
        t.since=Instant::now();
        if now==State::Waiting { t.asks=next_key(); }
        // 替主对话做事时停下来的，主对话那边也要看得到。
        workspace::relay::sync_request(self);
        let Some(t)=&mut self.terminal else { return };
        match now {
            State::Busy=>{
                self.started.get_or_insert_with(Instant::now);
                if was==State::Waiting { workspace::record(hwnd,self,Change::Resolved,"CLI"); }
            }
            State::Waiting=>workspace::record(hwnd,self,Change::Asking,self.cli_note()),
            State::Idle|State::Opening|State::Menu=>{
                self.started=None;
                // 替主对话干活的，答完由 `errand_done` 交回去再记，不在这里报「已完成」。
                let given=self.errand.as_ref().is_some_and(|e|e.taken);
                if std::mem::take(&mut t.asked) && !given {
                    self.unread|=!seen;
                    workspace::record(hwnd,self,Change::Done,&self.subject);
                }
            }
        }
        workspace::notify();
    }

    /// 停在 CLI 那一面。CLI 正在重开或已经退出时也算，画面不自己翻回聊天。
    pub(super) fn shows_cli(&self)->bool { self.terminal.as_ref().map_or(self.cli_left.is_some(),|t|!t.viewing_chat) }

    /// CLI 输入框里还没发的字，关着时是上次留下的。
    pub(super) fn cli_unsent(&self)->String { self.terminal.as_ref().map_or_else(||self.cli_draft.clone(),|t|t.draft()) }

    /// 这条聊天改跟另一条会话。
    fn follow_id(&mut self,id:&str,path:PathBuf,dir:&std::path::Path) {
        if let Some(g)=&mut self.gemini { g.adopt(id,dir); }
        else if let Some(s)=&mut self.claude { if let Some(p)=s.project.as_mut().and_then(|p|Project::reopen(dir,id,p.access)) { s.project=Some(p); } }
        else { self.id=id.into(); self.path=path; }
    }

    /// 聊天这边要说的 CLI 情况，没有时为空。
    pub(super) fn cli_note(&self)->&'static str { self.terminal.as_ref().and_then(|t|t.note()).unwrap_or_default() }

    /// CLI 停下来等用户选的这一次。
    pub(super) fn cli_request(&self)->Option<(u64,&'static str)> { self.terminal.as_ref().filter(|t|t.waiting()).map(|t|(t.asks,tr("等你确认","Needs you"))) }

    /// 工作台自己的提问和修改审批画在聊天那一面，停在 CLI 的翻过来。
    pub(super) fn face_chat(&mut self) {
        match &mut self.terminal {
            Some(t) if !t.viewing_chat=>(t.viewing_chat,t.since)=(true,Instant::now()),
            Some(_)=>{}
            None=>{ self.cli_left=None; self.cli_wait=false; }
        }
        self.read_from_cli();
    }

    /// CLI 里正在做事，或停下来等用户。第一轮还没答完时，聊天这边什么都还没有，全靠它认出这不是空白标签。
    pub(super) fn cli_engaged(&self)->bool { self.terminal.as_ref().is_some_and(|t|t.asked || t.background || t.busy()) }

    /// 正在做事：聊天在回答、有子代理，或 CLI 在回答。
    pub(super) fn working(&self)->bool { self.busy || self.agents>0 || self.errand.is_some() || self.terminal.as_ref().is_some_and(|t|t.busy()) }

    /// 有内容才重读，刚开又退出的空会话保持原样。
    fn read_again(&mut self) {
        self.cold|=match self.claude.as_mut().and_then(|s|s.project.as_mut()) {
            Some(p)=>{ let done=p.complete(); p.resume|=done; done }
            None=>!self.id.is_empty()
        };
    }

    /// 这份活有结果了：答完、又真的闲下来，或者放不进去。没等到最后的答复时再等一阵，仍没有就按没答完交。
    fn errand_over(&self)->bool {
        let (Some(e),Some(t))=(&self.errand,&self.terminal) else { return false };
        e.stuck.is_some() || e.taken && t.now()==State::Idle && !t.held() && (e.said.is_some() || t.since.elapsed().as_secs()>=45)
    }

    /// 这份活不在 CLI 里等了：把它交出来，多放行的项目外文件当场收回。
    fn end_errand(&mut self)->Option<Errand> {
        let e=self.errand.take()?;
        if self.gemini.is_some() && let Some(t)=&self.terminal { let _=t.input.try_send(Input::Files(Vec::new())); }
        Some(e)
    }

    /// 把活放进 CLI 的输入框并发出去，返回多少毫秒后再来看一眼，零是不用再看。
    /// 三家刚打开的几秒会丢掉文字，长的会缩成一个占位。看到输入框里有字了才按回车，按过以后绝不再放第二遍。
    /// 放进去以后用户动过输入框，就由他自己发或清掉。闲着太久没有动静的如实交回。
    fn place_errand(&mut self)->u32 {
        let live=self.relay.live();
        let Some(e)=&mut self.errand else { return 0 };
        if e.taken || e.stuck.is_some() { return 1000 }
        let Some(t)=self.terminal.as_mut().filter(|t|!t.closing) else { return 350 };
        if e.before.as_ref().is_some_and(|b|!b.is_finished()) { return 150 }
        e.before=None;
        // 主对话已经取消这一步，还没放进去的就不放了。
        if !live && e.tries==0 { self.end_errand(); return 0 }
        if t.state==State::Opening && e.tries==0 && e.at.elapsed().as_secs()>=3*STUCK { e.stuck=Some(tr("它的 CLI 一直没打开，任务书没有放进去","Its CLI never finished opening, so the task was not sent")); return 350 }
        // 停在信任目录之类的问题上、开着菜单，或正在答用户自己问的，都等它闲下来。
        if t.state!=State::Idle || t.held() { e.still=Instant::now(); return 350 }
        let stuck=e.still.elapsed().as_secs()>=STUCK;
        let waited=e.at.elapsed().as_millis();
        // 正在替用户敲命令、放回草稿，或整页的面板盖着输入框，都等一等。
        let ready=t.typed.is_none() && t.sent.is_none() && t.refill.is_none() && t.screen.takes_paste();
        let Some(now)=t.screen.composed().filter(|_|ready) else {
            if stuck { e.stuck=Some(tr("认不出它 CLI 的输入框，任务书没能放进去。可以改成在聊天里做","Its CLI input box was not recognized, so the task was not sent. Switch teammates to Chat")); }
            return 350
        };
        let empty=now==Composed::default();
        if e.pressed {
            // 回车有时会被吞掉，还是那份任务书就再按一次。
            let ours=!empty && now.text==e.seen && !t.touched;
            if stuck {
                if ours { t.send(vec![0x15;8]); }
                e.stuck=Some(tr("任务书已经发给它，但一直没看到它开始做。请到它的 CLI 里看一眼","The task was sent but it never started. Check its CLI"));
            } else if ours && live && waited>=2000 { e.at=Instant::now(); t.send(b"\r".to_vec()); }
            return 700
        }
        if empty {
            // 刚刚还有字、现在没了：可能是用户自己发出去的，等一等看它有没有开始做，免得再放一遍。
            if !e.seen.is_empty() { e.seen.clear(); e.at=Instant::now(); return 700 }
            if e.tries>0 && waited<if t.touched { 6000 } else { 2500 } { return 350 }
            if !live { self.end_errand(); return 0 }
            if stuck { e.stuck=Some(tr("任务书一直放不进它 CLI 的输入框","The task could not be put into its CLI")); return 700 }
            e.tries=e.tries.saturating_add(1);
            e.at=Instant::now();
            t.touched=false;
            let text=std::mem::take(&mut e.text);
            t.paste(&text);
            e.text=text;
            return 700
        }
        let same=std::mem::replace(&mut e.seen,now.text.clone())==now.text;
        // 框里是用户自己写的，或他改过的任务书：等他发完或清掉。
        if e.tries==0 || t.touched {
            if !live { self.end_errand(); return 0 }
            if !same { e.still=Instant::now(); }
            else if stuck { e.stuck=Some(tr("它的 CLI 输入框里有没发的字，任务书没有替你发出去","Its CLI has unsent text, so the task was not sent")); }
            return 700
        }
        if !same || waited<700 { return 350 }
        if !live { t.send(vec![0x15;8]); self.end_errand(); return 0 }
        if let Some(tag)=e.pass.take() && crate::receipt::claim(&tag).is_err() {
            t.send(vec![0x15;8]);
            e.stuck=Some(tr("这一步已经派出过，或派单记录存不下来，没有重复发送","Step already submitted or record unavailable. Nothing resent"));
            return 700
        }
        e.pressed=true;
        (e.at,e.still)=(Instant::now(),Instant::now());
        t.send(b"\r".to_vec());
        700
    }

    /// CLI 里的 Git 确认弹窗靠这份登记找到是哪条会话。每一问重新登记，上一问拒绝过的不算到这一问头上。
    fn watch_git(&mut self,hwnd:HWND,dir:&std::path::Path) {
        if self.provider()!=Agent::Codex || self.access==Permission::Full { return }
        self.guard_label=None;
        let title=[&self.marks.name,&self.saved_title,&self.subject].into_iter().find(|s|!s.is_empty()).map_or("",|s|s.as_str());
        let title=format!("#{} · {}",self.number,title.chars().filter(|c|!c.is_control()).take(72).collect::<String>());
        if !self.id.is_empty() { self.guard_label=publish_guard("Codex",&self.id,&title,dir,workspace::main_frame(),hwnd); }
    }

    /// 收掉放久了没用的 CLI，省内存。停在 CLI 画面的，回到这个标签时自动重开。
    pub(super) fn rest_cli(&mut self,now:Instant,shown:bool) {
        let active=self.active;
        let Some(t)=&mut self.terminal else { return };
        // 输入框里带着图片的不收：图片存不下来。
        if self.errand.is_some() || t.busy() || t.background || t.seen.image || active && shown && !t.viewing_chat { t.since=now; return }
        if !t.viewing_chat && active || now.saturating_duration_since(t.since).as_secs()<KEEP[!t.viewing_chat as usize] { return }
        self.cli_wait|=!t.viewing_chat;
        t.close();
    }
}

impl App {
    pub(super) fn cli_visible(&self)->bool { self.chat.active && !self.chat.menu && self.chat.shows_cli() }

    /// 用户来到这条会话，CLI 正停着等他选：停在聊天那一面的，翻到 CLI。工作台自己的提问在聊天那一面，反过来翻。
    /// 不算用户自己切的，也不抢别处的光标。
    pub(super) fn show_waiting_cli(&mut self) {
        if !self.chat.active || self.chat.menu { return }
        if self.chat.tasks.pending().is_some() {
            if self.chat.shows_cli() { self.chat.face_chat(); self.motion.change_page(self.hwnd); }
            return
        }
        let Some(t)=self.chat.terminal.as_mut().filter(|t|t.viewing_chat && t.waiting()) else { return };
        t.viewing_chat=false;
        t.since=Instant::now();
        if self.sessions.search_open { self.hide_search(); }
        self.motion.change_page(self.hwnd);
        if unsafe { GetFocus() }==self.draft.hwnd { self.focus_input(); }
    }

    /// CLI 面板在窗口里的位置。
    fn cli_area(&self,w:f32,h:f32)->[f32;4] { let top=self.header_height()+EDGE; [SIDE,top,w-2.*SIDE,h-FOOT-EDGE-top] }

    /// 光标放到正在看的那一边：CLI 或输入框。
    pub(super) fn focus_input(&self) {
        if self.cli_visible() { unsafe { let _=SetFocus(Some(self.hwnd)); } } else { self.draft.focus(false); }
    }

    /// 在聊天和 CLI 之间切换。CLI 留着不关；聊天正在回答时先记下，这轮答完自动切过去，不打断。
    pub(super) fn toggle_cli(&mut self) {
        self.info.clear();
        workspace::changes::repaint();
        if self.sessions.search_open { self.hide_search(); }
        workspace::remember_face(!self.cli_visible());
        if self.chat.terminal.is_none() && self.chat.cli_left.take().is_some() {
            self.chat.cli_wait=false;
            self.motion.change_page(self.hwnd);
            self.focus_input();
            return
        }
        if let Some(t)=&mut self.chat.terminal {
            t.viewing_chat=!t.viewing_chat;
            t.since=Instant::now();
            if !t.viewing_chat {
                self.chat.cli_wait=t.closing;
                self.renew_cli();
                if !self.info.is_empty() { self.show_header_info(); }
            } else {
                if t.busy() { self.info=t.waiting_note().into(); }
                self.chat.read_from_cli();
                if !self.info.is_empty() { self.show_header_info(); }
            }
            self.focus_input();
            return
        }
        if self.chat.cli_wait { self.chat.cli_wait=false; return }
        self.open_cli(None);
    }

    /// 型号、权限或协作方式换过了：闲着就带着没发的字重开，新的才生效。正在答的等它答完，返回这次有没有动手。
    fn renew_cli(&mut self)->bool {
        if self.chat.errand.is_some() { return false }
        let setup=self.chat.cli_setup();
        let open=self.chat.meter.open();
        let Some(t)=self.chat.terminal.as_mut().filter(|t|!t.viewing_chat && !t.closing && t.setup!=setup) else { return false };
        if open || !t.idle() || t.state==State::Opening { return false }
        if t.background || t.seen.image {
            if !t.warned {
                t.warned=true;
                self.info=if t.background { tr("后台任务结束后生效","Applies once the background tasks end") }
                    else { tr("图片发出后生效","Applies after the image is sent") }.into();
                self.show_header_info();
            }
            return false
        }
        t.close();
        self.chat.cli_wait=true;
        true
    }

    /// CLI 里还有后台任务时先提醒一次，返回这次是不是只提醒。再做一次就照做。
    pub(super) fn warn_background(&mut self)->bool {
        let Some(t)=self.chat.terminal.as_mut().filter(|t|t.background && !t.warned && t.idle()) else { return false };
        t.warned=true;
        self.info=tr("CLI 里还有后台任务，再做一次会中断它们","The CLI still has background tasks. Do it again to stop them").into();
        self.show_header_info();
        true
    }

    /// 聊天要接着写这条会话：闲着的 CLI 当场收回，返回现在能不能写。正在回答的不打断。
    pub(super) fn reclaim_cli(&mut self)->bool {
        let free=self.release_cli();
        if free { self.chat.cli_left=None; }
        free
    }

    /// 同上，但 CLI 那一面留着最后的画面，马上还要重开时用。
    pub(super) fn release_cli(&mut self)->bool {
        if self.warn_background() { return false }
        let key=self.chat.key;
        let Some(t)=&mut self.chat.terminal else { return true };
        let idle=t.idle();
        if idle { t.close(); }
        let end=Instant::now()+Duration::from_millis(if idle { 800 } else { 0 });
        while let Some(t)=&self.chat.terminal {
            if Instant::now()>=end {
                self.info=t.note().unwrap_or_default().into();
                self.show_header_info();
                return false
            }
            thread::sleep(Duration::from_millis(3));
            self.cli_output(key);
        }
        true
    }

    /// 打开 CLI。`typed` 是要替用户输入的命令，CLI 准备好以后自动提交。
    pub(super) fn open_cli(&mut self,typed:Option<String>) {
        if self.chat.temporary || !self.chat.active || self.chat.disconnected {
            self.info=tr("这条会话不能用 CLI 打开，请换一条项目会话","Open a project chat to use the CLI.").into();
            self.show_header_info();
            return
        }
        // 已经开着：直接切过去，命令替用户输进去。
        let setup=self.chat.cli_setup();
        if let Some(t)=self.chat.terminal.as_mut().filter(|t|!t.closing) {
            if t.setup==setup || !t.idle() || t.background {
                // 正在答或停在选择题上时先记着，闲下来再输入。
                if typed.is_some() { t.typed=typed; }
                if t.viewing_chat { self.toggle_cli(); }
                self.type_command();
                return
            }
            t.close();
        }
        if !self.can_switch_permission() || self.chat.agents>0 || updates::replacing(self.chat.agent()).is_some() {
            self.chat.cli_wait=true;
            self.chat.cli_typed=typed;
            self.info=tr("这轮结束后切到 CLI，再点取消","Switching after this turn. Click again to cancel.").into();
            self.show_header_info();
            return
        }
        if let Err(e)=self.launch_cli(typed,None) { self.info=e; self.show_header_info(); return }
        self.chat.meter.close();
        self.files.close();
        workspace::remember_face(true);
        self.motion.change_page(self.hwnd);
        self.focus_input();
    }

    /// 把 CLI 开起来。`hire` 是替主对话开的，不当队长，也不动用户正看着的画面和光标。
    fn launch_cli(&mut self,typed:Option<String>,hire:Option<session::Hire>)->session::Checked<()> {
        let target=Target::new(&self.chat,&self.directory)?;
        let setup=self.chat.cli_setup();
        // 聊天这边先放手，两边不会同时写同一条会话。
        self.chat.sleep_if_idle();
        self.chat.client=None;
        self.chat.meter.cancel_inspection();
        let mut screen=Screen::new();
        let [_,_,w,h]=self.cli_area(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        // 收在后面、还没摆过的那一栏没有大小，先按平常的来，露出来再改。
        let (w,h)=if w<240. || h<160. { (900.,520.) } else { (w,h) };
        let _=screen.fit(&self.fonts,w,h);
        let size=screen.size();
        let (input,rx)=mpsc::sync_channel(256);
        let (tx,output)=mpsc::sync_channel(64);
        let out=Out { tx,hwnd:std::sync::Arc::new((self.hwnd.0 as isize).into()),key:std::sync::Arc::new(self.chat.key.into()),posted:Default::default() };
        let worker=out.clone();
        let team=self.chat.flow.filter(|_|hire.is_none()).map(|f|crate::ask::guide(f,self.chat.agent()));
        let hired=hire.is_some();
        #[cfg(test)]
        let staged=tests::stage(&worker,self.chat.key,rx);
        #[cfg(not(test))]
        let staged=Some(rx);
        if let Some(rx)=staged && thread::Builder::new().name("cli".into()).spawn(move ||{
            let result=target.run(size,rx,&worker,team,hire);
            let _=worker.tx.send(Output::End(result));
            worker.wake();
        }).is_err() { return Err(tr("没有足够资源打开 CLI","Not enough resources to open the CLI").into()) }
        self.chat.cli_left=None;
        self.chat.cli_wait=false;
        let draft=std::mem::take(&mut self.chat.cli_draft);
        self.chat.terminal=Some(Terminal { agent:self.chat.agent(),screen,input,output,out,state:State::Opening,viewing_chat:false,closing:false,unseen:false,since:Instant::now(),
            asking:false,ready:false,asked:false,background:false,warned:false,typed,sent:None,setup,then_remove:false,handled:false,
            pastes:Vec::new(),seen:Composed::default(),kept:None,refill:(!draft.is_empty()).then(||(draft,0,Instant::now())),question:String::new(),orders:0,called:String::new(),hired,touched:false,again:false,asks:0 });
        self.chat.watch_git(self.hwnd,&self.directory);
        Ok(())
    }

    /// 等着做的事现在能做了就做：切到 CLI，或把刚才点了发送的草稿发出去。
    pub(super) fn cli_pending(&mut self)->bool {
        if self.renew_cli() { return true }
        self.chat.send_later=self.chat.send_later.filter(|&host|host==crate::bridge::host_pid());
        // 别的项目里的、单屏时收在后面的那一栏先不开，露出来再开。
        // 队友栏的说明盖着的那条也不开，免得它在看不见的地方问要不要信任目录。
        let open=self.chat.cli_wait && workspace::displayed(self.hwnd) && !workspace::covered(self.hwnd) && !self.board();
        if !(open || self.chat.send_later.is_some()) || workspace::leaving() || !self.can_switch_permission() || updates::replacing(self.chat.agent()).is_some() { return false }
        if !open && self.first_problem().is_some() && self.chat.meter.waiting_models() { return false }
        if open {
            self.chat.cli_wait=false;
            self.chat.send_later=None;
            let typed=self.chat.cli_typed.take();
            self.info.clear();
            // 自动打开的不抢别处的光标。
            let back=unsafe { GetFocus() };
            self.open_cli(typed);
            if !back.is_invalid() && ![self.hwnd,self.draft.hwnd].contains(&back) { unsafe { let _=SetFocus(Some(back)); } }
        } else {
            self.chat.send_later=None;
            self.info.clear();
            unsafe { let _=PostMessageW(Some(self.hwnd),SUBMIT,WPARAM(0),LPARAM(0)); }
        }
        true
    }

    /// 命令等到真能输入时再替用户敲进去，免得被当成选择题的回答。
    fn type_command(&mut self) {
        let Some(t)=self.chat.terminal.as_mut().filter(|t|t.state==State::Idle && t.idle() && !t.held()) else { return };
        let Some(text)=t.typed.take() else { return };
        // 输入框里写了一半的先收起来，命令执行完再放回去。
        let half=whole(&t.seen,&t.pastes);
        let lines=half.lines().count();
        if !half.is_empty() && t.refill.is_none() { t.refill=Some((half,0,Instant::now())); }
        // 多行的一次只能清一行，多清几次。
        if lines>1 { let _=t.input.try_send(Input::Write(vec![0x15;lines*2])); }
        // Claude 说能输入就是真能输入，直接提交。
        if t.agent=="Claude" { let _=t.input.try_send(Input::Submit(text)); return }
        t.sent=Some((text,0,false));
        self.press_enter();
    }

    /// Codex 和 AGY 刚打开的几秒会丢掉文字，或收下文字不理回车。看到命令真的在输入框里才按回车，没有就清空重敲，最多看 40 次。
    fn press_enter(&mut self) {
        let mut wait=0;
        for c in std::iter::once(&mut self.chat).chain(&mut self.sessions.others) {
            wait=wait.max(c.place_errand());
            let Some(t)=c.terminal.as_mut() else { continue };
            if t.put_back() { wait=wait.max(350); }
            let held=t.held();
            let Some((text,tries,pressed))=&mut t.sent else { continue };
            // 中途冒出信任目录之类的问题，等用户答完再敲。
            if held && !*pressed { wait=wait.max(350); continue }
            let there=t.screen.typed_in(text);
            if *tries>=40 || *pressed && !there {
                t.sent=None;
                if t.refill.is_some() { wait=wait.max(350); }
                continue
            }
            *tries+=1;
            *pressed|=there;
            let _=t.input.try_send(Input::Write(if there { b"\r".to_vec() } else { format!("\x15{text}").into_bytes() }));
            wait=wait.max(if there { 700 } else { 350 });
        }
        if wait>0 { unsafe { SetTimer(Some(self.hwnd),PRESS,wait,None); } }
        self.collect_errands();
    }

    fn cli_output(&mut self,key:u64)->bool {
        let hwnd=self.hwnd;
        let active=self.chat.key==key;
        let seen=active && workspace::reading(hwnd,&self.chat);
        let Some(c)=std::iter::once(&mut self.chat).chain(&mut self.sessions.others).find(|c|c.key==key) else { return false };
        if let Some(t)=&c.terminal { t.out.posted.store(false,std::sync::atomic::Ordering::Release); }
        for _ in 0..48 {
            let Some(t)=&mut c.terminal else { return false };
            match t.output.try_recv() {
                Ok(Output::Bytes(data))=>{
                    let reply=t.screen.feed(&data);
                    t.send(reply.bytes);
                    if let Some(text)=reply.copy { let _=copy(hwnd,&text); }
                }
                Ok(Output::State(state))=>{ c.cli_changed(hwnd,seen,|t|t.state=state); c.read_from_cli(); }
                Ok(Output::Asked(question))=>{
                    t.screen.note_questions();
                    c.watch_git(hwnd,&self.directory);
                    c.cli_asked(hwnd,seen,&question);
                    workspace::restore::claim(&self.space,c.agent(),&workspace::restore::catalog::session_id(c));
                }
                Ok(Output::Said(said))=>{
                    let touched=t.touched;
                    // 答得很快的那轮可能没单独报开始。已经完整答完的，不被用户后来问的别的事盖掉。
                    if let Some(e)=c.errand.as_mut().filter(|e|e.taken && e.said.as_ref().is_none_or(|s|!s.whole) || !e.taken && e.is(&said.question,touched)) {
                        e.said=Some(said);
                        if !std::mem::replace(&mut e.taken,true) { c.relay.accept(c.key,c.turn); }
                    }
                }
                Ok(Output::Background(left))=>{ t.background=left; t.warned=false; workspace::notify(); }
                Ok(Output::Turn)=>{
                    t.unseen=true;
                    // 有了可读的记录，这条会话就能恢复，重启后也接得上。
                    if let Some(p)=c.claude.as_mut().and_then(|s|s.project.as_mut()) { p.resume|=p.complete(); }
                    c.read_from_cli();
                    workspace::restore::changed();
                }
                Ok(Output::Started(id,path))=>{
                    if let Some(g)=&mut c.gemini { g.adopt(&id,&self.directory); } else { c.id=id; c.path=path; }
                    c.watch_git(hwnd,&self.directory);
                    workspace::restore::changed();
                }
                Ok(Output::Order(order))=>{
                    let out=t.out.clone();
                    self.cli_order(key,order);
                    // 后面可能还有没处理的输出。
                    out.wake();
                    return active
                }
                Ok(Output::Moved(id,path,turns))=>{ self.cli_moved(key,id,path,turns); return active }
                Ok(Output::End(result))=>{ self.cli_ended(key,result); return active }
                Err(mpsc::TryRecvError::Empty)=>{
                    if t.screen.waiting_frame() { unsafe { SetTimer(Some(hwnd),FRAME,120,None); } }
                    if t.agent!="Claude" { let asking=t.screen.asks(); c.cli_changed(hwnd,seen,|t|t.asking=asking); }
                    let Some(t)=&mut c.terminal else { return false };
                    t.ready|=t.state==State::Idle && !t.asking;
                    if t.look() { workspace::restore::changed(); }
                    // 正在敲命令时由定时器控制快慢，每来一次输出就重敲会把次数很快用完。
                    let waits=t.sent.is_none() && t.refill.as_ref().is_some_and(|r|r.1==0);
                    let errand=c.errand.is_some();
                    if active { self.type_command(); }
                    if waits { self.press_enter(); }
                    if errand { self.collect_errands(); }
                    return active
                }
                Err(_)=>{ self.cli_ended(key,Err(tr("CLI 已断开，原聊天已保留","CLI disconnected. The chat is kept.").into())); return active }
            }
        }
        // 输出很多时分批画，中间让出键盘和鼠标。
        if let Some(t)=&c.terminal { t.out.wake(); }
        active
    }

    /// CLI 里的队长派单。派不成的原因也交回 CLI，由它告诉用户。
    fn cli_order(&mut self,key:u64,order:crate::ask::Order) {
        let id=order.id.clone();
        let Some((question,orders))=self.find_key(key).and_then(|n|self.slot(n).terminal.as_ref()).map(|t|(t.question.clone(),t.orders)) else { crate::ask::fail(&id,tr("CLI 正在关闭，没有派出去","Not sent. The CLI is closing")); return };
        let result=if orders>=crate::ask::LIMIT { Err(tr("这次提问已经派了 4 次，没有再派。先把现有结果告诉用户，要不要继续由用户决定","this question has already used its 4 dispatches. Give the user what you have and let them decide whether to go on")) } else { self.lead_order(key,order,&question) };
        match result {
            Ok(())=>if let Some(t)=self.find_key(key).and_then(|n|self.slot_mut(n).terminal.as_mut()) { t.orders+=1; },
            Err(reason)=>crate::ask::fail(&id,&format!("{}{reason}",tr("没有派出去：","Not sent: "))),
        }
    }

    /// 队友做完了、CLI 却没在等：等它闲下来、输入框也空着，替用户叫它去取。返回 CLI 还在不在。
    pub(super) fn call_lead(&mut self,key:u64,id:&str,due:bool)->bool {
        let Some(n)=self.find_key(key) else { return false };
        let active=n==self.sessions.active;
        let c=self.slot_mut(n);
        let Some(t)=c.terminal.as_mut().filter(|t|!t.closing) else { return c.cli_wait };
        if due && t.called!=id && t.state==State::Idle && t.idle() && !t.held() && t.typed.is_none() && t.sent.is_none() && t.refill.is_none() && t.seen==Composed::default() {
            t.called=id.into();
            t.typed=Some(crate::ask::call(id));
            if active { self.type_command(); }
        }
        true
    }

    /// CLI 里用 /clear、/new 或 /resume 换了会话：页签跟着换过去，原来那条收进会话列表，两边各是各的记录。
    fn cli_moved(&mut self,key:u64,id:String,path:PathBuf,turns:session::Turns) {
        let Some(n)=self.find_key(key) else { return };
        // 派出去的活还没做完，或这一栏正看着本地预览：页签不换，在原地改跟新会话。
        if self.slot(n).relay.live() || !self.chat.active { return self.follow_here(n,&id,path,turns) }
        let back=(n!=self.sessions.active).then_some(self.chat.key);
        let focus=unsafe { GetFocus() };
        if back.is_some() { self.select_slot_quietly(n); }
        let dir=self.directory.clone();
        if self.chat.key!=key { return self.follow_here(n,&id,path,turns) }
        if let Some(g)=&mut self.chat.gemini && !turns.is_empty() { g.import_cli(turns); self.reader=Reader::new(History::gemini(g,&dir)); }
        let (agent,access,number)=(self.chat.agent(),self.chat.access,self.chat.number);
        let (flow,next,settings)=(self.chat.flow,self.chat.meter.next.clone(),self.chat.cli_settings());
        let Some(mut t)=self.chat.terminal.take() else { return };
        t.screen.new_session();
        // 内容要等看聊天时再读，先记下还没读过。
        if t.unseen { self.chat.read_again(); }
        if !self.create_slot() { self.chat.follow_id(&id,path,&dir); self.chat.terminal=Some(t); return }
        match agent {
            "Claude"=>{
                let project=Project::reopen(&dir,&id,access);
                self.init_claude(project,History::claude_project(&dir,access));
                if let Some(s)=&mut self.chat.claude { s.settings=settings; }
            }
            "Gemini"=>{
                let mode=match access { Permission::Read=>Access::Read,Permission::Review=>Access::Review,Permission::Full=>Access::Full };
                self.init_gemini(crate::gemini::Session::with_access(mode));
            }
            _=>match access { Permission::Read=>self.fresh(false),Permission::Review=>self.review_thread(),Permission::Full=>self.full_thread() }
        }
        let c=&mut self.chat;
        c.follow_id(&id,path,&dir);
        (c.flow,c.meter.next,c.explicit)=(flow,next,true);
        // 新会话接替原来的位置和编号，标签不跳到最后。
        let fresh=std::mem::replace(&mut c.number,number);
        t.unseen=true;
        t.rehost(self.hwnd,c.key);
        c.terminal=Some(t);
        self.sessions.active=n;
        let old=n+1;
        self.slot_mut(old).number=fresh;
        workspace::restore::claim(&self.space,agent,&id);
        if self.filled(self.slot(old)) {
            // 没能收进列表的，关闭时已经写明还能怎么找回，不改口说收好了。
            if self.remove_slot(old,false) && self.sessions.recent.last().is_some_and(|r|r.listed.is_some()) {
                self.info=tr("CLI 换了新会话，原来的收进了会话列表","The CLI moved to another conversation. The previous one is in the chat list").into();
            }
        } else { self.sessions.others.remove(n); }
        self.show_header_info();
        if let Some(i)=back.and_then(|key|self.find_key(key)) {
            self.select_slot_quietly(i);
            // 用户正在别的会话里打字，换完还回去。
            if !focus.is_invalid() { unsafe { let _=SetFocus(Some(focus)); } }
        } else { self.focus_input(); }
        workspace::notify();
    }

    /// 页签不换，原地改跟新会话。原来那条另编一个号，先收进会话列表，两边各用各的正文文件。
    fn follow_here(&mut self,n:usize,id:&str,path:PathBuf,turns:session::Turns) {
        let dir=self.directory.clone();
        let fresh=self.next_number();
        let c=self.slot_mut(n);
        let own=std::mem::replace(&mut c.number,fresh);
        if let Some(g)=&mut c.gemini { g.import_cli(turns); }
        let kept=workspace::restore::catalog::remember(self,self.slot(n));
        let c=self.slot_mut(n);
        c.number=own;
        if !matches!(kept,Ok(Some(_))) {
            c.status=tr("CLI 换了新会话，原来的没能收进会话列表，可以在 CLI 里用 /resume 找回","The CLI moved to another conversation. The previous one could not be listed; find it with /resume").into();
        }
        c.closed_file.clear();
        c.local_id.clear();
        // Gemini 的问答就存在会话里，新会话从空的开始。
        if let Some(g)=&mut c.gemini { *g=crate::gemini::Session::with_access(g.access()); }
        c.follow_id(id,path,&dir);
        if let Some(t)=&mut c.terminal { t.screen.new_session(); t.unseen=true; }
        let (agent,active)=(c.agent(),n==self.sessions.active);
        if self.chat.gemini.is_some() && active && self.chat.active { self.reader=Reader::new(History::gemini(self.chat.gemini.as_ref().unwrap(),&dir)); }
        workspace::restore::claim(&self.space,agent,id);
        workspace::restore::changed();
        workspace::notify();
    }

    fn cli_ended(&mut self,key:u64,result:session::Checked<session::Turns>) {
        let hwnd=self.hwnd;
        let active=self.chat.key==key;
        let seen=active && workspace::reading(hwnd,&self.chat);
        let dir=self.directory.clone();
        let Some(c)=std::iter::once(&mut self.chat).chain(&mut self.sessions.others).find(|c|c.key==key) else { return };
        let Some(mut t)=c.terminal.take() else { return };
        // 工作台自己关掉要按新的要求重开的：活还没交出去，接着开。用户关的、意外断开的不重开。
        let reopen=t.again && !t.then_remove && !workspace::leaving() && c.errand.as_ref().is_some_and(|e|!e.pressed);
        // 答到一半就没了，不能当成答完。
        let cut=t.asked && t.busy() && !t.closing;
        // 用户自己退出的，输入框本来就清空了；工作台关的和意外断开的都把没发的字留下，下次打开放回去。
        // 框里还没发出去的任务书是工作台放的，不当成用户的草稿。
        if let Some(e)=c.errand.as_mut().filter(|e|e.tries>0 && !e.taken && !t.touched) { (e.tries,t.kept)=(0,Some(String::new())); e.seen.clear(); }
        c.cli_draft=match t.kept.take() { Some(text)=>text,None if cut || result.is_err()=>t.draft(),None=>String::new() };
        c.started=None;
        let mut error=None;
        match result {
            Err(e)=>{
                // CLI 自己打印的原因比笼统的提示有用，只取屏幕上最后一行有字的。
                let said=t.screen.text().lines().rev().map(str::trim).find(|l|l.chars().count()>3).map(|l|l.chars().take(120).collect::<String>());
                error=Some(said.map_or_else(||e.clone(),|s|format!("{e} · {s}")));
            }
            Ok(turns)=>if let Some(g)=&mut c.gemini {
                if !turns.is_empty() {
                    g.import_cli(turns);
                    let reader=Reader::new(History::gemini(g,&dir));
                    if active { self.reader=reader; } else { c.parked=reader; }
                }
            } else if t.unseen { c.read_again(); }
        }
        if cut && error.is_none() { error=Some(tr("CLI 在回答中途退出了","The CLI exited in the middle of an answer").into()); }
        // 不在眼前时出的错也要留下来，侧栏和提醒里看得到。
        let failure=error.clone();
        if let Some(e)=&error && (cut || !seen) && c.errand.is_none() {
            c.status=e.clone();
            c.subject=e.clone();
            c.outcome=Some(Change::Partial);
            workspace::record(hwnd,c,Change::Partial,e);
        }
        // 停在 CLI 那一面的就停在那里，写明怎么回事、怎么接着用。
        if !t.viewing_chat && !t.then_remove {
            let note=error.clone().unwrap_or_else(||tr("{n} CLI 已退出","{n} CLI closed").replace("{n}",t.agent));
            c.cli_left=Some(Left { agent:t.agent,screen:t.screen,note });
        }
        if active {
            self.info.clear();
            if let Some(e)=error && !self.cli_visible() { self.info=e; self.show_header_info(); }
        }
        workspace::restore::changed();
        workspace::notify();
        let why=if reopen { self.on_slot(key,|a|a.hire_cli()).and_then(|r|r.err()) } else { Some(failure.unwrap_or_else(||tr("CLI 已经退出","The CLI exited").into())) };
        if let Some(why)=why { self.errand_done(key,Some(why)); }
        if let Some(n)=self.find_key(key).filter(|&n|self.slot(n).terminal.is_none()) {
            let c=self.slot_mut(n);
            c.guard_label=None;
            c.sync_guard(hwnd);
            workspace::relay::sync_request(c);
        }
        if t.then_remove && let Some(n)=self.find_key(key) { self.close_slot(n); }
    }

    /// 临时把那条会话换到手上，做完换回去。用户正看着的画面和输入框不动。
    fn on_slot<R>(&mut self,key:u64,f:impl FnOnce(&mut Self)->R)->Option<R> {
        let n=self.find_key(key)?;
        let other=(n!=self.sessions.active).then(||n-usize::from(n>self.sessions.active));
        if let Some(i)=other { std::mem::swap(&mut self.chat,&mut self.sessions.others[i]); }
        let result=f(self);
        if let Some(i)=other { std::mem::swap(&mut self.chat,&mut self.sessions.others[i]); }
        Some(result)
    }

    fn hire_cli(&mut self)->session::Checked<()> {
        let files=self.chat.relay.files(self.chat.key);
        self.launch_cli(None,Some(session::Hire { files }))?;
        unsafe { SetTimer(Some(self.hwnd),PRESS,350,None); }
        Ok(())
    }

    /// 主对话派来的一步在 CLI 里做：没开就先开，任务书放进它的输入框发出去。轮次、接收和交回都和聊天里派活一样。
    /// 调用时这条会话已经换到手上。
    pub(super) fn send_errand(&mut self,text:String,summary:&str)->session::Checked<()> {
        if updates::replacing(self.chat.agent()).is_some() { return Err(tr("这一家正在更新，没有派出去","This client is updating. Nothing sent.").into()) }
        let (files,setup)=(self.chat.relay.files(self.chat.key),self.chat.cli_setup());
        let gemini=self.chat.gemini.is_some();
        match &mut self.chat.terminal {
            // 正在关，或型号换过了：关掉重开，这一步在新开的里面做。
            Some(t) if t.closing || t.setup!=setup=>{ t.again=true; t.close(); }
            Some(t)=>{
                // 活在 CLI 里做，停在聊天那一面的翻过来。
                (t.hired,t.viewing_chat,t.since)=(true,false,Instant::now());
                if gemini { let _=t.input.try_send(Input::Files(files)); }
            }
            None=>self.hire_cli()?,
        }
        let task=self.chat.relay.task().unwrap_or_default();
        let before=task.prepare(&self.directory,self.git).and_then(|f|thread::Builder::new().name("cli-before".into()).spawn(f).ok());
        let c=&mut self.chat;
        c.task=task;
        c.turn=next_key();
        c.last_reply=Some(String::new());
        c.earlier.clear();
        (c.complete,c.outcome,c.finished,c.failed_reason)=(false,None,None,None);
        c.tasks=Default::default();
        c.relay.remember_task(&mut c.tasks,summary);
        c.patch=Default::default();
        c.patch_seen=0;
        c.activity.set(workspace::restore::catalog::now());
        c.set_subject(summary);
        let now=Instant::now();
        c.errand=Some(Errand { text,summary:summary.into(),before,tries:0,at:now,seen:String::new(),pressed:false,taken:false,said:None,still:now,stuck:None,pass:c.relay.order_tag(c.key) });
        workspace::restore::changed();
        unsafe { SetTimer(Some(self.hwnd),PRESS,120,None); }
        Ok(())
    }

    /// 队友在 CLI 里答完、又真的闲下来了，把答复交回去。
    fn collect_errands(&mut self) {
        let done=(0..=self.sessions.others.len()).map(|i|self.slot(i)).filter(|c|c.errand_over()).map(|c|(c.key,c.errand.as_ref().and_then(|e|e.stuck))).collect::<Vec<_>>();
        for (key,why) in done { self.errand_done(key,why.map(str::to_owned)); }
    }

    /// 这份活有了结果：答完的交回主对话，中途断了的写明原因。`why` 是没做完的原因。
    fn errand_done(&mut self,key:u64,why:Option<String>) {
        self.on_slot(key,|a|{
            let Some(e)=a.chat.end_errand() else { return };
            let said=e.said.unwrap_or_default();
            // 答完以后才退出的，照样算答完。
            let done=said.whole;
            // 和聊天里一样记下这一家能不能用。接口报错只有短短一句，长的是没写完的答复。
            if done { crate::members::worked(a.chat.agent()); }
            else if said.last.chars().count()<300 { crate::members::failed(a.chat.agent(),&said.last); }
            let c=&mut a.chat;
            (c.last_reply,c.earlier,c.complete)=(Some(said.last),said.earlier,done);
            c.finished=Some(Instant::now());
            c.started=None;
            c.outcome=(!done).then_some(Change::Stopped);
            c.failed_reason=why.filter(|_|!done);
            let late=done && c.relay.late_member(c.key,c.turn);
            let result=workspace::relay::finish(a,done);
            let c=&mut a.chat;
            let held=matches!(result,Ok(true)) && c.relay.held(c.key).is_some();
            if !c.relay.live() { c.task.finish(); }
            let change=match result {
                Err(reason)=>{ c.status=workspace::relay::shown(reason).into(); c.subject=c.status.clone(); Change::Partial }
                Ok(true)=>Change::Session(if held { "已收到" } else { "已交接" }),
                Ok(false) if late=>Change::Session("迟到回复"),
                Ok(false)=>if done { Change::Done } else { Change::Stopped },
            };
            c.outcome=Some(change);
            workspace::record(a.hwnd,&a.chat,change,&a.chat.subject);
            // 停在聊天那一面的，这时才把新问答读进来。
            a.chat.read_from_cli();
        });
        workspace::restore::changed();
        workspace::notify();
    }

    /// 只画 CLI 那部分：标签行和底栏沿用聊天的位置，切换时不跳。
    pub(super) fn draw_cli(&mut self,p:&Paint,w:f32,h:f32)->Result<()> {
        let area=self.cli_area(w,h);
        let [x,top,width,height]=area;
        let focused=unsafe { GetFocus() }==self.hwnd;
        let fonts=self.fonts.clone();
        let tone=self.chat.provider().tone();
        let opening=self.chat.cli_wait;
        if self.chat.terminal.as_ref().is_some_and(|t|!t.screen.blank()) { self.chat.cli_left=None; }
        // 正在重开时接着显示原来的画面，不闪一下空白。
        if let Some(t)=&mut self.chat.terminal && let Some(size)=t.screen.fit(&fonts,width,height)? { let _=t.input.try_send(Input::Resize(size)); }
        if let Some(l)=&mut self.chat.cli_left {
            l.screen.fit(&fonts,width,height)?;
            p.round(x-1.,top-1.,width+2.,height+2.,8.,PAL.frame);
            p.round(x,top,width,height,7.,screen::BACK);
            l.screen.draw(p,area,false);
            p.veil(x,top,width,height,7.,screen::BACK,0.45);
            let going=opening || self.chat.terminal.is_some();
            let text=if going { tr("正在重开 {n} CLI…","Reopening the {n} CLI…").replace("{n}",l.agent) } else { l.note.clone() };
            let [bx,by,bw,bh]=left_card(area,going);
            p.bubble(bx,by,bw,bh,6.);
            p.line(bx+14.,by+8.,bw-28.,&text,&p.fonts.single_bold,PAL.text);
            if !going { p.line(bx+14.,by+32.,bw-28.,tr("重新打开 · Enter","Reopen · Enter"),&p.fonts.single,PAL.link); }
            self.cli_footer(p,w,h);
            return Ok(())
        }
        let Some(t)=&mut self.chat.terminal else { return Ok(()) };
        // 正在输入的面板用这家 AI 的颜色描边，没在输入的用普通边线。
        p.round(x-1.,top-1.,width+2.,height+2.,8.,if focused { tone } else { PAL.frame });
        p.round(x,top,width,height,7.,screen::BACK);
        t.screen.draw(p,area,focused);
        if t.state==State::Opening && t.screen.blank() {
            p.paragraph(rect(x,top,width,height),&tr("正在打开 {n} CLI…","Opening {n} CLI…").replace("{n}",t.agent),&p.fonts.caption,PAL.muted);
        }
        self.cli_footer(p,w,h);
        Ok(())
    }

    /// 和聊天同一条底栏：型号、权限、单人或团队、用量都在原来的位置，中间写 CLI 现在怎样。
    fn cli_footer(&self,p:&Paint,w:f32,h:f32) {
        let [x,_,width,_]=self.team_area(w,h);
        let short=w-meter::usage_width(w)-x-width-16.<118.;
        let (text,tone)=match &self.chat.terminal {
            _ if self.chat.cli_wait=>(tr("正在重开…","Reopening…").to_owned(),PAL.muted),
            None=>(tr("CLI 已关","CLI closed").into(),PAL.muted),
            // 忙着时换过型号之类的，写明什么时候生效。
            Some(t) if t.setup!=self.chat.cli_setup() && !t.idle()=>(tr("下一轮生效","Applies next turn").into(),PAL.link),
            Some(t)=>(if short { t.short().into() } else { t.label().into() },match t.now() { State::Busy=>PAL.link,State::Waiting=>PAL.gold,State::Idle|State::Menu=>PAL.pos,State::Opening=>PAL.muted }),
        };
        p.fill(0.,h-FOOT,w,FOOT,PAL.panel);
        p.fill(0.,h-FOOT,w,1.,PAL.line);
        self.meter_footer(p,w,h,&format!("● {text}"),tone);
    }

    /// CLI 关着时留在那一面的画面：能翻、能选字复制，回车或点提示重开。
    fn left_message(&mut self,msg:u32,wp:WPARAM,x:f32,y:f32,area:[f32;4])->Option<LRESULT> {
        let hwnd=self.hwnd;
        let redraw=||{ unsafe { let _=InvalidateRect(Some(hwnd),None,false); } Some(LRESULT(0)) };
        let ctrl=unsafe { GetKeyState(VK_CONTROL.0 as i32)<0 };
        let going=self.chat.cli_wait || self.chat.terminal.is_some();
        let l=self.chat.cli_left.as_mut()?;
        match msg {
            WM_KEYDOWN if ctrl && wp.0==0xc0=>{ self.toggle_cli(); redraw() }
            WM_KEYDOWN if wp.0==13 && !going=>{ self.open_cli(None); redraw() }
            WM_KEYDOWN if wp.0==9 && ctrl=>None,
            WM_CHAR if wp.0==3=>{ if let Some(text)=l.screen.take_selection() { self.copy_from_cli(&text); } redraw() }
            WM_KEYDOWN|WM_CHAR=>Some(LRESULT(0)),
            WM_LBUTTONDOWN if !going && tabs::inside(left_card(area,false),x,y)=>{ self.open_cli(None); redraw() }
            WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_LBUTTONUP|WM_MOUSEWHEEL|WM_MOUSEMOVE=>{
                if msg==WM_LBUTTONDOWN { unsafe { let _=SetFocus(Some(hwnd)); SetCapture(hwnd); } }
                if msg==WM_LBUTTONUP { unsafe { if GetCapture()==hwnd { let _=ReleaseCapture(); } } }
                let reply=l.screen.mouse(if msg==WM_LBUTTONDBLCLK { WM_LBUTTONDOWN } else { msg },x-area[0],y-area[1],area[2],area[3],(wp.0>>16) as i16 as i32);
                let moved=msg!=WM_MOUSEMOVE || l.screen.dragging();
                if let Some(text)=reply.copy { self.copy_from_cli(&text); }
                if moved { redraw() } else { Some(LRESULT(0)) }
            }
            WM_RBUTTONDOWN|WM_RBUTTONUP|WM_MBUTTONDOWN|WM_MBUTTONUP|SUBMIT|PASTE|COMMAND_KEY=>Some(LRESULT(0)),
            _=>None
        }
    }

    /// CLI 相关的窗口消息。处理了返回结果，其余交给聊天。
    pub(super) fn cli_message(&mut self,msg:u32,wp:WPARAM,lp:LPARAM)->Option<LRESULT> {
        let hwnd=self.hwnd;
        let redraw=||{ unsafe { let _=InvalidateRect(Some(hwnd),None,false); } Some(LRESULT(0)) };
        if msg==OUTPUT { return if self.cli_output(wp.0 as u64) | self.cli_pending() { redraw() } else { Some(LRESULT(0)) } }
        if msg==WM_TIMER && wp.0==PRESS {
            unsafe { let _=KillTimer(Some(hwnd),PRESS); }
            self.press_enter();
            return Some(LRESULT(0))
        }
        if msg==WM_TIMER && wp.0==FRAME {
            unsafe { let _=KillTimer(Some(hwnd),FRAME); }
            for t in std::iter::once(&mut self.chat).chain(&mut self.sessions.others).filter_map(|c|c.terminal.as_mut()).filter(|t|t.screen.waiting_frame()) {
                let reply=t.screen.end_frame();
                t.send(reply.bytes);
                if let Some(text)=reply.copy { let _=copy(hwnd,&text); }
            }
            return redraw()
        }
        if !self.cli_visible() { return None }
        let held=|k:VIRTUAL_KEY|unsafe { GetKeyState(k.0 as i32)<0 };
        let (ctrl,shift,alt)=(held(VK_CONTROL),held(VK_SHIFT),held(VK_MENU));
        let (w,h)=(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let header=self.header_height();
        let area=self.cli_area(w,h);
        let (mut x,mut y)=(lp.0 as i16 as f32/self.scale,(lp.0>>16) as i16 as f32/self.scale);
        let scale=self.scale;
        if msg==WM_MOUSEWHEEL {
            let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
            unsafe { let _=ScreenToClient(hwnd,&mut pt); }
            (x,y)=(pt.x as f32/scale,pt.y as f32/scale);
        }
        // 型号面板、菜单和提示开着时按键和鼠标先归它们，标签行和底栏一直归工作台。
        let over=self.chat.meter.open() || self.closing_panel.is_some() || self.commands_visible();
        let dragging=self.chat.terminal.as_ref().map(|t|&t.screen).or(self.chat.cli_left.as_ref().map(|l|&l.screen)).is_some_and(|s|s.dragging());
        let mouse=matches!(msg,WM_MOUSEWHEEL|WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_LBUTTONUP|WM_MBUTTONDOWN|WM_MBUTTONUP|WM_MOUSEMOVE|WM_RBUTTONDOWN|WM_RBUTTONUP);
        // 新的一次按下说明上一次早已松开。
        let fresh=matches!(msg,WM_LBUTTONDOWN|WM_MBUTTONDOWN|WM_RBUTTONDOWN);
        if over && (mouse && (fresh || !dragging) || matches!(msg,WM_KEYDOWN|WM_CHAR|WM_KILLFOCUS)) { return None }
        if mouse && (fresh || !dragging) && (y<header || y>=h-FOOT) {
            if fresh && let Some(t)=&mut self.chat.terminal { t.screen.release(); }
            if let Some(t)=self.chat.terminal.as_mut().filter(|t|t.screen.hot) { t.screen.hot=false; redraw(); }
            return if msg==WM_MBUTTONDOWN || msg==WM_MBUTTONUP || y>=h-FOOT && matches!(msg,WM_RBUTTONDOWN|WM_RBUTTONUP|WM_LBUTTONDBLCLK) { if y<header { None } else { Some(LRESULT(0)) } } else { None }
        }
        if self.chat.terminal.is_none() || self.chat.cli_left.is_some() {
            if let Some(result)=self.left_message(msg,wp,x,y,area) { return Some(result) }
            if self.chat.terminal.is_none() { return None }
        }
        let t=self.chat.terminal.as_mut()?;
        match msg {
            // 鼠标移出窗口，滚动条恢复细的。
            0x02a3 if t.screen.hot=>{ t.screen.hot=false; redraw(); None }
            WM_KEYDOWN|WM_SYSKEYDOWN=>{
                if ctrl && wp.0==0xc0 { t.handled=true; self.toggle_cli(); return redraw() }
                // 查找归工作台，和聊天同一个查找框。
                if ctrl && !alt && wp.0==0x46 || wp.0==0x72 { t.handled=true; self.show_search(); return redraw() }
                // 换标签归工作台。
                if ctrl && wp.0==9 { t.handled=true; return None }
                // Alt+F4、Alt+空格等仍归系统。
                if msg==WM_SYSKEYDOWN && matches!(wp.0,0x73|0x20) { return None }
                // 老习惯的复制粘贴键，和系统终端一致。
                if wp.0==45 && shift { t.handled=true; self.paste_cli(); return redraw() }
                if wp.0==45 && ctrl { t.handled=true; if let Some(text)=t.screen.take_selection() { self.copy_from_cli(&text); } return redraw() }
                let data=t.screen.key(wp.0,ctrl,shift,alt);
                t.handled=data.is_some();
                let data=data?;
                t.by_hand();
                t.send(data);
                redraw()
            }
            WM_CHAR|WM_SYSCHAR=>{
                if std::mem::take(&mut t.handled) { return Some(LRESULT(0)) }
                let c=wp.0 as u16;
                if c==3 && let Some(text)=t.screen.take_selection() { self.copy_from_cli(&text); return redraw() }
                if c==3 && shift { return Some(LRESULT(0)) }
                if c==22 { self.paste_cli(); return redraw() }
                let data=t.screen.typed(c,msg==WM_SYSCHAR);
                t.by_hand();
                t.send(data);
                redraw()
            }
            WM_IME_STARTCOMPOSITION=>{
                use windows::Win32::UI::Input::Ime::*;
                let (cx,cy)=t.screen.caret(area);
                unsafe {
                    let ime=ImmGetContext(hwnd);
                    let form=COMPOSITIONFORM { dwStyle:CFS_POINT,ptCurrentPos:POINT { x:(cx*scale) as i32,y:(cy*scale) as i32 },..Default::default() };
                    let _=ImmSetCompositionWindow(ime,&form);
                    let _=ImmReleaseContext(hwnd,ime);
                }
                None
            }
            WM_SETFOCUS|WM_KILLFOCUS=>{ redraw(); None }
            WM_CAPTURECHANGED|WM_CANCELMODE=>{ t.screen.release(); None }
            WM_MOUSEWHEEL|WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_LBUTTONUP|WM_MBUTTONDOWN|WM_MBUTTONUP|WM_MOUSEMOVE|WM_RBUTTONDOWN|WM_RBUTTONUP=>{
                if fresh { t.screen.release(); }
                if msg==WM_LBUTTONUP { unsafe { if GetCapture()==hwnd { let _=ReleaseCapture(); } } }
                let bar=t.screen.on_bar(x-area[0],y-area[1],area[2],area[3]);
                let hot=std::mem::replace(&mut t.screen.hot,bar)!=bar;
                if hot && bar {
                    let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:hwnd,..Default::default() };
                    unsafe { let _=TrackMouseEvent(&mut track); }
                }
                match msg {
                    WM_RBUTTONDOWN=>return Some(LRESULT(0)),
                    // 右键：选了字就复制，没选就粘贴，和系统终端一致。
                    WM_RBUTTONUP=>{
                        if let Some(text)=t.screen.take_selection() { self.copy_from_cli(&text); } else { self.paste_cli(); }
                        return redraw()
                    }
                    WM_LBUTTONDOWN|WM_LBUTTONDBLCLK=>unsafe { let _=SetFocus(Some(hwnd)); SetCapture(hwnd); },
                    // 面板外的一圈留给拖动边线用的光标。
                    WM_MOUSEMOVE if x>=area[0]=>unsafe { SetCursor(LoadCursorW(None,if bar { IDC_ARROW } else { IDC_IBEAM }).ok()); },
                    _=>{}
                }
                let kind=if msg==WM_LBUTTONDBLCLK { WM_LBUTTONDOWN } else { msg };
                let reply=t.screen.mouse(kind,x-area[0],y-area[1],area[2],area[3],(wp.0>>16) as i16 as i32);
                let moved=msg!=WM_MOUSEMOVE || t.screen.dragging() || hot;
                t.send(reply.bytes);
                if let Some(text)=reply.copy { self.copy_from_cli(&text); }
                if moved { redraw() } else { Some(LRESULT(0)) }
            }
            SUBMIT|PASTE|ADD|COMMAND_KEY=>Some(LRESULT(0)),
            _=>None
        }
    }

    /// 把 CLI 里选中的文字放进剪贴板，没放成才提示。
    fn copy_from_cli(&mut self,text:&str) {
        if copy(self.hwnd,text).is_ok() { return }
        self.info=tr("复制失败，请重试","Copy failed. Try again.").into();
        self.show_header_info();
    }

    /// 把一段文字放进 CLI 的输入框，不提交。CLI 还没准备好，或不认整段粘贴时返回假。
    pub(super) fn type_into_cli(&mut self,text:&str)->bool {
        let Some(t)=self.chat.terminal.as_mut().filter(|t|!t.closing && t.state!=State::Opening && t.screen.takes_paste()) else { return false };
        t.by_hand();
        t.paste(text);
        true
    }

    /// 文件拖进 CLI：把路径放进它的输入框，和系统终端一致。
    pub(super) fn give_cli_files(&mut self,files:&[PathBuf]) {
        let Some(t)=&mut self.chat.terminal else { return };
        let text=files.iter().map(|f|{ let s=f.to_string_lossy(); if s.contains(' ') { format!("\"{s}\" ") } else { format!("{s} ") } }).collect::<String>();
        t.by_hand();
        t.paste(&text);
    }

    fn paste_cli(&mut self) {
        let text=attachments::clipboard::terminal_text(self.hwnd);
        let Some(t)=&mut self.chat.terminal else { return };
        // 剪贴板里是图片时让 CLI 自己去取，Claude 用 Alt+V，另外两家用 Ctrl+V。
        t.by_hand();
        match text { Some(s)=>t.paste(&s),None if t.agent=="Claude"=>t.send(b"\x1bv".to_vec()),None=>t.send(vec![22]) }
    }
}
