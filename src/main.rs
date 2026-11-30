#![windows_subsystem = "windows"]
//! Deckline：个人桌面应用，竖窗常驻在屏幕右侧。窗口没有系统标题栏，整块都是客户区：
//! 顶栏空白处拖动窗口，四边四角改尺寸，右上角有最小化和关闭按钮；任务栏有按钮，没有托盘图标。
//! 中间是 Orca 的项目和工作树列表（可滚动），单击一行就让 Orca 切到那个工作树和终端；底栏显示 Orca 的连接状态和提示。

mod config;
mod gfx;
mod json;
mod model;
mod orca;
mod sync;
mod sys;
mod theme;
mod view;

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use model::{Card, Jump, Snapshot};
use sync::{Cmd, Msg, WM_APP_WAKE};
use theme::{ROW_H, STATUS_H, TOPBAR_H, Theme, WHEEL_STEP};
use view::{Fonts, Hit};

/// 窗口类名；再次启动时按它找到已开的窗口
const CLASS: PCWSTR = w!("DecklineMain");
/// 窗口样式：WS_POPUP + WS_THICKFRAME 没有系统标题栏但能拖边缘缩放；WS_MINIMIZEBOX + WS_SYSMENU 让任务栏按钮能最小化、还原和关闭。
/// 没有 WS_MAXIMIZEBOX：窗口不能最大化，双击顶栏、Win+↑ 都不会把它变大
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_SYSMENU.0);
/// 四边四角可拖动改尺寸的宽度（DIP）
const EDGE: f32 = 6.0;
/// 首次启动的窗口宽（DIP）
const DEFAULT_W: f32 = 580.0;
/// 最窄宽度（DIP）
const MIN_W: f32 = 420.0;
/// 最矮高度（DIP）：顶栏、底栏和一行。再矮底栏就会盖到顶栏的按钮上
const MIN_H: f32 = TOPBAR_H + STATUS_H + ROW_H;
/// 每分钟刷新相对时间的定时器编号和间隔（毫秒）
const MINUTE_TIMER: usize = 1;
const MINUTE_MS: u32 = 60_000;
/// 鼠标离开窗口客户区的消息（申请跟踪后才会收到）
const WM_MOUSELEAVE: u32 = 0x02A3;

/// 界面状态：只在界面线程上读写
pub struct App {
    hwnd: HWND,
    d2d: ID2D1Factory1,
    gfx: gfx::Gfx,
    fonts: Fonts,
    theme: Theme,
    surf: Option<gfx::Surface>,
    /// 最近一帧里各个可点区域（DIP，客户区坐标）；行的区域带着画它时的跳转目标
    hits: Vec<(D2D_RECT_F, Hit)>,
    /// 左键按下时落在哪个可点区域上（连同那一帧里它的跳转目标）；抬起时还在同一个区域上才算点到它
    pressed: Option<Hit>,
    /// Orca 最近一次交来的完整状态；断线后保留，用来每分钟重算相对时间
    snap: Option<Snapshot>,
    /// 要显示的卡片，由 `snap` 算出
    cards: Vec<Card>,
    /// Orca 在线与否（一启动先当作在线，第一次同步失败时后台会通知）
    online: bool,
    /// 已请后台跳转、结果还没回来；这期间单击行不再发请求
    jumping: bool,
    /// 上一下单击点在哪一行（工作树编号）和它的时间（窗口消息的毫秒数），用来认出双击的第二下；上一下没点在行上时为空
    last_click: Option<(String, u32)>,
    /// 底栏提示，留到下一次单击（窗口内任何位置）或 Orca 断开；没有提示时为空
    notice: Option<String>,
    /// 列表滚动量（DIP）和内容总高（DIP，来自最近一帧）
    scroll: f32,
    content_h: f32,
    /// 鼠标下的可点区域：每画一帧取那一帧的悬停，鼠标移动时按最近一帧的区域更新；没有时为空
    hover: Option<Hit>,
    /// 鼠标在窗口里、已申请离开通知（离开窗口时清掉）
    tracking: bool,
    /// 发给后台同步线程的请求
    cmd: Sender<Cmd>,
    /// 后台同步线程送来的结果
    rx: Receiver<Msg>,
}

/// 窗口过程拿界面状态的入口，持有它到进程结束；窗口建好、状态放好之前为空
static mut APP: *mut App = std::ptr::null_mut();

/// 单线程 UI，全局状态只在主线程上访问。每次借用只用到那条语句或那个分支结束：
/// 会把消息同步送回本窗口的系统调用都在借用之外做，嵌套进来的那次消息处理自己再借，任何时刻只有一个可变引用
fn app() -> &'static mut App {
    unsafe { &mut *APP }
}

/// 窗口当前的缩放比例（1.0 即 96 DPI）：像素 = DIP × 缩放
fn scale(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

/// 现在的时间（毫秒，Unix 纪元起），和 Orca 给的时间同一个口径
fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// 消息参数里打包的 16 位有符号坐标（屏幕坐标或客户区坐标，多显示器下可为负）
fn lparam_pt(lp: LPARAM) -> POINT {
    POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 }
}

