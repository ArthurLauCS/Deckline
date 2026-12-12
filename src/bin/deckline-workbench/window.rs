//! 窗口和消息循环。后台线程只读选中的文件，通过消息唤醒窗口，静置时不轮询。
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
#[cfg(test)]
mod tests;
thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

struct App {
    gfx: Gfx,
    surface: Surface,
    fonts: Fonts,
    size: (u32,u32),
    scale: f32,
    reader: Reader,
    name: String,
    info: String,
    search: bool,
    query: Vec<u16>,
    selecting: bool,
    seeking: bool,
    loading: Option<Receiver<std::result::Result<(History,String),String>>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    details: Option<Receiver<(usize,std::result::Result<Vec<history::Row>,String>)>>,
}

impl App {
    fn new(hwnd: HWND) -> Result<Self> {
        let d2d = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let gfx = Gfx::new(&d2d)?;
        let surface = gfx.surface(hwnd, 1, 1)?;
        Ok(Self {
            gfx, surface, fonts: Fonts::new()?, size: (1,1), scale: 1.,
            reader: Reader::new(History::demo(120)), name: "排版示例 · 120 轮".into(), info: String::new(),
            search: false, query: Vec::new(), selecting: false, seeking: false, loading: None, details: None, cancel: Default::default(),
        })
    }

