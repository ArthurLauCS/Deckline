//! 文件和 Codex 分别在后台运行。接收回复时合批更新，静置时停止轮询。
use crate::codex::Access as Permission;
use crate::{gfx::{Gfx, Surface}, history::{self, History}, reader::Reader, style::*};
use std::{cell::RefCell, path::PathBuf, sync::mpsc::{self, Receiver}, time::Instant};
use windows::{core::{w, Result, PWSTR}, Win32::{
    Foundation::*, Graphics::{Direct2D::*, Gdi::*},
    System::{Com::*, DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{Controls::Dialogs::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
}};

const LOADED: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
const DETAIL: u32 = WM_APP + 3;
const SUBMIT: u32 = WM_APP + 4;
const ATTACHED:u32=WM_APP+5;
const PASTE:u32=WM_APP+6;
const ADD:u32=WM_APP+7;
const SYNC_BLOCKS:u32=WM_APP+8;
const MEASURED:u32=WM_APP+9;
const CLAUDE_EXIT:u32=WM_APP+10;
const CLAUDE_HISTORY:u32=WM_APP+11;
const REOPENED:u32=WM_APP+12;
const RELAY_MENU:u32=WM_APP+13;
const RECEIPT:u32=WM_APP+87;
const SKILLS:u32=WM_APP+14;
const COMMAND_KEY:u32=WM_APP+15;
const CHANGES:u32=WM_APP+16;
const COPY_DRAFT:u32=WM_APP+17;
const HEADER_INFO:usize=20;
const PULSE:usize=87;
const NEW_NOTICE:u32=WM_APP+93;
mod commands;
mod composer;
mod links;
mod toolbar;
mod tabs;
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
mod start;
// 新会话还没连上时、同一栏重排或重开时也不会指向别的事项。
fn next_key() -> u64 {
    use std::sync::atomic::{AtomicU64,Ordering};
    static NEXT:AtomicU64=AtomicU64::new(1);
    NEXT.fetch_add(1,Ordering::Relaxed)
}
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

struct App {
    card_stamp:std::cell::Cell<Option<workspace::relay::Stamp>>,
    shown_request:std::cell::Cell<Option<u64>>,
    commands:commands::Menu,
    painted:Option<ComposerState>,
    motion:motion::Motion,
    directory:PathBuf,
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
    selecting: bool,
    nav_drag:bool,
    link_press:Option<links::Press>,
    link_tip:Option<links::Item>,
    closing_panel:Option<(meter::Tab,usize,u64)>,
    seeking: bool,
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
        let surface = gfx.surface_at(hwnd, 1, 1, false)?;
        let draft=edit::Edit::new(hwnd,true)?;
        attachments::clipboard::hook(hwnd,draft.hwnd)?;
        Ok(Self {
            commands:Default::default(),motion:Default::default(),painted:None,shown_request:Default::default(),card_stamp:Default::default(),
            chat:chat::Chat::new(&directory,side),git:crate::projects::repository(&directory),directory,sessions:Default::default(),
            hwnd, side, gfx, surface, fonts, size: (1,1), buffer_width:1, scale: 1.,
            reader:Reader::new(History::default()),name:String::new(),info:String::new(),header_info:None,
            search: edit::Edit::new(hwnd,false)?, draft, files:Default::default(), replay: None, follow: false,
            answer:edit::Edit::new(hwnd,true)?,
            selecting:false,nav_drag:false,link_press:None,link_tip:None,closing_panel:None,
            seeking:false,loading:None,details:None,reopening:None,cancel:Default::default(),
        })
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
        self.info = "正在读取本地记录…".into();
        let handle = hwnd.0 as usize;
        std::thread::spawn(move || {
            let t = Instant::now();
            let result = history::read(&path,&cancel).map(|h| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                (h, format!("{name}   ·   {} ms", t.elapsed().as_millis()))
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
                self.reader = Reader::new(h);
                self.details = None;
                self.search.clear();
                self.replay = None;
                self.selecting = false;
                self.seeking = false;
            }
            Err(e) => self.info = e,
        }
    }

    fn trial(&mut self, hwnd: HWND) {
        if self.replay.take().is_some() {
            unsafe { let _ = KillTimer(Some(hwnd),REPLAY); }
            self.info = "已停止本地回放".into();
            return
        }
        let (input,prompt)=match self.files.prepare(&self.draft.text()) {
            Ok(data)=>data,
            Err(e)=>{ self.info=e; self.draft.focus(false); return }
        };
        if self.loading.is_some() { self.info = "记录打开后再试发".into(); return }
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
            self.info = "未能开始回放，请重试".into();
            return
        }
        self.files=Default::default();
        self.reader.begin_with_images(&prompt,"本地回放    /    示例回复",input.images);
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
        if self.adjustable() { workspace::splitter::height(self.side,h) } else { COMPOSER }
    }

    fn shows_reply(&self)->bool {
        self.chat.active && !self.chat.cold && !self.chat.loading && !self.chat.menu && !self.chat.meter.open()
            && !self.chat.tasks.open() && !self.files.open() && !self.reader.overlay_open()
    }

    fn draw(&mut self, hwnd: HWND) -> Result<()> {
        self.reader.set_image_window(hwnd);
        self.reopen_if_needed();
        if self.chat.unread && self.shows_reply() && workspace::reading(hwnd,&self.chat) {
            self.chat.unread=false;
            workspace::seen(self.chat.key);
        }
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
        let (w,h) = (size.0 as f32/self.scale,size.1 as f32/self.scale);
        self.reader.nav_preference=workspace::questions(self.side).or(self.reader.nav_preference);
        let left=self.input_left(w);
        self.place_header(w,dpi as u32)?;
        if self.chat.active && !self.chat.menu && !self.chat.stopping && !self.files.open() && !self.chat.meter.open() {
            self.chat.tasks.present_question(&self.answer);
        }
        let strip=self.file_bar();
        let bar=self.task_bar()+strip;
        let composer=self.composer(h);
        let question=self.chat.tasks.question_height(h);
        let answering=self.chat.tasks.answering();
        let input=self.input_layout(w,h-composer-FOOT);
        if answering {
            self.draft.hide();
            self.chat.tasks.input(&mut self.answer,dpi as u32,w,h-composer-FOOT)?;
        } else {
            self.answer.hide();
            self.draft.place(dpi as u32,left+32.,h-composer-FOOT+19.,(w-left-input.width-78.).max(60.),composer-37.)?;
        }
        if self.chat.menu { self.scroll_sessions(h,0); }
        self.gfx.bind(&swap,dpi)?;
        let (gfx,fonts)=(self.gfx.clone(),self.fonts.clone());
        let dc = &gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.bg))); }
        let p = Paint { gfx:&gfx,fonts:&fonts,press:self.motion.depth() };
        let reveal=if self.chat.meter.open() { 0. } else { self.motion.page_offset() };
        if reveal>0. {
            unsafe { dc.SetTransform(&windows_numerics::Matrix3x2::translation(0.,(12.*reveal).round())); }
        }
        let result = if self.chat.menu {
            self.sessions(&p,w,h);
            Ok(())
        } else if self.files.open() {
            self.files.draw(&p,w,h-composer-bar)
        } else if let Some(reader)=self.chat.tasks.reader() {
            reader.draw_rows(&p,w,h-composer-bar)
        } else if question>0. {
            self.reader.draw(&p,w,h-composer-bar-question)?;
            self.chat.tasks.draw_question(&p,w,h-composer-bar-FOOT-question,question)
        } else if let Some(bounds)=self.starter(w,h) {
            self.draw_starter(&p,bounds);
            Ok(())
        } else {
            let result=self.reader.draw(&p,w,h-composer-bar-self.feedback_height());
            if result.is_ok() && self.chat.active && self.chat.busy && !self.chat.stopping && self.chat.tasks.pending().is_none()
                && let Some(started)=self.chat.started {
                self.reader.waiting(&p,started.elapsed().as_secs_f32(),motion::enabled());
            }
            result
        };
        if reveal>0. {
            unsafe { dc.SetTransform(&windows_numerics::Matrix3x2::identity()); }
            p.veil(0.,HEADER,w,h-HEADER-composer-FOOT,0.,PAL.bg,0.62*reveal);
        }
        if result.is_ok() && !self.files.open() && !self.chat.menu && !self.chat.tasks.open() && !self.chat.meter.open() { self.follow = self.reader.following(); }
        let f = &fonts;
        let focus=unsafe { GetFocus() };
        let live=self.chat.active;
        let pending=if self.chat.stopping { None } else { self.chat.tasks.pending() };
        let searching=focus==self.search.hwnd;
        self.toolbar(&p,w);
        let y = h-composer-FOOT;
        if self.feedback_height()>0. {
            self.draw_card(&p,w,y-bar-toolbar::FEEDBACK);
            self.status_line(&p,w,y-bar-toolbar::FEEDBACK);
        }
        if bar>strip {
            self.chat.tasks.bar(&p,y-bar,w);
        }
        if strip>0. { self.files.bar(&p,y-strip,w); }
        p.fill(0.,y,w,composer,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        if self.adjustable() {
            let tone=if workspace::splitter::active(workspace::splitter::Handle::Input(self.side)) { PAL.link } else { PAL.track };
            p.fill(w*0.5-18.,y-1.,36.,3.,tone);
        }
        if answering {
            self.chat.tasks.controls(&p,w,y,&input);
        } else {
            if left>0. && !live { p.label(16.,y+16.,left-20.,crate::language::tr("本地试发","Offline preview"),&f.bold,PAL.muted); }
            p.field(left+20.,y+9.,w-left-input.width-54.,composer-18.,focus==self.draft.hwnd);
            if focus==self.draft.hwnd { self.motion.focus(&p,left+28.,y+composer-10.,w-left-input.width-70.); }
            self.draw_input(&p,&input);
        }
        p.fill(0.,h-FOOT,w,FOOT,PAL.panel);
        p.fill(0.,h-FOOT,w,1.,PAL.line);
        let his = &self.reader.history;
        let stats = if his.calls==0 {
            format!("{} 条提问     {} 项操作",his.questions.len(),his.operations)
        } else if his.operations>0 {
            format!("{} 条提问     {} 项操作     {} 次调用",his.questions.len(),his.operations,his.calls)
        } else { format!("{} 条提问     {} 次调用     {} 次配对", his.questions.len(),his.calls,his.paired) };
        let live_status=if self.feedback_height()>0. { String::new() } else { pending.unwrap_or_else(||self.chat.display_status()).to_owned() };
        let reading=self.files.panel(&mut self.chat.tasks).unwrap_or(&mut self.reader);
        let tip = if reading.history.cache_error { "正文缓存读取失败，请重新打开记录".into() } else if reading.searching() { crate::language::tr("正在搜索…","Searching…").into() } else if !self.info.is_empty() { self.info.clone() } else if reading.history.invalid > 0 { format!("已跳过 {} 行损坏记录",reading.history.invalid) }
            else if searching { String::new() }
            else if live { live_status }
            else if self.replay.is_some() { if self.follow { "正在回放示例回复".into() } else { "后台回放中".into() } }
            else { String::new() };
        let color=if reading.history.invalid==0 { PAL.muted } else { PAL.neg };
        let search=reading.search_count();
        if !self.chat.menu && !self.chat.meter.open() && let Some((index,total))=search {
            let (x,right)=search_area(w,live);
            if live { self.meter_footer(&p,w,h,"",PAL.muted,""); }
            for (l,mark) in [(x,"↑"),(right-32.,"↓")] {
                p.button(l,h-28.,32.,24.,false);
                p.paragraph(rect(l,h-28.,32.,24.),mark,&f.action,PAL.link);
            }
            let label=if total==0 { "未找到".into() } else { format!("{index} / {total}") };
            p.paragraph(rect(x+32.,h-28.,right-x-64.,24.),&label,&f.caption,PAL.text);
        } else if self.chat.menu {
            p.label(16.,h-26.,w-32.,&tip,&f.small,color);
        } else if !live && !self.info.is_empty() && w<900. {
            p.label(16.,h-26.,w-32.,&self.info,&f.small,PAL.text);
        } else if live {
            self.meter_footer(&p,w,h,&tip,color,"");
        } else if w<590. {
            p.label(16.,h-26.,w-32.,if self.replay.is_some() || searching || reading.searching() { &tip } else { &stats },&f.small,color);
        } else {
            p.label(16.,h-26.,278.,&stats,&f.small,PAL.muted);
            p.label(292.,h-26.,w-304.,&tip,&f.small,color);
        }
        if self.chat.meter.open() || self.closing_panel.is_some() { self.draw_meter(&p,w,h); }
        if self.body_visible() && let Some(item)=&self.link_tip {
            item.draw_tip(&p,w,h-FOOT-composer-bar-5.);
        }
        self.draft.scroll_mark(&p);
        self.answer.scroll_mark(&p);
        self.motion.paint_hover(&p);
        self.draw_commands(&p,w,h);
        if !self.draw_header_info(&p,w) {
            self.control_tip(&p,w,h);
            self.tab_tip(&p,w);
        }
        if self.side==1 && workspace::splitter::paired() {
            let dragging=workspace::splitter::active(workspace::splitter::Handle::Middle);
            p.fill(0.,0.,if dragging { 2. } else { 1. },h,if dragging { PAL.link } else { PAL.line });
            p.fill(1.,h*0.5-22.,2.,44.,if dragging { PAL.link } else { PAL.track });
        }
        unsafe { dc.EndDraw(None,None)?; }
        result?;
        self.gfx.present(&swap)?;
        self.painted=Some(self.controls_state(y));
        Ok(())
    }

    fn read_detail(&mut self, hwnd: HWND, index: usize, copying: bool, refresh: bool) {
        let Some(output) = self.reader.history.outputs.get(&index).cloned() else {
            let text=copy_rows(self.reader.history.rows[index].details.as_deref().unwrap_or_default());
            self.info=if copy(hwnd,&text).is_ok() { "已复制操作和输出" } else { "复制失败，请重试" }.into();
            return
        };
        if copying && let Some(text)=output.original() {
            self.info=if copy(hwnd,text).is_ok() { "已复制提问原文" } else { "复制失败，请重试" }.into();
            return
        }
        let (tx,rx) = mpsc::channel();
        self.details = Some(rx);
        if !refresh { self.info = if output.original().is_some() { "正在展开原文…" } else { "正在读取工具输出…" }.into(); }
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
        if y<HEADER { return self.header_hit(w,x,y).map(|hit|self.header_layout(w).area(hit)) }
        let composer=self.composer(h);
        let contains=|&[l,t,width,height]:&[f32;4]|(l..l+width).contains(&x) && (t..t+height).contains(&y);
        if y>=h-FOOT && self.body_visible() && self.reader.search_count().is_some() {
            let (l,r)=search_area(w,self.chat.active);
            if let Some(hit)=[[l,h-28.,32.,24.],[r-32.,h-28.,32.,24.]].into_iter().find(contains) { return Some(hit) }
        }
        if self.chat.active && !self.chat.menu && y>=h-FOOT {
            return [[12.,h-28.,meter::model_end(w)-12.,24.],[w-meter::usage_width(w),h-28.,meter::usage_width(w)-12.,24.]].into_iter().find(contains)
        }
        if self.chat.meter.open() { return self.meter_control(w,h,x,y) }
        if self.chat.menu && (HEADER..HEADER+48.).contains(&y) { return self.session_control(x,y).map(|v|v.0) }
        let input=h-FOOT-composer;
        if y>=input {
            if self.chat.tasks.answering() && let Some((_,_,rect))=self.chat.tasks.approvals(w,input).find(|v|tabs::inside(v.2,x,y)) { return Some(rect) }
            return self.input_layout(w,input).hit(x,y).map(|v|v.1)
        }
        let status=input-self.file_bar()-self.task_bar();
        if self.feedback_height()>0. && y>=status-toolbar::FEEDBACK && y<status {
            return self.peer_hit(w,status,x,y).map(|v|v.0)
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
        let ctrl = || unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
        if matches!(msg,WM_MOUSEWHEEL|WM_KEYDOWN|WM_SIZE|WM_KILLFOCUS|0x02a3) { self.link_tip=None; }
        if matches!(msg,WM_LBUTTONDOWN|WM_CAPTURECHANGED|WM_CANCELMODE|WM_MOUSEWHEEL|WM_SIZE) { self.link_press=None; }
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
            ATTACHED => self.poll_files(),
            CLAUDE_HISTORY=>self.saved_ready(),
            REOPENED=>self.reopened(),
            CLAUDE_EXIT=>{
                for c in std::iter::once(&mut self.chat).chain(&mut self.sessions.others) {
                    if c.key as usize==wp.0 && c.claude.as_ref().is_some_and(|s|s.generation==lp.0 as usize) && !c.disconnected && !c.asleep() {
                        if c.busy {
                            c.claude.as_mut().unwrap().exit_pending=true;
                            return false
                        }
                        c.claude.as_mut().unwrap().sleep();
                        if c.asleep() { c.status=crate::language::tr("已休眠，发送时恢复","Resumes on send").into(); }
                        else {
                            c.disconnected=true;
                            c.status="Claude 已断开，请恢复或新建会话".into();
                            workspace::record(hwnd,c,workspace::Change::Closed,&c.status);
                        }
                        workspace::notify();
                        return true
                    }
                }
                return false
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
            SUBMIT if self.chat.tasks.answering() => self.info="请点击确认按钮提交".into(),
            COMMAND_KEY if self.commands_visible()=>self.command_key(wp.0),
            SUBMIT if self.commands_visible()=>self.command_key(13),
            SUBMIT if self.chat.active && self.chat.busy=>self.send_busy(false),
            SUBMIT if !self.chat.active && self.replay.is_some() => {
                self.info="本轮还在运行，草稿已保留".into();
            }
            SUBMIT => self.submit(hwnd),
            WM_COMMAND if lp.0==self.draft.hwnd.0 as isize && wp.0>>16==0x300 => {
                if self.chat.active && !self.chat.temporary { workspace::restore::changed(); }
                self.sync_draft_badge();
                return self.command_changed()
            }
            WM_COMMAND if lp.0==self.answer.hwnd.0 as isize && wp.0>>16==0x300 => {
                if self.chat.tasks.relay_question() { workspace::restore::changed(); }
                let changed=self.chat.tasks.edit_changed() || !self.info.is_empty();
                self.info.clear();
                return changed
            }
            WM_TIMER if wp.0==HEADER_INFO => {
                unsafe { let _=KillTimer(Some(hwnd),HEADER_INFO); }
                return self.header_info.take().is_some()
            }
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
                    self.info = if self.follow { "回放完成".into() } else { "回放完成 · 未跟随".into() };
                }
            }
            WM_COMMAND if lp.0 == self.search.hwnd.0 as isize && wp.0>>16==0x300 => {
                if let Some(reader)=self.reading() { reader.start_search(String::new()); }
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
                            self.info = if copy(hwnd,&text).is_ok() { "已复制操作和输出" } else { "复制失败，请重试" }.into();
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
                if msg==WM_MOUSEHWHEEL { return false }
                if self.command_wheel(w,h,pos.x as f32/self.scale,pos.y as f32/self.scale,(wp.0>>16) as i16) { return true }
                let ticks = (wp.0 >> 16) as i16 as f32 / 120.;
                if self.chat.menu {
                    self.scroll_sessions(h,(-ticks*3.).round() as isize);
                } else if self.chat.meter.open() {
                    self.chat.meter.scroll(self.meter_panel(w,h).viewport(),(-ticks*3.).round() as isize,self.chat.busy);
                } else if self.chat.tasks.inline() && pos.y as f32/self.scale>=h-FOOT-composer-self.task_bar()-self.chat.tasks.question_height(h) {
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
                let top=h-composer-FOOT;
                if y>=top && y<h-FOOT && (self.chat.tasks.answering() || x>=w-245.) && self.painted!=Some(self.controls_state(top)) {
                    self.info="任务状态已变化，请核对当前操作".into();
                    return true
                }
                let status=top-self.file_bar()-self.task_bar();
                if (status-self.feedback_height()..status-toolbar::FEEDBACK).contains(&y) {
                    self.click_card(w,status-toolbar::FEEDBACK,x,y);
                    return true
                }
                if self.feedback_height()>0. && (status-toolbar::FEEDBACK..status).contains(&y) {
                    if self.shown_request.get()!=self.request_target() {
                        self.info="协作待办已变化，请核对后再点".into();
                        return true
                    }
                    if let Some((_,key))=self.peer_hit(w,status,x,y) {
                        unsafe { let _=PostMessageW(Some(hwnd),RELAY_MENU,WPARAM(self.chat.key as usize),LPARAM(key as isize)); }
                    }
                    return true
                }
                self.info.clear();
                unsafe { let _ = SetFocus(Some(hwnd)); }
                if y < HEADER {
                    use tabs::Hit;
                    match self.header_hit(w,x,y) {
                        Some(Hit::Tab(i))=>{
                            if !self.chat.active { self.switch(true); }
                            self.select_slot(i);
                        }
                        Some(Hit::Close(i))=>{ self.close_slot(i); self.show_header_info(); }
                        Some(Hit::Prev)=>self.scroll_tabs(w,-1),
                        Some(Hit::Next)=>self.scroll_tabs(w,1),
                        Some(Hit::Search)=>self.show_search(),
                        Some(Hit::Clear)=>self.hide_search(),
                        Some(Hit::More)=>{
                            if self.chat.menu { self.browse(hwnd,None); }
                            self.commands.set(self.chat.key,"",true);
                            self.draft.focus(false);
                        }
                        _=>{}
                    }
                } else if self.chat.menu && y<h-FOOT-composer {
                    self.pick_session(hwnd,x,y,h);
                } else if (h-FOOT-composer-self.file_bar() ..h-FOOT-composer).contains(&y) {
                    self.click_file(x,w);
                } else if (h-FOOT-composer-self.file_bar()-self.task_bar() ..h-FOOT-composer).contains(&y) {
                    self.click_bar(x,w);
                } else if self.chat.tasks.inline() && y<status && y>=status-self.chat.tasks.question_height(h) {
                    let local=HEADER+y-status+self.chat.tasks.question_height(h);
                    self.choose_answer(x,local);
                } else if y<h-FOOT-composer && (self.chat.tasks.open() && !self.chat.tasks.inline() || self.files.open()) {
                    if !self.choose_answer(x,y) && let Some(r)=self.files.panel(&mut self.chat.tasks) {
                        self.seeking=x>=w-14.;
                        if self.seeking { r.seek(y); } else { self.selecting=r.down(x,y); }
                        if self.selecting || self.seeking { unsafe { SetCapture(hwnd); } }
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
                    if self.reader.click_overlay(x,y) { self.follow=self.reader.following(); workspace::restore::changed(); return true }
                    if let Some((task,peer))=self.reader.receipt_at(x,y) {
                        unsafe { let _=PostMessageW(Some(hwnd),RECEIPT,WPARAM(self.chat.key as usize),LPARAM((task*4+peer) as isize)); }
                        return true
                    }
                    if let Some(row)=self.reader.patch_at(x,y) {
                        unsafe { let _=PostMessageW(Some(hwnd),CHANGES,WPARAM(row+2),LPARAM(self.chat.key as isize)); }
                        return true
                    }
                    if let Some(code)=self.reader.code_at(x,y) {
                        self.info=if code.is_empty() { "这段代码为空" } else if copy(hwnd,&code).is_ok() { "已复制整段代码" } else { "复制失败，请重试" }.into();
                        return true
                    }
                    self.follow = false;
                    self.seeking = x>=w-14.;
                    if self.seeking { self.reader.seek(y); }
                    else {
                        self.arm_link(x,y);
                        self.selecting = self.reader.down(x,y);
                        if let Some(index) = self.reader.requested.take() && self.details.is_none() {
                            self.read_detail(hwnd,index,self.reader.copying,false);
                        }
                    }
                    if self.selecting || self.seeking { unsafe { SetCapture(hwnd); } }
                } else if y<h-FOOT {
                    use composer::Input::*;
                    match self.input_layout(w,top).hit(x,y).map(|v|v.0) {
                        Some(Answer)=>self.reply(false),
                        Some(Previous)=>self.reply(true),
                        Some(Cancel) if self.chat.tasks.relay_question()=>self.cancel_relay_request(),
                        Some(Cancel)=>self.submit(hwnd),
                        Some(Main) if self.chat.menu=>self.browse(hwnd,None),
                        Some(Main) if self.chat.active && self.chat.tasks.pending().is_some()=>self.click_bar(32.,w),
                        Some(Main) if self.chat.active && self.chat.busy=>self.send_busy(true),
                        Some(Main)=>self.submit(hwnd),
                        Some(Stop)=>if !self.chat.stopping { self.submit(hwnd); },
                        Some(Swap)=>self.swap_draft(),
                        Some(Extras)=>{ self.commands.extras(self.chat.key,self.draft.text()); self.draft.focus(false); }
                        Some(hit @ (Skills|Attach))=>unsafe {
                            let _=PostMessageW(Some(hwnd),if hit==Skills { SKILLS } else { ADD },WPARAM(0),LPARAM(self.chat.key as isize));
                        }
                        None if self.chat.tasks.answering()=>self.chat.tasks.pick_approval(x,y-top,w),
                        None=>if x>self.input_left(w) { self.draft.focus(false); },
                    }
                } else if !self.chat.menu && !self.chat.meter.open() && (h-28. ..h-4.).contains(&y)
                    && let Some((l,r))=self.search_buttons(w) && ((l..l+32.).contains(&x) || (r-32. ..r).contains(&x)) {
                    let query=self.search.text();
                    self.follow=false;
                    if let Some(reader)=self.reading() { reader.find(query,x<l+32.); }
                } else if self.chat.active && !self.chat.menu {
                    let (model_end,usage)=(meter::model_end(w),meter::usage_width(w));
                    if (12. ..model_end).contains(&x) { self.open_meter(hwnd,meter::Tab::Models,false); }
                    if (w-usage ..w-12.).contains(&x) { self.open_meter(hwnd,meter::Tab::Usage,false); }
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
            WM_MOUSEMOVE if self.seeking => if let Some(r)=self.reading() { r.seek(y); }
            WM_MOUSEMOVE=>{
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
            WM_SIZE=>{ self.motion.hover(hwnd,None); }
            WM_LBUTTONUP | WM_CAPTURECHANGED | WM_CANCELMODE => {
                self.motion.release();
                if std::mem::take(&mut self.nav_drag) {
                    if msg!=WM_CAPTURECHANGED { unsafe { let _=ReleaseCapture(); } }
                    return true
                }
                if self.chat.meter.release() { if msg==WM_LBUTTONUP { unsafe { let _=ReleaseCapture(); } } return true }
                if !self.selecting && !self.seeking { return false }
                if self.selecting { self.reader.release_selection(); }
                self.selecting = false;
                self.seeking = false;
                if msg == WM_LBUTTONUP { unsafe { let _ = ReleaseCapture(); } }
            }
            WM_KEYDOWN if wp.0==9 && ctrl()=>self.cycle(unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 }),
            WM_KEYDOWN => {
                self.info.clear();
                let page = (h-HEADER-FOOT-composer-self.chat.tasks.question_height(h)-self.task_bar()-self.file_bar()-40.).max(24.);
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
                    0x43 if ctrl() => {
                        let s = reader.selected();
                        self.info = if s.is_empty() { "请先选中文字" } else if copy(hwnd,&s).is_ok() { "已复制" } else { "复制失败，请重试" }.into();
                    }
                    0x1b => { self.reader.start_search(String::new()); unsafe { let _ = SetFocus(Some(hwnd)); } }
                    0x0d | 0x72 => {
                        if !panel { self.follow=false; }
                        reader.find(self.search.text(),unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 });
                    }
                    0x24 => reader.jump(0),
                    0x23 => { reader.tail(); if !panel { self.follow=true; } }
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
        self.reading()?.search_count()?;
        Some(search_area(w,self.chat.active))
    }
}

fn search_area(w:f32,live:bool)->(f32,f32) {
    if live { (meter::model_end(w)+8.,w-meter::usage_width(w)-8.) } else { (12.,w-12.) }
}

fn copy(hwnd: HWND, text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(Some(hwnd))?;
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
        lpstrFilter: w!("Codex 对话记录\0*.jsonl;*.ndjson\0\0"), Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT | OFN_EXPLORER,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() { return None }
    Some(PathBuf::from(String::from_utf16_lossy(&data[..data.iter().position(|&c| c==0)?])))
}


extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg==RECEIPT {
        workspace::relay::visit_history(hwnd,wp.0 as u64,lp.0 as usize/4,lp.0 as usize%4);
        return LRESULT(0)
    }
    if msg==RELAY_MENU || msg==COPY_DRAFT {
        if let Some(side)=with_app(hwnd,|a|{
            (a.chat.key==wp.0 as u64 && a.chat.active && (msg!=COPY_DRAFT || a.chat.turn==lp.0 as u64)).then_some(a.side)
        }).flatten() {
            if msg==COPY_DRAFT { workspace::transfer(hwnd,side); }
            else if lp.0==0 { workspace::relay::open(hwnd); }
            else { workspace::relay::visit_peer(hwnd,lp.0 as u64); }
        } else { workspace::feedback(hwnd,"请返回原对话再操作"); }
        return LRESULT(0)
    }
    if msg==WM_TIMER && wp.0==workspace::relay::TIMER {
        workspace::relay::tick(hwnd);
        return LRESULT(0)
    }
    if workspace::splitter::event(hwnd,msg,lp) { return LRESULT(1) }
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
            a.chat.meter.open()
        }).unwrap_or(false);
        if !popup && workspace::panes::click(hwnd,lp) { return LRESULT(0) }
    }
    if msg==WM_LBUTTONDBLCLK { return LRESULT(0) }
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
                        1 if !a.chat.busy=>if a.chat.patch.is_empty() { a.chat.reviews.turn().map(Some) } else { Some(Some(a.chat.patch.clone())) },
                        1=>None,
                        n=>a.reader.patches.get(&(n-2)).cloned().map(Some),
                    }
                }).flatten();
                if let Some(data)=patch && workspace::changes::open(hwnd,data).is_err() {
                    workspace::feedback(hwnd,"暂时无法打开改动栏");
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
                            app.info="会话已切换，未添加附件".into();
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
                        else { app.info="会话已切换，未打开记录".into(); }
                    });
                    let _ = InvalidateRect(Some(hwnd),None,false);
                }
                return LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                with_app(hwnd,|a| {
                    if a.draw(hwnd).is_err() {
                        a.info = "绘图失败，请重新打开工作台".into();
                    }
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
            let changed=a.event(hwnd,msg,wp,lp);
            if msg==WM_LBUTTONDOWN { a.link_tip=None; }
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
