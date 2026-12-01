#![windows_subsystem = "windows"]
//! Deckline：个人桌面应用，竖窗常驻在屏幕右侧。窗口没有系统标题栏，整块都是客户区：
//! 顶栏空白处拖动窗口，四边四角改尺寸，右上角有最小化和关闭按钮；任务栏有按钮，没有托盘图标。
//! 中间是 Orca 的项目和工作树列表（滚轮平滑滚动），单击一行就让 Orca 切到那个工作树和终端；底栏显示 Orca 的连接状态和提示。
//! 项目可以按住头栏拖动排序、拖到另一个项目中间聚合成分组、拖进拖出分组；项目和分组都能折叠，分组能拆分、双击名字改名。
//! 这些编排只记在本地设置里，重排、拆分、聚合、折叠都有过渡动画。
//! 窗口拖到哪、拉多大，下次启动照旧（关闭和最小化时也记一次）；主题跟随系统深浅色，点顶栏的主题按钮就换成另一套并记住。

mod board;
mod config;
mod deck;
mod gfx;
mod input;
mod json;
mod model;
mod orca;
mod sync;
mod sys;
mod theme;
mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use board::{Block, Span};
use config::{Config, Place, WorkArea, tr};
use deck::{Deck, Key, Target};
use model::{Card, Jump, Snapshot};
use sync::{Cmd, Msg, WM_APP_WAKE};
use theme::{DRAG_START, EDGE_SPEED, EDGE_ZONE, MAKE_WAY_SECS, MOVE_SECS, RENAME_H, RENAME_PAD, ROW_H, SIZE_GROUP, STATUS_H, TOPBAR_H, Theme, WHEEL_STEP};
use view::{Dragging, Fonts, Hit, Scene};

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
    /// 设备丢失后用它重建绘图设备
    d2d: ID2D1Factory1,
    gfx: gfx::Gfx,
    fonts: Fonts,
    theme: Theme,
    /// 本地设置（手动选的主题、记住的窗口位置）
    cfg: Config,
    /// 设置文件所在的目录
    data: PathBuf,
    /// 窗口的绘制表面；还没建或要重建（设备丢失、换到缩放比例不同的显示器）时为空
    surf: Option<gfx::Surface>,
    /// 呼吸、旋转的动效图层，挂在 `surf` 上，随它重建；建不起来时为空
    motion: Option<gfx::Motion>,
    /// 最近一帧里各个可点区域（DIP，客户区坐标）；行的区域带着画它时的跳转目标
    hits: Vec<(D2D_RECT_F, Hit)>,
    /// 左键按下时落在哪个可点区域上（连同那一帧里它的跳转目标）；抬起时还在同一个区域上才算点到它
    pressed: Option<Hit>,
    /// Orca 最近一次交来的完整状态；断线后保留，用来每分钟重算相对时间
    snap: Option<Snapshot>,
    /// 要显示的卡片，由 `snap` 算出，按 Orca 的顺序
    cards: Vec<Card>,
    /// 列表里的一块块：卡片按本地的编排（`cfg.deck`）排好、分好组
    blocks: Vec<Block>,
    /// 过渡动画：编排变了（重排、拆分、聚合、折叠）或拖动时插入处变了，各块从原来的位置滑到新位置；没在动时为空
    tween: Option<Tween>,
    /// 按在项目头、分组头上，还没抬起：移动够远就开始拖动；没按着时为空
    drag: Option<Drag>,
    /// 已向节拍要了一拍、还没送到：滚动、过渡动画和拖动时的自动滚动共用一串节拍，同一时刻最多要着一拍
    beat_out: bool,
    /// 改名的输入框开着
    renaming: bool,
    /// 怎么开改名的输入框：正式运行是 `input::ask`（另起一个进程），测试里换成只记下请求的
    ask: fn(&input::Request, input::Done) -> bool,
    /// 往界面送结果的通道的另一头：改名输入框的结果从这里送回
    tx: Sender<Msg>,
    /// Orca 在线与否（一启动先当作在线，第一次同步失败时后台会通知）
    online: bool,
    /// 已请后台跳转、结果还没回来；这期间单击行不再发请求
    jumping: bool,
    /// 上一下单击点在哪一行或哪个分组名上，和它的时间（窗口消息的毫秒数），用来认出双击的第二下；上一下点在别处时为空
    last_click: Option<(Clicked, u32)>,
    /// 底栏提示，留到下一次单击（窗口内任何位置）或 Orca 断开；没有提示时为空
    notice: Option<String>,
    /// 画面现在的滚动量和要滚到的位置（DIP）
    scroll: f32,
    scroll_to: f32,
    /// 在不在滚只看它：在滚时是滚动动画上一步的时刻，这时正好有一拍要着、还没到；没在滚时为空，上面两个位置相等。
    /// 只有 `wheel` 让它有值（开始滚），只有 `tick_scroll` 让它变空（停下）
    scroll_at: Option<Instant>,
    /// 跟着显示器刷新的节拍：滚动动画每一步都在显示器刷新时走
    pacer: gfx::Pacer,
    /// 列表内容的总高（DIP，来自最近一帧）
    content_h: f32,
    /// 鼠标下的可点区域：每画一帧取那一帧的悬停，鼠标移动时按最近一帧的区域更新；没有时为空
    hover: Option<Hit>,
    /// 鼠标在窗口里、已申请离开通知（离开窗口时清掉）
    tracking: bool,
    /// 发给后台同步线程的请求
    cmd: Sender<Cmd>,
    /// 后台同步线程送来的结果
    rx: Receiver<Msg>,
    /// 占用记录：只在带 `--trace <文件>` 启动时有
    trace: Option<Trace>,
}

/// 双击要认的单击对象：一行（按工作树编号认）或一个分组名（按分组编号认）
#[derive(Clone, Debug, PartialEq)]
enum Clicked {
    Row(String),
    Name(String),
}

/// 一次过渡动画：开始的时刻、走多久（秒），和各块在开始时的位置
struct Tween {
    start: Instant,
    secs: f32,
    from: HashMap<Key, Span>,
}

impl Tween {
    /// 走到哪了（已缓动，0 到 1）
    fn progress(&self) -> f32 {
        board::ease(self.start.elapsed().as_secs_f32() / self.secs)
    }
}

/// 按在头栏上的一次拖动
struct Drag {
    /// 被拖的那一块
    key: Key,
    /// 按下的位置（DIP，客户区坐标）
    from: (f32, f32),
    /// 按下时鼠标在头栏上沿以下多少（DIP）：影子跟着鼠标时保持这个距离
    grab: f32,
    /// 已经移动够远、真的在拖了；没开始时抬起算一次单击
    active: bool,
    /// 鼠标此刻的纵坐标（DIP，客户区坐标）
    cursor_y: f32,
    /// 现在松手会放到哪；编排不会变的落点不算，为空
    target: Option<Target>,
    /// 靠近列表区上下边自动滚动时，上一步的时刻
    edge_at: Option<Instant>,
}

/// 占用记录最多逐帧记多少帧：量占用的脚本连续滚动约 16 秒，跟着 144 Hz 的显示器刷新也不到 2400 帧，这里留足；超出的帧只算进次数、最长和合计
const TRACE_FRAMES: usize = 4096;

/// 占用记录：画了几帧、最长一帧和合计的耗时（毫秒）、第一次画出列表的时刻，和逐帧的开始时刻、耗时、其中等光栅化画完的时间（毫秒），
/// 退出时写进 `path`。时刻都按单调时钟记成离记录开始过了多少毫秒（不受系统改时间的影响），写出时换成 Unix 毫秒；
/// 逐帧的那份在启动时一次留够容量，记帧时不再要内存
struct Trace {
    path: PathBuf,
    /// 记录开始的那一刻，和那一刻的 Unix 毫秒
    origin: (Instant, f64),
    frames: u32,
    max_ms: f64,
    total_ms: f64,
    /// 第一次画出列表的那一帧画完的时刻；还没画出过列表时为空
    list_at: Option<f64>,
    /// 逐帧的开始时刻、耗时、其中等光栅化的时间
    each: Vec<(f64, f32, f32)>,
}

impl Trace {
    /// 一份空的占用记录，退出时写进 `path`；逐帧记录的容量这时一次留够
    fn new(path: PathBuf) -> Trace {
        Trace { path, origin: (Instant::now(), now_ms() as f64), frames: 0, max_ms: 0.0, total_ms: 0.0, list_at: None, each: Vec::with_capacity(TRACE_FRAMES) }
    }

    /// 记下一帧：`start` 是它开始的时刻，`ms` 是耗时，`raster_ms` 是其中等光栅化画完的时间，
    /// `list` 是这一帧有没有画出列表（第一次画出时记下这一帧画完的时刻）。逐帧记满 `TRACE_FRAMES` 帧以后，之后的帧只算进次数、最长和合计
    fn frame(&mut self, start: Instant, ms: f64, raster_ms: f64, list: bool) {
        let since = start.duration_since(self.origin.0).as_secs_f64() * 1e3;
        self.frames += 1;
        self.max_ms = self.max_ms.max(ms);
        self.total_ms += ms;
        if self.each.len() < TRACE_FRAMES {
            self.each.push((since, ms as f32, raster_ms as f32));
        }
        if list && self.list_at.is_none() {
            self.list_at = Some(since + ms);
        }
    }

    /// 写进文本文件，每行一个名字和值，空格隔开：先是 `frames`、`max_ms`、`total_ms`，画出过列表时再加 `list_at`（Unix 毫秒，取整）；
    /// 然后一帧一行：`frame`、开始的时刻（Unix 毫秒，带三位小数）、耗时、其中等光栅化的时间。写不了时不报错
    fn write(&self) {
        let mut s = format!("frames {}\nmax_ms {:.3}\ntotal_ms {:.3}\n", self.frames, self.max_ms, self.total_ms);
        if let Some(at) = self.list_at {
            s += &format!("list_at {:.0}\n", self.origin.1 + at);
        }
        for (since, ms, raster_ms) in &self.each {
            s += &format!("frame {:.3} {ms:.3} {raster_ms:.3}\n", self.origin.1 + since);
        }
        let _ = std::fs::write(&self.path, s);
    }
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
/// 高是工作区全高，右边贴工作区右缘。`work` 是主显示器工作区
fn first_rect(work: WorkArea, scale: f32) -> (i32, i32, i32, i32) {
    let w = ((DEFAULT_W * scale).round() as i32).min(work.2 - work.0);
    (work.2 - w, work.1, w, work.3 - work.1)
}

/// 启动时窗口放在哪：记住的那块显示器还在就回到原处，不小于最小尺寸；不在或没有记住过就贴主屏右缘。
/// `place` 是记住的位置，`monitors` 是现有各显示器的设备名和工作区，`primary` 是主显示器工作区；返回左、上、宽、高（像素）
fn start_rect(place: Option<&Place>, monitors: &[(String, WorkArea)], primary: WorkArea, scale: f32) -> (i32, i32, i32, i32) {
    let remembered = place.and_then(|p| monitors.iter().find(|(mon, _)| *mon == p.mon).map(|(_, work)| config::to_px(p.frac, *work)));
    let Some((x, y, w, h)) = remembered else { return first_rect(primary, scale) };
    // 那块显示器的分辨率变小后，按比例算出的尺寸可能不够：左上角不动，宽高补到最小
    let (min_w, min_h) = min_size(scale);
    (x, y, w.max(min_w), h.max(min_h))
}

/// 现在该用暗色还是亮色：手动选过就用选的那套，没选过跟随系统
fn want_dark(cfg: &Config) -> bool {
    cfg.theme.unwrap_or_else(sys::system_dark)
}

/// 拖动时自动滚动的速度（DIP/秒，向下为正）：鼠标纵坐标 `y` 离列表区 `area`（上沿、下沿）的上边或下边不到 `EDGE_ZONE` 时滚，越靠边越快，
/// 出了列表区按最快算；其余时候为 0
fn edge_speed(y: f32, area: (f32, f32)) -> f32 {
    let (top, bottom) = area;
    if y < top + EDGE_ZONE {
        -EDGE_SPEED * ((top + EDGE_ZONE - y) / EDGE_ZONE).min(1.0)
    } else if y > bottom - EDGE_ZONE {
        EDGE_SPEED * ((y - bottom + EDGE_ZONE) / EDGE_ZONE).min(1.0)
    } else {
        0.0
    }
}

/// 颜色写成 0xRRGGBB（不透明度不算）
fn rgb(c: D2D1_COLOR_F) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
}

