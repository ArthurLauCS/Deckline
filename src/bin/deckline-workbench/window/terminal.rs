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
use session::{Input,Out,Output,State,Target};

pub(super) const OUTPUT:u32=WM_APP+196;
/// 程序声明一帧没画完后，最多等这么久就先显示。
const FRAME:usize=0x5241;
const PRESS:usize=0x5242;
/// CLI 面板四周留出的边，和标签行、底栏、旁边的聊天分得开。
const EDGE:f32=6.;
/// 左右和输入框、底栏按钮对齐。
const SIDE:f32=16.;
/// 切回聊天后，闲着的 CLI 再留这么多秒；停在后台标签里的留得久一些。
const KEEP:[u64;2]=[180,900];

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
    pub(super) fn in_use(&self)->bool { !self.viewing_chat || !self.idle() || self.background }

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
        let Some(t)=self.terminal.as_mut().filter(|t|t.viewing_chat && t.unseen && !t.busy()) else { return };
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
        // 工作台替用户叫它取结果、后台任务来的通知，都不是新的提问，原来的限制和派单次数照旧。
        let own=!question.starts_with(crate::ask::CALL) && question!=tr("后台任务有了结果","A background task finished");
        if let Some(t)=&mut self.terminal {
            t.asked=true;
            if own { (t.question,t.orders)=(question.into(),0); }
        }
        if own { self.set_subject(question); }
        if self.saved_title.is_empty() { self.saved_title=self.subject.clone(); }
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
        match now {
            State::Busy=>{
                self.started.get_or_insert_with(Instant::now);
                if was==State::Waiting { workspace::record(hwnd,self,Change::Resolved,"CLI"); }
            }
            State::Waiting=>workspace::record(hwnd,self,Change::Asking,self.cli_note()),
            State::Idle|State::Opening|State::Menu=>{
                self.started=None;
                if std::mem::take(&mut t.asked) {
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

    /// 正在做事：聊天在回答、有子代理，或 CLI 在回答。
    pub(super) fn working(&self)->bool { self.busy || self.agents>0 || self.terminal.as_ref().is_some_and(|t|t.busy()) }

    /// 有内容才重读，刚开又退出的空会话保持原样。
    fn read_again(&mut self) {
        self.cold|=match self.claude.as_mut().and_then(|s|s.project.as_mut()) {
            Some(p)=>{ let done=p.complete(); p.resume|=done; done }
            None=>!self.id.is_empty()
        };
    }

    /// 收掉放久了没用的 CLI，省内存。停在 CLI 画面的，回到这个标签时自动重开。
    pub(super) fn rest_cli(&mut self,now:Instant,shown:bool) {
        let active=self.active;
        let Some(t)=&mut self.terminal else { return };
        // 输入框里带着图片的不收：图片存不下来。
        if t.busy() || t.background || t.seen.image || active && shown && !t.viewing_chat { t.since=now; return }
        if !t.viewing_chat && active || now.saturating_duration_since(t.since).as_secs()<KEEP[!t.viewing_chat as usize] { return }
        self.cli_wait|=!t.viewing_chat;
        t.close();
    }
}

impl App {
    pub(super) fn cli_visible(&self)->bool { self.chat.active && !self.chat.menu && self.chat.shows_cli() }

    /// 用户从侧栏或提醒过来处理选择题：停在聊天那一面的，翻到 CLI。
    pub(super) fn show_waiting_cli(&mut self) {
        if self.chat.active && self.chat.terminal.as_ref().is_some_and(|t|t.viewing_chat && t.waiting()) { self.toggle_cli(); }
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
        let target=match Target::new(&self.chat,&self.directory) {
            Ok(t)=>t,Err(e)=>{ self.info=e; self.show_header_info(); return }
        };
        // 聊天这边先放手，两边不会同时写同一条会话。
        self.chat.sleep_if_idle();
        self.chat.client=None;
        let mut screen=Screen::new();
        let [_,_,w,h]=self.cli_area(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let _=screen.fit(&self.fonts,w,h);
        let size=screen.size();
        let (input,rx)=mpsc::sync_channel(256);
        let (tx,output)=mpsc::sync_channel(64);
        let out=Out { tx,hwnd:std::sync::Arc::new((self.hwnd.0 as isize).into()),key:std::sync::Arc::new(self.chat.key.into()),posted:Default::default() };
        let worker=out.clone();
        let team=self.chat.flow.map(|f|crate::ask::guide(f,self.chat.agent()));
        if thread::Builder::new().name("cli".into()).spawn(move ||{
            let result=target.run(size,rx,&worker,team);
            let _=worker.tx.send(Output::End(result));
            worker.wake();
        }).is_err() { self.info=tr("没有足够资源打开 CLI","Not enough resources to open the CLI").into(); return }
        self.chat.meter.close();
        self.files.close();
        workspace::remember_face(true);
        let draft=std::mem::take(&mut self.chat.cli_draft);
        self.chat.terminal=Some(Terminal { agent:self.chat.agent(),screen,input,output,out,state:State::Opening,viewing_chat:false,closing:false,unseen:false,since:Instant::now(),
            asking:false,ready:false,asked:false,background:false,warned:false,typed,sent:None,setup,then_remove:false,handled:false,
            pastes:Vec::new(),seen:Composed::default(),kept:None,refill:(!draft.is_empty()).then(||(draft,0,Instant::now())),question:String::new(),orders:0,called:String::new() });
        self.motion.change_page(self.hwnd);
        self.focus_input();
    }

    /// 等着做的事现在能做了就做：切到 CLI，或把刚才点了发送的草稿发出去。
    pub(super) fn cli_pending(&mut self)->bool {
        if self.renew_cli() { return true }
        self.chat.send_later=self.chat.send_later.filter(|&host|host==crate::bridge::host_pid());
        // 单屏时收在后面的那一栏先不开，露出来再开。
        let open=self.chat.cli_wait && !workspace::covered(self.hwnd);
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
        for t in std::iter::once(&mut self.chat).chain(&mut self.sessions.others).filter_map(|c|c.terminal.as_mut()) {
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
                Ok(Output::Asked(question))=>{ t.screen.note_questions(); c.cli_asked(hwnd,seen,&question); }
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
                    if active { self.type_command(); }
                    if waits { self.press_enter(); }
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
        let Some((question,orders))=self.find_key(key).and_then(|n|self.slot(n).terminal.as_ref()).map(|t|(t.question.clone(),t.orders)) else { crate::ask::fail(&id,"CLI 正在关闭，没有派出去"); return };
        let result=if orders>=crate::ask::LIMIT { Err("这次提问已经派了 4 次，没有再派。先把现有结果告诉用户，要不要继续由用户决定") } else { self.lead_order(key,order,&question) };
        match result {
            Ok(())=>if let Some(t)=self.find_key(key).and_then(|n|self.slot_mut(n).terminal.as_mut()) { t.orders+=1; },
            Err(reason)=>crate::ask::fail(&id,&format!("没有派出去：{reason}")),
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
            t.typed=Some(format!("{}{id}。请用 deckline 的 wait 工具取回答复，核对后给我完整的结果。",crate::ask::CALL));
            if active { self.type_command(); }
        }
        true
    }

    /// CLI 里用 /clear、/new 或 /resume 换了会话：页签跟着换过去，原来那条收进会话列表，两边各是各的记录。
    fn cli_moved(&mut self,key:u64,id:String,path:PathBuf,turns:session::Turns) {
        let Some(n)=self.find_key(key) else { return };
        // 派出去的活还没做完：页签不换，结果照样回到这里。原来那条另编一个号，收进会话列表。
        if self.slot(n).relay.live() {
            let dir=self.directory.clone();
            let fresh=self.next_number();
            let own=std::mem::replace(&mut self.slot_mut(n).number,fresh);
            let _=workspace::restore::catalog::remember(self,self.slot(n));
            let c=self.slot_mut(n);
            c.number=own;
            c.follow_id(&id,path,&dir);
            if let Some(t)=&mut c.terminal { t.screen.new_session(); t.unseen=true; }
            workspace::notify();
            return
        }
        let back=(n!=self.sessions.active).then_some(self.chat.key);
        if back.is_some() { self.select_slot_quietly(n); }
        let dir=self.directory.clone();
        // 栏里正忙着读别的记录，换不了页签：留在原页签里改跟新会话。
        if self.chat.key!=key || self.chat.loading || self.details.is_some() { self.slot_mut(n).follow_id(&id,path,&dir); return }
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
        if self.filled(self.slot(old)) {
            if self.remove_slot(old,false) { self.info=tr("CLI 换了新会话，原来的收进了会话列表","The CLI moved to another conversation. The previous one is in the chat list").into(); }
        } else { self.sessions.others.remove(n); }
        self.show_header_info();
        self.focus_input();
        if let Some(i)=back.and_then(|key|self.find_key(key)) { self.select_slot_quietly(i); }
        workspace::notify();
    }

    fn cli_ended(&mut self,key:u64,result:session::Checked<session::Turns>) {
        let hwnd=self.hwnd;
        let active=self.chat.key==key;
        let seen=active && workspace::reading(hwnd,&self.chat);
        let dir=self.directory.clone();
        let Some(c)=std::iter::once(&mut self.chat).chain(&mut self.sessions.others).find(|c|c.key==key) else { return };
        let Some(mut t)=c.terminal.take() else { return };
        // 答到一半就没了，不能当成答完。
        let cut=t.asked && t.busy() && !t.closing;
        // 用户自己退出的，输入框本来就清空了；工作台关的和意外断开的都把没发的字留下，下次打开放回去。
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
        if let Some(e)=&error && (cut || !seen) {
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
        if t.then_remove && let Some(n)=self.find_key(key) { self.close_slot(n); }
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
                // 用户自己动手了，不再替他输入。
                t.sent=None;
                t.screen.bottom();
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
                t.sent=None;
                t.screen.bottom();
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
        t.screen.bottom();
        t.paste(text);
        true
    }

    /// 文件拖进 CLI：把路径放进它的输入框，和系统终端一致。
    pub(super) fn give_cli_files(&mut self,files:&[PathBuf]) {
        let Some(t)=&mut self.chat.terminal else { return };
        let text=files.iter().map(|f|{ let s=f.to_string_lossy(); if s.contains(' ') { format!("\"{s}\" ") } else { format!("{s} ") } }).collect::<String>();
        t.screen.bottom();
        t.paste(&text);
    }

    fn paste_cli(&mut self) {
        let text=attachments::clipboard::terminal_text(self.hwnd);
        let Some(t)=&mut self.chat.terminal else { return };
        // 剪贴板里是图片时让 CLI 自己去取，Claude 用 Alt+V，另外两家用 Ctrl+V。
        t.sent=None;
        t.screen.bottom();
        match text { Some(s)=>t.paste(&s),None if t.agent=="Claude"=>t.send(b"\x1bv".to_vec()),None=>t.send(vec![22]) }
    }
}
