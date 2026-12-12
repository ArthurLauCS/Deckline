//! 文件和 Codex 分别在后台运行。接收回复时合批更新，静置时停止轮询。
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
const REPLAY: usize = 1;
const COMPOSER: f32 = 88.;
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
mod attachments;
mod edit;
mod chat;
mod sessions;
mod tasks;
mod meter;
mod resources;
#[cfg(test)]
mod tests;
thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

struct App {
    chat: chat::Chat,
    sessions:sessions::Sessions,
    gfx: Gfx,
    surface: Surface,
    fonts: Fonts,
    size: (u32,u32),
    scale: f32,
    reader: Reader,
    name: String,
    info: String,
    search: edit::Edit,
    draft: edit::Edit,
    files: attachments::Attachments,
    answer: edit::Edit,
    replay: Option<std::vec::IntoIter<String>>,
    follow: bool,
    selecting: bool,
    seeking: bool,
    loading: Option<Receiver<std::result::Result<(History,String),String>>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    details: Option<Receiver<std::result::Result<Detail,String>>>,
}

impl App {
    fn new(hwnd: HWND) -> Result<Self> {
        let d2d = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let gfx = Gfx::new(&d2d)?;
        let surface = gfx.surface_at(hwnd, 1, 1, false)?;
        let draft=edit::Edit::new(hwnd,true)?;
        attachments::clipboard::hook(hwnd,draft.hwnd)?;
        Ok(Self {
            chat: chat::Chat::new(),sessions:Default::default(),
            gfx, surface, fonts: Fonts::new()?, size: (1,1), scale: 1.,
            reader: Reader::new(History::demo(120)), name: "排版示例 · 120 轮".into(), info: String::new(),
            search: edit::Edit::new(hwnd,false)?, draft, files:Default::default(), replay: None, follow: false,
            answer:edit::Edit::new(hwnd,true)?,
            selecting: false, seeking: false, loading: None, details: None, cancel: Default::default(),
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
        let (_,prompt)=match self.files.prepare(&self.draft.text()) {
            Ok(data)=>data,
            Err(e)=>{ self.info=e; self.draft.focus(false); return }
        };
        if self.loading.is_some() { self.info = "记录打开后再试发".into(); return }
        let mut chunks = Vec::new();
        for line in [
            "已收到本地试发的文字。这是预设回放，没有调用 AI。",
            "可以在回复生成时输入下一条，或者向上翻阅之前的对话。",
            "滚动到历史位置后，新内容继续追加。点击右上角的「末尾」可以回到最新内容。",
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
        self.reader.trial(&prompt);
        self.replay = Some(chunks.into_iter());
        self.follow = true;
        self.info.clear();
        self.draft.clear();
        self.draft.focus(false);
    }

    fn draw(&mut self, hwnd: HWND) -> Result<()> {
        if !self.chat.menu && !self.reader.refresh.is_empty() { self.refresh_detail(hwnd); }
        let mut rc = RECT::default();
        unsafe { GetClientRect(hwnd,&mut rc)?; }
        if rc.right <= 0 || rc.bottom <= 0 { return Ok(()) }
        let size = (rc.right as u32,rc.bottom as u32);
        let swap = self.surface.swap.clone();
        if self.size != size {
            self.gfx.resize(&swap, size.0, size.1)?;
            self.size = size;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(1) as f32;
        self.scale = dpi/96.;
        let (w,h) = (size.0 as f32/self.scale,size.1 as f32/self.scale);
        let left = if w>=850. { NAV } else { 0. };
        let search_w = if w<650. { 70. } else { 121. };
        self.search.place(dpi as u32,w-194.-search_w,14.,search_w,21.)?;
        let strip=self.file_bar();
        let bar=self.task_bar()+strip;
        let answering=self.chat.tasks.answering();
        if answering {
            self.draft.hide();
            self.chat.tasks.input(&mut self.answer,dpi as u32,w,h-COMPOSER-FOOT)?;
        } else {
            self.answer.hide();
            self.draft.place(dpi as u32,left+32.,h-COMPOSER-FOOT+19.,(w-left-174.).max(60.),51.)?;
        }
        if self.chat.menu { self.scroll_sessions(h,0); }
        self.gfx.bind(&swap,dpi)?;
        let dc = &self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(BG))); }
        let p = Paint { gfx: &self.gfx, fonts: &self.fonts };
        let result = if self.chat.menu {
            self.sessions(&p,w,h);
            Ok(())
        } else if self.chat.meter.open() {
            self.chat.meter.draw(&p,w,h-bar,self.chat.busy);
            Ok(())
        } else if self.files.open() {
            self.files.draw(&p,w,h-COMPOSER-bar)
        } else if let Some(reader)=self.chat.tasks.reader() {
            reader.draw_rows(&p,w,h-COMPOSER-bar)
        } else { self.reader.draw(&p,w,h-COMPOSER-bar) };
        if result.is_ok() && !self.files.open() && !self.chat.menu && !self.chat.tasks.open() && !self.chat.meter.open() { self.follow = self.reader.following(); }
        let f = &self.fonts;
        p.fill(0.,0.,w,HEADER,PANEL);
        p.fill(0.,HEADER-1.,w,1.,LINE);
        p.fill(16.,15.,4.,18.,ACCENT);
        if w >= 650. { p.label(28.,10.,106.,"Deckline",&f.title,TEXT); }
        let tabs = if w>=650. { 124. } else { 28. };
        let live = self.chat.active;
        let pending=if self.chat.stopping { None } else { self.chat.tasks.pending() };
        let badge=self.badge();
        let tab=if !live && self.sessions.others.iter().any(|c|c.busy || c.unread) || !live && self.chat.unread { "Codex ●" } else if pending.is_some() { "Codex ●" } else if self.chat.busy { "Codex ···" } else { "Codex" };
        for (x,label,on) in [(tabs,"本地预览",!live),(tabs+84.,tab,live)] {
            p.fill(x,9.,78.,30.,if on { QUESTION } else { SURFACE });
            p.label(x+8.,14.,70.,label,&f.bold,if on || x>tabs && pending.is_some() { ACCENT } else { TEXT });
            if on { p.fill(x,38.,78.,1.,ACCENT); }
        }
        if w > 770. {
            let title = if live { if self.chat.review { "逐次审批" } else if self.chat.temporary { "只读临时会话" } else { "只读会话" } } else { &self.name };
            p.label(302.,14.,w-672.,title,&f.small,MUTED);
        }
        let searching = unsafe { GetFocus() == self.search.hwnd };
        let search_x = w-237.-search_w;
        p.fill(search_x,9.,search_w+51.,30.,SURFACE);
        if searching { p.fill(search_x,38.,search_w+51.,1.,ACCENT); }
        p.label(search_x+8.,14.,32.,"搜索",&f.small,MUTED);
        p.fill(w-178.,9.,58.,30.,SURFACE);
        p.label(w-162.,14.,48.,"末尾",&f.bold,TEXT);
        p.fill(w-112.,9.,96.,30.,QUESTION);
        p.label(w-91.,14.,80.,if self.chat.menu { "返回对话" } else if live { &badge } else { "打开记录" },&f.bold,ACCENT);
        let y = h-COMPOSER-FOOT;
        if bar>strip { self.chat.tasks.bar(&p,y-bar,w); }
        if strip>0. { self.files.bar(&p,y-strip,w); }
        p.fill(0.,y,w,COMPOSER,PANEL);
        p.fill(0.,y,w,1.,LINE);
        if answering {
            self.chat.tasks.controls(&p,w,y);
        } else {
            if left > 0. {
                p.label(16.,y+16.,212.,if !live { "本地试发   ·   未连接 AI" } else if self.chat.temporary { "Codex   ·   临时会话" } else { "Codex   ·   保存会话" },&f.bold,ACCENT);
                p.label(16.,y+46.,218.,if live { pending.unwrap_or(&self.chat.status) } else { "仅在当前窗口保留，不写回文件" },&f.small,MUTED);
            }
            p.fill(left+20.,y+9.,w-left-150.,70.,SURFACE);
            if unsafe { GetFocus() == self.draft.hwnd } { p.fill(left+20.,y+78.,w-left-150.,1.,ACCENT); }
            p.fill(w-112.,y+9.,96.,34.,QUESTION);
            let action = match (live,self.chat.busy,self.chat.stopping,self.replay.is_some()) {
                (true,_,true,_) => "停止中…",
                (true,true,_,_) => "停止生成",
                (true,false,_,_) => "发送给 AI",
                (_,_,_,true) => "停止回放",
                _ => "本地试发",
            };
            p.label(w-94.,y+15.,78.,if self.chat.menu { "返回对话" } else { action },&f.bold,ACCENT);
            if self.chat.can_swap() {
                p.fill(w-112.,y+49.,30.,30.,SURFACE);
                p.label(w-105.,y+54.,24.,"＋",&f.bold,TEXT);
                p.fill(w-78.,y+49.,62.,30.,QUESTION);
                p.label(w-68.,y+54.,50.,"换草稿",&f.small,ACCENT);
            } else if !self.chat.menu {
                p.fill(w-112.,y+49.,96.,30.,SURFACE);
                p.label(w-91.,y+54.,72.,"＋ 附件",&f.bold,TEXT);
            }
        }
        p.fill(0.,h-FOOT,w,FOOT,PANEL);
        p.fill(0.,h-FOOT,w,1.,LINE);
        let his = &self.reader.history;
        let stats = if his.calls==0 {
            format!("{} 条提问     {} 项操作",his.questions.len(),his.operations)
        } else if his.operations>0 {
            format!("{} 条提问     {} 项操作     {} 次调用",his.questions.len(),his.operations,his.calls)
        } else { format!("{} 条提问     {} 次调用     {} 次配对", his.questions.len(),his.calls,his.paired) };
        let reading=self.files.panel(&mut self.chat.tasks).unwrap_or(&mut self.reader);
        let tip = if reading.history.cache_error { "正文缓存读取失败，请重新打开记录".into() } else if reading.searching() { "正在搜索…".into() } else if !self.info.is_empty() { self.info.clone() } else if reading.history.invalid > 0 { format!("已跳过 {} 行损坏记录",reading.history.invalid) }
            else if searching { "回车下一处    Shift+回车上一处    Esc 退出".into() }
            else if live { pending.unwrap_or(&self.chat.status).to_owned() }
            else if self.replay.is_some() { if self.follow { "正在回放示例回复".into() } else { "后台回放中，点「末尾」继续跟随".into() } }
            else { "Ctrl+F 搜索    ·    拖入 JSONL    ·    Ctrl+O 打开".into() };
        let color=if self.info.is_empty() && reading.history.invalid==0 { MUTED } else { ACCENT };
        if !self.info.is_empty() && !self.chat.menu && w<900. {
            // 窄窗仍需完整读到附件失败原因，保留两侧的模型和额度入口。
            if live {
                p.fill(12.,h-FOOT+4.,64.,24.,SURFACE);
                p.label(24.,h-26.,48.,"模型 ▾",&f.small,TEXT);
                p.label(86.,h-26.,w-178.,&self.info,&f.small,ACCENT);
                p.fill(w-76.,h-FOOT+4.,64.,24.,SURFACE);
                p.label(w-63.,h-26.,48.,"用量 ›",&f.small,TEXT);
            } else { p.label(16.,h-26.,w-32.,&self.info,&f.small,ACCENT); }
        } else if live && !self.chat.menu {
            let mode=if self.chat.review { "逐次审批" } else if self.chat.temporary { "只读临时" } else { "只读保存" };
            self.chat.meter.footer(&p,w,h,&tip,color,mode);
        } else {
            p.label(16.,h-26.,278.,&stats,&f.small,MUTED);
            p.label(292.,h-26.,w-304.,&tip,&f.small,color);
        }
        unsafe { dc.EndDraw(None,None)?; }
        result?;
        self.gfx.present(&swap)
    }

    fn read_detail(&mut self, hwnd: HWND, index: usize, copying: bool, refresh: bool) {
        let Some(output) = self.reader.history.outputs.get(&index).cloned() else {
            let text=copy_rows(self.reader.history.rows[index].details.as_deref().unwrap_or_default());
            self.info=if copy(hwnd,&text).is_ok() { "已复制操作和输出" } else { "复制失败，请重试" }.into();
            return
        };
        let (tx,rx) = mpsc::channel();
        self.details = Some(rx);
        if !refresh { self.info = "正在读取工具输出…".into(); }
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

    fn event(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let x = (lp.0 as i16) as f32/self.scale;
        let y = ((lp.0 >> 16) as i16) as f32/self.scale;
        let (w,h) = (self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let ctrl = || unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
        match msg {
            ATTACHED => self.poll_files(),
            MEASURED => {
                for chat in &mut self.sessions.others { chat.meter.sample.finish(); }
                return self.chat.meter.sample.finish() && self.chat.active && self.chat.meter.tab==meter::Tab::Usage
            }
            SYNC_BLOCKS => self.sync_blocks(),
            PASTE => self.info=self.paste(hwnd).err().unwrap_or_default(),
            LOADED => {
                self.loaded();
                if self.replay.is_none() { unsafe { let _ = KillTimer(Some(hwnd),REPLAY); } }
            }
            SUBMIT if self.chat.tasks.answering() => self.info="请点击确认按钮提交".into(),
            SUBMIT => self.submit(hwnd),
            WM_COMMAND if lp.0==self.answer.hwnd.0 as isize && wp.0>>16==0x300 => {
                let changed=self.chat.tasks.edit_changed() || !self.info.is_empty();
                self.info.clear();
                return changed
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
                    self.info = if self.follow { "回放完成".into() } else { "回放完成，点击「末尾」查看".into() };
                }
            }
            WM_COMMAND if lp.0 == self.search.hwnd.0 as isize && wp.0>>16==0x300 => {
                if let Some(reader)=self.reading() { reader.start_search(String::new()); }
                self.info.clear();
            }
            WM_COMMAND if lp.0==self.search.hwnd.0 as isize && wp.0>>16==0x100 => self.chat.meter.close(),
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
            WM_SIZE => {}
            WM_DROPFILES => {
                self.info.clear();
                if let Err(e)=self.dropped(hwnd,HDROP(wp.0 as _),h-FOOT-COMPOSER) { self.info=e; }
            }
            WM_MOUSEWHEEL => {
                let mut pos = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
                unsafe { let _ = ScreenToClient(hwnd,&mut pos); }
                let ticks = (wp.0 >> 16) as i16 as f32 / 120.;
                if self.chat.menu {
                    self.scroll_sessions(h,(-ticks*3.).round() as isize);
                } else if self.chat.meter.open() {
                    self.chat.meter.scroll(h-self.task_bar()-self.file_bar(),(-ticks*3.).round() as isize,self.chat.busy);
                } else if let Some(r)=self.files.panel(&mut self.chat.tasks) {
                    r.scroll(-ticks*78.);
                } else if self.files.open() { return false }
                else if (pos.x as f32) < self.reader.nav*self.scale {
                    self.reader.nav_scroll((-ticks*3.).round() as isize);
                } else { self.follow=false; self.reader.scroll(-ticks*78.); }
            }
            WM_LBUTTONDOWN => {
                let compact=!self.info.is_empty() && w<900.;
                self.info.clear();
                unsafe { let _ = SetFocus(Some(hwnd)); }
                if y < HEADER {
                    let tabs = if w>=650. { 124. } else { 28. };
                    if (tabs..tabs+78.).contains(&x) { self.switch(false); }
                    if (tabs+84. ..tabs+162.).contains(&x) { self.switch(true); }
                    if (w-if w<650. { 307. } else { 358. } ..w-186.).contains(&x) { self.chat.meter.close(); self.search.focus(true); }
                    if (w-112. ..w-16.).contains(&x) {
                        if self.chat.active { self.browse(hwnd,None); } else { request_file(hwnd); }
                    }
                    if (w-178. ..w-120.).contains(&x) {
                        if let Some(r)=self.files.panel(&mut self.chat.tasks) { r.tail(); } else if !self.files.open() { self.reader.tail(); self.follow=true; }
                    }
                } else if self.chat.menu && y<h-FOOT-COMPOSER {
                    self.pick_session(hwnd,x,y,h);
                } else if (h-FOOT-COMPOSER-self.file_bar() ..h-FOOT-COMPOSER).contains(&y) {
                    self.click_file(x,w);
                } else if (h-FOOT-COMPOSER-self.file_bar()-self.task_bar() ..h-FOOT-COMPOSER).contains(&y) {
                    self.files.close();
                    self.chat.meter.close();
                    self.click_bar(x,w);
                } else if y<h-FOOT-COMPOSER && self.chat.meter.open() {
                    self.pick_meter(hwnd,x,y,w,h-self.task_bar()-self.file_bar());
                } else if y<h-FOOT-COMPOSER && (self.chat.tasks.open() || self.files.open()) {
                    if !self.choose_answer(x,y) && let Some(r)=self.files.panel(&mut self.chat.tasks) {
                        self.seeking=x>=w-14.;
                        if self.seeking { r.seek(y); } else { self.selecting=r.down(x,y); }
                        if self.selecting || self.seeking { unsafe { SetCapture(hwnd); } }
                    }
                } else if y < h-FOOT-COMPOSER {
                    self.follow = false;
                    self.seeking = x>=w-14.;
                    if self.seeking { self.reader.seek(y); }
                    else {
                        self.selecting = self.reader.down(x,y);
                        if let Some(index) = self.reader.requested.take() && self.details.is_none() {
                            self.read_detail(hwnd,index,self.reader.copying,false);
                        }
                    }
                    if self.selecting || self.seeking { unsafe { SetCapture(hwnd); } }
                } else if y<h-FOOT && self.chat.tasks.answering() {
                    let dy=y-h+FOOT+COMPOSER;
                    if (w-242. ..w-137.).contains(&x) {
                        if (8. ..38.).contains(&dy) { self.reply(false); }
                        if (46. ..76.).contains(&dy) { self.reply(true); }
                    } else if (w-129. ..w-16.).contains(&x) && (46. ..76.).contains(&dy) { self.submit(hwnd); }
                } else if y < h-FOOT {
                    if (w-112. ..w-16.).contains(&x) && (9. ..43.).contains(&(y-h+FOOT+COMPOSER)) {
                        if self.chat.menu { self.browse(hwnd,None); } else { self.submit(hwnd); }
                    }
                    else if !self.chat.menu && (w-112. ..w-16.).contains(&x) && (49. ..79.).contains(&(y-h+FOOT+COMPOSER)) {
                        if self.chat.can_swap() && x>=w-78. { self.swap_draft(); }
                        else { unsafe { let _=PostMessageW(Some(hwnd),ADD,WPARAM(0),LPARAM(0)); } }
                    }
                    else if x>self.reader.nav { self.draft.focus(false); }
                } else if self.chat.active && !self.chat.menu {
                    let (model_end,usage)=if compact { (76.,76.) } else { (214.,meter::usage_width(w)) };
                    if (12. ..model_end).contains(&x) { self.open_meter(hwnd,meter::Tab::Models,false); }
                    if (w-usage ..w-12.).contains(&x) { self.open_meter(hwnd,meter::Tab::Usage,false); }
                }
            }
            WM_MOUSEMOVE if self.selecting => if let Some(r)=self.reading() { r.drag(x,y); }
            WM_MOUSEMOVE if self.seeking => if let Some(r)=self.reading() { r.seek(y); }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                if !self.selecting && !self.seeking { return false }
                self.selecting = false;
                self.seeking = false;
                if msg == WM_LBUTTONUP { unsafe { let _ = ReleaseCapture(); } }
            }
            WM_KEYDOWN if wp.0==9 && ctrl()=>self.cycle(unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 }),
            WM_KEYDOWN => {
                self.info.clear();
                let page = (h-HEADER-FOOT-COMPOSER-40.).max(24.);
                if self.chat.meter.open() && (wp.0==0x72 || wp.0==0x46 && ctrl()) { self.chat.meter.close(); }
                if self.chat.meter.open() {
                    match wp.0 as u16 {
                        0x1b => self.chat.meter.close(),
                        0x21 | 0x26 => self.chat.meter.scroll(h-self.task_bar()-self.file_bar(),-1,self.chat.busy),
                        0x22 | 0x28 => self.chat.meter.scroll(h-self.task_bar()-self.file_bar(),1,self.chat.busy),
                        _ => return false,
                    }
                    return true
                }
                if self.chat.tasks.open() && wp.0==0x1b {
                    self.chat.tasks.save_answer(&self.answer);
                    self.chat.tasks.close();
                    unsafe { let _=SetFocus(Some(hwnd)); }
                    return true
                }
                if self.files.open() && wp.0==0x1b { self.files.close(); return true }
                if self.files.open() && self.files.reader.is_none() { return false }
                let panel=self.chat.tasks.open() || self.files.open();
                let reader=self.files.panel(&mut self.chat.tasks).unwrap_or(&mut self.reader);
                match wp.0 as u16 {
                    0x1b if self.chat.menu && !self.chat.loading => self.browse(hwnd,None),
                    0x4f if ctrl() => request_file(hwnd),
                    0x46 if ctrl() => self.search.focus(true),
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
                    0x23 => reader.tail(),
                    0x21 => reader.scroll(-page),
                    0x22 => reader.scroll(page),
                    0x26 => reader.scroll(-26.),
                    0x28 => reader.scroll(26.),
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }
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
    unsafe {
        match msg {
            WM_CTLCOLOREDIT => return edit::background(HDC(wp.0 as _)),
            WM_DESTROY => { PostQuitMessage(0); return LRESULT(0) }
            WM_GETMINMAXINFO => {
                let scale = GetDpiForWindow(hwnd) as f32/96.;
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x:(550.*scale) as i32, y:(320.*scale) as i32 };
                return LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd,None,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOZORDER|SWP_NOACTIVATE);
                return LRESULT(0)
            }
            ADD => {
                if let Some(paths)=attachments::clipboard::choose_files(hwnd) {
                    APP.with_borrow_mut(|a| if let Some(app)=a {
                        app.info=app.attach(hwnd,paths).err().unwrap_or_default();
                        app.draft.focus(false);
                    });
                    let _=InvalidateRect(Some(hwnd),None,false);
                }
                return LRESULT(0)
            }
            OPEN => {
                if let Some(path) = choose(hwnd) {
                    APP.with_borrow_mut(|a| if let Some(app) = a { app.open(hwnd,path); });
                    let _ = InvalidateRect(Some(hwnd),None,false);
                }
                return LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                APP.with(|cell| {
                    if let Ok(mut app) = cell.try_borrow_mut() && let Some(a) = app.as_mut() && a.draw(hwnd).is_err() {
                        a.info = "绘图失败，请重新打开工作台".into();
                    }
                });
                let _ = EndPaint(hwnd,&ps);
                return LRESULT(0)
            }
            _ => {}
        }
        let handled = APP.with(|cell| cell.try_borrow_mut().is_ok_and(|mut app| app.as_mut().is_some_and(|a| a.event(hwnd,msg,wp,lp))));
        if handled {
            let _ = InvalidateRect(Some(hwnd),None,false);
            return LRESULT(0)
        }
        DefWindowProcW(hwnd,msg,wp,lp)
    }
}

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

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok()?;
        let hwnd = create()?;
        let mut app = App::new(hwnd)?;
        let (search,draft,answer) = (app.search.hwnd,app.draft.hwnd,app.answer.hwnd);
        if let Some(path) = std::env::args_os().nth(1) { app.open(hwnd,PathBuf::from(path)); }
        APP.with_borrow_mut(|a| *a = Some(app));
        let _ = ShowWindow(hwnd,SW_SHOWNORMAL);
        let mut msg = MSG::default();
        loop {
            // 有输入、重绘等消息时先处理。只在搜索期间利用队列空隙，空闲时仍阻塞等待。
            if APP.with_borrow_mut(|a| a.as_mut().is_some_and(|a| a.reading().is_some_and(|r|r.searching()))) && !PeekMessageW(&mut msg,None,0,0,PM_NOREMOVE).as_bool() {
                APP.with_borrow_mut(|state| {
                    let Some(app) = state else { return };
                    if let Some(found) = app.reading().and_then(Reader::search_slice) {
                        if !found { app.info = "正文中没有找到，折叠内容请先展开".into(); }
                        let _ = InvalidateRect(Some(hwnd),None,false);
                    }
                });
                continue
            }
            if GetMessageW(&mut msg,None,0,0).0 <= 0 { break }
            if msg.message==WM_KEYDOWN && (msg.hwnd==search || msg.hwnd==draft || msg.hwnd==answer) {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32)<0;
                if msg.hwnd==draft {
                    let key=msg.wParam.0;
                    if key==0x56 && ctrl || key==0x2d && GetKeyState(VK_SHIFT.0 as i32)<0 {
                        SendMessageW(hwnd,PASTE,None,None);
                        continue
                    }
                    if matches!(key,8|0x2e) && !ctrl && APP.with_borrow_mut(|a|a.as_mut().is_some_and(|a|a.delete_marker(key==8))) {
                        let _=InvalidateRect(Some(hwnd),None,false);
                        continue
                    }
                }
                match msg.wParam.0 {
                    0x0d if msg.hwnd==draft && ctrl => { SendMessageW(hwnd,SUBMIT,None,None); continue }
                    0x41 if ctrl => { SendMessageW(msg.hwnd,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); continue }
                    0x09 if ctrl => msg.hwnd=hwnd,
                    0x09 => { let _ = SetFocus(Some(if msg.hwnd!=search { search } else if IsWindowVisible(answer).as_bool() { answer } else if IsWindowVisible(draft).as_bool() { draft } else { hwnd })); continue }
                    0x1b | 0x72 => msg.hwnd = hwnd,
                    0x0d if msg.hwnd==search => msg.hwnd = hwnd,
                    0x46 | 0x4f if ctrl => msg.hwnd = hwnd,
                    _ => {}
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(mut app) = APP.with_borrow_mut(Option::take) { for chat in &mut app.sessions.others { chat.shutdown(); } app.chat.shutdown(); }
        CoUninitialize();
        Ok(())
    }
}