impl App {
    /// 请系统重画窗口
    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// 窗口有没有在等重画：请求过重画、还没画
    fn redraw_pending(&self) -> bool {
        unsafe { GetUpdateRect(self.hwnd, None, false).as_bool() }
    }

    /// 画一帧，记下这一帧里各个可点区域的位置和光标下的那一个，并把呼吸、旋转的图层摆到这一帧里对应的行上。
    /// 悬停按此刻鼠标的位置画；画完把滚动量和要滚到的位置都收回到内容之内（内容变短或窗口拉高后），在滚的话接着滚向收回后的目标。
    /// 带 `--trace` 启动时记下这一帧：先等这一帧光栅化画完再呈现，耗时从开始画量到呈现完、动效图层摆好。
    /// 最小化、客户区为空或图形设备出错时这一帧不画、不记
    fn paint(&mut self) {
        // 只在要记录时计时
        let started = self.trace.is_some().then(Instant::now);
        unsafe {
            let _ = ValidateRect(Some(self.hwnd), None);
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            // 最小化的窗口仍有一小块客户区，单看尺寸认不出来
            if IsIconic(self.hwnd).as_bool() || rc.right <= 0 || rc.bottom <= 0 {
                return;
            }
            // 交换链新建时，挂在旧交换链上的动效图层一起换掉
            if self.surf.is_none() {
                self.motion = None;
                self.surf = self.gfx.surface(self.hwnd, rc.right as u32, rc.bottom as u32).ok();
            }
            let Some(surf) = self.surf.clone() else { return };
            let s = scale(self.hwnd);
            if self.gfx.bind(&surf.swap, s * 96.0).is_err() {
                return self.reset_gfx();
            }
            let size = (rc.right as f32 / s, rc.bottom as f32 / s);
            // 鼠标在窗口里时，此刻的位置（DIP）
            let mut pt = POINT::default();
            let in_window = self.tracking && GetCursorPos(&mut pt).is_ok() && ScreenToClient(self.hwnd, &mut pt).as_bool();
            let cursor = in_window.then(|| (pt.x as f32 / s, pt.y as f32 / s));
            self.gfx.dc.BeginDraw();
            let p = view::P { dc: &self.gfx.dc, br: &self.gfx.brush, theme: &self.theme, fonts: &self.fonts };
            let dragging = self.dragging();
            let scene = Scene { blocks: &self.blocks, tween: self.tween.as_ref().map(|t| (&t.from, t.progress())), drag: dragging.as_ref() };
            let frame = view::draw(&p, &scene, self.online, self.notice.as_deref(), self.scroll, cursor, size);
            if self.gfx.dc.EndDraw(None, None).is_err() {
                return self.reset_gfx();
            }
            // EndDraw 只把命令交给 WARP，由它在自己的线程上光栅化：要记录时等它画完，否则量不到这一段
            let raster = started.map(|_| {
                let wait = Instant::now();
                let _ = self.gfx.finish();
                wait.elapsed()
            });
            let _ = self.gfx.present(&surf.swap);
            // 动效图层：先建容器和动画，主题或缩放变了重画竖轨和圆环那两块图，再摆到这一帧的位置上。
            // 出错时这一帧没有动效图层，下一帧再试
            if self.motion.is_none() {
                self.motion = self.gfx.motion_new(&surf).ok();
            }
            if let Some(m) = &mut self.motion {
                let (br, theme, fonts) = (&self.gfx.brush, &self.theme, &self.fonts);
                let rail = |dc: &ID2D1DeviceContext| view::rail_art(&view::P { dc, br, theme, fonts }, 0.0, 0.0);
                let ring = |dc: &ID2D1DeviceContext| view::ring_art(&view::P { dc, br, theme, fonts }, 0.0, 0.0);
                let _ = self.gfx.motion_art(m, self.theme.dark, s, &rail, &ring).and_then(|()| self.gfx.motion(m, &frame.spots, view::list_area(size.1), s));
            }
            self.hits = frame.hits;
            self.hover = frame.hover;
            self.content_h = frame.content_h;
            // 正在滚的话，接着滚向收回后的目标
            self.scroll = view::clamp_scroll(self.scroll, frame.content_h, size.1);
            self.scroll_to = view::clamp_scroll(self.scroll_to, frame.content_h, size.1);
            if let (Some(trace), Some(start), Some(raster)) = (&mut self.trace, started, raster) {
                trace.frame(start, start.elapsed().as_secs_f64() * 1e3, raster.as_secs_f64() * 1e3, !self.blocks.is_empty());
            }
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

    /// 左键按下：记下按在哪个可点区域上（连同这一帧里它的跳转目标）。Orca 在线、按在项目头或分组头（含分组名）上时，
    /// 再记下这可能是一次拖动的开始。按在可点区域上时返回真，要捕获鼠标等它抬起
    fn press(&mut self, pt: POINT) -> bool {
        self.pressed = self.hit_at(pt).cloned();
        self.drag = None;
        let key = match &self.pressed {
            Some(Hit::Head(k)) => Some(k.clone()),
            Some(Hit::Name(g)) => Some(Key::Group(g.clone())),
            _ => None,
        };
        if let Some(key) = key.filter(|_| self.online) {
            let s = scale(self.hwnd);
            let (x, y) = (pt.x as f32 / s, pt.y as f32 / s);
            // 头栏的上沿取这一帧里那块头栏的可点区域
            let head_top = self.hits.iter().find(|(_, hit)| *hit == Hit::Head(key.clone())).map_or(y, |(rc, _)| rc.top);
            self.drag = Some(Drag { key, from: (x, y), grab: y - head_top, active: false, cursor_y: y, target: None, edge_at: None });
        }
        self.pressed.is_some()
    }

    /// 左键抬起：正在拖动就放下；否则是一次单击，抬起时还在按下的那个可点区域上就是点到了它，否则算点在空白处。
    /// `at` 是抬起的时间（窗口消息的毫秒数）
    fn release(&mut self, pt: POINT, at: u32) {
        if self.drag.as_ref().is_some_and(|d| d.active) {
            self.pressed = None;
            return self.drop_drag();
        }
        self.drag = None;
        let target = self.pressed.take().filter(|hit| self.hit_at(pt) == Some(hit));
        self.click(target, at);
    }

    /// 一次单击：先清掉底栏提示；点在行上就请后台跳到它的终端，Orca 不在线、上一次跳转还没结束，或这是同一行在双击间隔内的第二下时不跳；
    /// 双击分组名就改名；点在折叠按钮、「拆分分组」「移出组」「新建分组」上就改编排（Orca 不在线时不改）；
    /// 点在主题按钮上就换成另一套主题并记住；点在最小化、关闭按钮上就最小化、退出；点在别处不做别的。
    /// `target` 是点到的可点区域，点在别处（空白处、底栏、顶栏拖动区、四边四角）为空；`at` 是这一下的时间（窗口消息的毫秒数）
    fn click(&mut self, target: Option<Hit>, at: u32) {
        if self.notice.take().is_some() {
            self.invalidate();
        }
        // 每一下只和上一下比：这一下点在别处，下一下就不是哪一行、哪个分组名的第二下。
        // 消息时间约 49.7 天绕回一次，按差值比
        let previous = self.last_click.take();
        let second = |me: &Clicked| previous.as_ref().is_some_and(|(it, t)| it == me && at.wrapping_sub(*t) <= unsafe { GetDoubleClickTime() });
        match target {
            // 同一行按工作树认：Orca 回得快时，第二下之前这一行的跳转目标可能已经变了。请求送到了后台线程才算在跳转
            Some(Hit::Row(to)) => {
                let (Jump::Focus { worktree, .. } | Jump::Open { worktree, .. }) = &to;
                let me = Clicked::Row(worktree.clone());
                let again = second(&me);
                self.last_click = Some((me, at));
                if self.online && !self.jumping && !again {
                    self.jumping = self.cmd.send(Cmd::Jump(to)).is_ok();
                }
            }
            // 第二下开始改名，之后重新数：紧接着的第三下不算又一次双击
            Some(Hit::Name(g)) => {
                let me = Clicked::Name(g.clone());
                if !second(&me) {
                    self.last_click = Some((me, at));
                } else if self.online {
                    self.rename(&g);
                }
            }
            Some(Hit::NewGroup) if self.online => {
                let shown: Vec<String> = self.cards.iter().map(|c| c.id.clone()).collect();
                if !self.reshape(|d| d.new_group(&|id| shown.iter().any(|s| s == id)).is_some()) {
                    self.notice = Some(tr("所有项目都已在分组中", "Every project is already in a group").to_string());
                    self.invalidate();
                }
            }
            Some(Hit::Fold(key)) if self.online => {
                self.reshape(|d| d.toggle(&key));
            }
            Some(Hit::Split(g)) if self.online => {
                self.reshape(|d| d.split(&g));
            }
            Some(Hit::Ungroup(p)) if self.online => {
                self.reshape(|d| d.ungroup(&p));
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
            // 记下与现在相反的那一套，之后不再跟随系统
            Some(Hit::Theme) => {
                self.cfg.theme = Some(!self.theme.dark);
                config::save(&self.data, &self.cfg);
                self.retheme();
            }
            // 头栏、托盘、空白处，和 Orca 不在线时的编排按钮
            _ => {}
        }
    }

    /// 改一次编排：`change` 改了编排（返回真）就存进设置、重排各块，各块从此刻画着的位置滑到新位置。改了返回真
    fn reshape(&mut self, change: impl FnOnce(&mut Deck) -> bool) -> bool {
        let from = self.drawn_spans();
        if !change(&mut self.cfg.deck) {
            return false;
        }
        config::save(&self.data, &self.cfg);
        self.rebuild();
        self.start_tween(from, MOVE_SECS);
        true
    }

    /// 按卡片和编排重排各块；变了返回真
    fn rebuild(&mut self) -> bool {
        let blocks = board::arrange(&self.cards, &self.cfg.deck);
        let changed = blocks != self.blocks;
        self.blocks = blocks;
        changed
    }

    /// 各块此刻画在哪：拖动时让出的空隙、过渡动画走到的位置都算上
    fn drawn_spans(&self) -> HashMap<Key, Span> {
        let target = self.drag.as_ref().and_then(|d| d.target.as_ref());
        let (_, placed) = board::layout(&self.blocks, target, self.tween.as_ref().map(|t| (&t.from, t.progress())));
        board::spans(&placed)
    }

    /// 开始一次过渡动画：各块从 `from` 用 `secs` 秒滑到排好的位置，每次显示器刷新画一帧
    fn start_tween(&mut self, from: HashMap<Key, Span>, secs: f32) {
        self.tween = Some(Tween { start: Instant::now(), secs, from });
        self.invalidate();
        self.want_beat();
    }

    /// 要下一拍；已经要着一拍时不再要
    fn want_beat(&mut self) {
        if !self.beat_out {
            self.beat_out = true;
            self.pacer.next();
        }
    }

    /// 显示器刷新的一拍：滚动、过渡动画、拖动时的自动滚动各走一步；拖动中影子跟着鼠标画一帧。`refreshed` 为假时这一拍没等到刷新
    fn beat(&mut self, refreshed: bool) {
        self.tick_scroll(refreshed);
        self.tick_tween();
        self.tick_edge();
        if self.drag_active() {
            self.invalidate();
        }
    }

    /// 过渡动画的一步：重画；还没走完就要下一拍。走完就停：最后一帧当场画掉，不在滚、不在拖时再像滚动停下那样交回连续绘制攒下的缓冲
    fn tick_tween(&mut self) {
        let Some(t) = &self.tween else { return };
        let done = t.start.elapsed().as_secs_f32() >= t.secs;
        self.invalidate();
        if !done {
            return self.want_beat();
        }
        self.tween = None;
        if self.scroll_at.is_none() && !self.drag_active() {
            self.paint();
            self.gfx.trim();
        }
    }

    /// 拖动中鼠标靠近列表区上下边时自动滚动的一步：越靠边越快；滚动了就重算落点、重画。还能接着滚就要下一拍，滚到头或离开边上就停
    fn tick_edge(&mut self) {
        let h = self.client_h();
        let Some(d) = self.drag.as_mut().filter(|d| d.active) else { return };
        let speed = edge_speed(d.cursor_y, view::list_area(h));
        let now = Instant::now();
        let secs = d.edge_at.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        d.edge_at = (speed != 0.0).then_some(now);
        if speed == 0.0 {
            return;
        }
        let to = view::clamp_scroll(self.scroll + speed * secs, self.content_h, h);
        if to != self.scroll {
            (self.scroll, self.scroll_to) = (to, to);
            self.retarget();
            self.invalidate();
        }
        if view::clamp_scroll(to + speed.signum(), self.content_h, h) != to {
            self.want_beat();
        } else if let Some(d) = &mut self.drag {
            d.edge_at = None;
        }
    }

    /// 按着左键移动：按在头栏上移动够远就开始拖动（这一下不再算单击）；拖动中重算落点，影子等下一拍跟着鼠标画（一次显示器刷新最多画一帧），
    /// 靠近列表区上下边时那一拍开始自动滚动。在拖动时返回真（这时没有悬停）
    fn drag_move(&mut self, pt: POINT) -> bool {
        let s = scale(self.hwnd);
        let (x, y) = (pt.x as f32 / s, pt.y as f32 / s);
        let Some(d) = &mut self.drag else { return false };
        if !d.active {
            if (x - d.from.0).hypot(y - d.from.1) < DRAG_START {
                return false;
            }
            d.active = true;
            self.pressed = None;
        }
        d.cursor_y = y;
        self.retarget();
        self.want_beat();
        true
    }

    /// 按鼠标此刻的位置重算拖动的落点（编排不会变的落点不算）；落点变了，插入处的空隙就从此刻画着的位置滑过去
    fn retarget(&mut self) {
        let h = self.client_h();
        let s = scale(self.hwnd);
        let Some(d) = &self.drag else { return };
        let y = d.cursor_y - view::list_area(h).0 + view::shown_scroll(self.scroll, self.content_h, h, s);
        let placed = board::place(&self.blocks, None);
        let target = board::target_at(&self.blocks, &placed, &d.key, y).filter(|t| self.cfg.deck.clone().put(&d.key, t));
        if target != d.target {
            let from = self.drawn_spans();
            if let Some(d) = &mut self.drag {
                d.target = target;
            }
            self.start_tween(from, MAKE_WAY_SECS);
        }
    }

    /// 放下拖着的那一块：落点有效就改编排并存进设置；放没放成，各块都从此刻画着的位置（含让出的空隙）滑到排好的位置
    fn drop_drag(&mut self) {
        let from = self.drawn_spans();
        let Some(d) = self.drag.take() else { return };
        if let Some(t) = &d.target
            && self.cfg.deck.put(&d.key, t)
        {
            config::save(&self.data, &self.cfg);
            self.rebuild();
        }
        self.start_tween(from, MOVE_SECS);
    }

    /// 放弃拖动（Esc、鼠标被别的窗口抢走、Orca 断开、被拖的项目从 Orca 消失）：已经拖起来的，插入处的空隙收回去
    fn cancel_drag(&mut self) {
        if self.drag_active() {
            let from = self.drawn_spans();
            self.drag = None;
            self.start_tween(from, MOVE_SECS);
        }
        self.drag = None;
    }

    /// 正在拖：按下后已经移动够远，拖起来了
    fn drag_active(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.active)
    }

    /// 列表内容变了（Orca 送来新数据）之后的拖动：被拖的那一块不在了就放弃；拖起来了的，内容变短时先把滚动量收回到新内容之内，
    /// 再按新的内容重算落点（不等下一帧量出新的内容高，落点总在鼠标下）
    fn redrag(&mut self) {
        let Some(d) = &self.drag else { return };
        let (_, placed) = board::layout(&self.blocks, d.target.as_ref(), None);
        if !placed.iter().any(|p| p.key == d.key) {
            return self.cancel_drag();
        }
        if d.active {
            let h = self.client_h();
            self.content_h = board::content_height(&placed);
            self.scroll = view::clamp_scroll(self.scroll, self.content_h, h);
            self.scroll_to = view::clamp_scroll(self.scroll_to, self.content_h, h);
            self.retarget();
        }
    }

    /// 这一帧拖动的样子；没在拖（或还没拖起来）时为空
    fn dragging(&self) -> Option<Dragging> {
        let d = self.drag.as_ref().filter(|d| d.active)?;
        Some(Dragging { key: d.key.clone(), ghost_top: d.cursor_y - d.grab, target: d.target.clone() })
    }

    /// 给分组 `id` 改名：在分组名上盖一个输入框（另一个进程，见 `input`），从分组名的左缘到「拆分分组」之前；
    /// 改好的名字经通道送回来再改编排。输入框已经开着、这一帧里看不到这个分组名时什么都不做
    fn rename(&mut self, id: &str) {
        if self.renaming {
            return;
        }
        let find = |want: Hit| self.hits.iter().find(|(_, hit)| *hit == want).map(|(rc, _)| *rc);
        let (Some(name), Some(split)) = (find(Hit::Name(id.into())), find(Hit::Split(id.into()))) else { return };
        let Some(group) = self.cfg.deck.groups().find(|g| g.id == id) else { return };
        let s = scale(self.hwnd);
        let px = |v: f32| (v * s).round() as i32;
        let mid = (name.top + name.bottom) / 2.0;
        let (left, right) = (name.left - RENAME_PAD, split.left - RENAME_PAD);
        // 整个窗口都是客户区：客户区原点在屏幕上的位置
        let mut origin = POINT::default();
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut origin);
        }
        let req = input::Request {
            rect: (origin.x + px(left), origin.y + px(mid - RENAME_H / 2.0), px(right - left), px(RENAME_H)),
            font_px: px(SIZE_GROUP),
            colors: [rgb(self.theme.raised), rgb(self.theme.text), rgb(self.theme.accent)],
            text: group.name.clone(),
        };
        let (tx, hwnd, gid) = (self.tx.clone(), self.hwnd.0 as usize, id.to_string());
        self.renaming = (self.ask)(
            &req,
            Box::new(move |text| {
                sync::deliver(&tx, Msg::Renamed(gid, text), hwnd);
            }),
        );
    }

