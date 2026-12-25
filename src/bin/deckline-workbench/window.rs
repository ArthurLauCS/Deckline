//! 文件和 Codex 分别在后台运行。接收回复时合批更新，静置时停止轮询。
use crate::codex::Access as Permission;
#[cfg(test)]
use crate::codex::Client;
#[cfg(not(test))]
use crate::bridge::Client;
use crate::{gfx::{Gfx, Surface}, history::{self, History}, reader::Reader, style::*};
use std::{cell::RefCell, path::PathBuf, sync::mpsc::{self, Receiver}, time::Instant};
use windows::{core::{w, Result, PWSTR}, Win32::{
    Foundation::*, Graphics::{Direct2D::*, Gdi::*},
    System::{Com::*, DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{Controls::Dialogs::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
}};

/// 本栏是否独占所在窗口。按分栏器的真实布局判断，不按宽度比例猜：
/// 两栏合在一个窗口里并排时一律是双栏，左右对话分屏时每栏各占一个窗口才是单栏。
fn single_column(hwnd:HWND)->bool { workspace::single_column(hwnd) }

fn publish_guard(agent:&str,id:&str,title:&str,dir:&std::path::Path,main:HWND,pane:HWND)->Option<crate::guard::Session> {
    crate::guard::Session::publish(agent,id,title,dir,main.0 as isize,pane.0 as isize)
}

pub(crate) fn focus_guard(handle:isize)->bool {
    let hwnd=HWND(handle as _);
    unsafe {
        let mut name=[0;64];
        let n=GetClassNameW(hwnd,&mut name);
        if !name[..n as usize].iter().copied().eq("DecklineGitPrompt".encode_utf16()) { return false }
        let _=ShowWindow(hwnd,SW_RESTORE);
        // 后台进程不一定能取得键盘焦点。此时仍把已确认身份的弹窗放到最前并闪烁。
        let _=SetForegroundWindow(hwnd);
        let _=SetWindowPos(hwnd,Some(HWND_TOPMOST),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE|SWP_SHOWWINDOW);
        let _=FlashWindowEx(&FLASHWINFO { cbSize:size_of::<FLASHWINFO>() as u32,hwnd,dwFlags:FLASHW_ALL,uCount:4,dwTimeout:0 });
    }
    true
}

const LOADED: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
const DETAIL: u32 = WM_APP + 3;
const SUBMIT: u32 = WM_APP + 4;
const ATTACHED:u32=WM_APP+5;
const PASTE:u32=WM_APP+6;
const ADD:u32=WM_APP+7;
const SYNC_BLOCKS:u32=WM_APP+8;
const MEASURED:u32=WM_APP+9;
const BACKEND_READY:u32=WM_APP+10;

#[cfg(test)]
struct BackendWake {
    handle:usize,
    session:crate::protocol::SessionId,
}

#[cfg(test)]
impl crate::events::Wake for BackendWake {
    fn ready(&self,generation:usize) {
        unsafe {
            let _=PostMessageW(Some(HWND(self.handle as _)),BACKEND_READY,WPARAM(self.session as usize),LPARAM(generation as isize));
        }
    }
}

const CLAUDE_HISTORY:u32=WM_APP+11;
const REOPENED:u32=WM_APP+12;
const RELAY_MENU:u32=WM_APP+13;
const RECEIPT:u32=WM_APP+87;
const SKILLS:u32=WM_APP+14;
const COMMAND_KEY:u32=WM_APP+15;
const PERMISSIONS:u32=WM_APP+175;
/// 打开单人和团队的选择菜单。
const TEAM:u32=WM_APP+176;
const CHANGES:u32=WM_APP+16;
const COPY_DRAFT:u32=WM_APP+17;
/// 原生多行输入框被鼠标按下。父窗口据此收起覆盖式抽屉，输入框照常定位光标。
pub(super) const EDIT_PRESS:u32=WM_APP+18;
/// BTW 输入框按 Enter：只发给 BTW 的只读通道，与主输入框的 SUBMIT 分开。
const BTW_SUBMIT:u32=WM_APP+19;
const HEADER_INFO:usize=20;
const PRIME_MODELS:usize=184;
const PULSE:usize=87;
const NEW_NOTICE:u32=WM_APP+93;
mod commands;
mod composer;
mod steer;
mod links;
mod toolbar;
mod tabs;
mod agent_icon;
mod drawer;
mod btw;
const REPLAY: usize = 1;
const COMPOSER: f32 = 88.;

// 触控板会分多次发出半格滚动。只改列表起点，键盘选择由方向键单独管理。
#[derive(Default)]
struct ListWheel(i32);

impl ListWheel {
    fn scroll(&mut self,delta:i16,first:usize,count:usize,rows:usize)->usize {
        self.0-=delta as i32*3;
        let steps=self.0/120;
        self.0%=120;
        first.saturating_add_signed(steps as isize).min(count.saturating_sub(rows))
    }
}
mod motion;
mod working;
mod pulse;
mod start;
use crate::protocol::next_key;

enum Detail {
    Expand(usize,history::Output,Vec<history::Row>,bool),
    Copy(String),
}

fn copy_rows(rows: &[history::Row]) -> String {
    let mut result=String::new();
    for (n,row) in rows.iter().enumerate() {
        if n>0 && !row.continued { result.push_str("\r\n"); }
        result.push_str(&row.text);
    }
    result
}
pub(crate) mod attachments;
mod edit;
mod chat;
mod sessions;
mod tasks;
mod meter;
mod updates;
mod terminal;
mod team;
mod health;
mod resources;
mod workspace;
pub use workspace::run;
use workspace::{with_app,other_pane};
use std::rc::Rc;
#[cfg(test)]
mod tests;

// 鼠标只能执行上一帧实际展示的动作。任务恰好结束时，旧的“撤回”不能变成“发送”。
#[derive(Clone,Copy,PartialEq)]
struct ComposerState {
    session:u64,turn:u64,live:bool,menu:bool,running:bool,stopping:bool,queued:bool,swap:bool,
    question:Option<u64>,pending:bool,relay:bool,top:f32,
}

#[derive(Clone,Copy)]
enum Seek { Chat, Inputs, Panel, Question(u64,usize) }

struct App {
    card_stamp:std::cell::Cell<Option<workspace::relay::Stamp>>,
    /// 底部协作条固定按钮的实测字宽，按 (字体, 字号, 语言) 缓存。
    bar_cache:std::cell::Cell<Option<((usize,u32,bool),[f32;4])>>,
    drawer:Option<drawer::Drawer>,
    /// 各会话的 BTW 记录与 BTW 自己的输入框。
    btw:std::collections::HashMap<u64,btw::Log>,
    btw_edit:edit::Edit,
    /// BTW 输入框当前装的是哪个会话的草稿。
    btw_bound:u64,
    /// 下一帧把键盘焦点交给 BTW 输入框。
    btw_focus:bool,
    shown_request:std::cell::Cell<Option<u64>>,
    /// 本帧正文末尾是否完整画出了工作提示。为真时底部状态条不再重复同样的文案和第二份动效。
    work_shown:std::cell::Cell<bool>,
    /// 脉冲局部重绘的上一帧、失效区域与会动的位置。
    pulse:pulse::Pulse,
    /// 启动页上次按紧凑排版布局，点击与绘制共用。
    starter_compact:std::cell::Cell<bool>,
    commands:commands::Menu,
    painted:Option<ComposerState>,
    motion:motion::Motion,
    directory:PathBuf,
    /// 稳定工作区身份。主工作树与实际目录相同；通用对话是 `<根>\<general>` 虚拟路径，
    /// 与主工作树共用实际目录，但历史归属、关闭后命名和后台接回都按它区分。
    space:PathBuf,
    git:bool,
    hwnd: HWND,
    side: usize,
    chat: chat::Chat,
    sessions:sessions::Sessions,
    gfx: Rc<Gfx>,
    surface: Surface,
    buffer_width:u32,
    fonts: Rc<Fonts>,
    size: (u32,u32),
    scale: f32,
    reader: Reader,
    name: String,
    info: String,
    header_info:Option<(u64,String)>,
    search: edit::Edit,
    draft: edit::Edit,
    files: attachments::Attachments,
    answer: edit::Edit,
    replay: Option<std::vec::IntoIter<String>>,
    follow: bool,
    drop_hover:bool,
    selecting: bool,
    nav_drag:bool,
    link_press:Option<links::Press>,
    link_tip:Option<links::Item>,
    closing_panel:Option<(meter::Tab,usize,u64)>,
    seeking: Option<Seek>,
    loading: Option<Receiver<std::result::Result<(History,String),String>>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    details: Option<Receiver<std::result::Result<Detail,String>>>,
    reopening:Option<Receiver<Option<History>>>,
}

impl App {
    fn device() -> Result<Rc<Gfx>> {
        let d2d = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        Ok(Rc::new(Gfx::new(&d2d)?))
    }

    /// 换到新的绘图设备。图片和整帧缓存属于旧设备，下次绘制时再解码。
    fn revive(&mut self,gfx:&Rc<Gfx>,fonts:&Rc<Fonts>)->Result<()> {
        gfx.adopt(&mut self.gfx,&mut self.surface,self.hwnd)?;
        self.fonts=fonts.clone();
        (self.size,self.buffer_width)=((1,1),1);
        self.pulse=Default::default();
        self.reader.release_images();
        self.files.release_images();
        Ok(())
    }

    #[cfg(test)]
    fn new(hwnd: HWND) -> Result<Self> {
        let mut app=Self::pane(hwnd,0,Self::device()?,Rc::new(Fonts::new()?),crate::codex::workspace().unwrap())?;
        app.preview_example();
        Ok(app)
    }

    fn preview_example(&mut self) {
        self.reader=Reader::new(History::demo(120));
        self.name="排版示例 · 120 轮".into();
    }

    fn pane(hwnd:HWND,side:usize,gfx:Rc<Gfx>,fonts:Rc<Fonts>,directory:PathBuf) -> Result<Self> {
        let surface = gfx.pane_surface(hwnd)?;
        let draft=edit::Edit::new(hwnd,true)?;
        attachments::clipboard::hook(hwnd,draft.hwnd)?;
        // 草稿框的占位提示由 clipboard::hook 绘制，它会避开输入法组字。
        let search=edit::Edit::new(hwnd,false)?;
        search.hint("在对话中查找 · Ctrl+F","Find in chat · Ctrl+F");
        let answer=edit::Edit::new(hwnd,true)?;
        answer.hint("输入自定义回答 · Enter 确认","Type your own answer · Enter to confirm");
        let btw_edit=edit::Edit::new(hwnd,true)?;
        btw_edit.hint("顺便问 · Enter 发送 · Esc 收起","Ask BTW · Enter to send · Esc to close");
        Ok(Self {
            commands:Default::default(),motion:Default::default(),painted:None,shown_request:Default::default(),work_shown:Default::default(),pulse:Default::default(),starter_compact:Default::default(),card_stamp:Default::default(),bar_cache:Default::default(),drawer:None,
            btw:Default::default(),btw_edit,btw_bound:0,btw_focus:false,
            chat:chat::Chat::new(&directory),git:crate::projects::repository(&directory),space:directory.clone(),directory,sessions:Default::default(),
            hwnd, side, gfx, surface, fonts, size: (1,1), buffer_width:1, scale: 1.,
            reader:Reader::new(History::default()),name:String::new(),info:String::new(),header_info:None,
            search, draft, files:Default::default(), replay: None, follow: false,
            answer,
            drop_hover:false,selecting:false,nav_drag:false,link_press:None,link_tip:None,closing_panel:None,
            seeking:None,loading:None,details:None,reopening:None,cancel:Default::default(),
        })
    }

    // 鼠标抬起、系统取消和切换页面都要收尾。失去捕获后不释放其他窗口新接手的拖动。
    fn end_drag(&mut self,lost:bool)->bool {
        self.motion.release();
        let active=self.selecting || self.nav_drag || self.seeking.is_some() || self.chat.meter.dragging();
        if !active { return false }
        self.link_press=None;
        self.nav_drag=false;
        self.seeking=None;
        self.chat.meter.release();
        if std::mem::take(&mut self.selecting) {
            if let Some(r)=self.reading() { r.release_selection(); }
            unsafe { let _=KillTimer(Some(self.hwnd),93); }
        }
        unsafe { if !lost && GetCapture()==self.hwnd { let _=ReleaseCapture(); } }
        true
    }

    fn reading(&mut self) -> Option<&mut Reader> {
        if self.files.open() && self.files.reader.is_none() { return None }
        Some(self.files.panel(&mut self.chat.tasks).unwrap_or(&mut self.reader))
    }

    fn open(&mut self, hwnd: HWND, path: PathBuf) {
        self.switch(false);
        if self.chat.active { return }
        self.files.close();
        self.cancel.store(true,std::sync::atomic::Ordering::Relaxed);
        self.cancel = Default::default();
        let cancel = self.cancel.clone();
        let (tx,rx) = mpsc::channel();
        self.loading = Some(rx);
        self.info = crate::language::tr("正在读取本地记录…","Reading local history…").into();
        let handle = hwnd.0 as usize;
        std::thread::spawn(move || {
            let t = Instant::now();
            let result = history::read(&path,&cancel).map(|h| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                (h, format!("{name} · {} ms", t.elapsed().as_millis()))
            });
            if tx.send(result).is_ok() {
                unsafe { let _ = PostMessageW(Some(HWND(handle as _)), LOADED, WPARAM(0), LPARAM(0)); }
            }
        });
    }

    fn loaded(&mut self) {
        let Some(Ok(result)) = self.loading.as_ref().map(|r| r.try_recv()) else { return };
        self.loading = None;
        match result {
            Ok((h, name)) => {
                self.name = name;
                self.info.clear();
                self.end_drag(false);
                self.reader = Reader::new(h);
                self.details = None;
                self.search.clear();
                self.replay = None;
            }
            Err(e) => self.info = e,
        }
    }

    fn trial(&mut self, hwnd: HWND) {
        if self.replay.take().is_some() {
            unsafe { let _ = KillTimer(Some(hwnd),REPLAY); }
            self.info = crate::language::tr("已停止本地回放","Replay stopped").into();
            return
        }
        let (input,prompt)=match self.files.prepare(&self.draft.text()) {
            Ok(data)=>data,
            Err(e)=>{ self.info=e; self.draft.focus(false); return }
        };
        if self.loading.is_some() { self.info = crate::language::tr("记录打开后再试发","Wait for the history to open").into(); return }
        let mut chunks = Vec::new();
        for line in [
            "已收到本地试发的文字。这是预设回放，没有调用 AI。",
            "可以在回复生成时输入下一条，或者向上翻阅之前的对话。",
            "滚动到历史位置后，新内容继续追加。点击正文底部的向下箭头可以回到最新内容。",
            "这里还可以测试中文、English、数字 123 和表情 😀 混合输入。",
            "本次回放结束。试发内容仅在当前窗口保留，原始文件没有改变。",
        ] {
            let chars: Vec<_> = line.chars().collect();
            chunks.extend(chars.chunks(2).map(|part| part.iter().collect::<String>()));
            chunks.push("\n".into());
        }
        if unsafe { SetTimer(Some(hwnd),REPLAY,60,None) } == 0 {
            self.info = crate::language::tr("未能开始回放，请重试","Replay failed to start. Try again.").into();
            return
        }
        self.files=Default::default();
        self.reader.begin_with_images(&prompt,"本地回放 / 示例回复",input.images);
        self.replay = Some(chunks.into_iter());
        self.follow = true;
        self.info.clear();
        self.draft.clear();
        self.draft.focus(false);
    }

    fn adjustable(&self) -> bool {
        !self.chat.tasks.answering() && !self.chat.menu
    }

    fn controls_state(&self,top:f32) -> ComposerState {
        ComposerState { session:self.chat.key,turn:self.chat.turn,live:self.chat.active,menu:self.chat.menu,
            running:if self.chat.active { self.chat.busy } else { self.replay.is_some() },
            stopping:self.chat.stopping,queued:self.chat.queued(),swap:self.chat.can_swap(),
            question:self.chat.tasks.current_key(),pending:self.chat.tasks.pending().is_some(),
            relay:self.chat.relay.live(),top }
    }

    fn composer(&self,h:f32) -> f32 {
        // CLI 自带输入框，下面直接就是底栏。
        if self.cli_visible() { return 0. }
        if !self.adjustable() { return COMPOSER }
        let preferred=workspace::splitter::height(self.side,h);
        if self.chat.tasks.pending().is_some() || !unsafe { IsWindowVisible(self.draft.hwnd).as_bool() } { return preferred }
        let lines=unsafe { SendMessageW(self.draft.hwnd,0xba,None,None).0 };
        preferred.max((37.+lines.clamp(1,8) as f32*(self.fonts.metrics.body+6.)).min(h*0.4))
    }

    fn shows_reply(&self)->bool {
        self.chat.active && !self.chat.shows_cli() && !self.chat.cold && !self.chat.loading && !self.chat.menu && !self.chat.meter.open()
            && !self.chat.tasks.open() && !self.files.open() && !self.reader.overlay_open()
    }

    /// 视口是否真的到了新内容。有未读起点时要看到起点这一行，
    /// 用户正在上翻读旧内容时为否，新回复不会被误判为已读；没有起点时正文一显示即算看到。
    pub(super) fn sees_unread(&self)->bool {
        let rows=self.reader.history.rows.len();
        match self.chat.unread_from {
            Some(r) if r<rows=>self.reader.last_seen_row().is_some_and(|last|last>=r),
            _=>true,
        }
    }

    /// 把这条会话记为已读。返回是否刚记为已读。
    /// 有未读起点时，要用户真正滚到底部看完最新内容才算；刚定位到第一条未读
    /// 时不清，用户往上翻仍能看到「回到未读」；显式离开时另由 leave_unread 处理。
    /// 没有起点时以实际看到正文为准，正文一显示即算。
    pub(super) fn acknowledge(&mut self)->bool {
        // 接回后台任务、正文还在重放或未读起点尚未放回时不判断，免得先清标记、后放起点。
        if self.chat.replaying || self.chat.pending_unread.is_some() { return false }
        // 跟随到底的阅读器在用户离开期间已滚过第一条未读：
        // 先定位到第一条未读，不把末屏当作看过。
        if self.shows_reply() && self.skipped_unread() { self.revisit(); return false }
        let start=self.chat.unread_from.is_some_and(|r|r<self.reader.history.rows.len());
        // CLI 画面停在最新处，看到就算读过。
        if !self.chat.unread || !self.cli_visible() && (!self.shows_reply() || start && !self.reader.sees_end()) { return false }
        self.chat.unread=false;
        self.chat.unread_seen=false;
        workspace::seen(self.chat.key);
        true
    }

    /// 回到有新回复的会话。离开前停在末尾的
    /// 从第一条未读接着看；离开前上翻过的保持原处，由顶部「回到未读」带回。这里只定位，不清未读。
    pub(super) fn revisit(&mut self) {
        if !self.follow { return }
        let Some(row)=self.unread_start() else { return };
        self.reader.jump(row);
        self.follow=false;
    }

    /// 第一条未读所在行。已标为未读，或长回复仍在生成、用户离开期间已记下起点时都算。
    pub(super) fn unread_start(&self)->Option<usize> {
        if !self.chat.unread && !self.chat.busy { return None }
        self.chat.unread_from.filter(|&r|r<self.reader.history.rows.len())
    }

    /// 用户没看到第一条未读，阅读器却因跟随到底已经越过它。
    fn skipped_unread(&self)->bool {
        if !self.follow || self.chat.unread_seen { return false }
        self.unread_start().is_some_and(|r|self.reader.passed(r))
    }

    /// 接回后台任务的会话，等 Host 重放完正文再放回保存的阅读位置与未读起点，不被重放拉到底。
    pub(super) fn settle_replayed(&mut self) {
        let c=&mut self.chat;
        if c.replaying || c.cold || c.loading { return }
        if c.position.is_none() && c.pending_unread.is_none() { return }
        if workspace::restore::settle(c,&mut self.reader) { self.follow=false; }
    }

    /// 用户正在看的位置在第一条未读之上，顶部显示「回到未读」。
    pub(super) fn unread_hint(&self)->bool {
        self.unread_start().is_some() && self.shows_reply() && !self.sees_unread()
    }

    /// 点「回到未读」：跳到第一条未读。看完到底或离开时才记为已读。
    pub(super) fn back_to_unread(&mut self)->bool {
        let Some(row)=self.chat.unread_from.filter(|&r|r<self.reader.history.rows.len()) else { return false };
        self.reader.jump(row);
        self.follow=false;
        self.chat.unread_seen=true;
        workspace::restore::changed();
        true
    }

    /// 记下未读起点。用户还没看过这条会话时不猜。
    pub(super) fn mark_unread_start(&mut self) {
        if self.chat.unread_from.is_some() || self.chat.seen_rows==0 { return }
        let rows=if self.chat.active { self.reader.history.rows.len() } else { self.chat.parked.history.rows.len() };
        if self.chat.seen_rows<rows { self.chat.unread_from=Some(self.chat.seen_rows); }
    }

    /// 记下真实看到的位置。生成中的末行还会继续变长，不算看完，
    /// 新回复的第一段即使续写在这一行里也会落在未读分割线之后。
    /// 长段落只露出开头时，这一行后面的内容不算看过。
    fn note_seen(&mut self) {
        let rows=self.reader.history.rows.len();
        let Some(last)=self.reader.last_seen_row() else { return };
        let seen=if self.chat.busy { (last+1).min(rows.saturating_sub(1)) } else { last+1 };
        let seen=if self.reader.last_row_whole() { seen } else { seen.min(last) };
        self.chat.seen_rows=self.chat.seen_rows.min(rows).max(seen);
        // 第一条未读这一行真的出现在视口里：之后用户显式离开即算读过。跟随到底时只看到末屏，不算看过起点。
        if self.chat.unread_from.is_some_and(|r|self.reader.shows_row(r)) { self.chat.unread_seen=true; }
    }

    fn draw(&mut self, hwnd: HWND) -> Result<()> {
        self.reader.set_image_window(hwnd);
        self.reopen_if_needed();
        self.settle_replayed();
        workspace::relay::release_archived(self);
        self.prime_settings();
        // 只有真实在看时才记录读到哪一行；视口到了新内容才算已读。未读分割线随会话画出。
        let reading=self.shows_reply() && workspace::reading(hwnd,&self.chat) && !self.chat.replaying && self.chat.pending_unread.is_none();
        let scrolling=self.reader.scrolling();
        if workspace::reading(hwnd,&self.chat) { workspace::looked(hwnd,self.chat.key); if self.cli_visible() { self.acknowledge(); } }
        // 滚动事件刚改变位置，可见行还是上一帧的。等排版完成后再判断未读。
        if reading && !scrolling {
            self.acknowledge();
            self.note_seen();
        }
        self.reader.unread_row=self.chat.unread_from;
        self.reader.unread_hint=self.unread_hint();
        if !self.chat.menu && !self.reader.refresh.is_empty() { self.refresh_detail(hwnd); }
        let mut rc = RECT::default();
        unsafe { GetClientRect(hwnd,&mut rc)?; }
        if rc.right <= 0 || rc.bottom <= 0 { return Ok(()) }
        let size = (rc.right as u32,rc.bottom as u32);
        let swap = self.surface.swap.clone();
        // 只在拖动时给两栏保留一点横向余量。窗口负责裁剪，正文始终按实际宽度排版。
        let dragging=workspace::splitter::active(workspace::splitter::Handle::Middle) || workspace::splitter::active(workspace::splitter::Handle::Sidebar);
        let width=if dragging && size.0<=self.buffer_width { self.buffer_width }
            else if dragging { size.0.next_multiple_of(128) } else { size.0 };
        if (self.buffer_width,self.size.1)!=(width,size.1) {
            self.gfx.resize(&swap,width,size.1)?;
            self.buffer_width=width;
        }
        self.size=size;
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(1) as f32;
        self.scale = dpi/96.;
        let (w,h)=(size.0 as f32/self.scale,size.1 as f32/self.scale);
        if self.board() || self.cli_visible() {
            let focus=unsafe { GetFocus() };
            for e in [&mut self.draft,&mut self.answer] { e.hide(); }
            if [self.draft.hwnd,self.answer.hwnd].contains(&focus) { unsafe { let _=SetFocus(Some(hwnd)); } }
            self.place_header(w,dpi as u32)?;
            self.place_btw(dpi as u32,None)?;
            // 只有标签图标换了一格时，只重画那几个图标，不带着整个画面重画。
            let mut dirty=self.pulse.take(size,self.buffer_width,self.scale,dragging);
            (self.pulse.areas,self.pulse.seconds)=Default::default();
            self.gfx.bind(&swap,dpi)?;
            let (gfx,fonts)=(self.gfx.clone(),self.fonts.clone());
            let batch=if dirty.is_some() { gfx.begin_dirty(&self.pulse.frame)? } else { None };
            let partial=batch.is_some();
            if !partial { unsafe { gfx.dc.BeginDraw(); gfx.dc.Clear(Some(&color(PAL.bg))); } }
            let p=Paint { gfx:&gfx,fonts:&fonts,press:self.motion.depth() };
            if partial { p.fill(0.,0.,w,h,PAL.bg); }
            #[cfg(test)]
            if partial { self.pulse.partial_frames+=1; }
            let result=if self.board() { self.draw_board(&p,w,h); Ok(()) } else { self.draw_cli(&p,w,h) };
            self.toolbar(&p,w);
            if !self.board() {
                self.draw_find(&p,w);
                if self.chat.meter.open() || self.closing_panel.is_some() { self.draw_meter(&p,w,h); }
            }
            if self.board() || self.motion.hovered().is_none_or(|a|a[1]>=self.header_height()) { self.motion.paint_hover(&p); } else { self.motion.paint_press(&p); }
            if !self.board() { self.draw_commands(&p,w,h); }
            if !self.draw_header_info(&p,w) { self.control_tip(&p,w,h); self.tab_tip(&p,w); }
            workspace::drag::draw(&p,self,w,h);
            let ended=if let (Some(batch),Some((clip,_)))=(batch,&dirty) { gfx.end_dirty(batch,clip) } else { unsafe { gfx.dc.EndDraw(None,None) } };
            let keep=ended.is_ok() && result.is_ok() && self.sessions.beat.get().is_some();
            if !keep { self.pulse.frame=None; }
            ended?;
            result?;
            if keep { gfx.keep_frame(&mut self.pulse.frame)?; }
            return match &mut dirty { Some((_,rects)) if partial=>gfx.present_dirty(&swap,rects),_=>gfx.present(&swap) }
        }
        self.reader.nav_preference=workspace::questions(self.side).or(self.reader.nav_preference);
        let left=self.input_left(w);
        self.place_header(w,dpi as u32)?;
        // 集中确认条展开时正文让出同样高度，说明与按钮不压在正文上。
        self.reader.header=self.header_height()+self.pending_height();
        if self.chat.active && !self.chat.menu && !self.chat.stopping && !self.files.open() && !self.chat.meter.open()
            && !commands::composing(self.draft.hwnd) && !commands::composing(unsafe { GetFocus() }) {
            self.chat.tasks.present_question(&self.answer);
        }
        let strip=self.file_bar();
        let bar=self.task_bar()+strip;
        let composer=self.composer(h);
        let question=self.chat.tasks.fit_question(&self.fonts,w,h)?;
        let answering=self.chat.tasks.answering();
        let input=self.input_layout(w,h-composer-FOOT);
        if answering {
            self.draft.hide();
            self.chat.tasks.input(&mut self.answer,dpi as u32,w,h-composer-FOOT)?;
        } else {
            self.answer.hide();
            self.draft.place(dpi as u32,left+28.,h-composer-FOOT+19.,(w-left-input.width-66.).max(60.),composer-37.)?;
        }
        if self.chat.menu { self.scroll_sessions(h,0); }
        self.gfx.bind(&swap,dpi)?;
        let (gfx,fonts)=(self.gfx.clone(),self.fonts.clone());
        let dc = &gfx.dc;
        let reveal=if self.chat.meter.open() { 0. } else { self.motion.page_offset() };
        // 脉冲触发的这一帧只重画会动的位置，其余沿用上一帧。
        let mut dirty=self.pulse.take(size,self.buffer_width,self.scale,dragging || reveal>0.);
        let batch=if dirty.is_some() { gfx.begin_dirty(&self.pulse.frame)? } else { None };
        let partial=batch.is_some();
        if !partial { unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.bg))); } }
        let p = Paint { gfx:&gfx,fonts:&fonts,press:self.motion.depth() };
        if partial { p.fill(0.,0.,w,h,PAL.bg); }
        #[cfg(test)]
        if partial { self.pulse.partial_frames+=1; }
        let mut areas=vec![[0.,0.,w,tabs::TOP]];
        if reveal>0. {
            unsafe { dc.SetTransform(&windows_numerics::Matrix3x2::translation(0.,(12.*reveal).round())); }
        }
        self.work_shown.set(false);
        let work=self.work_now(Instant::now());
        self.reader.set_work(if work.is_some() { working::ROW } else { 0. });
        let result = if self.chat.menu {
            self.sessions(&p,w,h);
            Ok(())
        } else if self.files.open() {
            self.files.draw(&p,w,h-composer-bar)
        } else if let Some(reader)=self.chat.tasks.reader() {
            reader.draw_rows(&p,w,h-composer-bar)
        } else if question>0. {
            self.reader.single=single_column(self.hwnd);
            self.reader.draw(&p,w,h-composer-bar-question)
                .and_then(|_|self.chat.tasks.draw_question(&p,w,h-composer-bar-FOOT-question,question))
        } else if let Some(bounds)=self.starter(w,h) {
            self.draw_starter(&p,bounds);
            Ok(())
        } else {
            workspace::relay::apply_retags(self);
            self.sync_drawer();
            attachments::clipboard::talking(self.draft.hwnd,self.speaking());
            // 有回执的会话：协作记录、成员状态、语言或主题没变时沿用上次的映射，不再每帧遍历收集。
            let view=(!self.reader.receipts.is_empty() || !self.reader.relay_actions.is_empty())
                .then(||(self.chat.relay.display_key(),self.reader.receipts.len(),self.reader.relay_actions.len()));
            if view!=self.reader.view_key {
                self.reader.receipt_states=if self.reader.receipts.is_empty() { Default::default() } else { self.chat.relay.receipt_states(&self.reader.receipts) };
                self.reader.action_states=if self.reader.relay_actions.is_empty() { Default::default() } else { self.chat.relay.action_states(&self.reader.relay_actions) };
                self.reader.view_key=view;
            }
            let drawer=self.drawer_frame(w,h-composer-FOOT-bar-self.feedback_height());
            let docked=drawer.filter(|f|f.docked).map_or(w,|f|f.x);
            self.reader.single=single_column(self.hwnd);
            let result=self.reader.draw(&p,docked,h-composer-bar-self.feedback_height());
            // 记录长的要读一会儿，中间写明在读，不是空的。
            if (self.chat.loading || self.chat.cold && !self.chat.disconnected) && self.reader.history.rows.is_empty() {
                let top=self.header_height();
                p.paragraph(rect(0.,top,docked,(h-composer-bar-top).max(0.)),crate::language::tr("正在读取记录…","Loading the chat…"),&fonts.caption,PAL.muted);
            }
            if result.is_ok() && self.chat.active && let Some(work)=&work && let Some((x,y,width))=self.reader.work_line() {
                // 覆盖式抽屉压住工作行时，只按露出的宽度排字；露出不足一条简写时视为看不见，由状态条接管。
                let width=working::visible_width(x,y,width,drawer);
                if width>=working::MIN_VISIBLE {
                    self.draw_work(&p,work,x,y,width);
                    self.work_shown.set(true);
                    areas.push([x,y,width,working::ROW]);
                }
            }
            result
        };
        if reveal>0. {
            unsafe { dc.SetTransform(&windows_numerics::Matrix3x2::identity()); }
            p.veil(0.,self.header_height(),w,h-self.header_height()-composer-FOOT,0.,PAL.bg,0.62*reveal);
        }
        if result.is_ok() && !self.files.open() && !self.chat.menu && (!self.chat.tasks.open() || self.chat.tasks.inline()) && !self.chat.meter.open() {
            self.follow=self.reader.following();
            if reading && scrolling {
                self.note_seen();
                // 手动滚到最新内容与按 End 相同。生成期间下次离开应从新的阅读位置记录未读。
                if self.follow && self.unread_start().is_some() {
                    if self.chat.busy { self.chat.unread_from=None; self.chat.unread_seen=false; }
                    else { self.chat.unread_seen=true; }
                }
                self.acknowledge();
            }
        }
        let f = &fonts;
        let focus=unsafe { GetFocus() };
        let live=self.chat.active;
        let pending=if self.chat.stopping { None } else { self.chat.tasks.pending() };
        let searching=focus==self.search.hwnd;
        self.toolbar(&p,w);
        // 即使抽屉排版或原生输入框定位失败，也要结束这一帧并恢复绘制目标。
        let result=result.and_then(|_|{
            let frame=self.drawer_frame(w,h-composer-FOOT-bar-self.feedback_height());
            if let Some(view)=&frame && let Some(d)=&mut self.drawer {
                d.draw(&p,view,self.motion.hovered())?;
                if d.sliding() { self.motion.start(hwnd); }
            }
            self.place_btw(dpi as u32,frame)
        });
        self.draw_pending(&p,w);
        let y = h-composer-FOOT;
        if self.feedback_height()>0. {
            self.draw_card(&p,w,y-bar-toolbar::FEEDBACK);
            self.status_line(&p,w,y-bar-toolbar::FEEDBACK);
            areas.push([0.,y-bar-self.feedback_height(),w,self.feedback_height()]);
        }
        if bar>strip {
            self.chat.tasks.bar(&p,y-bar,w);
        }
        if strip>0. { self.files.bar(&p,y-strip,w,hwnd); }
        p.fill(0.,y,w,composer,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        if self.adjustable() {
            let tone=if workspace::splitter::active(workspace::splitter::Handle::Input(self.side)) { PAL.link } else { PAL.track };
            // 手柄画在分隔线下方，不切入上方的协作或排队文字。
            p.round(w*0.5-18.,y+2.,36.,3.,1.5,tone);
        }
        if answering {
            self.chat.tasks.controls(&p,w,y,&input);
        } else {
            if left>0. && !live { p.line(16.,y+14.,left-20.,crate::language::tr("本地试发","Offline preview"),&f.single_bold,PAL.muted); }
            p.field(left+16.,y+9.,w-left-input.width-42.,composer-18.,focus==self.draft.hwnd);
            if focus==self.draft.hwnd { self.motion.focus(&p,left+24.,y+composer-10.,w-left-input.width-58.); }
            self.draw_input(&p,&input);
        }
        p.fill(0.,h-FOOT,w,FOOT,PAL.panel);
        p.fill(0.,h-FOOT,w,1.,PAL.line);
        let his = &self.reader.history;
        let stats=offline_stats(his.questions.len(),his.operations,his.calls,his.paired);
        let live_status=if self.feedback_height()>0. { String::new() } else { pending.unwrap_or_else(||self.chat.display_status()).to_owned() };
        let reading=self.files.panel(&mut self.chat.tasks).unwrap_or(&mut self.reader);
        let tip = if reading.history.cache_error { crate::language::tr("正文缓存读取失败，请重新打开记录","Cached text failed to load. Reopen the chat.").into() } else if reading.searching() { crate::language::tr("正在搜索…","Searching…").into() } else if !self.info.is_empty() { self.info.clone() } else if reading.history.invalid > 0 { format!("{} {}",crate::language::tr("已跳过损坏记录","Skipped damaged lines:"),reading.history.invalid) }
            else if searching { String::new() }
            else if live { live_status }
            else if self.replay.is_some() { if self.follow { crate::language::tr("正在回放示例回复","Replaying sample reply").into() } else { crate::language::tr("后台回放中","Replaying in background").into() } }
            else { String::new() };
        let color=if reading.history.invalid==0 { PAL.muted } else { PAL.neg };
        if self.chat.menu {
            p.line(16.,h-28.,w-32.,&tip,&f.single,color);
        } else if !live && !self.info.is_empty() && w<900. {
            p.line(16.,h-28.,w-32.,&self.info,&f.single,PAL.text);
        } else if live {
            let tip=self.chat.terminal.as_ref().and_then(|t|t.note()).unwrap_or(&tip);
            self.meter_footer(&p,w,h,tip,color);
            // 运行中底栏的计时按秒变化，记为会动的位置，跨秒时只重画这一条。
            if self.chat.busy { areas.push([0.,h-FOOT,w,FOOT]); }
        } else if w<590. {
            p.line(16.,h-28.,w-32.,if self.replay.is_some() || searching || reading.searching() { &tip } else { &stats },&f.single,color);
        } else {
            p.line(16.,h-28.,278.,&stats,&f.single,PAL.muted);
            p.line(292.,h-28.,w-304.,&tip,&f.single,color);
        }
        self.draw_find(&p,w);
        if self.chat.meter.open() || self.closing_panel.is_some() { self.draw_meter(&p,w,h); }
        if self.body_visible() && let Some(item)=&self.link_tip {
            item.draw_tip(&p,w,h-FOOT-composer-bar-5.);
        }
        self.draft.scroll_mark(&p);
        self.answer.scroll_mark(&p);
        // 顶栏的标签和按钮自己画悬停底色，这里只补按压，避免两层悬停叠影。
        if self.motion.hovered().is_some_and(|a|a[1]<self.header_height()) { self.motion.paint_press(&p); } else { self.motion.paint_hover(&p); }
        self.draw_commands(&p,w,h);
        if self.drop_hover {
            p.fill(0.,0.,w,3.,PAL.link);
            p.fill(0.,h-3.,w,3.,PAL.link);
            p.fill(0.,0.,3.,h,PAL.link);
            p.fill(w-3.,0.,3.,h,PAL.link);
            p.bubble(w*0.5-112.,HEADER+12.,224.,38.,6.);
            p.paragraph(rect(w*0.5-112.,HEADER+12.,224.,38.),crate::language::tr("松开添加附件","Drop to attach"),&self.fonts.caption,PAL.link);
        }
        if !self.draw_header_info(&p,w) {
            self.control_tip(&p,w,h);
            self.tab_tip(&p,w);
        }
        workspace::drag::draw(&p,self,w,h);
        let ended=if let (Some(batch),Some((clip,_)))=(batch,&dirty) { gfx.end_dirty(batch,clip) }
            else { unsafe { dc.EndDraw(None,None) } };
        let keep=ended.is_ok() && result.is_ok() && self.keeps_frame();
        if !keep { self.pulse.frame=None; }
        ended?;
        result?;
        if keep { self.gfx.keep_frame(&mut self.pulse.frame)?; }
        areas.extend(self.reader.live.iter().copied());
        // 第一块是标签行，只随动效相位变化；其余位置都带按秒变化的文字。
        self.pulse.seconds=areas[1..].to_vec();
        self.pulse.areas=areas;
        match &mut dirty { Some((_,rects)) if partial=>self.gfx.present_dirty(&swap,rects)?, _=>self.gfx.present(&swap)? }
        self.painted=Some(self.controls_state(y));
        Ok(())
    }

    fn read_detail(&mut self, hwnd: HWND, index: usize, copying: bool, refresh: bool) {
        // 流式中的派单折叠块只在需要原文时同步一次。
        self.reader.history.flush_protocol();
        let Some(output) = self.reader.history.outputs.get(&index).cloned() else {
            let text=copy_rows(self.reader.history.rows[index].details.as_deref().unwrap_or_default());
            self.info=if copy(hwnd,&text).is_ok() { crate::language::tr("已复制操作和输出","Copied action and output") } else { crate::language::tr("复制失败，请重试","Copy failed. Try again.") }.into();
            return
        };
        if copying && let Some(text)=output.original() {
            self.info=if copy(hwnd,text).is_ok() { crate::language::tr("已复制提问原文","Copied original prompt") } else { crate::language::tr("复制失败，请重试","Copy failed. Try again.") }.into();
            return
        }
        let (tx,rx) = mpsc::channel();
        self.details = Some(rx);
        if !refresh { self.info = if output.original().is_some() { crate::language::tr("正在展开原文…","Expanding original…") } else { crate::language::tr("正在读取工具输出…","Reading tool output…") }.into(); }
        let handle = hwnd.0 as usize;
        std::thread::spawn(move || {
            let detail = output.load().map(|rows| if copying { Detail::Copy(copy_rows(&rows)) } else { Detail::Expand(index,output,rows,refresh) });
            if tx.send(detail).is_ok() {
                unsafe { let _ = PostMessageW(Some(HWND(handle as _)),DETAIL,WPARAM(0),LPARAM(0)); }
            }
        });
    }

    fn refresh_detail(&mut self, hwnd: HWND) {
        if self.details.is_none() && let Some(index)=self.reader.refresh.iter().next().copied() {
            self.reader.refresh.remove(&index);
            self.read_detail(hwnd,index,false,true);
        }
    }

    fn control_at(&self,w:f32,h:f32,x:f32,y:f32)->Option<[f32;4]> {
        let contains=|&[l,t,width,height]:&[f32;4]|(l..l+width).contains(&x) && (t..t+height).contains(&y);
        if (42. ..66.).contains(&y) && self.sessions.search_open && self.found().is_some() {
            let (l,r)=search_area(w);
            if let Some(hit)=[[l,42.,32.,24.],[r-32.,42.,32.,24.]].into_iter().find(contains) { return Some(hit) }
        }
        if y<self.header_height() { return self.header_hit(w,x,y).map(|hit|self.header_layout(w).area(hit)) }
        if let Some((area,choice))=self.pending_hit(w,x,y) { return choice.map(|_|area) }
        let composer=self.composer(h);
        if let Some(frame)=self.drawer_frame(w,self.drawer_bottom(h)) && frame.contains(x,y) {
            return self.drawer.as_ref().and_then(|d|d.control(&frame,x,y))
        }
        if self.chat.active && !self.chat.menu && y>=h-FOOT {
            return [[16.,h-28.,meter::model_end(w)-16.,24.],[w-meter::usage_width(w),h-28.,meter::usage_width(w)-16.,24.],toolbar::access_area(w,h),self.team_area(w,h),
                [meter::model_end(w),h-FOOT,w-meter::usage_width(w)-meter::model_end(w),FOOT]].into_iter().find(contains)
        }
        if self.chat.meter.open() { return self.meter_control(w,h,x,y) }
        if self.cli_visible() { return None }
        if self.chat.menu && (HEADER..HEADER+48.).contains(&y) { return self.session_control(x,y).map(|v|v.0) }
        let input=h-FOOT-composer;
        if y>=input {
            if self.chat.tasks.answering() && let Some((_,_,rect))=self.chat.tasks.approvals(w,input).find(|v|tabs::inside(v.2,x,y)) { return Some(rect) }
            return self.input_layout(w,input).hit(x,y).map(|v|v.1)
        }
        let status=input-self.file_bar()-self.task_bar();
        let strip=input-self.file_bar();
        if self.file_bar()>0. && (strip..input).contains(&y) {
            return self.files.controls(w).into_iter().map(|[l,t,width,height]|[l,strip+t,width,height]).find(contains)
        }
        if self.task_bar()>0. && (status..strip).contains(&y) {
            return self.chat.tasks.bar_controls(w).into_iter().map(|[l,t,width,height]|[l,status+t,width,height]).find(contains)
        }
        if self.feedback_height()>toolbar::FEEDBACK && (status-self.feedback_height()..status-toolbar::FEEDBACK).contains(&y) {
            return self.card_control(w,status-toolbar::FEEDBACK,x,y)
        }
        if self.feedback_height()>0. && y>=status-toolbar::FEEDBACK && y<status {
            if let Some((r,..))=self.send_controls(w,status).into_iter().find(|v|tabs::inside(v.0,x,y)) { return Some(r) }
            return self.peer_hit(w,status,x,y).map(|v|v.0).or(Some([16.,status-toolbar::FEEDBACK,w-32.,toolbar::FEEDBACK]))
        }
        if !self.chat.menu && !self.chat.tasks.open() && !self.files.open() && self.starter(w,h).is_none()
            && let Some(hit)=self.reader.control_at(x,y) { return Some(hit) }
        self.example_at(w,h,x,y).map(|(_,area)|area)
    }

    fn body_visible(&self)->bool {
        !self.chat.menu && !self.chat.meter.open() && !self.files.open() && (!self.chat.tasks.open() || self.chat.tasks.inline()) && !self.reader.overlay_open()
    }

    fn event(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let x = (lp.0 as i16) as f32/self.scale;
        let y = ((lp.0 >> 16) as i16) as f32/self.scale;
        let (w,h) = (self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let composer=self.composer(h);
        let question_top=h-FOOT-composer-self.file_bar()-self.task_bar()-self.chat.tasks.question_height();
        let ctrl = || unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
        if matches!(msg,WM_MOUSEWHEEL|WM_KEYDOWN|WM_SIZE|WM_KILLFOCUS|0x02a3) { self.link_tip=None; }
        if matches!(msg,WM_LBUTTONDOWN|WM_CAPTURECHANGED|WM_CANCELMODE|WM_MOUSEWHEEL|WM_SIZE) { self.link_press=None; }
        if msg==WM_KEYDOWN && wp.0==0x42 && ctrl() && self.chat.active && !self.chat.menu {
            self.toggle_btw();
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            return true
        }
        if msg==BTW_SUBMIT {
            self.btw_submit();
            return true
        }
        if msg==WM_TIMER && wp.0==btw::TIMER { return self.btw_poll() }
        if msg==WM_TIMER && wp.0==tabs::BEAT { self.beat(); return false }
        if msg==WM_KEYDOWN && wp.0==27 && self.drawer.as_ref().is_some_and(|d|d.owner==self.chat.key && d.section!=drawer::Section::Talk) {
            self.close_drawer();
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            return true
        }
        if msg==WM_KEYDOWN && wp.0==27 && self.chat.compose.confirm.is_some() {
            self.dismiss_interrupt();
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            return true
        }
        if msg==WM_KEYDOWN && wp.0==27 && self.sessions.pending.is_some() {
            self.settle_pending(false);
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            return true
        }
        if self.sessions.confirm.is_some() {
            if msg==WM_KEYDOWN && wp.0==27 { self.sessions.confirm=None; self.header_info=None; return true }
            if matches!(msg,0x02a3|WM_SIZE|WM_MOUSEWHEEL) || msg==WM_MOUSEMOVE && !self.chat.menu &&
                !matches!(self.header_hit(w,x,y),Some(tabs::Hit::Close(i)) if self.confirming(self.slot(i).key)) {
                self.sessions.confirm=None;
                self.header_info=None;
                unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            }
        }
        match msg {
            NEW_NOTICE=>{
                if motion::enabled() && unsafe { GetForegroundWindow()==GetAncestor(hwnd,GA_ROOT) && IsWindowVisible(hwnd).as_bool() } {
                    self.sessions.pulses.insert(wp.0 as u64,(Instant::now(),lp.0==1));
                    unsafe { SetTimer(Some(hwnd),PULSE,32,None); }
                }
            }
            WM_TIMER if wp.0==93=>{
                if !self.selecting { unsafe { let _=KillTimer(Some(hwnd),93); } return false }
                let mut pt=POINT::default();
                unsafe { if GetCursorPos(&mut pt).is_err() || !ScreenToClient(hwnd,&mut pt).as_bool() { return false } }
                let scale=self.scale;
                return self.reading().is_some_and(|r|r.auto_drag(pt.x as f32/scale,pt.y as f32/scale))
            }
            WM_TIMER if wp.0==PULSE=>{
                let visible=motion::enabled() && unsafe { GetForegroundWindow()==GetAncestor(hwnd,GA_ROOT) && IsWindowVisible(hwnd).as_bool() };
                self.sessions.pulses.retain(|_,(t,ask)|visible && t.elapsed().as_millis()<if *ask { 2400 } else { 400 });
                if self.sessions.pulses.is_empty() { unsafe { let _=KillTimer(Some(hwnd),PULSE); } }
                return visible
            }
            WM_TIMER if wp.0==sessions::CLOSE_TIMER=>{
                unsafe { let _=KillTimer(Some(hwnd),sessions::CLOSE_TIMER); }
                self.sessions.confirm=None;
                return true
            }
            commands::READY=>{ self.found_files(); self.natives_ready(); }
            ATTACHED => self.poll_files(),
            CLAUDE_HISTORY=>self.saved_ready(),
            REOPENED=>self.reopened(),
            BACKEND_READY=>{
                let Some(c)=std::iter::once(&mut self.chat).chain(&mut self.sessions.others).find(|c|c.key as usize==wp.0) else { return false };
                if c.disconnected || !c.claude.as_ref().is_some_and(|s|s.current(lp.0 as usize)) { return false }
                c.woken=true;
                return self.poll(hwnd)
            }
            MEASURED => {
                let catalog=self.finish_catalog();
                for chat in &mut self.sessions.others { chat.meter.sample.finish(); }
                return self.chat.meter.sample.finish() && self.chat.active && self.chat.meter.tab==meter::Tab::Usage || catalog
            }
            SYNC_BLOCKS => self.sync_blocks(),
            PASTE => {
                self.info=self.paste(hwnd).err().unwrap_or_default();
                if self.info.is_empty() { self.command_changed(); }
            }
            LOADED => {
                self.loaded();
                if self.replay.is_none() { unsafe { let _ = KillTimer(Some(hwnd),REPLAY); } }
            }
            SUBMIT if self.chat.tasks.answering() => self.info=crate::language::tr("请点击确认按钮提交","Click the confirm button to submit").into(),
            COMMAND_KEY if self.commands_visible()=>self.command_key(wp.0),
            SUBMIT if self.commands_visible()=>self.command_key(13),
            // 顺便问草稿只发往 BTW，与主任务当前的审批、排队或停止状态无关。
            SUBMIT if self.chat.active && !self.chat.menu && self.chat.compose.btw=>self.send_btw_draft(),
            SUBMIT if self.local_query()=>{}
            SUBMIT if self.compose_on()=>self.send_compose(),
            SUBMIT if self.chat.active && self.chat.busy=>self.send_busy(false),
            SUBMIT if !self.chat.active && self.replay.is_some() => {
                self.info=crate::language::tr("本轮还在运行，草稿已保留","Turn still running. Draft kept.").into();
            }
            SUBMIT => self.submit(hwnd),
            // 输入框是原生子窗口，点它不经过本窗口的鼠标消息；获得焦点时同样收起覆盖式抽屉。
            WM_COMMAND if lp.0==self.btw_edit.hwnd.0 as isize && wp.0>>16==0x300=>{
                if self.btw_bound==self.chat.key && !self.chat.temporary { workspace::restore::changed(); }
                return false
            }
            WM_COMMAND if lp.0==self.draft.hwnd.0 as isize && wp.0>>16==0x100 => {
                let (w,h)=(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
                if self.drawer_frame(w,self.drawer_bottom(h)).is_some_and(|f|!f.docked && !f.full) { self.close_drawer(); return true }
                return false
            }
            // 输入框已持有焦点时再点它不会有新的获得焦点通知，由输入框在按下时同步告知。
            // BTW 输入框在抽屉里，点它不收起抽屉。
            EDIT_PRESS if lp.0==self.btw_edit.hwnd.0 as isize => return false,
            EDIT_PRESS => {
                let (w,h)=(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
                if self.drawer_frame(w,self.drawer_bottom(h)).is_some_and(|f|!f.docked && !f.full) { self.close_drawer(); return true }
                return false
            }
            WM_COMMAND if lp.0==self.draft.hwnd.0 as isize && wp.0>>16==0x300 => {
                if self.chat.active && !self.chat.temporary { workspace::restore::changed(); }
                self.sync_draft_badge();
                self.chat.send_later=None;
                return self.command_changed()
            }
            WM_COMMAND if lp.0==self.answer.hwnd.0 as isize && wp.0>>16==0x300 => {
                if self.chat.tasks.relay_question() { workspace::restore::changed(); }
                let changed=self.chat.tasks.edit_changed() || !self.info.is_empty();
                self.info.clear();
                return changed
            }
            WM_TIMER if wp.0==PRIME_MODELS=>{
                unsafe { let _=KillTimer(Some(hwnd),PRIME_MODELS); }
                if !self.chat.meter.waiting { return false }
                self.prime_settings();
                return !self.chat.meter.waiting
            }
            WM_TIMER if wp.0==HEADER_INFO => {
                unsafe { let _=KillTimer(Some(hwnd),HEADER_INFO); }
                return self.header_info.take().is_some()
            }
            crate::guard::CHANGED=>return self.poll(hwnd),
            WM_TIMER if wp.0==chat::POLL => {
                let changed=self.poll(hwnd);
                if !self.chat.menu { self.refresh_detail(hwnd); }
                return changed
            }
            WM_TIMER if wp.0==REPLAY => {
                if let Some(chunk) = self.replay.as_mut().and_then(Iterator::next) {
                    if !self.reader.append(&chunk,self.follow) { return false }
                } else {
                    unsafe { let _ = KillTimer(Some(hwnd),REPLAY); }
                    self.replay = None;
                    self.info = if self.follow { crate::language::tr("回放完成","Replay finished").into() } else { crate::language::tr("回放完成 · 未跟随","Replay finished · Not following").into() };
                }
            }
            WM_COMMAND if lp.0 == self.search.hwnd.0 as isize && wp.0>>16==0x300 => {
                let query=self.search.text();
                if self.cli_visible() { if let Some(t)=&mut self.chat.terminal { t.find(&query,0); } self.info.clear(); return true }
                if !query.is_empty() { self.follow=false; }
                if let Some(reader)=self.reading() { reader.start_search(query); }
                self.info.clear();
            }
            WM_COMMAND if wp.0>>16==0x100 => self.chat.meter.close(),
            WM_COMMAND if matches!(wp.0>>16,0x100|0x200) => {}
            DETAIL => {
                if let Some(Ok(result)) = self.details.as_ref().map(|rx| rx.try_recv()) {
                    self.details = None;
                    match result {
                        Ok(Detail::Expand(index,source,rows,refresh)) => {
                            if !refresh || self.reader.is_expanded(index) {
                                if source.same_version(&self.reader.history.outputs[&index]) {
                                    self.reader.expand(index,rows);
                                    self.info.clear();
                                } else {
                                    self.reader.refresh.remove(&index);
                                    self.read_detail(hwnd,index,false,refresh);
                                }
                            }
                        }
                        Ok(Detail::Copy(text)) => {
                            self.info = if copy(hwnd,&text).is_ok() { crate::language::tr("已复制操作和输出","Copied action and output") } else { crate::language::tr("复制失败，请重试","Copy failed. Try again.") }.into();
                        }
                        Err(e) => self.info = e,
                    }
                    self.refresh_detail(hwnd);
                }
            }
            WM_KILLFOCUS if self.chat.meter.open() && !self.chat.meter.dragging()=>self.chat.meter.close(),
            WM_SETFOCUS | WM_KILLFOCUS => {}
            WM_DROPFILES => {
                self.info.clear();
                if let Err(e)=self.dropped(hwnd,HDROP(wp.0 as _),h-FOOT-composer) { self.info=e; }
            }
            WM_MBUTTONDOWN if y<tabs::TOP=>{
                if let Some(tabs::Hit::Tab(i)|tabs::Hit::Close(i))=self.header_hit(w,x,y) { self.close_slot(i); }
            }
            WM_MOUSEWHEEL|WM_MOUSEHWHEEL => {
                let mut pos = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
                unsafe { let _ = ScreenToClient(hwnd,&mut pos); }
                if (0. ..tabs::TOP).contains(&(pos.y as f32/self.scale)) {
                    let delta=(wp.0>>16) as i16 as i32;
                    self.sessions.tab_wheel+=if msg==WM_MOUSEHWHEEL { delta } else { -delta };
                    let steps=self.sessions.tab_wheel/120;
                    self.sessions.tab_wheel%=120;
                    self.scroll_tabs(w,steps as isize);
                    return true
                }
                // 抽屉上的滚轮只滚抽屉，不平移背后的代码块，也不交给命令面板。
                if let Some(frame)=self.drawer_frame(w,self.drawer_bottom(h)) && frame.contains(pos.x as f32/self.scale,pos.y as f32/self.scale) {
                    if msg==WM_MOUSEWHEEL && let Some(d)=&mut self.drawer { d.scroll(-((wp.0>>16) as i16 as f32/120.)*78.); }
                    return true
                }
                if (msg==WM_MOUSEHWHEEL || wp.0&4!=0) && self.body_visible() {
                    let delta=(wp.0>>16) as i16 as f32/120.*if msg==WM_MOUSEHWHEEL { 60. } else { -60. };
                    if self.reader.pan_code(pos.y as f32/self.scale,delta) { return true }
                }
                if msg==WM_MOUSEHWHEEL { return false }
                if self.command_wheel(w,h,pos.x as f32/self.scale,pos.y as f32/self.scale,(wp.0>>16) as i16) { return true }
                let ticks = (wp.0 >> 16) as i16 as f32 / 120.;
                if self.chat.menu {
                    self.scroll_sessions(h,(-ticks*3.).round() as isize);
                } else if self.chat.meter.open() {
                    self.chat.meter.scroll(self.meter_panel(w,h).viewport(),(-ticks*3.).round() as isize,self.chat.busy);
                } else if self.chat.tasks.inline() && !self.files.open() && (question_top..question_top+self.chat.tasks.question_height()).contains(&(pos.y as f32/self.scale)) {
                    self.chat.tasks.scroll_question(-ticks*78.);
                } else if let Some(r)=self.files.panel(&mut self.chat.tasks) {
                    r.scroll(-ticks*78.);
                } else if self.files.open() { return false }
                else if (pos.x as f32) < self.reader.nav*self.scale {
                    self.reader.nav_scroll((-ticks*3.).round() as isize);
                } else { self.follow=false; self.reader.scroll(-ticks*78.); workspace::restore::changed(); }
            }
            WM_LBUTTONDOWN => {
                if self.chat.meter.open() { self.panel_click(hwnd,w,h,x,y); return true }
                if self.closing_panel.take().is_some() { return true }
                if let Some((_,choice))=self.pending_hit(w,x,y) {
                    if let Some(close)=choice {
                        self.settle_pending(close);
                        self.show_header_info();
                        workspace::restore::changed();
                        workspace::notify();
                    }
                    return true
                }
                let top=h-composer-FOOT;
                // 抽屉与正文共用同一个指针入口：抽屉内只给抽屉；覆盖时按在外面任何位置都先收起。
                if self.drawer_pointer(hwnd,msg,lp) { return true }
                if y>=top && y<h-FOOT && (self.chat.tasks.answering() || x>=w-245.) && self.painted!=Some(self.controls_state(top)) {
                    self.info=crate::language::tr("任务状态已变化，请核对当前操作","Task changed. Check before acting.").into();
                    return true
                }
                let status=top-self.file_bar()-self.task_bar();
                if (status-self.feedback_height()..status-toolbar::FEEDBACK).contains(&y) {
                    self.click_card(w,status-toolbar::FEEDBACK,x,y);
                    return true
                }
                if self.feedback_height()>0. && (status-toolbar::FEEDBACK..status).contains(&y) {
                    if self.shown_request.get()!=self.request_target() {
                        self.info=crate::language::tr("协作待办已变化，请核对后再点","Team task changed. Check before clicking.").into();
                        return true
                    }
                    if let Some((_,ctl,_))=self.send_controls(w,status).into_iter().find(|v|tabs::inside(v.0,x,y)) {
                        self.click_send_control(ctl);
                        return true
                    }
                    if let Some((_,key))=self.peer_hit(w,status,x,y) {
                        if let Some((local,_))=self.chat.local_request().filter(|v|v.0==key) {
                            if let Some((_,handle,_))=&self.chat.git_wait {
                                if self.chat.guard_label.as_ref().and_then(|s|s.pending_handle())!=Some(*handle) || !focus_guard(*handle) {
                                    self.info=crate::language::tr("Git 确认已结束","Git confirmation ended").into();
                                }
                            } else { self.chat.tasks.show(local,&self.answer); }
                            return true
                        }
                        if self.chat.display(false)==workspace::Change::Failed && self.chat.relay.can_resend() { self.resend_dispatch(); return true }
                        unsafe { let _=PostMessageW(Some(hwnd),RELAY_MENU,WPARAM(self.chat.key as usize),LPARAM(key as isize)); }
                    }
                    return true
                }
                self.info.clear();
                unsafe { let _ = SetFocus(Some(hwnd)); }
                if y < self.header_height() {
                    use tabs::Hit;
                    if self.sessions.search_open && (42. ..66.).contains(&y) && let Some((l,r))=self.search_buttons(w)
                        && ((l..l+32.).contains(&x) || (r-32. ..r).contains(&x)) {
                        self.find_next(x<l+32.);
                        self.search.focus(false);
                        return true
                    }
                    let hit=self.header_hit(w,x,y);
                    match hit {
                        Some(Hit::Tab(i))=>{
                            if !self.chat.active { self.switch(true); }
                            self.select_slot(i);
                        }
                        Some(Hit::Close(i))=>{ self.close_slot(i); self.show_header_info(); }
                        Some(Hit::Prev)=>self.scroll_tabs(w,-1),
                        Some(Hit::Next)=>self.scroll_tabs(w,1),
                        // 点的是当前这一半就不动，等着切换时再点一次是取消。
                        Some(Hit::View)=>{
                            let [left,_,width,_]=self.header_layout(w).area(Hit::View);
                            if (x>=left+width/2.)!=self.cli_visible() || self.chat.cli_wait { self.toggle_cli(); }
                        }
                        Some(Hit::Search)=>self.show_search(),
                        Some(Hit::Clear)=>self.hide_search(),
                        Some(Hit::More)=>{
                            if self.chat.menu { self.browse(hwnd,None); }
                            self.commands=commands::Menu::more(self.chat.key,self.chat.redirect());
                            self.draft.focus(false);
                        }
                        _=>{}
                    }
                } else if self.chat.menu && y<h-FOOT-composer {
                    self.pick_session(hwnd,x,y,h);
                } else if (h-FOOT-composer-self.file_bar() ..h-FOOT-composer).contains(&y) {
                    self.file_action(x,y-(h-FOOT-composer-self.file_bar()),w);
                } else if (h-FOOT-composer-self.file_bar()-self.task_bar() ..h-FOOT-composer).contains(&y) {
                    self.click_bar(x,w);
                } else if self.chat.tasks.inline() && !self.files.open() && (question_top..status).contains(&y) {
                    let local=HEADER+y-question_top;
                    if x>=w-14. {
                        if let Some((key,index,r))=self.chat.tasks.question_reader() {
                            r.begin_seek(local);
                            self.seeking=Some(Seek::Question(key,index));
                            unsafe { SetCapture(hwnd); }
                        }
                    } else { self.choose_answer(x,local); }
                } else if y<h-FOOT-composer && (self.chat.tasks.open() && !self.chat.tasks.inline() || self.files.open()) {
                    if !self.choose_answer(x,y) && let Some(r)=self.files.panel(&mut self.chat.tasks) {
                        self.seeking=(x>=w-14.).then_some(Seek::Panel);
                        if self.seeking.is_some() { r.begin_seek(y); } else { self.selecting=r.down(x,y); }
                        if self.selecting || self.seeking.is_some() { unsafe { SetCapture(hwnd); if self.selecting { SetTimer(Some(hwnd),93,40,None); } } }
                    }
                } else if y < h-FOOT-composer && !self.chat.tasks.inline() && self.starter(w,h).is_some() {
                    if let Some((i,_))=self.example_at(w,h,x,y) { self.insert_example(i); }
                    else { self.draft.focus(false); }
                } else if y < h-FOOT-composer {
                    if let Some([l,t,width,height])=self.reader.nav_toggle() && (l..l+width).contains(&x) && (t..t+height).contains(&y) {
                        let prior=self.reader.nav_preference.unwrap_or(NAV as i32).abs();
                        let width=if self.reader.nav>0. { -prior } else { prior };
                        self.reader.nav_preference=Some(width);
                        workspace::set_questions(self.side,width);
                        return true
                    }
                    if self.reader.divider(x,y) {
                        self.nav_drag=true;
                        unsafe { SetCapture(hwnd); }
                        return true
                    }
                    if self.reader.hint_at(x,y) && self.back_to_unread() { return true }
                    if x>=w-14. && let Some(inputs)=self.reader.input_list() && inputs.in_view(y) {
                        inputs.begin_seek(y);
                        self.seeking=Some(Seek::Inputs);
                        unsafe { SetCapture(hwnd); }
                        return true
                    }
                    if self.reader.click_overlay(x,y) { self.follow=self.reader.following(); workspace::restore::changed(); return true }
                    if let Some((index,action))=self.reader.relay_action_at(x,y) {
                        self.relay_action(index,action);
                        return true
                    }
                    if let Some((task,peer))=self.reader.receipt_at(x,y) {
                        unsafe { let _=PostMessageW(Some(hwnd),RECEIPT,WPARAM(self.chat.key as usize),LPARAM((task*4+peer) as isize)); }
                        return true
                    }
                    if let Some(row)=self.reader.patch_at(x,y) {
                        unsafe { let _=PostMessageW(Some(hwnd),CHANGES,WPARAM(row+2),LPARAM(self.chat.key as isize)); }
                        return true
                    }
                    if let Some(code)=self.reader.code_at(x,y) {
                        self.info=if code.is_empty() { crate::language::tr("这段代码为空","This code block is empty") } else if copy(hwnd,&code).is_ok() { crate::language::tr("已复制整段代码","Copied code block") } else { crate::language::tr("复制失败，请重试","Copy failed. Try again.") }.into();
                        return true
                    }
                    self.follow = false;
                    self.seeking=(x>=w-14.).then_some(Seek::Chat);
                    if self.seeking.is_some() { self.reader.begin_seek(y); }
                    else {
                        self.arm_link(x,y);
                        self.selecting = self.reader.down(x,y);
                        if let Some(index) = self.reader.requested.take() && self.details.is_none() {
                            self.read_detail(hwnd,index,self.reader.copying,false);
                        }
                    }
                    if self.selecting || self.seeking.is_some() { unsafe { SetCapture(hwnd); if self.selecting { SetTimer(Some(hwnd),93,40,None); } } }
                } else if y<h-FOOT {
                    use composer::Input::*;
                    match self.input_layout(w,top).hit(x,y).map(|v|v.0) {
                        Some(Answer)=>self.reply(false),
                        Some(Previous)=>self.reply(true),
                        Some(Cancel) if self.chat.tasks.relay_question()=>self.cancel_relay_request(),
                        Some(Cancel)=>self.submit(hwnd),
                        Some(Main) if self.chat.menu=>self.browse(hwnd,None),
                        Some(Main) if self.chat.active && self.chat.tasks.pending().is_some()=>self.click_bar(32.,w),
                        Some(Main) if self.chat.active && !self.chat.menu && self.chat.compose.btw=>self.send_btw_draft(),
                        Some(Main) if self.local_query()=>{}
                        Some(Main) if self.compose_on()=>self.send_compose(),
                        Some(Main) if self.chat.active && self.chat.busy=>self.send_busy(true),
                        Some(Main)=>self.submit(hwnd),
                        Some(Stop)=>if !self.chat.stopping { self.submit(hwnd); },
                        Some(Swap)=>self.swap_draft(),
                        Some(Extras)=>{ self.commands=commands::Menu::extras(self.chat.key,self.draft.text()); self.draft.focus(false); }
                        Some(hit @ (Skills|Attach))=>unsafe {
                            let _=PostMessageW(Some(hwnd),if hit==Skills { SKILLS } else { ADD },WPARAM(0),LPARAM(self.chat.key as isize));
                        }
                        None if self.chat.tasks.answering()=>self.chat.tasks.pick_approval(x,y-top,w),
                        None=>if x>self.input_left(w) { self.draft.focus(false); },
                    }
                } else if self.chat.active && !self.chat.menu {
                    let (model_end,usage)=(meter::model_end(w),meter::usage_width(w));
                    if tabs::inside(toolbar::access_area(w,h),x,y) {
                        if !self.chat.temporary { unsafe { let _=PostMessageW(Some(hwnd),PERMISSIONS,WPARAM(0),LPARAM(self.chat.key as isize)); } }
                        return true
                    }
                    if tabs::inside(self.team_area(w,h),x,y) { unsafe { let _=PostMessageW(Some(hwnd),TEAM,WPARAM(0),LPARAM(self.chat.key as isize)); } return true }
                    if (16. ..model_end).contains(&x) { self.open_meter(hwnd,meter::Tab::Models,false); }
                    if (w-usage ..w-16.).contains(&x) { self.open_meter(hwnd,meter::Tab::Usage,false); }
                }
            }
            WM_MOUSEMOVE if self.nav_drag=>{
                let width=x.round().clamp(160.,Reader::max_nav(w)) as i32;
                self.reader.nav_preference=Some(width);
                workspace::set_questions(self.side,width);
                unsafe { SetCursor(LoadCursorW(None,IDC_SIZEWE).ok()); }
            }
            WM_MOUSEMOVE if self.chat.meter.dragging()=>{
                let panel=self.meter_panel(w,h);
                return self.chat.meter.drag(x-panel.x,panel.width)
            }
            WM_MOUSEMOVE if self.selecting => {
                self.drag_link(x,y);
                if let Some(r)=self.reading() { r.drag(x,y); }
            }
            // 拖动中可能收到下一题、关闭面板或切换会话，后续移动不能落到另一份内容。
            WM_MOUSEMOVE if self.seeking.is_some() => match self.seeking {
                Some(Seek::Chat) if self.body_visible()=>self.reader.seek(y),
                Some(Seek::Inputs)=>if let Some(inputs)=self.reader.input_list() { inputs.seek(y); },
                Some(Seek::Panel)=>if let Some(r)=self.files.panel(&mut self.chat.tasks) { r.seek(y); },
                Some(Seek::Question(key,index))=>if let Some((k,i,r))=self.chat.tasks.question_reader() && (key,index)==(k,i) { r.seek(HEADER+y-question_top); },
                _=>{},
            }
            WM_MOUSEMOVE=>{
                if self.drawer_pointer(hwnd,msg,lp) { return true }
                if self.command_mouse(w,h,x,y,false) { return true }
                if self.body_visible() && self.reader.divider(x,y) { unsafe { SetCursor(LoadCursorW(None,IDC_SIZEWE).ok()); } }
                let hit=self.control_at(w,h,x,y);
                let hot=x>=w-14. && self.body_visible();
                let changed=hot!=self.reader.scroll_hot;
                self.reader.scroll_hot=hot;
                if hot && changed {
                    let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:hwnd,..Default::default() };
                    unsafe { let _=TrackMouseEvent(&mut track); }
                }
                return changed | self.hover_link(x,y) | self.motion.hover(hwnd,hit)
            }
            0x02a3=>{ self.commands.hover=None; self.reader.scroll_hot=false; self.motion.hover(hwnd,None); }
            WM_SIZE=>{ self.motion.hover(hwnd,None); self.chat.meter.close(); self.closing_panel=None; }
            WM_LBUTTONUP | WM_CAPTURECHANGED | WM_CANCELMODE => return self.end_drag(msg==WM_CAPTURECHANGED),
            WM_KEYDOWN if wp.0==9 && ctrl()=>self.cycle(unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 }),
            WM_KEYDOWN => {
                self.info.clear();
                let page = (h-self.header_height()-FOOT-composer-self.chat.tasks.question_height()-self.task_bar()-self.file_bar()-40.).max(24.);
                if self.chat.meter.open() && (wp.0==0x72 || wp.0==0x46 && ctrl()) { self.chat.meter.close(); }
                if self.chat.meter.open() {
                    match wp.0 as u16 {
                        0x1b => self.chat.meter.close(),
                        0x21 | 0x26 => self.chat.meter.scroll(self.meter_panel(w,h).viewport(),-1,self.chat.busy),
                        0x22 | 0x28 => self.chat.meter.scroll(self.meter_panel(w,h).viewport(),1,self.chat.busy),
                        _ => return false,
                    }
                    return true
                }
                if wp.0==0x1b && self.sessions.search_open { self.hide_search(); return true }
                // 查找框里的回车：CLI 从最新的往上找，Shift 反过来。
                if self.cli_visible() {
                    if matches!(wp.0,13|0x72) && self.sessions.search_open { self.find_next(unsafe { GetKeyState(VK_SHIFT.0 as i32)>=0 }); return true }
                    return false
                }
                if self.chat.tasks.inline() && !self.chat.menu && (!self.sessions.search_open || unsafe { GetFocus() }==self.answer.hwnd) && matches!(wp.0,13|38|40) {
                    if lp.0&(1<<30)==0 { self.answer_key(wp.0); }
                    return true
                }
                if self.chat.tasks.open() && wp.0==0x1b {
                    self.chat.tasks.save_answer(&self.answer);
                    self.chat.tasks.close();
                    unsafe { let _=SetFocus(Some(hwnd)); }
                    return true
                }
                if wp.0==0x1b && !self.chat.menu && !self.files.open() && !self.chat.tasks.open() && !self.chat.meter.open() && self.reader.close_overlay() { return true }
                if self.files.open() && wp.0==0x1b { self.files.close(); return true }
                if self.files.open() && self.files.reader.is_none() { return false }
                let panel=self.chat.tasks.open() && !self.chat.tasks.inline() || self.files.open();
                let reader=self.files.panel(&mut self.chat.tasks).unwrap_or(&mut self.reader);
                match wp.0 as u16 {
                    0x1b if self.chat.menu && !self.chat.loading => self.browse(hwnd,None),
                    0x4f if ctrl() => request_file(hwnd),
                    0x46 if ctrl() => self.show_search(),
                    0x41 if ctrl()=>reader.select_all(),
                    0x43 if ctrl() => {
                        let s = reader.selected();
                        self.info = if s.is_empty() { crate::language::tr("请先选中文字","Select text first") } else if copy(hwnd,&s).is_ok() { crate::language::tr("已复制","Copied") } else { crate::language::tr("复制失败，请重试","Copy failed. Try again.") }.into();
                    }
                    0x1b => { self.reader.start_search(String::new()); self.draft.focus(false); }
                    0x0d | 0x72 => {
                        if !panel { self.follow=false; }
                        reader.find(self.search.text(),unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 });
                    }
                    0x24 => reader.jump(0),
                    // 用户自己按 End 跳到底：视为有意跳过，不再被拉回第一条未读。
                    0x23 => { reader.manual_tail(); if !panel { self.follow=true; } }
                    0x21 => reader.scroll(-page),
                    0x22 => reader.scroll(page),
                    0x26|0x28 if ctrl() && !panel && !self.chat.menu=>reader.step_question(wp.0==0x28),
                    0x26 => reader.scroll(-26.),
                    0x28 => reader.scroll(26.),
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }

    fn search_buttons(&mut self,w:f32)->Option<(f32,f32)> {
        self.found()?;
        Some(search_area(w))
    }

    /// 查找到第几处、共几处：正看着的是 CLI 就在 CLI 里数，否则在聊天或打开的面板里数。
    fn found(&self)->Option<(usize,usize)> {
        if self.cli_visible() { return self.chat.terminal.as_ref().and_then(|t|t.found()) }
        if self.files.open() { return self.files.reader.as_ref()?.search_count() }
        self.chat.tasks.shown().unwrap_or(&self.reader).search_count()
    }

    fn find_next(&mut self,up:bool) {
        let query=self.search.text();
        if self.cli_visible() { if let Some(t)=&mut self.chat.terminal { t.find(&query,if up { -1 } else { 1 }); } }
        else if let Some(reader)=self.reading() { reader.find(query,up); }
    }

    fn draw_find(&self,p:&Paint,w:f32) {
        let Some((index,total))=self.found().filter(|_|self.sessions.search_open) else { return };
        let (x,right)=search_area(w);
        for (l,mark) in [(x,"↑"),(right-32.,"↓")] {
            p.button(l,42.,32.,24.,false);
            p.paragraph(rect(l,42.,32.,24.),mark,&p.fonts.action,PAL.link);
        }
        if right-x>100. { p.paragraph(rect(x+32.,42.,right-x-64.,24.),&format!("{index} / {total}"),&p.fonts.caption,PAL.text); }
    }
}

/// 离线页脚的统计，按界面语言输出，统一用「 · 」分隔。
fn offline_stats(questions:usize,operations:usize,calls:usize,paired:usize)->String {
    use crate::language::tr;
    let q=format!("{questions} {}",tr("条提问","prompts"));
    if calls==0 { format!("{q} · {operations} {}",tr("项操作","actions")) }
    else if operations>0 { format!("{q} · {operations} {} · {calls} {}",tr("项操作","actions"),tr("次调用","calls")) }
    else { format!("{q} · {calls} {} · {paired} {}",tr("次调用","calls"),tr("次配对","paired")) }
}

#[test]
fn offline_stats_use_single_separators_and_follow_the_language() {
    assert_eq!(offline_stats(3,2,0,0),"3 条提问 · 2 项操作");
    crate::language::set(true);
    let en=offline_stats(3,0,4,1);
    crate::language::set(false);
    assert_eq!(en,"3 prompts · 4 calls · 1 paired");
}

/// 查找框右边两个箭头和中间「第几处」的左右边界。窄栏放不下数字时只留箭头。
fn search_area(w:f32)->(f32,f32) { (w-if w<400. { 178. } else { 264. },w-112.) }

fn copy(hwnd: HWND, text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        // 剪贴板历史之类的程序会占用一瞬间，稍等再试。
        let mut tries = 0;
        while let Err(e) = OpenClipboard(Some(hwnd)) {
            tries += 1;
            if tries>5 { return Err(e) }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let result = (|| {
            let mem = GlobalAlloc(GMEM_MOVEABLE,wide.len()*2)?;
            let ptr = GlobalLock(mem);
            if ptr.is_null() {
                let e = windows::core::Error::from_thread();
                let _ = GlobalFree(Some(mem));
                return Err(e)
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(),ptr.cast(),wide.len());
            let _ = GlobalUnlock(mem);
            if let Err(e) = EmptyClipboard().and_then(|_| SetClipboardData(13,Some(HANDLE(mem.0)))) {
                let _ = GlobalFree(Some(mem));
                return Err(e)
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

fn request_file(hwnd: HWND) {
    unsafe { let _ = PostMessageW(Some(hwnd),OPEN,WPARAM(0),LPARAM(0)); }
}

fn choose(hwnd: HWND) -> Option<PathBuf> {
    let mut data = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32, hwndOwner: hwnd, lpstrFile: PWSTR(data.as_mut_ptr()), nMaxFile: data.len() as u32,
        lpstrFilter: if crate::language::is_en() { w!("Codex chat records\0*.jsonl;*.ndjson\0\0") } else { w!("Codex 对话记录\0*.jsonl;*.ndjson\0\0") }, Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT | OFN_EXPLORER,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() { return None }
    Some(PathBuf::from(String::from_utf16_lossy(&data[..data.iter().position(|&c| c==0)?])))
}

/// 窗口过程的外壳。里面出 panic 时只作废这条消息，改由系统默认处理，窗口和会话继续用。
fn shield(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM,run:fn(HWND,u32,WPARAM,LPARAM)->LRESULT)->LRESULT {
    if cfg!(test) { return run(hwnd,msg,wp,lp) }
    crate::fault::caught(||run(hwnd,msg,wp,lp)).unwrap_or_else(||{
        workspace::revive::broken();
        unsafe { DefWindowProcW(hwnd,msg,wp,lp) }
    })
}

extern "system" fn proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,pane_event) }

fn pane_event(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg==WM_DESTROY && !cfg!(test) { unsafe { let _=windows::Win32::System::Ole::RevokeDragDrop(hwnd); } }
    // 边线先于 CLI：CLI 会收走整块区域的鼠标，不先问一遍就拖不动侧边栏。
    if workspace::splitter::event(hwnd,msg,lp) { return LRESULT(1) }
    if workspace::drag::event(hwnd,msg,wp,lp) { return LRESULT(0) }
    if let Some(result)=team::board_event(hwnd,msg,wp,lp) { return result }
    if let Some(result)=with_app(hwnd,|a|a.cli_message(msg,wp,lp)).flatten() { return result }
    if msg==RECEIPT {
        workspace::relay::visit_history(hwnd,wp.0 as u64,lp.0 as usize/4,lp.0 as usize%4);
        return LRESULT(0)
    }
    if msg==PERMISSIONS {
        if with_app(hwnd,|a|a.chat.active && a.chat.key==lp.0 as u64 && workspace::displayed(hwnd))==Some(true) { workspace::panes::permission_menu(hwnd); }
        return LRESULT(0)
    }
    if msg==TEAM {
        if with_app(hwnd,|a|a.chat.active && !a.chat.temporary && a.chat.key==lp.0 as u64 && workspace::displayed(hwnd))==Some(true) { let _=workspace::team_menu(hwnd); }
        return LRESULT(0)
    }
    if msg==RELAY_MENU || msg==COPY_DRAFT {
        if let Some(side)=with_app(hwnd,|a|{
            (a.chat.key==wp.0 as u64 && a.chat.active && (msg!=COPY_DRAFT || a.chat.turn==lp.0 as u64)).then_some(a.side)
        }).flatten() {
            if msg==COPY_DRAFT { workspace::transfer(hwnd,side); }
            else if lp.0==0 { workspace::relay::open(hwnd); }
            else { workspace::relay::visit_peer(hwnd,lp.0 as u64); }
        } else { workspace::feedback(hwnd,crate::language::tr("请返回原对话再操作","Return to the original chat first")); }
        return LRESULT(0)
    }
    if msg==WM_TIMER && wp.0==workspace::relay::TIMER {
        workspace::relay::tick(hwnd);
        return LRESULT(0)
    }
    // 顶部提示盖住的区域截住按键，只收起提示，绝不把这次点击传给下面的确认条、标签或正文。
    if matches!(msg,WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_RBUTTONDOWN|WM_RBUTTONUP|WM_MBUTTONDOWN) && with_app(hwnd,|a|{
        let covered=a.header_info_hit(lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale);
        if covered && msg!=WM_RBUTTONUP { a.header_info=None; unsafe { let _=InvalidateRect(Some(hwnd),None,false); } }
        covered
    })==Some(true) { return LRESULT(0) }
    if let Some(handled)=with_app(hwnd,|a|a.drawer_pointer(hwnd,msg,lp)) && handled { return LRESULT(0) }
    if msg==WM_RBUTTONUP && let Some(key)=with_app(hwnd,|a|{
        let hit=a.header_hit(a.size.0 as f32/a.scale,lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale)?;
        let (tabs::Hit::Tab(i)|tabs::Hit::Close(i))=hit else { return None };
        a.sessions.confirm=None;
        Some(a.slot(i).key)
    }).flatten() {
        let _=workspace::close_menu(hwnd,key,lp);
        return LRESULT(0)
    }
    if matches!(msg,WM_LBUTTONUP|WM_RBUTTONUP) && let Some(item)=with_app(hwnd,|a|a.take_link(lp,msg==WM_RBUTTONUP)).flatten() {
        if msg==WM_RBUTTONUP {
            let _=workspace::link_menu(item,POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 });
        } else {
            with_app(hwnd,|a|a.event(hwnd,msg,wp,lp));
            item.apply(links::Action::Open);
        }
        return LRESULT(0)
    }
    // 正文有选区时右键是轻量菜单。链接、标签与抽屉的右键已在前面各自处理。
    if msg==WM_RBUTTONUP && let Some((key,text))=with_app(hwnd,|a|a.selection_at(lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale)).flatten() {
        let _=workspace::text_menu(hwnd,key,text,lp);
        return LRESULT(0)
    }
    if msg==WM_LBUTTONDOWN {
        let menu=with_app(hwnd,|a|{
            if a.header_info.take().is_some() { unsafe { let _=InvalidateRect(Some(hwnd),None,false); } }
            a.commands_visible()
        }).unwrap_or(false);
        if menu && with_app(hwnd,|a|{
            let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
            a.command_mouse(w,h,lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale,true)
        })==Some(true) {
            workspace::restore::changed();
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            return LRESULT(0)
        }
        if menu { unsafe { let _=InvalidateRect(Some(hwnd),None,false); } }
        let popup=with_app(hwnd,|a|{
            let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
            let hit=a.control_at(w,h,lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale);
            a.motion.push(hwnd,hit);
            a.chat.meter.open() || a.closing_panel.is_some()
        }).unwrap_or(false);
        if !popup && workspace::panes::click(hwnd,lp) { return LRESULT(0) }
    }
    if msg==WM_LBUTTONDBLCLK {
        with_app(hwnd,|a|{
            let (x,y)=(lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale);
            if let Some(r)=a.reading() { r.multi_click(x,y); }
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
        });
        return LRESULT(0)
    }
    unsafe {
        if msg==WM_SETFOCUS || msg==WM_COMMAND && wp.0>>16==0x100 {
            workspace::remember(hwnd,GetFocus());
            let frame=GetAncestor(hwnd,GA_ROOT);
            if frame!=hwnd { SetWindowLongPtrW(frame,GWLP_USERDATA,GetFocus().0 as isize); }
        }
        match msg {
            WM_CTLCOLOREDIT => return edit::background(HDC(wp.0 as _)),
            CHANGES=>{
                let patch=with_app(hwnd,|a|{
                    if a.chat.key!=lp.0 as u64 { return None }
                    match wp.0 {
                        0 if !a.git=>{ a.info=crate::language::tr("当前目录不是 Git 仓库","Not a Git repository").into(); a.show_header_info(); let _=InvalidateRect(Some(hwnd),None,false); None }
                        0=>Some(None),
                        1 if !a.chat.busy=>a.chat.review_patch().map(Some),
                        1=>None,
                        n=>a.reader.patches.get(&(n-2)).cloned().map(Some),
                    }
                }).flatten();
                if let Some(data)=patch && workspace::changes::open(hwnd,data).is_err() {
                    workspace::feedback(hwnd,crate::language::tr("暂时无法打开改动栏","Unable to open changes now"));
                }
                return LRESULT(0)
            }
            SKILLS=>{
                let query=if wp.0==1 { with_app(hwnd,|a|std::mem::take(&mut a.commands.filter)).unwrap_or_default() } else { String::new() };
                if workspace::skills::open(hwnd,lp.0 as u64,&query).is_err() {
                    let _=PostMessageW(Some(hwnd),ADD,WPARAM(1),lp);
                }
                return LRESULT(0)
            }
            ADD => {
                let source=with_app(hwnd,|app|(app.chat.key,app.chat.active));
                let skill=wp.0==1;
                if lp.0!=0 && source.map(|(key,_)|key)!=Some(lp.0 as u64) { return LRESULT(0) }
                if let Some(paths)=attachments::clipboard::choose_files(hwnd,skill) {
                    with_app(hwnd,|app| {
                        if source!=Some((app.chat.key,app.chat.active)) {
                            app.info=crate::language::tr("会话已切换，未添加附件","The chat changed. Nothing was attached").into();
                            return
                        }
                        app.info=if skill { app.attach_skill(hwnd,paths,true).err().unwrap_or_default() }
                            else { app.attach(hwnd,paths).err().unwrap_or_default() };
                        if workspace::foreground(hwnd) { app.draft.focus(false); }
                    });
                    let _=InvalidateRect(Some(hwnd),None,false);
                }
                return LRESULT(0)
            }
            OPEN => {
                let source=with_app(hwnd,|app|(app.chat.key,app.chat.active));
                if let Some(path) = choose(hwnd) {
                    with_app(hwnd,|app| {
                        if source==Some((app.chat.key,app.chat.active)) { app.open(hwnd,path); }
                        else { app.info=crate::language::tr("会话已切换，未打开记录","The chat changed. The record was not opened").into(); }
                    });
                    let _ = InvalidateRect(Some(hwnd),None,false);
                }
                return LRESULT(0)
            }
            WM_PAINT => {
                let dirty=pulse::update_rects(hwnd);
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                with_app(hwnd,|a| {
                    a.pulse.dirty=Some(dirty);
                    if a.draw(hwnd).is_err() { workspace::revive::request(); }
                });
                let _ = EndPaint(hwnd,&ps);
                return LRESULT(0)
            }
            _ => {}
        }
        if with_app(hwnd,|a| {
            if msg==WM_TIMER && wp.0==motion::TICK { return a.motion.tick(hwnd) }
            if msg==WM_SETFOCUS || msg==WM_COMMAND && wp.0>>16==0x100 { a.motion.start(hwnd); }
            if !matches!(msg,WM_TIMER|WM_LBUTTONDOWN|WM_MBUTTONDOWN|WM_KEYDOWN|COMMAND_KEY|SUBMIT|CLAUDE_HISTORY|PASTE|ADD|ATTACHED|SYNC_BLOCKS)
                && !(a.chat.meter.open() && matches!(msg,WM_COMMAND|WM_KILLFOCUS)) { return a.event(hwnd,msg,wp,lp) }
            let panel=(a.chat.meter.tab,a.chat.meter.top,a.chat.key);
            let state=(a.chat.active,a.chat.key,a.chat.menu,a.chat.meter.open(),a.files.open(),a.chat.tasks.open());
            let replaying=a.replay.is_some();
            let before=workspace::activity(a);
            let changed=a.event(hwnd,msg,wp,lp) | a.cli_pending();
            if msg==WM_LBUTTONDOWN { a.link_tip=None; }
            if a.chat.active && !a.chat.menu && !a.chat.meter.open() &&
                (msg==WM_LBUTTONDOWN || msg==WM_KEYDOWN && (state.1!=a.chat.key || state.5!=a.chat.tasks.open())) {
                workspace::visited(a.chat.key,a.chat.tasks.current_key());
            }
            if matches!(msg,SUBMIT|ATTACHED|PASTE|SYNC_BLOCKS|WM_LBUTTONDOWN|WM_MBUTTONDOWN|WM_KEYDOWN) && a.chat.active {
                workspace::restore::changed();
            }
            if msg!=WM_TIMER || changed { a.sync_draft_badge(); }
            let activity_changed=before!=workspace::activity(a);
            if state!=(a.chat.active,a.chat.key,a.chat.menu,a.chat.meter.open(),a.files.open(),a.chat.tasks.open()) {
                workspace::notify();
                a.closing_panel=None;
                if state.3 && !a.chat.meter.open() && matches!(msg,WM_LBUTTONDOWN|WM_KEYDOWN|WM_KILLFOCUS|WM_COMMAND) {
                    a.motion.retract(hwnd);
                    if a.motion.progress()<1. { a.closing_panel=Some(panel); }
                } else { a.motion.change_page(hwnd); }
            } else if activity_changed || replaying!=a.replay.is_some() {
                workspace::notify();
                a.motion.start(hwnd);
            }
            changed
        })==Some(true) {
            let _ = InvalidateRect(Some(hwnd),None,false);
            return LRESULT(0)
        }
        DefWindowProcW(hwnd,msg,wp,lp)
    }
}

#[cfg(test)]
fn create() -> Result<HWND> {
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc), hInstance: GetModuleHandleW(None)?.into(), hCursor: LoadCursorW(None,IDC_ARROW)?,
            lpszClassName: w!("DecklineWorkbenchReader"), ..Default::default()
        };
        RegisterClassW(&wc);
        CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP|WS_EX_ACCEPTFILES,wc.lpszClassName,w!("Deckline Workbench   /   对话"),WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,CW_USEDEFAULT,1160,820,None,None,Some(wc.hInstance),None)
    }
}