/// 鼠标落在窗口边缘的哪个方向
#[derive(Clone, Copy, PartialEq, Debug)]
enum Edge {
    None,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// 点 `p` 在窗口矩形 `r`（左、上、右、下）的哪条边或哪个角上，`e` 是边缘宽度（像素）；都不在返回 `Edge::None`
fn edge_of(p: (i32, i32), r: (i32, i32, i32, i32), e: i32) -> Edge {
    let (l, rt, t, b) = (p.0 < r.0 + e, p.0 >= r.2 - e, p.1 < r.1 + e, p.1 >= r.3 - e);
    match (l, rt, t, b) {
        (true, _, true, _) => Edge::TopLeft,
        (_, true, true, _) => Edge::TopRight,
        (true, _, _, true) => Edge::BottomLeft,
        (_, true, _, true) => Edge::BottomRight,
        (true, ..) => Edge::Left,
        (_, true, ..) => Edge::Right,
        (_, _, true, _) => Edge::Top,
        (_, _, _, true) => Edge::Bottom,
        _ => Edge::None,
    }
}

/// 窗口能缩到的最小尺寸（宽、高，像素）
fn min_size(scale: f32) -> (i32, i32) {
    ((MIN_W * scale).ceil() as i32, (MIN_H * scale).ceil() as i32)
}

/// 首次启动的窗口矩形（左、上、宽、高，像素）：宽是 580 DIP 按缩放换算（最宽不超过工作区），
/// 高是工作区全高，右边贴工作区右缘。`work` 是主显示器工作区（左、上、右、下）
fn first_rect(work: (i32, i32, i32, i32), scale: f32) -> (i32, i32, i32, i32) {
    let w = ((DEFAULT_W * scale).round() as i32).min(work.2 - work.0);
    (work.2 - w, work.1, w, work.3 - work.1)
}

impl App {
    /// 请系统重画窗口
    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// 画一帧：悬停按此刻鼠标的位置画；记下这一帧的可点区域、内容总高和悬停区域，滚动量收回到内容之内
    fn paint(&mut self) {
        unsafe {
            let _ = ValidateRect(Some(self.hwnd), None);
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            // 最小化时客户区是 0x0，没有东西可画
            if rc.right <= 0 || rc.bottom <= 0 {
                return;
            }
            if self.surf.is_none() {
                self.surf = self.gfx.surface(self.hwnd, rc.right as u32, rc.bottom as u32).ok();
            }
            let Some(surf) = self.surf.clone() else { return };
            let s = scale(self.hwnd);
            if self.gfx.bind(&surf, s * 96.0).is_err() {
                return self.reset_gfx();
            }
            let size = (rc.right as f32 / s, rc.bottom as f32 / s);
            // 鼠标在窗口里时，此刻的位置（DIP）
            let mut pt = POINT::default();
            let in_window = self.tracking && GetCursorPos(&mut pt).is_ok() && ScreenToClient(self.hwnd, &mut pt).as_bool();
            let cursor = in_window.then(|| (pt.x as f32 / s, pt.y as f32 / s));
            self.gfx.dc.BeginDraw();
            let p = view::P { dc: &self.gfx.dc, br: &self.gfx.brush, theme: &self.theme, fonts: &self.fonts };
            let frame = view::draw(&p, &self.cards, self.online, self.notice.as_deref(), self.scroll, cursor, size);
            if self.gfx.dc.EndDraw(None, None).is_err() {
                return self.reset_gfx();
            }
            let _ = self.gfx.present(&surf);
            self.hits = frame.hits;
            self.hover = frame.hover;
            self.content_h = frame.content_h;
            // 内容变少或窗口拉高后，滚动量收回到内容之内
            self.scroll = view::clamp_scroll(self.scroll, frame.content_h, size.1);
        }
    }

    /// 设备丢失（驱动更新、显卡重置）后重建
    fn reset_gfx(&mut self) {
        if let Ok(g) = gfx::Gfx::new(&self.d2d) {
            self.gfx = g;
            self.surf = None;
            self.invalidate();
        }
    }

    /// 客户区像素坐标 `pt` 上是最近一帧里的哪个可点区域
    fn hit_at(&self, pt: POINT) -> Option<&Hit> {
        let s = scale(self.hwnd);
        view::hit_at(&self.hits, pt.x as f32 / s, pt.y as f32 / s)
    }

    /// 左键按下：记下按在哪个可点区域上（连同这一帧里它的跳转目标）。按在可点区域上时返回真，要捕获鼠标等它抬起
    fn press(&mut self, pt: POINT) -> bool {
        self.pressed = self.hit_at(pt).cloned();
        self.pressed.is_some()
    }

    /// 左键抬起，这是一次单击：抬起时还在按下的那个可点区域上就是点到了它，否则算点在空白处。`at` 是抬起的时间（窗口消息的毫秒数）
    fn release(&mut self, pt: POINT, at: u32) {
        let target = self.pressed.take().filter(|hit| self.hit_at(pt) == Some(hit));
        self.click(target, at);
    }