    /// 取出后台线程送来的结果：新的列表内容或 Orca 断开就更新界面，跳转的结果交给专门的处理。
    /// 有跳转成功时返回 Orca 的进程号：把 Orca 切到前台会让本窗口失去激活、消息同步送回，由窗口过程放开界面状态后再做
    fn drain(&mut self) -> Option<u32> {
        // 卡片、在线状态或底栏提示真的变了才重画；滚动位置不动
        let mut changed = false;
        let mut raise = None;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                // Orca 里新出现的项目收进编排，排到顶层末尾（不写设置：下次启动照样会收进来）
                Msg::Data(snap) => {
                    let ids: Vec<&str> = snap.projects.iter().map(|p| p.id.as_str()).collect();
                    self.cfg.deck.adopt(&ids);
                    self.cards = model::build_cards(&snap, now_ms());
                    changed |= self.rebuild() || !self.online;
                    self.redrag();
                    self.online = true;
                    self.snap = Some(snap);
                }
                // 断线后保留最后的内容，由绘制整体变弱；底栏提示随断开消失，只显示「Orca 未运行」。正在拖的放弃
                Msg::Offline => {
                    changed |= self.online || self.notice.is_some();
                    self.online = false;
                    self.notice = None;
                    self.cancel_drag();
                }
                // 改名的输入框关了：改好了就改编排
                Msg::Renamed(id, text) => {
                    self.renaming = false;
                    if let Some(text) = text {
                        self.reshape(|d| d.rename(&id, &text));
                    }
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

    /// 滚轮滚动列表：定下要滚到的位置，不超出内容两端，由滚动动画平滑滚过去；滚不动时什么都不做。
    /// 停着时滚动动画从这里开始：记下起点的时刻，要显示器刷新的第一拍；已经在滚就只改目标。`notches` 是滚轮格数，为正是向上滚
    fn wheel(&mut self, notches: f32) {
        // 连滚几格时从上一个目标接着算
        let to = view::clamp_scroll(self.scroll_to - notches * WHEEL_STEP, self.content_h, self.client_h());
        if to != self.scroll_to {
            if self.scroll_at.is_none() {
                self.scroll_at = Some(Instant::now());
                self.want_beat();
            }
            self.scroll_to = to;
        }
    }

    /// 滚动动画的一步，显示器每刷新一次走一步：按离上一步过了多久向要滚到的位置挪一段，画面上的位置（取整到设备像素）变了才重画。
    /// 没到就要下一拍。到了就停下、不再要拍：窗口还在等的那次重画当场画掉，再让图形设备交回这一阵连续绘制攒下的内部缓冲，
    /// 之后静置时既不重画也不碰设备。`refreshed` 为假时这一拍没等到刷新（屏幕关着、显示器断开等）：直接落到目标停下。没在滚时什么都不做。
    /// 每一拍都先经过这里：要着的那一拍已经送到
    fn tick_scroll(&mut self, refreshed: bool) {
        self.beat_out = false;
        let Some(at) = self.scroll_at else { return };
        let now = Instant::now();
        let next = if refreshed { view::scroll_step(self.scroll, self.scroll_to, now.duration_since(at).as_secs_f32() * 1e3) } else { self.scroll_to };
        let (h, s) = (self.client_h(), scale(self.hwnd));
        if view::shown_scroll(next, self.content_h, h, s) != view::shown_scroll(self.scroll, self.content_h, h, s) {
            self.invalidate();
        }
        self.scroll = next;
        // 拖着的时候列表滚了：鼠标下的落点跟着变
        if self.drag_active() {
            self.retarget();
        }
        if next != self.scroll_to {
            self.scroll_at = Some(now);
            self.want_beat();
            return;
        }
        self.scroll_at = None;
        // 交回要排在最后一次绘制之后，否则随后那次重画又把缓冲要回去。等着的那次重画本来就要画，只是不等系统发 WM_PAINT，
        // 在这里调同一个 paint（不用 UpdateWindow：它会同步再进一次窗口过程，这时界面状态正借着）
        if self.redraw_pending() {
            self.paint();
        }
        // 过渡动画还在走、正在拖时还要接着画，等它们停下再交回
        if self.tween.is_none() && !self.drag_active() {
            self.gfx.trim();
        }
    }

    /// 客户区的高（DIP）
    fn client_h(&self) -> f32 {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        rc.bottom as f32 / scale(self.hwnd)
    }

    /// 记下鼠标停在哪个可点区域上（鼠标不在任何区域上或已离开窗口时为空），画出来会变样才重画：
    /// Orca 断开时列表里（行、头栏、托盘）的悬停不变样，在它们之间移动不重画；顶栏的按钮照样会亮
    fn hover(&mut self, target: Option<Hit>) {
        let online = self.online;
        let lit = |h: &Option<Hit>| h.clone().filter(|h| online || h.works_offline());
        let changed = lit(&target) != lit(&self.hover);
        self.hover = target;
        if changed {
            self.invalidate();
        }
    }

    /// 每分钟重算一次相对时间，文字变了才重画
    fn tick_minute(&mut self) {
        let Some(snap) = &self.snap else { return };
        self.cards = model::build_cards(snap, now_ms());
        if self.rebuild() {
            self.invalidate();
        }
    }

    /// 记住窗口现在在哪块显示器上、占它工作区的哪一部分，写进设置文件
    fn save_rect(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let (mon, work) = sys::monitor_of(&r);
        let frac = config::to_frac((r.left, r.top, r.right - r.left, r.bottom - r.top), work);
        self.cfg.place = Some(Place { mon, frac });
        config::save(&self.data, &self.cfg);
    }

    /// 该用的主题和现在的不一样时换过去并重画；一样时什么都不做
    fn retheme(&mut self) {
        let dark = want_dark(&self.cfg);
        if dark != self.theme.dark {
            self.theme = Theme::new(dark);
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

/// 主窗口的消息处理：绘制、尺寸、拖动与缩放（结束时记住位置和尺寸）、滚轮和滚动动画（显示器每刷新一次走一步）、悬停、单击、后台结果、每分钟刷新、系统深浅色变化、关闭。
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
            gfx::WM_APP_FRAME => app().beat(wp.0 != 0),
            WM_MOUSEWHEEL => app().wheel((wp.0 >> 16) as i16 as f32 / 120.0),
            WM_MOUSEMOVE => {
                let a = app();
                // 要收到鼠标离开窗口的消息，得先申请跟踪（每次离开后失效）；离开的消息是投递来的，不会嵌套
                if !a.tracking {
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut track);
                    a.tracking = true;
                }
                // 拖动时没有悬停
                let pt = lparam_pt(lp);
                let hit = if a.drag_move(pt) { None } else { a.hit_at(pt).cloned() };
                a.hover(hit);
            }
            // Esc 放弃正在进行的拖动
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => app().cancel_drag(),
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
                        let _ = a.gfx.resize(&s.swap, (lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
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
            // 拖动或缩放结束：记住位置和尺寸。最小化不发这条消息，记下的总是正常显示时的矩形
            WM_EXITSIZEMOVE => app().save_rect(),
            // 关闭、最小化之前也记一次：用 Win+方向键贴靠、换屏挪过的位置也能记下。已经最小化时窗口不在原处，不记
            WM_CLOSE if !IsIconic(hwnd).as_bool() => app().save_rect(),
            WM_SYSCOMMAND if (wp.0 & 0xFFF0) as u32 == SC_MINIMIZE && !IsIconic(hwnd).as_bool() => app().save_rect(),
            // 系统设置变了，可能是深浅色：没有手动选过主题时跟着换。这条广播会连发很多次，主题没变就什么都不做
            WM_SETTINGCHANGE => app().retheme(),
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
            // 按住期间鼠标被别的窗口抢走（弹窗、Alt+Tab）：放弃这次单击或拖动
            WM_CAPTURECHANGED if lp.0 != hwnd.0 as isize => {
                let a = app();
                a.pressed = None;
                a.cancel_drag();
            }
            // 后台同步线程可能正在等管道：只通知它退出，不等它；等刷新的线程没人要节拍时停着不醒。
            // 消息循环结束后进程直接退出，两个线程随之结束；带 --trace 启动时先写下占用记录
            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), MINUTE_TIMER);
                let a = app();
                if let Some(trace) = &a.trace {
                    trace.write();
                }
                let _ = a.cmd.send(Cmd::Quit);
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
            // 项目头按界面上的样子：项目名、待确认和完成未看的行数。
            // 每行按界面上的样子：状态、标题、工作树名 · 分支名、摘要、代理标（括号里是弱化）、相对时间，最后是单击去哪（只写种类，不写句柄和编号）
            for c in &cards {
                s += &format!("\n项目 {}  待确认 {}  完成未看 {}\n", c.name, c.confirm, c.unseen);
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
                        r.branch.as_ref().map_or(r.dir.clone(), |branch| format!("{} · {branch}", r.dir)),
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

/// 程序入口：只允许一个实例，已经开着时把已开的窗口切到前台后退出；读回上次的窗口位置、尺寸和主题，建窗口，启动后台同步，进入消息循环
fn main() {
    // 没有控制台，崩溃信息写到 %TEMP%\deckline-crash.txt
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(std::env::temp_dir().join("deckline-crash.txt"), format!("{info}\n{}", std::backtrace::Backtrace::force_capture()));
    }));
    let args: Vec<String> = std::env::args().collect();
    // 改名用的输入框进程（见 `input`）：不建界面、不关输入法，放在单实例检查之前
    if args.get(1).map(String::as_str) == Some(input::ARG) {
        std::process::exit(input::run(&args[2..]));
    }
    // 不开窗口的验证：--dump <文件>。放在单实例检查之前，窗口开着时也能用
    if let Some(out) = config::arg(&args, "--dump") {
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

        // 读回上次的设置：窗口回到记住的位置和尺寸，没有记住过、或记住的那块显示器不在了就贴主屏右缘；主题用手动选过的那套，没选过跟随系统
        let data = config::data_dir(&args);
        let cfg = config::load(&data);
        let s = GetDpiForSystem() as f32 / 96.0;
        let mut wa = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let (x, y, w, h) = start_rect(cfg.place.as_ref(), &sys::monitors(), (wa.left, wa.top, wa.right, wa.bottom), s);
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
        let cmd = sync::spawn(hwnd.0 as usize, tx.clone());
        // 界面状态交给 APP 持有到进程结束；main 自己不留引用，之后只有窗口过程借它
        APP = Box::into_raw(Box::new(App {
            hwnd,
            d2d,
            gfx,
            fonts,
            theme: Theme::new(want_dark(&cfg)),
            cfg,
            data,
            surf: None,
            motion: None,
            hits: Vec::new(),
            pressed: None,
            snap: None,
            cards: Vec::new(),
            blocks: Vec::new(),
            tween: None,
            drag: None,
            beat_out: false,
            renaming: false,
            ask: input::ask,
            tx,
            online: true,
            jumping: false,
            last_click: None,
            notice: None,
            scroll: 0.0,
            scroll_to: 0.0,
            scroll_at: None,
            pacer: gfx::Pacer::new(hwnd.0 as usize),
            content_h: 0.0,
            hover: None,
            tracking: false,
            cmd,
            rx,
            // 量占用用：带 --trace <文件> 时记下每一帧开始的时刻、耗时和其中等光栅化的时间，以及列表出现的时刻，退出时写进那个文件；不带时什么都不记
            trace: config::arg(&args, "--trace").map(|path| Trace::new(path.into())),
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

    /// 主屏 1920x1080，任务栏在下
    const PRIMARY: WorkArea = (0, 0, 1920, 1040);

    /// 两块显示器：主屏，和接在它左边的一块 1280x1024 的副屏（任务栏也在下）
    fn displays() -> Vec<(String, WorkArea)> {
        vec![(r"\\.\DISPLAY1".into(), PRIMARY), (r"\\.\DISPLAY2".into(), (-1280, 0, 0, 984))]
    }

    /// 记在某块显示器上的位置
    fn place(mon: &str, frac: [f32; 4]) -> Place {
        Place { mon: mon.into(), frac }
    }

    #[test]
    fn start_returns_to_the_remembered_place_on_its_display() {
        // 记在副屏上：左半边、上下撑满
        let left_half = place(r"\\.\DISPLAY2", [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(start_rect(Some(&left_half), &displays(), PRIMARY, 1.0), (-1280, 0, 640, 984));
        // 那块显示器换了分辨率：按比例摆回去
        let bigger = [(r"\\.\DISPLAY2".to_string(), (-1600, 0, 0, 1160))];
        assert_eq!(start_rect(Some(&left_half), &bigger, PRIMARY, 1.0), (-1600, 0, 800, 1160));
    }

    #[test]
    fn start_goes_to_the_right_edge_of_the_main_display_when_nothing_is_remembered_or_its_display_is_gone() {
        assert_eq!(start_rect(None, &displays(), PRIMARY, 1.0), (1340, 0, 580, 1040));
        assert_eq!(start_rect(None, &displays(), PRIMARY, 1.5), first_rect(PRIMARY, 1.5));
        // 记住的是一块现在没接着的显示器
        let gone = place(r"\\.\DISPLAY3", [0.1, 0.1, 0.5, 0.9]);
        assert_eq!(start_rect(Some(&gone), &displays(), PRIMARY, 1.0), (1340, 0, 580, 1040));
        assert_eq!(start_rect(Some(&gone), &displays(), PRIMARY, 1.5), first_rect(PRIMARY, 1.5));
    }

    #[test]
    fn a_remembered_size_below_the_minimum_grows_to_it_from_the_same_top_left_corner() {
        // 记住时那块显示器更大，现在分辨率小了：按比例算出来只有 128x49，比最窄、最矮还小
        let small = place(r"\\.\DISPLAY2", [0.5, 0.5, 0.6, 0.55]);
        assert_eq!(start_rect(Some(&small), &displays(), PRIMARY, 1.0), (-640, 492, 420, 152));
        assert_eq!(start_rect(Some(&small), &displays(), PRIMARY, 1.5), (-640, 492, 630, 228));
    }

    #[test]
    fn a_chosen_theme_wins_and_without_a_choice_the_system_decides() {
        assert!(want_dark(&Config { theme: Some(true), ..Default::default() }));
        assert!(!want_dark(&Config { theme: Some(false), ..Default::default() }));
        assert_eq!(want_dark(&Config::default()), sys::system_dark());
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
                cfg: Config::default(),
                // 单击主题按钮、拖动结束会写设置：写到一个临时目录，写了的用例用完删掉
                data: config::temp_path(),
                surf: None,
                motion: None,
                hits: Vec::new(),
                pressed: None,
                snap: None,
                cards: Vec::new(),
                blocks: Vec::new(),
                tween: None,
                drag: None,
                beat_out: false,
                renaming: false,
                ask: fake_ask,
                tx: tx.clone(),
                online: true,
                jumping: false,
                last_click: None,
                notice: None,
                scroll: 0.0,
                scroll_to: 0.0,
                scroll_at: None,
                pacer: gfx::Pacer::new(hwnd.0 as usize),
                content_h: 0.0,
                hover: None,
                tracking: false,
                cmd,
                rx,
                trace: None,
            };
            (app, cmd_rx, tx)
        }
    }

    /// 后台送来一份完整状态：一个个项目，各行是 `ids` 里的工作树，都没有代理会话（单击时只打开工作树）
    fn snap(projects: &[&[&str]]) -> Snapshot {
        let worktree = |id: &&str| model::Worktree { id: id.to_string(), dir: id.to_string(), branch: "main".into(), main: false, inactive: false, last_activity: 0, agents: Vec::new() };
        let project = |(i, ids): (usize, &&[&str])| model::Project { id: format!("p-{i}"), name: format!("demo-app-{i}"), folder: false, rows: ids.iter().map(worktree).collect() };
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
        let _data = config::TempDir(app.data.clone());
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        let (theme, minimize) = (POINT { x: 270, y: 20 }, POINT { x: 320, y: 20 });
        app.hits.push((D2D_RECT_F { left: 250.0, top: 0.0, right: 290.0, bottom: 40.0 }, Hit::Theme));
        app.hits.push((D2D_RECT_F { left: 300.0, top: 0.0, right: 340.0, bottom: 40.0 }, Hit::Minimize));
        // 点主题按钮、最小化按钮、Orca 不在线时点行、上一次跳转没结束时点行：提示都清掉，都不发跳转
        let cases = [(theme, true, false), (minimize, true, false), (row_point(0), false, false), (row_point(0), true, true)];
        for (n, (pt, online, jumping)) in cases.into_iter().enumerate() {
            (app.notice, app.online, app.jumping) = (hint(), online, jumping);
            click_at(&mut app, pt, apart(n as u32));
            assert_eq!(app.notice, None, "点在 {pt:?}，在线 {online}，跳转中 {jumping}");
            assert!(jumps_sent(&cmds).is_empty(), "点在 {pt:?}，在线 {online}，跳转中 {jumping}");
        }
        // Orca 在线、没有跳转在进行：清掉提示，发一次跳转
        (app.notice, app.online, app.jumping) = (hint(), true, false);
        click_at(&mut app, row_point(0), apart(4));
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

    /// 一个不显示的普通窗口，摆在 `r`（左、上、宽、高，像素）。只收消息的窗口没有位置
    fn hidden_window(r: (i32, i32, i32, i32)) -> HWND {
        unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WS_POPUP, r.0, r.1, r.2, r.3, None, None, None, None).expect("建隐藏窗口失败") }
    }

    /// 一个看得见的窗口，宽 `w`、高 `h`（像素），摆在所有显示器之外：不抢激活、任务栏上没有按钮。系统只给看得见的窗口记要重画的区域
    fn offscreen_window(w: i32, h: i32) -> HWND {
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        unsafe { CreateWindowExW(ex, w!("STATIC"), PCWSTR::null(), WS_POPUP | WS_VISIBLE, -30_000, -30_000, w, h, None, None, None, None).expect("建窗口失败") }
    }

    /// 当作这一帧已经画过：清掉等着的重画
    fn painted(app: &App) {
        unsafe {
            let _ = ValidateRect(Some(app.hwnd), None);
        }
    }

    #[test]
    fn the_theme_button_switches_to_the_other_theme_at_once_and_remembers_it() {
        let (mut app, _cmds, _tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        app.hwnd = offscreen_window(400, 300);
        let button = POINT { x: 270, y: 20 };
        app.hits.push((D2D_RECT_F { left: 250.0, top: 0.0, right: 290.0, bottom: 40.0 }, Hit::Theme));
        // 一直跟随系统，现在是系统的那一套；已经记着一个窗口位置
        app.theme = Theme::new(sys::system_dark());
        app.cfg.place = Some(place(r"\\.\DISPLAY1", [0.7, 0.0, 1.0, 1.0]));
        for n in 0..3 {
            let before = app.theme.dark;
            painted(&app);
            click_at(&mut app, button, apart(n));
            assert_eq!(app.theme.dark, !before, "第 {} 下换成另一套", n + 1);
            assert!(app.redraw_pending(), "第 {} 下立即重画", n + 1);
            // 记住了：下次启动读回来是这一套，窗口位置照旧
            assert_eq!(app.cfg.theme, Some(app.theme.dark));
            let saved = config::load(&app.data);
            assert_eq!(saved, app.cfg);
            assert_eq!(want_dark(&saved), app.theme.dark);
        }
    }

    #[test]
    fn while_orca_is_offline_moving_between_rows_does_not_redraw() {
        let (mut app, _cmds, _tx) = test_app();
        app.hwnd = offscreen_window(400, 300);
        // 断开时行不可点、悬停不变样：鼠标在行与行之间移动，画面没有变化，不重画
        app.online = false;
        for id in ["a", "b"] {
            painted(&app);
            app.hover(Some(Hit::Row(open(id))));
            assert!(!app.redraw_pending(), "断开时移到行 {id} 上却重画");
        }
        // 「新建分组」断开时点了没用，也不亮
        painted(&app);
        app.hover(Some(Hit::NewGroup));
        assert!(!app.redraw_pending(), "断开时移到「新建分组」上却重画");
        app.hover(None);
        // 主题、最小化、关闭断开时照样会亮：移上去、移开都重画
        for target in [Some(Hit::Close), None] {
            painted(&app);
            app.hover(target);
            assert!(app.redraw_pending());
        }
        // 连着时移到另一行上要重画
        app.online = true;
        for id in ["a", "b"] {
            painted(&app);
            app.hover(Some(Hit::Row(open(id))));
            assert!(app.redraw_pending(), "连着时移到行 {id} 上没有重画");
        }
    }

    #[test]
    fn a_system_theme_change_is_followed_only_while_no_theme_was_chosen() {
        let (mut app, _cmds, _tx) = test_app();
        app.hwnd = offscreen_window(400, 300);
        let system = sys::system_dark();
        // 没有手动选过：系统的深浅色变了（把现在的主题设成与系统相反来模拟），跟着换并重画
        app.theme = Theme::new(!system);
        painted(&app);
        app.retheme();
        assert_eq!(app.theme.dark, system);
        assert!(app.redraw_pending());
        // 广播连发：该用的和现在一样，什么都不做，不重画
        for _ in 0..3 {
            painted(&app);
            app.retheme();
            assert_eq!(app.theme.dark, system);
            assert!(!app.redraw_pending());
        }
        // 手动选过：系统怎么变都不换
        app.cfg.theme = Some(!system);
        app.theme = Theme::new(!system);
        painted(&app);
        app.retheme();
        assert_eq!(app.theme.dark, !system);
        assert!(!app.redraw_pending());
        // 跟随系统不写设置
        assert!(!app.data.exists());
    }

    #[test]
    fn the_end_of_a_drag_or_resize_remembers_the_display_and_where_on_it_the_window_is() {
        let (mut app, _cmds, _tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        // 一个不显示的窗口，摆在主显示器的工作区里
        let mut wa = RECT::default();
        unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut RECT as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).unwrap();
        }
        let work = (wa.left, wa.top, wa.right, wa.bottom);
        let rect = (work.0 + 100, work.1 + 50, 500, 400);
        app.hwnd = hidden_window(rect);
        app.cfg.theme = Some(false);
        app.save_rect();
        // 记下的是主显示器的设备名，和窗口四条边在它工作区里的比例
        assert_eq!(app.cfg.place.as_ref().map(|p| p.frac), Some(config::to_frac(rect, work)));
        let monitors = sys::monitors();
        let primary = monitors.iter().find(|(_, w)| *w == work).map(|(mon, _)| mon);
        assert_eq!(app.cfg.place.as_ref().map(|p| &p.mon), primary);
        // 写进了设置文件，手动选的主题也还在
        assert_eq!(config::load(&app.data), app.cfg);
        // 下次启动回到同一个矩形
        assert_eq!(start_rect(app.cfg.place.as_ref(), &monitors, work, 1.0), rect);
    }

    /// 把测试的界面状态挂到窗口 `hwnd` 上：重画请求和刷新的节拍都落到它身上
    fn put_on(app: &mut App, hwnd: HWND) {
        app.hwnd = hwnd;
        app.pacer = gfx::Pacer::new(hwnd.0 as usize);
    }

    /// 后台送来一份列表（`rows` 里一个数是一个项目的行数），然后画一帧：内容的高由这一帧量出
    fn show(app: &mut App, tx: &Sender<Msg>, rows: &[usize]) {
        let ids: Vec<Vec<String>> = rows.iter().enumerate().map(|(p, &n)| (0..n).map(|k| format!("wt-{p}-{k}")).collect()).collect();
        let ids: Vec<Vec<&str>> = ids.iter().map(|v| v.iter().map(String::as_str).collect()).collect();
        let projects: Vec<&[&str]> = ids.iter().map(Vec::as_slice).collect();
        tx.send(Msg::Data(snap(&projects))).unwrap();
        app.drain();
        app.paint();
    }

    /// 记录着每一帧时（`app.trace` 有值）到现在画了几帧；没在记录时为 0
    fn frames_drawn(app: &App) -> u32 {
        app.trace.as_ref().map_or(0, |t| t.frames)
    }

    /// 等下一拍送到，像窗口过程那样交给滚动动画走一步，给出这一拍有没有跟上刷新；等不到为空
    fn beat(app: &mut App) -> Option<bool> {
        let refreshed = gfx::next_beat(app.hwnd)?;
        app.tick_scroll(refreshed);
        Some(refreshed)
    }

    /// 当作离上一步过了 `ms` 毫秒、显示器刚刷新了一次，走一步滚动动画
    fn step_after(app: &mut App, ms: f64) {
        app.scroll_at = Some(Instant::now() - std::time::Duration::from_secs_f64(ms / 1e3));
        app.tick_scroll(true);
    }

    /// 等下一拍送到，再当作离上一步过了 `ms` 毫秒、显示器刚刷新，走一步；等不到返回假。
    /// 节拍是真的，每一步走多远不看测试跑得快慢
    fn beat_after(app: &mut App, ms: f64) -> bool {
        let came = gfx::next_beat(app.hwnd).is_some();
        if came {
            step_after(app, ms);
        }
        came
    }

    #[test]
    fn wheel_notches_add_up_to_where_the_list_is_heading_and_stay_inside_the_content() {
        let (mut app, _cmds, _tx) = test_app();
        app.hwnd = hidden_window((0, 0, 400, 600));
        // 内容比列表区（窗口高减去顶栏和底栏）高出 100
        app.content_h = 600.0 - TOPBAR_H - STATUS_H + 100.0;
        // 向下连滚：每格 40 累加在要滚到的位置上，到底就停在底；画面先不动，由滚动动画滚过去
        for want in [40.0, 80.0, 100.0, 100.0] {
            app.wheel(-1.0);
            assert_eq!((app.scroll_to, app.scroll), (want, 0.0));
        }
        // 向上：从要滚到的位置往回算，到顶就停在顶
        app.wheel(1.0);
        assert_eq!(app.scroll_to, 60.0);
        app.wheel(5.0);
        assert_eq!(app.scroll_to, 0.0);
    }

    #[test]
    fn a_list_that_fits_does_not_scroll_and_starts_no_animation() {
        let (mut app, _cmds, _tx) = test_app();
        put_on(&mut app, offscreen_window(400, 300));
        // 窗口高 300，列表区 228；内容只有 100
        app.content_h = 100.0;
        painted(&app);
        app.wheel(-1.0);
        app.wheel(1.0);
        assert_eq!((app.scroll, app.scroll_to, app.scroll_at), (0.0, 0.0, None));
        assert!(gfx::no_beat(app.hwnd), "没在滚却要了节拍");
        assert!(!app.redraw_pending());
    }

    #[test]
    fn the_scroll_animation_takes_a_step_at_each_display_refresh_until_it_arrives_and_then_stops() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 300));
        // 记录着每一帧，好数画了几帧
        app.trace = Some(Trace::new(PathBuf::new()));
        // 6 行，比列表区高出不止一格
        show(&mut app, &tx, &[6]);
        let started = Instant::now();
        app.wheel(-1.0);
        // 每一拍都更靠近目标、不越过它；画面上的位置（整像素，测试窗口不缩放）变了才重画：
        // 没到时请求重画，到位的那一拍当场画完
        let (mut beats, mut all_refreshed) = (0, true);
        while app.scroll != app.scroll_to {
            let (before, drawn) = (app.scroll, frames_drawn(&app));
            painted(&app);
            let refreshed = beat(&mut app).unwrap_or_else(|| panic!("第 {} 拍没来", beats + 1));
            all_refreshed &= refreshed;
            beats += 1;
            let moved = app.scroll.round() != before.round();
            assert!(app.scroll > before && app.scroll <= WHEEL_STEP, "第 {beats} 拍从 {before} 到 {}", app.scroll);
            if app.scroll_at.is_some() {
                assert_eq!((app.redraw_pending(), frames_drawn(&app)), (moved, drawn), "第 {beats} 拍从 {before} 到 {}", app.scroll);
            } else {
                assert_eq!((app.redraw_pending(), frames_drawn(&app)), (false, drawn + moved as u32), "到位的第 {beats} 拍从 {before} 到 {}", app.scroll);
            }
            assert!(refreshed || app.scroll == WHEEL_STEP, "没有刷新可跟的那一拍没有直接到位");
            assert!(beats <= 100, "过了 {beats} 拍还没到");
        }
        // 跟着刷新走时，不早于一次滚动的时长（约 0.12 秒）到位：每一步走多远按经过的时间算，与来了几拍无关。
        // 机器忙时节拍来得晚，到位只会更晚，所以这里不查上限；各种帧长下什么时候到位，由 `at_any_refresh_rate_one_notch_lands_on_the_target_in_about_0_12_seconds` 按给定的帧长核对
        let took = started.elapsed().as_secs_f64();
        assert!(!all_refreshed || took >= theme::SCROLL_SECS as f64 - 0.01, "{beats} 拍、{took:.3} 秒就到了");
        // 到位就停：不再有节拍，也不再重画
        assert_eq!((app.scroll, app.scroll_at), (WHEEL_STEP, None));
        let drawn = frames_drawn(&app);
        assert!(gfx::no_beat(app.hwnd), "到位后还有节拍");
        assert_eq!((app.redraw_pending(), frames_drawn(&app)), (false, drawn));
    }

    #[test]
    fn a_step_that_does_not_move_the_list_by_a_whole_pixel_on_screen_does_not_redraw() {
        let (mut app, _cmds, _tx) = test_app();
        app.hwnd = offscreen_window(400, 300);
        app.content_h = 1000.0;
        // 刚起步的半毫秒只挪了零点几个 DIP：滚动量变了，画面上还在原处，不重画，接着滚
        (app.scroll, app.scroll_to) = (0.0, 10.0);
        painted(&app);
        step_after(&mut app, 0.5);
        assert!(app.scroll > 0.0 && app.scroll < 0.5, "半毫秒挪到 {}", app.scroll);
        assert!(!app.redraw_pending(), "画面没动却重画");
        assert!(app.scroll_at.is_some(), "没到就停了");
        // 下一帧挪过了整像素：重画
        step_after(&mut app, 16.0);
        assert!(app.scroll >= 0.5, "一帧挪到 {}", app.scroll);
        assert!(app.redraw_pending());
        // 最后不足半个 DIP 直接落到目标，画面上还是同一个像素：停下，不重画
        (app.scroll, app.scroll_to) = (20.0, 20.4);
        painted(&app);
        step_after(&mut app, 16.0);
        assert_eq!((app.scroll, app.scroll_at), (20.4, None));
        assert!(!app.redraw_pending(), "画面没动却重画");
    }

    #[test]
    fn at_any_refresh_rate_one_notch_lands_on_the_target_in_about_0_12_seconds() {
        // 144、99、60 Hz 显示器的一帧，和掉帧时的 33 毫秒
        for period in [1000.0 / 144.0, 1000.0 / 99.0, 1000.0 / 60.0, 33.0] {
            let (mut app, _cmds, _tx) = test_app();
            app.hwnd = hidden_window((0, 0, 400, 600));
            app.content_h = 1000.0;
            app.wheel(-1.0);
            let mut took = 0.0;
            while app.scroll_at.is_some() {
                step_after(&mut app, period);
                took += period;
                assert!(took < 300.0, "一帧 {period:.2} 毫秒时过了 {took:.1} 毫秒还没到");
            }
            assert_eq!(app.scroll, WHEEL_STEP);
            assert!((110.0..=120.0 + period).contains(&took), "一帧 {period:.2} 毫秒时 {took:.1} 毫秒到位");
        }
    }

    #[test]
    fn wheeling_during_the_animation_only_moves_the_target_and_asks_for_no_extra_beat() {
        let (mut app, _cmds, _tx) = test_app();
        put_on(&mut app, hidden_window((0, 0, 400, 600)));
        app.content_h = 1000.0;
        app.wheel(-1.0);
        for k in 1..=3 {
            assert!(beat_after(&mut app, 16.0), "第 {k} 拍没来");
        }
        let (scroll, at) = (app.scroll, app.scroll_at);
        assert!(scroll > 0.0 && scroll < WHEEL_STEP, "滚了三拍在 {scroll}");
        // 再滚一格：画面停在原处，动画不从头算，只有目标多了一格
        app.wheel(-1.0);
        assert_eq!((app.scroll, app.scroll_at, app.scroll_to), (scroll, at, 2.0 * WHEEL_STEP));
        // 接着每拍一步滚到新的目标，到了就停；节拍只有一串，到位后不再来
        let mut beats = 0;
        while app.scroll_at.is_some() {
            beats += 1;
            assert!(beat_after(&mut app, 16.0), "改目标后第 {beats} 拍没来");
            assert!(beats <= 20, "过了 {beats} 拍还没到");
        }
        assert_eq!(app.scroll, 2.0 * WHEEL_STEP);
        assert!(gfx::no_beat(app.hwnd), "到位后还有节拍");
    }

    #[test]
    fn when_the_list_gets_shorter_mid_scroll_both_positions_come_back_inside_and_the_next_beat_ends_the_animation() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 300));
        let list_h = 300.0 - TOPBAR_H - STATUS_H;
        // 后台送来一个有 6 行的项目，画一帧
        show(&mut app, &tx, &[6]);
        let bottom = app.content_h - list_h;
        assert!(bottom > 200.0, "6 行时能滚 {bottom}");
        // 一下滚到底，走了两拍，正在半路
        app.wheel(-20.0);
        assert_eq!(app.scroll_to, bottom);
        for k in 1..=2 {
            assert!(beat_after(&mut app, 16.0), "第 {k} 拍没来");
        }
        assert!(app.scroll > 20.0 && app.scroll < bottom, "走了两拍在 {}", app.scroll);
        // 只剩 2 行，内容只比列表区高 20：两个位置都收回到 20
        show(&mut app, &tx, &[2]);
        assert_eq!(app.content_h - list_h, 20.0);
        assert_eq!((app.scroll, app.scroll_to), (20.0, 20.0));
        // 等着的那一拍来了：已经到位，停下，画面没动不重画，之后不再有节拍
        assert!(beat_after(&mut app, 16.0), "等着的那一拍没来");
        assert_eq!((app.scroll, app.scroll_at), (20.0, None));
        assert!(!app.redraw_pending());
        assert!(gfx::no_beat(app.hwnd), "到位后还有节拍");
        // 只剩 1 行，放得下：都回到顶，也不会再滚
        show(&mut app, &tx, &[1]);
        assert_eq!((app.scroll, app.scroll_to, app.scroll_at), (0.0, 0.0, None));
        assert!(gfx::no_beat(app.hwnd));
    }

    #[test]
    fn with_no_display_refresh_to_follow_the_scroll_lands_on_the_target_at_once_and_stops() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 300));
        // 记录着每一帧，好数画了几帧；6 行，比列表区高出不止一格
        app.trace = Some(Trace::new(PathBuf::new()));
        show(&mut app, &tx, &[6]);
        // 正在滚（画面在 10，要到 40），这一拍标明没等到刷新（屏幕关着）：直接到目标，当场画一次，不再要节拍
        (app.scroll, app.scroll_to, app.scroll_at) = (10.0, 40.0, Some(Instant::now()));
        let drawn = frames_drawn(&app);
        app.tick_scroll(false);
        assert_eq!((app.scroll, app.scroll_at), (40.0, None));
        assert_eq!((app.redraw_pending(), frames_drawn(&app)), (false, drawn + 1));
        assert!(gfx::no_beat(app.hwnd), "停下后还有节拍");
    }

    #[test]
    fn a_window_minimized_mid_scroll_still_lands_on_the_target_and_then_wants_no_more_beats() {
        let (mut app, _cmds, _tx) = test_app();
        put_on(&mut app, offscreen_window(400, 300));
        app.content_h = 1000.0;
        app.wheel(-1.0);
        assert!(beat(&mut app).is_some(), "第一拍没来");
        // 最小化时客户区是 0x0，什么都不画；节拍照常来，按经过的时间走完一次滚动就停，不空转
        unsafe {
            SetWindowPos(app.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
        }
        let mut beats = 1;
        while app.scroll_at.is_some() {
            beats += 1;
            assert!(beat(&mut app).is_some(), "第 {beats} 拍没来");
            assert!(beats <= 100, "过了 {beats} 拍还没到");
        }
        assert_eq!(app.scroll, WHEEL_STEP);
        assert!(gfx::no_beat(app.hwnd), "到位后还有节拍");
    }

    #[test]
    fn the_trace_keeps_each_frame_with_its_time_and_the_count_longest_total_and_when_the_list_first_showed() {
        let dir = config::TempDir(config::temp_path());
        std::fs::create_dir_all(&dir.0).unwrap();
        let mut trace = Trace::new(dir.0.join("trace.txt"));
        // 记录开始在 Unix 毫秒 1796000000000 那一刻
        let t0 = Instant::now();
        trace.origin = (t0, 1_796_000_000_000.0);
        let ms = |v: f64| t0 + std::time::Duration::from_secs_f64(v / 1e3);
        trace.frame(ms(0.5), 3.0, 1.0, false);
        trace.frame(ms(16.75), 7.5, 2.5, true);
        trace.frame(ms(26.875), 1.25, 0.5, true);
        trace.write();
        // 先是汇总：重画次数、最长一帧、合计（毫秒）、第一次画出列表的那一帧画完的时刻（Unix 毫秒，16.75 + 7.5 取整）；
        // 再一行一帧：开始的时刻（Unix 毫秒，带小数，量得出帧间隔）、耗时、其中等光栅化的时间
        assert_eq!(
            std::fs::read_to_string(&trace.path).unwrap_or_default(),
            "frames 3\nmax_ms 7.500\ntotal_ms 11.750\nlist_at 1796000000024\n\
             frame 1796000000000.500 3.000 1.000\nframe 1796000000016.750 7.500 2.500\nframe 1796000000026.875 1.250 0.500\n"
        );
        // 一直没有画出列表（比如 Orca 没在运行）：没有那一行
        let mut empty = Trace::new(dir.0.join("empty.txt"));
        empty.origin = (t0, 1_796_000_000_000.0);
        empty.frame(t0, 2.0, 0.5, false);
        empty.write();
        assert_eq!(std::fs::read_to_string(&empty.path).unwrap_or_default(), "frames 1\nmax_ms 2.000\ntotal_ms 2.000\nframe 1796000000000.000 2.000 0.500\n");
    }

    #[test]
    fn the_trace_makes_room_for_its_frames_once_at_the_start_and_past_that_only_counts_them() {
        let mut trace = Trace::new(PathBuf::new());
        let room = trace.each.capacity();
        assert!(room >= TRACE_FRAMES, "一开始就留够 {TRACE_FRAMES} 帧，实际 {room}");
        // 一毫秒一帧
        let t0 = trace.origin.0;
        for k in 0..TRACE_FRAMES + 10 {
            trace.frame(t0 + std::time::Duration::from_millis(k as u64), 1.0, 0.5, true);
        }
        // 记帧时不再要内存；记满之后只算进次数和合计
        assert_eq!(trace.each.capacity(), room);
        assert_eq!(trace.each.len(), TRACE_FRAMES);
        let last = trace.each.last().map_or(0.0, |&(since, ..)| since);
        assert!((last - (TRACE_FRAMES - 1) as f64).abs() < 1e-6, "记下的最后一帧在 {last} 毫秒");
        assert_eq!((trace.frames as usize, trace.total_ms), (TRACE_FRAMES + 10, (TRACE_FRAMES + 10) as f64));
    }

    #[test]
    fn the_list_is_drawn_at_whole_pixels_while_the_scroll_keeps_its_fraction() {
        let (mut app, _cmds, tx) = test_app();
        app.hwnd = hidden_window((0, 0, 400, 300));
        show(&mut app, &tx, &[6]);
        let s = scale(app.hwnd);
        // 滚动动画走到半路：滚动量带着小数，画面按整像素画，可点区域跟着画出来的位置
        (app.scroll, app.scroll_to) = (37.4, 37.4);
        app.paint();
        assert_eq!((app.scroll, app.scroll_to), (37.4, 37.4), "滚动量仍是小数");
        let rows: Vec<&D2D_RECT_F> = app.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).map(|(rc, _)| rc).collect();
        // 第一行被顶栏切开，从第二行起是整行；整行的上沿落在整像素上
        assert!(rows.len() >= 2);
        for rc in &rows[1..] {
            let px = rc.top * s;
            assert!((px - px.round()).abs() < 1e-3, "行的上沿在 {px} 像素");
        }
    }

    #[test]
    fn with_a_trace_each_drawn_frame_is_recorded_and_a_minimized_window_draws_none() {
        let (mut app, _cmds, tx) = test_app();
        app.hwnd = hidden_window((0, 0, 400, 300));
        app.trace = Some(Trace::new(PathBuf::new()));
        let recorded = |app: &App| app.trace.as_ref().map(|t| (t.frames, t.list_at));
        // 第一帧还没有列表
        app.paint();
        assert_eq!(recorded(&app), Some((1, None)));
        // 后台送来内容，这一帧画出了列表
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        // 离记录开始过了多少毫秒
        let since = |app: &App| app.trace.as_ref().map_or(0.0, |t| t.origin.0.elapsed().as_secs_f64() * 1e3);
        let before = since(&app);
        app.paint();
        let after = since(&app);
        // 列表出现的时刻是这一帧画完的时刻
        let Some((2, Some(at))) = recorded(&app) else { panic!("第二帧：{:?}", recorded(&app)) };
        assert!((before..=after).contains(&at), "列表出现在 {at}，应在 {before}..={after}");
        let trace = app.trace.as_ref().unwrap();
        assert!(trace.max_ms > 0.0 && trace.total_ms >= trace.max_ms, "最长 {}，合计 {}", trace.max_ms, trace.total_ms);
        // 每一帧都记下了开始的时刻、耗时和其中等光栅化画完的时间
        assert_eq!(trace.each.len(), 2);
        assert!(trace.each.iter().all(|&(t, ms, raster)| (0.0..=after).contains(&t) && ms > 0.0 && (0.0..=ms).contains(&raster)), "{:?}", trace.each);
        assert!(trace.each[1].0 >= before && trace.each[0].0 <= trace.each[1].0, "{:?}", trace.each);
        // 最小化时客户区是 0x0，什么都没画，不算一帧；列表出现的时刻只记第一次
        unsafe {
            SetWindowPos(app.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
        }
        app.paint();
        assert_eq!(recorded(&app), Some((2, Some(at))));
    }

    thread_local! {
        /// 这个测试线程里要过的改名输入框
        static ASKED: std::cell::RefCell<Vec<input::Request>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// 测试用的「开改名输入框」：不开进程，只记下请求，当作开成了。结果由用例自己经通道送回
    fn fake_ask(req: &input::Request, _done: input::Done) -> bool {
        ASKED.with(|a| a.borrow_mut().push(req.clone()));
        true
    }

    /// 上次取过以来要过的改名输入框
    fn asked() -> Vec<input::Request> {
        ASKED.with(|a| a.take())
    }

    /// 项目 `id` 这一块
    fn project(id: &str) -> Key {
        Key::Project(id.into())
    }

    /// 现在从上往下排着的各块
    fn keys(app: &App) -> Vec<Key> {
        app.blocks.iter().map(Block::key).collect()
    }

    /// 最近一帧里 `want` 的可点区域
    fn rect_of(app: &App, want: &Hit) -> D2D_RECT_F {
        app.hits.iter().find(|(_, hit)| hit == want).map(|(rc, _)| *rc).unwrap_or_else(|| panic!("这一帧里没有 {want:?}"))
    }

    /// 窗口里纵坐标 `y`（DIP）、横坐标在列表中间的一点（像素）
    fn at_y(app: &App, y: f32) -> POINT {
        let s = scale(app.hwnd);
        POINT { x: (200.0 * s).round() as i32, y: (y * s).round() as i32 }
    }

    /// 最近一帧里点下去正好落在 `want` 上的一点（像素）：在它的可点区域中间那条线上从右往左找，避开叠在它上面的按钮
    fn spot(app: &App, want: &Hit) -> POINT {
        let s = scale(app.hwnd);
        let rc = rect_of(app, want);
        let y = (rc.top + rc.bottom) / 2.0;
        let mut x = rc.right - 2.0;
        while x > rc.left + 2.0 {
            let pt = POINT { x: (x * s).round() as i32, y: (y * s).round() as i32 };
            if app.hit_at(pt) == Some(want) {
                return pt;
            }
            x -= 1.0;
        }
        panic!("{want:?} 整个被别的可点区域盖住了");
    }

    /// 当作过渡动画已经走完，画一帧：可点区域都在排好的位置上（实际使用时两下点击之间动画早已走完）
    fn settle(app: &mut App) {
        app.tween = None;
        app.paint();
    }

    /// 在最近一帧里 `hit` 的可点区域上单击；`at` 是抬起的时间
    fn click_on(app: &mut App, hit: &Hit, at: u32) {
        let pt = spot(app, hit);
        click_at(app, pt, at);
    }

    /// 在 `from` 按下左键，经 `via` 各点移到最后一点抬起；`at` 是抬起的时间
    fn drag(app: &mut App, from: POINT, via: &[POINT], at: u32) {
        assert!(app.press(from), "按在 {from:?} 上不是可点区域");
        for &pt in via {
            app.drag_move(pt);
        }
        app.release(*via.last().unwrap_or(&from), at);
    }

    /// 后台送来一份列表，画一帧；用例要写设置时用 `TempDir` 收拾。窗口不显示、够高，项目都放得下
    fn board_app(rows: &[usize]) -> (App, Receiver<Cmd>, Sender<Msg>) {
        let (mut app, cmds, tx) = test_app();
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        show(&mut app, &tx, rows);
        (app, cmds, tx)
    }

    /// 项目 `p` 第 `k` 行的可点区域（各行都只打开工作树）
    fn row_of(app: &App, p: usize, k: usize) -> D2D_RECT_F {
        rect_of(app, &Hit::Row(open(&format!("wt-{p}-{k}"))))
    }

    #[test]
    fn dragging_a_project_head_past_another_moves_it_there_remembers_it_and_slides_into_place() {
        let (mut app, cmds, _tx) = board_app(&[1, 1, 1]);
        let _data = config::TempDir(app.data.clone());
        let from = spot(&app, &Hit::Head(project("p-0")));
        // 落在最后一个项目的下沿附近：放到它后面
        let below = at_y(&app, row_of(&app, 2, 0).bottom - 2.0);
        assert!(app.press(from));
        // 挪动不到 DRAG_START：还不算拖起来
        assert!(!app.drag_move(POINT { x: from.x + 2, y: from.y + 1 }));
        assert!(app.dragging().is_none());
        assert!(app.drag_move(below));
        let shown = app.dragging().expect("拖起来了");
        assert_eq!(shown.target, Some(Target::Root { anchor: project("p-2"), after: true }));
        // 影子跟着鼠标，按住的那一点相对影子不变
        let grab = from.y as f32 / scale(app.hwnd) - rect_of(&app, &Hit::Head(project("p-0"))).top;
        assert!((shown.ghost_top - (below.y as f32 / scale(app.hwnd) - grab)).abs() < 1e-3);
        app.release(below, apart(0));
        assert_eq!(keys(&app), [project("p-1"), project("p-2"), project("p-0")]);
        assert!(app.drag.is_none() && app.tween.is_some(), "放下后滑到新位置");
        // 写进了设置，下次启动还是这个顺序；拖动不算单击，不发跳转
        assert_eq!(config::load(&app.data).deck, app.cfg.deck);
        assert!(jumps_sent(&cmds).is_empty());
    }

    #[test]
    fn dropping_a_project_on_the_middle_of_another_makes_a_group_of_the_two() {
        let (mut app, _cmds, _tx) = board_app(&[1, 1, 1]);
        let _data = config::TempDir(app.data.clone());
        let head = rect_of(&app, &Hit::Head(project("p-1")));
        let middle = at_y(&app, (head.top + row_of(&app, 1, 0).bottom) / 2.0);
        let from = spot(&app, &Hit::Head(project("p-0")));
        drag(&mut app, from, &[middle], apart(0));
        let groups: Vec<&deck::Group> = app.cfg.deck.groups().collect();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].members, ["p-1", "p-0"]);
        assert_eq!(keys(&app), [Key::Group(groups[0].id.clone()), project("p-2")]);
        assert_eq!(config::load(&app.data).deck, app.cfg.deck);
    }

    #[test]
    fn a_drag_put_back_where_it_was_changes_nothing_and_writes_nothing() {
        let (mut app, _cmds, _tx) = board_app(&[1, 1]);
        let from = spot(&app, &Hit::Head(project("p-0")));
        // 拖起来，在自己身上放下
        drag(&mut app, from, &[POINT { x: from.x, y: from.y + 10 }], apart(0));
        assert_eq!(keys(&app), [project("p-0"), project("p-1")]);
        assert!(!app.data.exists(), "没改编排却写了设置");
    }

    #[test]
    fn escape_losing_the_mouse_or_orca_going_away_cancels_a_drag_without_moving_anything() {
        let (mut app, _cmds, tx) = board_app(&[1, 1, 1]);
        let from = spot(&app, &Hit::Head(project("p-0")));
        let below = at_y(&app, row_of(&app, 2, 0).bottom - 2.0);
        // Esc、鼠标被抢走走的是 cancel_drag；Orca 断开经通道送来
        for offline in [false, true] {
            assert!(app.press(from));
            assert!(app.drag_move(below));
            if offline {
                tx.send(Msg::Offline).unwrap();
                app.drain();
            } else {
                app.cancel_drag();
            }
            assert!(app.drag.is_none() && app.dragging().is_none(), "断开 {offline}");
            assert!(app.tween.is_some(), "让出的空隙收回去");
            // 之后抬起不放下，也不算单击
            app.release(below, apart(offline as u32));
            assert_eq!(keys(&app), [project("p-0"), project("p-1"), project("p-2")], "断开 {offline}");
        }
        assert!(!app.data.exists());
    }

    #[test]
    fn while_orca_is_offline_nothing_on_the_board_can_be_dragged_or_rearranged() {
        let (mut app, _cmds, tx) = board_app(&[1, 1]);
        tx.send(Msg::Offline).unwrap();
        app.drain();
        let (head, fold, new_group) = (spot(&app, &Hit::Head(project("p-0"))), spot(&app, &Hit::Fold(project("p-0"))), spot(&app, &Hit::NewGroup));
        let below = at_y(&app, row_of(&app, 1, 0).bottom - 2.0);
        drag(&mut app, head, &[below], apart(0));
        click_at(&mut app, fold, apart(1));
        click_at(&mut app, new_group, apart(2));
        assert_eq!(keys(&app), [project("p-0"), project("p-1")]);
        assert!(app.cfg.deck.folded.is_empty());
        assert!(!app.data.exists());
    }

    #[test]
    fn the_fold_button_folds_and_unfolds_a_project_and_remembers_it() {
        let (mut app, _cmds, _tx) = board_app(&[2, 1]);
        let _data = config::TempDir(app.data.clone());
        let fold = spot(&app, &Hit::Fold(project("p-0")));
        for (n, folded) in [true, false].into_iter().enumerate() {
            click_at(&mut app, fold, apart(n as u32));
            assert_eq!(app.cfg.deck.folded.contains(&"p-0".to_string()), folded, "第 {} 下", n + 1);
            assert!(app.tween.is_some(), "折叠、展开有过渡");
            assert_eq!(config::load(&app.data).deck, app.cfg.deck);
        }
    }

    #[test]
    fn new_group_split_and_move_out_rearrange_the_board_and_say_so_when_nothing_is_left_to_group() {
        let (mut app, _cmds, _tx) = board_app(&[1, 1]);
        let _data = config::TempDir(app.data.clone());
        // 新建分组：第一个项目原地变成只有它的一个分组
        click_on(&mut app, &Hit::NewGroup, apart(0));
        let first = app.cfg.deck.groups().next().map(|g| g.id.clone()).expect("建了分组");
        assert_eq!(keys(&app), [Key::Group(first.clone()), project("p-1")]);
        settle(&mut app);
        // 再建一个就轮到第二个项目；所有项目都在分组里时底栏说明
        click_on(&mut app, &Hit::NewGroup, apart(1));
        assert_eq!(app.cfg.deck.groups().count(), 2);
        settle(&mut app);
        click_on(&mut app, &Hit::NewGroup, apart(2));
        assert_eq!(app.cfg.deck.groups().count(), 2);
        assert!(app.notice.is_some(), "没有可建分组的项目时没有说明");
        // 拆分第一个分组：项目回到原处
        click_on(&mut app, &Hit::Split(first), apart(3));
        assert_eq!(keys(&app)[0], project("p-0"));
        settle(&mut app);
        // 把第二个项目移出它的分组：空了的分组随之去掉
        click_on(&mut app, &Hit::Ungroup("p-1".into()), apart(4));
        assert_eq!(keys(&app), [project("p-0"), project("p-1")]);
        assert_eq!(config::load(&app.data).deck, app.cfg.deck);
    }

    #[test]
    fn a_double_click_on_a_group_name_opens_one_input_box_over_it_and_the_typed_name_is_kept() {
        let (mut app, _cmds, tx) = board_app(&[1, 1]);
        let _data = config::TempDir(app.data.clone());
        click_on(&mut app, &Hit::NewGroup, apart(0));
        settle(&mut app);
        let gid = app.cfg.deck.groups().next().map(|g| g.id.clone()).expect("建了分组");
        let old = app.cfg.deck.groups().next().map(|g| g.name.clone()).unwrap_or_default();
        let name = spot(&app, &Hit::Name(gid.clone()));
        // 单击不改名；双击间隔之内的第二下开输入框，盖在分组名上，里面是原来的名字
        click_at(&mut app, name, apart(1));
        assert!(asked().is_empty());
        click_at(&mut app, name, apart(1) + double_click_ms() / 2);
        let req = asked();
        assert_eq!(req.len(), 1);
        assert_eq!(req[0].text, old);
        let (s, rc) = (scale(app.hwnd), rect_of(&app, &Hit::Name(gid.clone())));
        // 窗口不缩放、贴在屏幕原点：左缘比分组名往左 RENAME_PAD，和分组名垂直居中对齐，右边到「拆分分组」之前
        let split = rect_of(&app, &Hit::Split(gid.clone()));
        let px = |v: f32| (v * s).round() as i32;
        let mid = (rc.top + rc.bottom) / 2.0;
        assert_eq!(req[0].rect, (px(rc.left - RENAME_PAD), px(mid - RENAME_H / 2.0), px(split.left - rc.left), px(RENAME_H)));
        assert!(app.renaming);
        // 输入框开着时再双击：不开第二个
        click_at(&mut app, name, apart(3));
        click_at(&mut app, name, apart(3) + 1);
        assert!(asked().is_empty());
        // 改好了：去掉首尾空白和换行后记下
        tx.send(Msg::Renamed(gid.clone(), Some("  游戏项目\r\n".into()))).unwrap();
        app.drain();
        assert!(!app.renaming);
        assert_eq!(app.cfg.deck.groups().next().map(|g| g.name.as_str()), Some("游戏项目"));
        assert_eq!(config::load(&app.data).deck, app.cfg.deck);
        // 取消（Esc）或改成空的：名字不变；之后又能开输入框
        for text in [None, Some("   ".to_string())] {
            tx.send(Msg::Renamed(gid.clone(), text)).unwrap();
            app.drain();
            assert_eq!(app.cfg.deck.groups().next().map(|g| g.name.as_str()), Some("游戏项目"));
        }
        click_at(&mut app, name, apart(5));
        click_at(&mut app, name, apart(5) + 1);
        assert_eq!(asked().len(), 1);
    }

    #[test]
    fn projects_new_in_orca_join_the_end_of_the_board_and_the_arrangement_is_kept() {
        let (mut app, _cmds, tx) = board_app(&[1, 1]);
        // 用户把第二个项目拖到了最前面
        assert!(app.cfg.deck.move_project("p-1", &Target::Root { anchor: project("p-0"), after: false }));
        app.rebuild();
        // Orca 里多了一个项目：排到最后，原来的顺序不动；收进来不写设置
        show(&mut app, &tx, &[1, 1, 1]);
        assert_eq!(keys(&app), [project("p-1"), project("p-0"), project("p-2")]);
        assert!(!app.data.exists());
    }

    #[test]
    fn near_the_top_or_bottom_of_the_list_a_drag_scrolls_faster_the_closer_it_gets() {
        let area = (44.0, 500.0);
        assert_eq!(edge_speed(200.0, area), 0.0);
        assert_eq!(edge_speed(44.0 + EDGE_ZONE, area), 0.0);
        assert_eq!(edge_speed(44.0 + EDGE_ZONE / 2.0, area), -EDGE_SPEED / 2.0);
        assert_eq!(edge_speed(500.0 - EDGE_ZONE / 4.0, area), EDGE_SPEED * 0.75);
        // 出了列表区按最快算
        assert_eq!(edge_speed(0.0, area), -EDGE_SPEED);
        assert_eq!(edge_speed(900.0, area), EDGE_SPEED);
    }

    #[test]
    fn dragging_at_the_bottom_edge_scrolls_the_list_and_retargets_until_the_end() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, hidden_window((0, 0, 400, 300)));
        show(&mut app, &tx, &[4, 4, 4, 4]);
        let from = spot(&app, &Hit::Head(project("p-0")));
        assert!(app.press(from));
        // 拖到窗口最下面：列表区之外，按最快滚
        assert!(app.drag_move(at_y(&app, 299.0)));
        let target = app.drag.as_ref().and_then(|d| d.target.clone());
        // 当作离上一步过了 0.1 秒
        let mut steps = 0;
        while app.scroll < app.content_h - (300.0 - TOPBAR_H - STATUS_H) {
            if let Some(d) = &mut app.drag {
                d.edge_at = Some(Instant::now() - std::time::Duration::from_millis(100));
            }
            let before = app.scroll;
            app.tick_edge();
            assert!(app.scroll > before, "第 {} 步没滚", steps + 1);
            steps += 1;
            assert!(steps <= 100, "滚了 {steps} 步还没到底");
        }
        assert_eq!(app.scroll, app.scroll_to);
        assert_ne!(app.drag.as_ref().and_then(|d| d.target.clone()), target, "滚动后落点跟着变");
        // 到底就不再要拍
        assert!(app.drag.as_ref().is_some_and(|d| d.edge_at.is_none()));
        app.cancel_drag();
    }

    #[test]
    fn a_wheel_turned_while_dragging_moves_the_drop_point_with_the_list() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, hidden_window((0, 0, 400, 400)));
        show(&mut app, &tx, &[1, 1, 1, 1, 1, 1]);
        let from = spot(&app, &Hit::Head(project("p-0")));
        assert!(app.press(from));
        // 拖到第二个项目的中间，离列表区上下边都远，不会自动滚
        let second = rect_of(&app, &Hit::Head(project("p-1")));
        assert!(app.drag_move(at_y(&app, second.bottom + 20.0)));
        let before = app.drag.as_ref().and_then(|d| d.target.clone());
        assert!(before.is_some());
        // 鼠标不动，滚轮往下滚三格：滚动动画每走一步，落点跟着鼠标下的内容变
        app.wheel(-3.0);
        while app.scroll_at.is_some() {
            step_after(&mut app, 16.0);
        }
        assert!(app.scroll > 0.0);
        let after = app.drag.as_ref().and_then(|d| d.target.clone());
        assert!(after.is_some() && after != before, "滚动前落点 {before:?}，滚动后 {after:?}");
        app.cancel_drag();
    }

    #[test]
    fn a_dragged_project_that_leaves_orca_ends_the_drag_and_one_that_stays_keeps_it() {
        let (mut app, _cmds, tx) = board_app(&[1, 1, 1]);
        // 拖着最后一个项目时 Orca 又送来一份内容：它还在，接着拖
        assert!(app.press(spot(&app, &Hit::Head(project("p-2")))));
        assert!(app.drag_move(at_y(&app, row_of(&app, 0, 0).bottom - 2.0)));
        show(&mut app, &tx, &[1, 1, 1]);
        assert!(app.drag_active());
        // 它从 Orca 消失了：放弃拖动，松手什么都不改
        show(&mut app, &tx, &[1, 1]);
        assert!(app.drag.is_none());
        app.release(at_y(&app, 100.0), apart(0));
        assert!(!app.data.exists(), "放弃了的拖动却改了编排");
        // 按住还没拖起来时它消失：之后移动也不会拖起来
        assert!(app.press(spot(&app, &Hit::Head(project("p-1")))));
        show(&mut app, &tx, &[1]);
        assert!(!app.drag_move(at_y(&app, 300.0)));
        assert!(app.drag.is_none());
    }

    #[test]
    fn while_dragging_a_mouse_move_is_drawn_at_the_next_display_refresh() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 900));
        show(&mut app, &tx, &[1, 1, 1]);
        let from = spot(&app, &Hit::Head(project("p-0")));
        assert!(app.press(from));
        assert!(app.drag_move(POINT { x: from.x, y: from.y + 10 }));
        // 落点没变的移动：不当场重画，要一拍
        painted(&app);
        assert!(app.drag_move(POINT { x: from.x, y: from.y + 12 }));
        assert!(!app.redraw_pending(), "鼠标一动就重画");
        // 那一拍来了才画
        let refreshed = gfx::next_beat(app.hwnd).expect("没要到拍");
        app.beat(refreshed);
        assert!(app.redraw_pending());
        app.cancel_drag();
    }

    #[test]
    fn after_a_transition_ends_nothing_more_is_drawn_and_no_beats_are_asked() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 900));
        show(&mut app, &tx, &[2, 1]);
        let _data = config::TempDir(app.data.clone());
        click_on(&mut app, &Hit::Fold(project("p-0")), apart(0));
        assert!(app.tween.is_some());
        // 每拍画一帧，走完就停
        let mut beats = 0;
        while app.tween.is_some() {
            let refreshed = gfx::next_beat(app.hwnd).unwrap_or_else(|| panic!("第 {} 拍没来", beats + 1));
            app.beat(refreshed);
            beats += 1;
            assert!(beats <= 200, "过了 {beats} 拍动画还没走完");
        }
        // 最后一帧当场画掉：不再等着重画，也不再要拍
        assert!(!app.redraw_pending());
        assert!(gfx::no_beat(app.hwnd), "动画走完还有节拍");
    }

    /// 这个进程已提交的私有内存（字节）：任务管理器里的「提交大小」，量测脚本里的「私有字节」
    fn private_bytes() -> usize {
        // PROCESS_MEMORY_COUNTERS_EX 的布局：`windows` 里这个结构所在的特性没有开，这里自己声明
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_faults: u32,
            peak_working_set: usize,
            working_set: usize,
            peak_paged_pool: usize,
            paged_pool: usize,
            peak_nonpaged_pool: usize,
            nonpaged_pool: usize,
            pagefile: usize,
            peak_pagefile: usize,
            private: usize,
        }
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(process: HANDLE, counters: *mut Counters, cb: u32) -> BOOL;
        }
        let mut c = Counters { cb: size_of::<Counters>() as u32, ..Default::default() };
        let _ = unsafe { K32GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut c, c.cb) };
        c.private
    }

    /// 标明「这是单独开出来跑一个用例的进程」的环境变量
    const ALONE: &str = "DECKLINE_TEST_ALONE";

    /// 在一个单独的进程里只跑用例 `name`（`tests::` 之后的名字），返回它通过没有和它的输出。
    /// 量整个进程内存的用例要这样跑：同一个进程里别的用例同时在画、在要内存，量不准
    fn run_alone(name: &str) -> (bool, String) {
        let exe = std::env::current_exe().expect("找不到用例程序");
        let out = std::process::Command::new(exe).args([&format!("tests::{name}"), "--exact", "--test-threads=1", "--nocapture"]).env(ALONE, "1").output().expect("开不了单独的进程");
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    #[test]
    fn after_the_scroll_stops_the_memory_drawing_took_while_scrolling_is_handed_back() {
        if std::env::var_os(ALONE).is_none() {
            let (passed, output) = run_alone("after_the_scroll_stops_the_memory_drawing_took_while_scrolling_is_handed_back");
            assert!(passed, "{output}");
            return;
        }
        // 默认窗口的大小，23 行分在 6 个项目里，比窗口高
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(580, 1032));
        show(&mut app, &tx, &[4, 4, 4, 4, 4, 3]);
        let before = private_bytes();
        let mb = |b: usize| b as f64 / 1048576.0;
        // 走一步滚动动画，画面动了就画（像收到重画请求的窗口过程那样）。实机上两步之间隔着一次刷新，
        // WARP 早已把上一帧光栅化完；这里也等它画完再走下一步，不让几帧同时压在 WARP 手里
        let step = |app: &mut App| {
            step_after(app, 10.0);
            if app.redraw_pending() {
                app.paint();
                let _ = app.gfx.finish();
            }
        };
        // 像量测脚本那样连续滚 15 秒：显示器 100 Hz，每 4 次刷新（40 毫秒）滚一格，每 20 格换一次方向。
        // 之后不再滚，走到位停下。连着来三回，每回停下以后都不比滚动之前多出 1 MB 以上
        for round in 1..=3 {
            for k in 0..1500 {
                if k % 4 == 0 {
                    app.wheel(if (k / 80) % 2 == 0 { -1.0 } else { 1.0 });
                }
                if app.scroll_at.is_some() {
                    step(&mut app);
                }
            }
            while app.scroll_at.is_some() {
                step(&mut app);
            }
            let after = private_bytes();
            println!("第 {round} 回：滚动之前 {:.2} MB，停下以后 {:.2} MB", mb(before), mb(after));
            assert!(after <= before + 1048576, "第 {round} 回：滚动之前 {:.2} MB，停下以后 {:.2} MB", mb(before), mb(after));
        }
    }
}