    fn open(&mut self, hwnd: HWND, path: PathBuf) {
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
                self.query.clear();
                self.search = false;
                self.selecting = false;
                self.seeking = false;
            }
            Err(e) => self.info = e,
        }
    }

    fn draw(&mut self, hwnd: HWND) -> Result<()> {
        let mut rc = RECT::default();
        unsafe { GetClientRect(hwnd,&mut rc)?; }
        if rc.right <= 0 || rc.bottom <= 0 { return Ok(()) }
        let size = (rc.right as u32,rc.bottom as u32);
        let swap = &self.surface.swap;
        if self.size != size {
            self.gfx.resize(swap, size.0, size.1)?;
            self.size = size;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(1) as f32;
        self.scale = dpi/96.;
        let (w,h) = (size.0 as f32/self.scale,size.1 as f32/self.scale);
        self.gfx.bind(swap,dpi)?;
        let dc = &self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(BG))); }
        let p = Paint { gfx: &self.gfx, fonts: &self.fonts };
        let result = self.reader.draw(&p,w,h);
        let f = &self.fonts;
        p.fill(0.,0.,w,HEADER,PANEL);
        p.fill(0.,HEADER-1.,w,1.,LINE);
        p.fill(16.,15.,4.,18.,ACCENT);
        p.label(28.,10.,106.,"Deckline",&f.title,TEXT);
        if w > 630. { p.label(126.,14.,124.,"本地记录   /   只读",&f.small,MUTED); }
        if w > 890. { p.label(NAV+20.,14.,w-NAV-408.,&self.name,&f.small,MUTED); }
        let query = String::from_utf16_lossy(&self.query);
        let field = if self.search { format!("{query}│") } else if query.is_empty() { "搜索正文    Ctrl+F".into() } else { query };
        p.fill(w-358.,9.,172.,30.,SURFACE);
        if self.search { p.fill(w-358.,38.,172.,1.,ACCENT); }
        p.label(w-349.,14.,156.,&field,&f.small,if self.search { TEXT } else { MUTED });
        p.fill(w-178.,9.,58.,30.,SURFACE);
        p.label(w-162.,14.,48.,"末尾",&f.bold,TEXT);
        p.fill(w-112.,9.,96.,30.,QUESTION);
        p.label(w-91.,14.,80.,"打开记录",&f.bold,ACCENT);
        p.fill(0.,h-FOOT,w,FOOT,PANEL);
        p.fill(0.,h-FOOT,w,1.,LINE);
        let his = &self.reader.history;
        let stats = format!("{} 条提问     {} 次操作     {} 次配对", his.questions.len(),his.calls,his.paired);
        let tip = if his.cache_error { "正文缓存读取失败，请重新打开记录".into() } else if self.reader.searching() { "正在搜索…".into() } else if !self.info.is_empty() { self.info.clone() } else if his.invalid > 0 { format!("已跳过 {} 行损坏记录",his.invalid) }
            else if self.search { "回车下一处    Shift+回车上一处    Esc 退出".into() } else { "拖入 JSONL    ·    Ctrl+O 打开    ·    Ctrl+C 复制".into() };
        p.label(16.,h-26.,278.,&stats,&f.small,MUTED);
        p.label(292.,h-26.,w-304.,&tip,&f.small,if self.info.is_empty() && his.invalid == 0 { MUTED } else { ACCENT });
        unsafe { dc.EndDraw(None,None)?; }
        result?;
        self.gfx.present(swap)
    }

    fn event(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let x = (lp.0 as i16) as f32/self.scale;
        let y = ((lp.0 >> 16) as i16) as f32/self.scale;
        let (w,h) = (self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let ctrl = || unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
        match msg {
            LOADED => self.loaded(),
            DETAIL => {
                if let Some(Ok((index,result))) = self.details.as_ref().map(|rx| rx.try_recv()) {
                    self.details = None;
                    match result {
                        Ok(rows) => { self.reader.expand(index,rows); self.info.clear(); }
                        Err(e) => self.info = e,
                    }
                }
            }
            WM_SIZE => {}
            WM_DROPFILES => unsafe {
                let drop = HDROP(wp.0 as _);
                let mut buffer = vec![0; DragQueryFileW(drop,0,None) as usize+1];
                let n = DragQueryFileW(drop,0,Some(&mut buffer));
                DragFinish(drop);
                if n>0 { self.open(hwnd,PathBuf::from(String::from_utf16_lossy(&buffer[..n as usize]))); }
            }
            WM_MOUSEWHEEL => {
                let mut pos = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
                unsafe { let _ = ScreenToClient(hwnd,&mut pos); }
                let ticks = (wp.0 >> 16) as i16 as f32 / 120.;
                if (pos.x as f32) < self.reader.nav*self.scale {
                    self.reader.nav_scroll((-ticks*3.).round() as isize);
                } else { self.reader.scroll(-ticks*78.); }
            }
            WM_LBUTTONDOWN => {
                self.info.clear();
                self.search = y<HEADER && (w-358. ..w-186.).contains(&x);
                if y < HEADER {
                    if (w-112. ..w-16.).contains(&x) { request_file(hwnd); }
                    if (w-178. ..w-120.).contains(&x) { self.reader.tail(); }
                } else if y < h-FOOT {
                    self.seeking = x>=w-14.;
                    if self.seeking { self.reader.seek(y); }
                    else {
                        self.selecting = self.reader.down(x,y);
                        if let Some(index) = self.reader.requested.take() && self.details.is_none() {
                            let output = self.reader.history.outputs[&index].clone();
                            let (tx,rx) = mpsc::channel();
                            self.details = Some(rx);
                            self.info = "正在读取工具输出…".into();
                            let handle = hwnd.0 as usize;
                            std::thread::spawn(move || {
                                if tx.send((index,output.load())).is_ok() {
                                    unsafe { let _ = PostMessageW(Some(HWND(handle as _)),DETAIL,WPARAM(0),LPARAM(0)); }
                                }
                            });
                        }
                    }
                    if self.selecting || self.seeking { unsafe { SetCapture(hwnd); } }
                }
            }
            WM_MOUSEMOVE if self.selecting => self.reader.drag(x,y),
            WM_MOUSEMOVE if self.seeking => self.reader.seek(y),
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                if !self.selecting && !self.seeking { return false }
                self.selecting = false;
                self.seeking = false;
                if msg == WM_LBUTTONUP { unsafe { let _ = ReleaseCapture(); } }
            }
            WM_KEYDOWN => {
                self.info.clear();
                let page = (h-HEADER-FOOT-40.).max(24.);
                match wp.0 as u16 {
                    0x4f if ctrl() => request_file(hwnd),
                    0x46 if ctrl() => { self.search = true; self.query.clear(); self.reader.start_search(String::new()); }
                    0x43 if ctrl() => {
                        let s = self.reader.selected();
                        self.info = if s.is_empty() { "请先选中文字" } else if copy(hwnd,&s).is_ok() { "已复制" } else { "复制失败，请重试" }.into();
                    }
                    0x1b => { self.search = false; self.query.clear(); self.reader.start_search(String::new()); }
                    0x0d | 0x72 if !self.query.is_empty() => {
                        self.reader.find(String::from_utf16_lossy(&self.query),unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 });
                    }
                    0x24 => self.reader.jump(0),
                    0x23 => self.reader.tail(),
                    0x21 => self.reader.scroll(-page),
                    0x22 => self.reader.scroll(page),
                    0x26 => self.reader.scroll(-26.),
                    0x28 => self.reader.scroll(26.),
                    _ => return false,
                }
            }
            WM_CHAR if self.search => {
                match wp.0 as u16 {
                    8 => { if matches!(self.query.pop(),Some(0xdc00..=0xdfff)) { self.query.pop(); } }
                    ch if ch >= 32 => self.query.push(ch),
                    _ => return false,
                }
                self.reader.start_search(String::new());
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
        CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP|WS_EX_ACCEPTFILES,wc.lpszClassName,w!("Deckline Workbench   /   本地对话"),WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,CW_USEDEFAULT,1160,820,None,None,Some(wc.hInstance),None)
    }
}

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok()?;
        let hwnd = create()?;
        let mut app = App::new(hwnd)?;
        if let Some(path) = std::env::args_os().nth(1) { app.open(hwnd,PathBuf::from(path)); }
        APP.with_borrow_mut(|a| *a = Some(app));
        let _ = ShowWindow(hwnd,SW_SHOWNORMAL);
        let mut msg = MSG::default();
        loop {
            // 有输入、重绘等消息时先处理。只在搜索期间利用队列空隙，空闲时仍阻塞等待。
            if APP.with_borrow(|a| a.as_ref().is_some_and(|a| a.reader.searching())) && !PeekMessageW(&mut msg,None,0,0,PM_NOREMOVE).as_bool() {
                APP.with_borrow_mut(|state| {
                    let Some(app) = state else { return };
                    if let Some(found) = app.reader.search_slice() {
                        if !found { app.info = "正文中没有找到，折叠内容请先展开".into(); }
                        let _ = InvalidateRect(Some(hwnd),None,false);
                    }
                });
                continue
            }
            if GetMessageW(&mut msg,None,0,0).0 <= 0 { break }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        APP.with_borrow_mut(|a| *a = None);
        CoUninitialize();
        Ok(())
    }
}