    /// 一次单击：先清掉底栏提示；点在行上就请后台跳到它，Orca 不在线、上一次跳转还没结束，或这是同一行在系统双击间隔内的第二下时不跳；
    /// 点在最小化、关闭按钮上就最小化、退出。`target` 是点到的可点区域，点在别处（空白处、项目名、底栏、顶栏拖动区、四边四角）为空；
    /// `at` 是这一下的时间（窗口消息的毫秒数）
    fn click(&mut self, target: Option<Hit>, at: u32) {
        if self.notice.take().is_some() {
            self.invalidate();
        }
        // 每一下只和上一下比：这一下没点在行上，下一下就不是哪一行的第二下
        let previous = self.last_click.take();
        match target {
            // 同一行按工作树认：Orca 回得快时，第二下之前这一行的跳转目标可能已经变了。
            // 消息时间约 49.7 天绕回一次，按差值比。请求送到了后台线程才算在跳转
            Some(Hit::Row(to)) => {
                let (Jump::Focus { worktree, .. } | Jump::Open { worktree, .. }) = &to;
                let second = previous.is_some_and(|(row, t)| row == *worktree && at.wrapping_sub(t) <= unsafe { GetDoubleClickTime() });
                self.last_click = Some((worktree.clone(), at));
                if self.online && !self.jumping && !second {
                    self.jumping = self.cmd.send(Cmd::Jump(to)).is_ok();
                }
            }
            // 两个按钮都只投递消息、不等它处理（和任务栏的最小化、关闭走同一条路）：
            // 最小化和销毁窗口都会把消息同步送回本窗口，不能在借着界面状态时直接做
            Some(Hit::Minimize) => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
            },
            // WM_CLOSE → 销毁窗口 → 退出消息循环
            Some(Hit::Close) => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            None => {}
        }
    }

    /// 取出后台线程送来的结果：新的列表内容或 Orca 断开就更新界面，跳转的结果交给专门的处理。
    /// 有跳转成功时返回 Orca 的进程号：把 Orca 切到前台会让本窗口失去激活、消息同步送回，由窗口过程放开界面状态后再做
    fn drain(&mut self) -> Option<u32> {
        // 卡片、在线状态或底栏提示真的变了才重画；滚动位置不动
        let mut changed = false;
        let mut raise = None;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Data(snap) => {
                    let cards = model::build_cards(&snap, now_ms());
                    changed |= cards != self.cards || !self.online;
                    self.cards = cards;
                    self.online = true;
                    self.snap = Some(snap);
                }
                // 断线后保留最后的内容，由绘制整体变弱；底栏提示随断开消失，只显示「Orca 未运行」
                Msg::Offline => {
                    changed |= self.online || self.notice.is_some();
                    self.online = false;
                    self.notice = None;
                }
                Msg::Jumped(result) => {
                    if let Some(pid) = self.jumped(result) {
                        raise = Some(pid);
                    }
                }
            }
        }
        if changed {
            self.invalidate();
        }
        raise
    }

    /// 一次跳转结束：成功时返回 Orca 的进程号（窗口过程据此把 Orca 窗口切到前台），失败就在底栏显示原因
    fn jumped(&mut self, result: std::result::Result<u32, Option<String>>) -> Option<u32> {
        self.jumping = false;
        match result {
            Ok(pid) => Some(pid),
            Err(Some(hint)) => {
                self.notice = Some(hint);
                self.invalidate();
                None
            }
            // Orca 断开造成的失败：不另加提示，断开由随后的通知显示在底栏
            Err(None) => None,
        }
    }

    /// 滚动列表，不超出内容两端；`notches` 为正是向上滚。滚不动时不重画
    fn wheel(&mut self, notches: f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let next = view::clamp_scroll(self.scroll - notches * WHEEL_STEP, self.content_h, rc.bottom as f32 / scale(self.hwnd));
        if next != self.scroll {
            self.scroll = next;
            self.invalidate();
        }
    }

    /// 记下鼠标停在哪个可点区域上（鼠标不在任何区域上或已离开窗口时为空），换了区域才重画
    fn hover(&mut self, target: Option<Hit>) {
        if target != self.hover {
            self.hover = target;
            self.invalidate();
        }
    }

    /// 每分钟重算一次相对时间，文字变了才重画
    fn tick_minute(&mut self) {
        let Some(snap) = &self.snap else { return };
        let cards = model::build_cards(snap, now_ms());
        if cards != self.cards {
            self.cards = cards;
            self.invalidate();
        }
    }

    /// 鼠标（屏幕坐标 `lp`）在窗口的哪个部位：八个方向的缩放边、顶栏空白处的拖动区，或普通内容
    fn nc_hit(&self, lp: LPARAM) -> LRESULT {
        let p = lparam_pt(lp);
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let s = scale(self.hwnd);
        let code = match edge_of((p.x, p.y), (r.left, r.top, r.right, r.bottom), (EDGE * s) as i32) {
            Edge::TopLeft => HTTOPLEFT,
            Edge::TopRight => HTTOPRIGHT,
            Edge::BottomLeft => HTBOTTOMLEFT,
            Edge::BottomRight => HTBOTTOMRIGHT,
            Edge::Left => HTLEFT,
            Edge::Right => HTRIGHT,
            Edge::Top => HTTOP,
            Edge::Bottom => HTBOTTOM,
            // 整个窗口都是客户区，窗口左上角就是客户区原点
            Edge::None => {
                let c = POINT { x: p.x - r.left, y: p.y - r.top };
                if (c.y as f32) < TOPBAR_H * s && self.hit_at(c).is_none() { HTCAPTION } else { HTCLIENT }
            }
        };
        LRESULT(code as isize)
    }
}

/// 主窗口的消息处理：绘制、尺寸、拖动与缩放、滚轮、悬停、单击、后台结果、每分钟刷新、关闭。
/// 界面状态每次只借到那条语句或那个分支结束；会把消息同步送回本窗口的系统调用（捕获和放开鼠标、按新缩放比例移动窗口、
/// 把 Orca 切到前台，以及最后交给系统的默认处理）都在借用之外做，嵌套进来的那次消息处理自己再借
unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // 整个窗口都是客户区，没有系统边框
            WM_NCCALCSIZE if wp.0 != 0 => return LRESULT(0),
            WM_ERASEBKGND => return LRESULT(1),
            _ => {}
        }
        if APP.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        match msg {
            WM_PAINT => app().paint(),
            // 有跳转成功：把 Orca 的窗口切到前台（最小化的先还原），本窗口随之失去激活；Deckline 自己的窗口不动
            WM_APP_WAKE => {
                let raise = app().drain();
                if let Some(pid) = raise
                    && let Some(orca) = sys::orca_window(pid)
                {
                    sys::raise(orca);
                }
            }
            WM_TIMER if wp.0 == MINUTE_TIMER => app().tick_minute(),
            WM_MOUSEWHEEL => app().wheel((wp.0 >> 16) as i16 as f32 / 120.0),
            WM_MOUSEMOVE => {
                let a = app();
                // 要收到鼠标离开窗口的消息，得先申请跟踪（每次离开后失效）；离开的消息是投递来的，不会嵌套
                if !a.tracking {
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut track);
                    a.tracking = true;
                }
                a.hover(a.hit_at(lparam_pt(lp)).cloned());
            }
            WM_MOUSELEAVE => {
                let a = app();
                a.tracking = false;
                a.hover(None);
            }
            WM_SIZE => {
                let a = app();
                let minimized = wp.0 as u32 == SIZE_MINIMIZED;
                // 最小化时后台放慢同步，还原时立即同步一次
                let _ = a.cmd.send(Cmd::Pace(!minimized));
                // 最小化时尺寸是 0x0，不改交换链，还原后再按新尺寸重画
                if !minimized {
                    if let Some(s) = &a.surf {
                        a.gfx.resize(s, (lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
                    }
                    a.invalidate();
                }
            }
            // 换到缩放比例不同的显示器：交换链按新尺寸重建。先丢掉旧的，再按系统给的矩形移动窗口，
            // 移动时同步送回的 WM_SIZE 就不会再去改旧的
            WM_DPICHANGED => {
                app().surf = None;
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_NCHITTEST => return app().nc_hit(lp),
            WM_GETMINMAXINFO => {
                let mm = &mut *(lp.0 as *mut MINMAXINFO);
                (mm.ptMinTrackSize.x, mm.ptMinTrackSize.y) = min_size(scale(hwnd));
            }
            // 按在可点区域上就捕获鼠标：抬起时即使已在窗口外也会送回来
            WM_LBUTTONDOWN => {
                if app().press(lparam_pt(lp)) {
                    SetCapture(hwnd);
                }
            }
            WM_LBUTTONUP => {
                app().release(lparam_pt(lp), GetMessageTime() as u32);
                let _ = ReleaseCapture();
            }
            // 按在顶栏拖动区或四边四角：系统接着拖动或缩放窗口，抬起不会再送来，按下就算一次单击
            WM_NCLBUTTONDOWN => app().click(None, GetMessageTime() as u32),
            // 按住期间鼠标被别的窗口抢走（弹窗、Alt+Tab）：放弃这次单击
            WM_CAPTURECHANGED if lp.0 != hwnd.0 as isize => app().pressed = None,
            // 后台线程可能正在等管道：只通知它退出，不等它。消息循环结束后进程直接退出
            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), MINUTE_TIMER);
                let _ = app().cmd.send(Cmd::Quit);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// 不开窗口：同步一次，把会显示的列表和耗时写进文本文件
fn dump(out: &str) -> i32 {
    let mut poller = sync::Poller::new(Box::new(orca::locate));
    let started = Instant::now();
    let msg = poller.tick();
    let mut s = format!("一次同步共 {:.2} ms\n", started.elapsed().as_secs_f64() * 1e3);
    // 每个入口的往返耗时、回复大小，以及其中读懂回复花的时间
    if let Some(rt) = &poller.rt {
        for t in &rt.traces {
            s += &format!("{:<20} 往返 {:>7.2} ms  回复 {:>7} 字节  解析 {:>6.2} ms\n", t.method, t.total.as_secs_f64() * 1e3, t.bytes, t.parse.as_secs_f64() * 1e3);
        }
    }
    for (step, d) in &poller.timings {
        s += &format!("{step:<20} {:>7.2} ms\n", d.as_secs_f64() * 1e3);
    }
    let code = match msg {
        Some(Msg::Data(snap)) => {
            let t = Instant::now();
            let cards = model::build_cards(&snap, now_ms());
            s += &format!("{:<20} {:>7.2} ms\n", "build_cards", t.elapsed().as_secs_f64() * 1e3);
            let rows: usize = cards.iter().map(|c| c.rows.len()).sum();
            let agents: usize = cards.iter().flat_map(|c| &c.rows).map(|r| r.marks.len()).sum();
            s += &format!("项目 {} 个，工作树 {rows} 个，代理会话 {agents} 个\n", cards.len());
            // 每行按界面上的样子：状态、标题、第二行、摘要、代理标（括号里是弱化）、相对时间，最后是单击去哪（只写种类，不写句柄和编号）
            for c in &cards {
                s += &format!("\n项目 {}\n", c.name);
                for r in &c.rows {
                    let marks: Vec<String> = r.marks.iter().map(|(kind, weak)| if *weak { format!("({kind:?})") } else { format!("{kind:?}") }).collect();
                    let jump = match &r.jump {
                        Jump::Focus { .. } => "切终端",
                        Jump::Open { pane: Some(_), .. } => "打开并停面板",
                        Jump::Open { pane: None, .. } => "只打开",
                    };
                    s += &format!(
                        "  [{:?}]{} 标题={} | {} | 摘要={}{} | 代理标={} | {} | 跳转={jump}\n",
                        r.state,
                        if r.main { " 主" } else { "" },
                        r.title,
                        r.line2,
                        r.summary,
                        if r.summary_weak { "(弱)" } else { "" },
                        marks.join(","),
                        r.ago
                    );
                }
            }
            0
        }
        _ => {
            s += "Orca 未运行或连不上\n";
            1
        }
    };
    if std::fs::write(out, s).is_err() {
        return 1;
    }
    code
}

/// 程序入口：只允许一个实例，已经开着时把已开的窗口切到前台后退出；建窗口，启动后台同步，进入消息循环
fn main() {
    // 没有控制台，崩溃信息写到 %TEMP%\deckline-crash.txt
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(std::env::temp_dir().join("deckline-crash.txt"), format!("{info}\n{}", std::backtrace::Backtrace::force_capture()));
    }));
    // 不开窗口的验证：--dump <文件>。放在单实例检查之前，窗口开着时也能用
    let args: Vec<String> = std::env::args().collect();
    if let Some(out) = args.iter().position(|a| a == "--dump").and_then(|i| args.get(i + 1)) {
        std::process::exit(dump(out));
    }
    unsafe {
        let _guard = CreateMutexW(None, true, w!("Deckline-single-instance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // 已经开着：按窗口类名找到那个窗口，切到前台（最小化的先还原），自己不开第二个窗口。
            // 那个实例还在启动、窗口还没建好时找不到，直接退出
            if let Ok(open) = FindWindowW(CLASS, PCWSTR::null()) {
                sys::raise(open);
            }
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // 界面没有输入框：关掉本线程的输入法。否则窗口一拿到焦点，系统就把输入法（如搜狗拼音）加载进本进程，私有内存约 +34 MB
        let _ = windows::Win32::UI::Input::Ime::ImmDisableIME(windows::Win32::System::Threading::GetCurrentThreadId());
        config::set_lang(None);

        let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("D2D 初始化失败");
        let gfx = gfx::Gfx::new(&d2d).expect("D3D 初始化失败");
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DirectWrite 初始化失败");
        let fonts = Fonts::new(&dw);

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            lpszClassName: CLASS,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);

        // 首次启动：宽 580 DIP、主显示器工作区全高、贴右缘
        let s = GetDpiForSystem() as f32 / 96.0;
        let mut wa = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let (x, y, w, h) = first_rect((wa.left, wa.top, wa.right, wa.bottom), s);
        // 普通应用窗口：不是工具窗口（任务栏有按钮）、不置顶、没有所有者；样式见 STYLE。
        // WS_EX_NOREDIRECTIONBITMAP 因为内容由 DirectComposition 交换链呈现
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Deckline"),
            STYLE,
            x,
            y,
            w,
            h,
            None,
            None,
            None,
            None,
        )
        .expect("创建窗口失败");

        // 后台同步线程：结果经通道送回，再发消息叫醒界面线程；线程只带窗口句柄的整数值
        let (tx, rx) = mpsc::channel();
        let cmd = sync::spawn(hwnd.0 as usize, tx);
        // 界面状态交给 APP 持有到进程结束；main 自己不留引用，之后只有窗口过程借它
        APP = Box::into_raw(Box::new(App {
            hwnd,
            d2d,
            gfx,
            fonts,
            theme: Theme::new(true),
            surf: None,
            hits: Vec::new(),
            pressed: None,
            snap: None,
            cards: Vec::new(),
            online: true,
            jumping: false,
            last_click: None,
            notice: None,
            scroll: 0.0,
            content_h: 0.0,
            hover: None,
            tracking: false,
            cmd,
            rx,
        }));
        SetTimer(Some(hwnd), MINUTE_TIMER, MINUTE_MS, None);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_rect_is_full_height_at_right_edge() {
        // 工作区 1920x1040（任务栏在下），100% 缩放
        assert_eq!(first_rect((0, 0, 1920, 1040), 1.0), (1340, 0, 580, 1040));
        // 150% 缩放：宽按缩放换算，仍贴右缘、全高
        assert_eq!(first_rect((0, 0, 2560, 1400), 1.5), (2560 - 870, 0, 870, 1400));
        // 工作区不从原点开始（任务栏在左、上）
        assert_eq!(first_rect((60, 40, 1980, 1080), 1.0), (1980 - 580, 40, 580, 1040));
        // 工作区比 580 还窄：宽收到工作区宽
        assert_eq!(first_rect((0, 0, 500, 800), 1.0), (0, 0, 500, 800));
    }

    #[test]
    fn edge_codes() {
        let r = (100, 50, 700, 850); // l t r b
        let e = 6;
        assert_eq!(edge_of((100, 50), r, e), Edge::TopLeft);
        assert_eq!(edge_of((699, 50), r, e), Edge::TopRight);
        assert_eq!(edge_of((100, 849), r, e), Edge::BottomLeft);
        assert_eq!(edge_of((699, 849), r, e), Edge::BottomRight);
        assert_eq!(edge_of((300, 52), r, e), Edge::Top);
        assert_eq!(edge_of((300, 849), r, e), Edge::Bottom);
        assert_eq!(edge_of((103, 400), r, e), Edge::Left);
        assert_eq!(edge_of((696, 400), r, e), Edge::Right);
        // 边缘宽度之内算边缘，之外是内部
        assert_eq!(edge_of((105, 400), r, e), Edge::Left);
        assert_eq!(edge_of((106, 400), r, e), Edge::None);
        assert_eq!(edge_of((300, 56), r, e), Edge::None);
        assert_eq!(edge_of((300, 400), r, e), Edge::None);
    }

    #[test]
    fn window_keeps_topbar_statusbar_and_one_row() {
        // 最窄 420、最矮 152（顶栏 44 + 底栏 28 + 一行 80），按缩放换算成像素，不足一像素的进位
        assert_eq!(min_size(1.0), (420, 152));
        assert_eq!(min_size(1.5), (630, 228));
        assert_eq!(min_size(1.25), (525, 190));
    }

    #[test]
    fn window_cannot_be_maximized() {
        // 没有最大化按钮：双击顶栏、Win+↑ 都不会把窗口变大
        assert!(!STYLE.contains(WS_MAXIMIZEBOX));
        // 仍能拖边缘改尺寸、能最小化，任务栏按钮有系统菜单
        assert!(STYLE.contains(WS_THICKFRAME) && STYLE.contains(WS_MINIMIZEBOX) && STYLE.contains(WS_SYSMENU));
    }

    /// 测试用的界面状态，一启动先当作在线。挂在一个只收消息、不显示的窗口上：重画请求和按钮投递的消息都落在它身上，
    /// 不碰屏幕，也没有消息循环去处理。返回它和两条通道的另一头：后台收到的请求、往界面送结果
    fn test_app() -> (App, Receiver<Cmd>, Sender<Msg>) {
        unsafe {
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).expect("建隐藏窗口失败");
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            let gfx = gfx::Gfx::new(&d2d).unwrap();
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let (cmd, cmd_rx) = mpsc::channel();
            let (tx, rx) = mpsc::channel();
            let app = App {
                hwnd,
                d2d,
                gfx,
                fonts: Fonts::new(&dw),
                theme: Theme::new(true),
                surf: None,
                hits: Vec::new(),
                pressed: None,
                snap: None,
                cards: Vec::new(),
                online: true,
                jumping: false,
                last_click: None,
                notice: None,
                scroll: 0.0,
                content_h: 0.0,
                hover: None,
                tracking: false,
                cmd,
                rx,
            };
            (app, cmd_rx, tx)
        }
    }

    /// 后台送来一份完整状态：一个个项目，各行是 `ids` 里的工作树，都没有代理会话（单击时只打开工作树）
    fn snap(projects: &[&[&str]]) -> Snapshot {
        let worktree = |id: &&str| model::Worktree { id: id.to_string(), dir: id.to_string(), branch: "main".into(), main: false, inactive: false, last_activity: 0, agents: Vec::new() };
        let project = |(i, ids): (usize, &&[&str])| model::Project { name: format!("demo-app-{i}"), folder: false, rows: ids.iter().map(worktree).collect() };
        Snapshot { projects: projects.iter().enumerate().map(project).collect() }
    }

    /// 把这些卡片画成一帧：各行从上往下排（跨卡片连着数），每行高 60、从纵坐标 100 起，带着各自的跳转目标
    fn frame(cards: &[Card]) -> Vec<(D2D_RECT_F, Hit)> {
        let rows = cards.iter().flat_map(|c| &c.rows);
        rows.enumerate().map(|(k, r)| (D2D_RECT_F { left: 0.0, top: 100.0 + 60.0 * k as f32, right: 400.0, bottom: 160.0 + 60.0 * k as f32 }, Hit::Row(r.jump.clone()))).collect()
    }

    /// 那一帧里从上往下第 `k` 行中间的一点（像素；测试窗口不缩放）
    fn row_point(k: usize) -> POINT {
        POINT { x: 200, y: 130 + 60 * k as i32 }
    }

    /// 列表之外、不在任何可点区域上的一点
    const BLANK: POINT = POINT { x: 200, y: 20 };

    /// 只打开工作树 `id` 的跳转
    fn open(id: &str) -> Jump {
        Jump::Open { worktree: id.into(), pane: None }
    }

    /// 在 `pt` 按下左键、原地抬起；`at` 是抬起的时间（窗口消息的毫秒数）
    fn click_at(app: &mut App, pt: POINT, at: u32) {
        app.press(pt);
        app.release(pt, at);
    }

    /// 系统的双击间隔（毫秒）
    fn double_click_ms() -> u32 {
        unsafe { GetDoubleClickTime() }
    }

    /// 第 `n` 下单击的时间：相邻两下隔得比系统双击间隔长，不会被当成双击
    fn apart(n: u32) -> u32 {
        n * (double_click_ms() + 1)
    }

    /// 后台送来上一次跳转成功的结果（Orca 回得快时，下一下单击之前就到了）
    fn answer(app: &mut App, tx: &Sender<Msg>) {
        tx.send(Msg::Jumped(Ok(4242))).unwrap();
        app.drain();
    }

    /// 上次取过以来发给后台的跳转
    fn jumps_sent(cmds: &Receiver<Cmd>) -> Vec<Jump> {
        cmds.try_iter().filter_map(|c| if let Cmd::Jump(to) = c { Some(to) } else { None }).collect()
    }

    /// Orca 拒绝跳转时底栏的提示
    fn hint() -> Option<String> {
        Some("请在 Orca 里打开".to_string())
    }

    #[test]
    fn clicks_on_a_row_send_one_jump_until_the_result_comes_back() {
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        // 结果没回来之前再点（每两下都隔得比双击间隔长）：只发一次
        for n in 0..3 {
            click_at(&mut app, row_point(0), apart(n));
        }
        assert_eq!(jumps_sent(&cmds), [open("wt-a")]);
        assert!(app.jumping);
        // 结果回来后（成功、失败都一样）又能跳
        tx.send(Msg::Jumped(Err(None))).unwrap();
        app.drain();
        assert!(!app.jumping);
        click_at(&mut app, row_point(0), apart(3));
        assert_eq!(jumps_sent(&cmds), [open("wt-a")]);
    }

    #[test]
    fn a_double_click_or_rapid_clicks_on_a_row_jump_once_even_when_orca_answers_fast() {
        // Orca 回得快：每一下之前，上一下的结果都已经回来。每一下都在上一下的双击间隔之内（隔得刚好等于间隔也算），
        // 四下前后加起来超过一个间隔，也只跳第一下；窗口消息的时间约 49.7 天绕回一次，绕回前后照样按间隔算
        for step in [double_click_ms() * 2 / 3, double_click_ms()] {
            for first in [1_000, u32::MAX - 10] {
                let (mut app, cmds, tx) = test_app();
                tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
                app.drain();
                app.hits = frame(&app.cards);
                for n in 0..4 {
                    click_at(&mut app, row_point(0), first.wrapping_add(n * step));
                    answer(&mut app, &tx);
                }
                assert_eq!(jumps_sent(&cmds), [open("wt-a")], "每两下隔 {step} 毫秒，第一下在 {first}");
            }
        }
    }

    #[test]
    fn a_click_after_the_double_click_time_or_on_another_row_jumps_again() {
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a", "wt-b"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        let late = 1_000 + double_click_ms() + 1;
        click_at(&mut app, row_point(0), 1_000);
        answer(&mut app, &tx);
        // 隔了超过一个双击间隔再点同一行
        click_at(&mut app, row_point(0), late);
        answer(&mut app, &tx);
        // 双击间隔之内点另一行
        click_at(&mut app, row_point(1), late + 1);
        answer(&mut app, &tx);
        // 中间点了一下别处，再点回这一行：不是双击的第二下
        click_at(&mut app, BLANK, late + 2);
        click_at(&mut app, row_point(1), late + 3);
        assert_eq!(jumps_sent(&cmds), [open("wt-a"), open("wt-a"), open("wt-b"), open("wt-b")]);
    }

    #[test]
    fn a_double_click_on_a_row_whose_target_changed_in_between_jumps_once() {
        // 双击一个休眠行：第一下打开工作树，Orca 很快唤醒它并同步回来，这一行改成切到终端
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        click_at(&mut app, row_point(0), 1_000);
        answer(&mut app, &tx);
        let mut woke = snap(&[&["wt-a"]]);
        let terminal = model::Agent {
            kind: model::AgentKind::Claude,
            state: model::AgentState::Working,
            live: true,
            chat: false,
            unread: false,
            prompt: String::new(),
            reply: String::new(),
            since: 1,
            handle: Some("term_1".into()),
            pane: "tab1:leaf1".into(),
        };
        woke.projects[0].rows[0].agents.push(terminal);
        tx.send(Msg::Data(woke)).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        assert!(matches!(app.hits[0].1, Hit::Row(Jump::Focus { .. })), "这一行的跳转目标已经变了");
        // 第二下点的仍是同一个工作树的那一行：不再跳
        click_at(&mut app, row_point(0), 1_000 + double_click_ms());
        assert_eq!(jumps_sent(&cmds), [open("wt-a")]);
    }

    #[test]
    fn rows_cannot_be_clicked_while_orca_is_offline() {
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        tx.send(Msg::Offline).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        // 断开后保留的那一行点了不发，也不算在跳转
        click_at(&mut app, row_point(0), apart(0));
        assert!(jumps_sent(&cmds).is_empty());
        assert!(!app.jumping);
        // 重新连上后同一行能跳
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        click_at(&mut app, row_point(0), apart(1));
        assert_eq!(jumps_sent(&cmds), [open("wt-a")]);
    }

    #[test]
    fn a_row_click_counts_as_jumping_only_when_the_sync_thread_got_it() {
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        // 后台线程已经不在：请求送不出去，不能留下一个永远等不到结果的「跳转中」
        drop(cmds);
        click_at(&mut app, row_point(0), apart(0));
        assert!(!app.jumping);
    }

    #[test]
    fn click_goes_to_the_row_drawn_under_the_cursor_at_press_time() {
        // 第 3 行画的是 wt-x，鼠标在它上面按下又抬起；这期间后台送来新内容，界面还没来得及重画
        let before: &[&[&str]] = &[&["wt-a", "wt-b", "wt-x"]];
        // 同一项目里 wt-x 前面多了一个工作树；或者前面多了一个项目
        let worktree_inserted: &[&[&str]] = &[&["wt-a", "wt-b", "wt-new", "wt-x"]];
        let project_inserted: &[&[&str]] = &[&["wt-o1", "wt-o2", "wt-o3"], &["wt-a", "wt-b", "wt-x"]];
        for after in [worktree_inserted, project_inserted] {
            // 新内容在按下之后到达，或者在按下之前就到了（屏幕上还是旧的一帧）
            for arrives_before_press in [false, true] {
                let (mut app, cmds, tx) = test_app();
                tx.send(Msg::Data(snap(before))).unwrap();
                app.drain();
                app.hits = frame(&app.cards);
                if arrives_before_press {
                    tx.send(Msg::Data(snap(after))).unwrap();
                    app.drain();
                }
                assert!(app.press(row_point(2)));
                if !arrives_before_press {
                    tx.send(Msg::Data(snap(after))).unwrap();
                    app.drain();
                }
                app.release(row_point(2), apart(0));
                assert_eq!(jumps_sent(&cmds), [open("wt-x")], "新内容 {after:?}，在按下之前到达：{arrives_before_press}");
            }
        }
    }

    #[test]
    fn a_click_clears_the_hint_and_only_a_row_can_jump() {
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        let minimize = POINT { x: 320, y: 20 };
        app.hits.push((D2D_RECT_F { left: 300.0, top: 0.0, right: 340.0, bottom: 40.0 }, Hit::Minimize));
        // 点最小化按钮、Orca 不在线时点行、上一次跳转没结束时点行：提示都清掉，都不发跳转
        for (n, (pt, online, jumping)) in [(minimize, true, false), (row_point(0), false, false), (row_point(0), true, true)].into_iter().enumerate() {
            (app.notice, app.online, app.jumping) = (hint(), online, jumping);
            click_at(&mut app, pt, apart(n as u32));
            assert_eq!(app.notice, None, "点在 {pt:?}，在线 {online}，跳转中 {jumping}");
            assert!(jumps_sent(&cmds).is_empty(), "点在 {pt:?}，在线 {online}，跳转中 {jumping}");
        }
        // Orca 在线、没有跳转在进行：清掉提示，发一次跳转
        (app.notice, app.online, app.jumping) = (hint(), true, false);
        click_at(&mut app, row_point(0), apart(3));
        assert_eq!(app.notice, None);
        assert_eq!(jumps_sent(&cmds), [open("wt-a")]);
        assert!(app.jumping);
    }

    #[test]
    fn hint_goes_away_on_a_click_anywhere_in_the_window() {
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        // 点在空白处（项目名、底栏同样不是可点区域）；在行上按下、移到空白处才抬起
        for (n, (down, up)) in [(BLANK, BLANK), (row_point(0), BLANK)].into_iter().enumerate() {
            app.notice = hint();
            app.press(down);
            app.release(up, apart(n as u32));
            assert_eq!(app.notice, None, "按下 {down:?} 抬起 {up:?}");
        }
        // 按在顶栏拖动区或四边四角：系统接着拖动或缩放，按下就算单击
        app.notice = hint();
        app.click(None, apart(2));
        assert_eq!(app.notice, None);
        assert!(jumps_sent(&cmds).is_empty());
    }

    #[test]
    fn hint_goes_away_when_orca_disconnects() {
        let (mut app, _cmds, tx) = test_app();
        app.notice = hint();
        tx.send(Msg::Offline).unwrap();
        app.drain();
        assert!(!app.online);
        assert_eq!(app.notice, None, "断开后底栏只显示 Orca 未运行");
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        assert!(app.online);
        assert_eq!(app.notice, None, "重连后底栏只显示 Orca 已连接");
    }

    #[test]
    fn jump_result_goes_back_to_the_window_procedure_to_raise_orca() {
        // 跳转成功：Orca 的进程号交回窗口过程，由它在放开界面状态之后切前台；界面状态里只清掉跳转中
        let (mut app, _cmds, tx) = test_app();
        app.jumping = true;
        tx.send(Msg::Jumped(Ok(4242))).unwrap();
        assert_eq!(app.drain(), Some(4242));
        assert!(!app.jumping);
        // 被 Orca 拒绝：底栏显示原因，不切前台
        app.jumping = true;
        tx.send(Msg::Jumped(Err(hint()))).unwrap();
        assert_eq!(app.drain(), None);
        assert_eq!((app.jumping, app.notice.clone()), (false, hint()));
    }
}
