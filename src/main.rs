#![windows_subsystem = "windows"]
//! Deckline：个人桌面应用，竖窗常驻在屏幕右侧。窗口没有系统标题栏，整块都是客户区：
//! 顶栏空白处拖动窗口，四边四角改尺寸，右上角的关闭只把窗口藏到托盘。不占任务栏，入口是托盘图标：左键显示、藏起，
//! 右键菜单里显示或隐藏、开机自启（设置弹层里也有）、退出；藏着时额度、托管、自动取名和打卡照常在后台跑。
//! 中间是 Orca 的项目和工作树列表（滚轮平滑滚动），单击一行就让 Orca 切到那个工作树和终端；底栏显示 Orca 的连接状态和提示。
//! 项目可以按住头栏拖动排序、拖到另一个项目中间聚合成分组、拖进拖出分组；项目和分组都能折叠，分组能拆分、双击名字改名。
//! 这些编排只记在本地设置里，重排、拆分、聚合、折叠都有过渡动画。
//! 列表上方的筛选栏按状态筛（全部、待确认、完成未看、运行中，带计数），搜索框边打边筛。每张卡片里有通用对话栏：
//! 轻量聊天发给项目主工作区里的专用终端，也能开启一个新工作树并交给代理任务（文件夹项目只能聊天）。
//! 行里的「确认」和单击这一行一样，「详情」打开抽屉：看这个工作树的各个代理会话并跳过去，给它起简短名，用哪个编辑器打开或切过去。
//! 行的右端是编辑器控件（`editors`）：开着 VS Code / Cursor 窗口时点它切到最前面那个窗口（还有别的窗口标「+N」），「×」安全关闭；
//! 没开时是默认编辑器的淡图标，点了用它打开这个工作树。项目头、分组头标编辑器窗口数，底栏标总数；筛选栏的「IDE」页签只列开着编辑器的行
//! （临时展开折叠的分组和项目），还能关掉空闲、休眠行的窗口；没加入 Orca 的编辑器窗口列在最下面。Orca 未运行时列表换成本机全部编辑器窗口。
//! 窗口拖到哪、拉多大，下次启动照旧（藏起、退出时也记一次）；按住顶栏拖到显示器上缘松手就吸顶：窗口置顶、收成顶边一条细触发条，
//! 鼠标停上去滑出、离开收回，向下拖离顶边解除，重开照旧吸顶（`dock`）。顶栏的设置弹层里换主题（默认跟随系统深浅色）、
//! 高亮模式（柔和呼吸或静默省电）、界面语言（中文或英文）、自动取名（默认关）和默认编辑器（VS Code 或 Cursor），都记住。
//! 自动取名开着时，代理一轮回复结束，Deckline 用 Claude Code 给附加工作树取简短名，也写到 Orca 卡片的标题上（`naming`）；手动改的名字锁定。
//! 顶栏「清理」只读地检查各附加工作树，请 Claude Code 写一份清理建议报告存到数据目录的 reports 下，底栏给出路径，点了用默认程序打开（`cleanup`）。
//! 托管：任何终端里的 `deckline` 命令（`src/bin/deckline-cli.rs`）经本机命名管道（`pipe`）请 Deckline 给工作树取名、隐藏、显示、
//! 休眠、删除（先进 24 小时回收站）；顶栏「托管」抽屉里开闲置自动休眠、已合并自动隐藏，看最近操作并撤销。
//! 隐藏的行默认不在列表里，底栏的「显示隐藏」把它们淡着显示出来；底栏右端还有 Deckline 自己的内存占用。
//! 额度和用量（`meter`）：顶栏下的微条显示 Claude 和反重力的 5 小时、周额度和 VPS 定时唤醒，点进「用量」页看 Token 热力图、项目消耗、
//! 各账号额度（点其他本机账号切换过去）和后台服务；没配对 VPS 时本机空闲自动打卡。第一次启动时搬来 ClaudeTile 的数据和设置（`migrate`）。

mod accounts;
mod agy;
mod board;
mod claude;
mod clock;
mod cleanup;
mod compose;
mod config;
mod deck;
mod dock;
mod editors;
mod gfx;
mod input;
mod json;
mod link;
mod manage;
mod meter;
mod migrate;
mod model;
mod naming;
mod orca;
mod pair;
mod pipe;
mod quota;
mod sync;
mod sys;
mod theme;
mod tokens;
mod view;
mod waker;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFY_ICON_MESSAGE, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use board::{Block, Span};
use compose::{Draft, Outcome};
use config::{Config, Place, WorkArea, tr};
use deck::{Deck, Key, Target};
use manage::{Act, By, Command, New, Plan, Quick, Request};
use model::{Card, Counts, Filter, Jump, RowState, Scope, Snapshot};
use sync::{Cmd, Msg, Tend, Unremoved, WM_APP_WAKE, Work};
use theme::{
    BAND_TOP, DRAG_START, DRAWER_SECS, EDGE_SPEED, EDGE_ZONE, LOCATE_SECS, MAKE_WAY_SECS, MOVE_SECS, NAME_BOX_H, POP_GAP, RENAME_H, RENAME_PAD, ROW_BTN_PAD_X, ROW_H, SEARCH_PAD_X,
    SIZE_GROUP, SIZE_INFO, SIZE_SOFT, STATUS_H, TOOLBAR_H, TOOLBAR_WRAP_H, TOPBAR_H, Theme, WHEEL_STEP,
};
use view::{BinLine, Dragging, Drawer, Flash, FlashKind, Fonts, Hit, LogLine, Manage, Opt, Pop, Scene};

/// 窗口类名；再次启动时按它找到已开的窗口
const CLASS: PCWSTR = w!("DecklineMain");
/// 窗口样式：WS_POPUP + WS_THICKFRAME 没有系统标题栏但能拖边缘缩放；WS_SYSMENU 让 Alt+F4 送来关闭（藏到托盘）。
/// 没有 WS_MINIMIZEBOX、WS_MAXIMIZEBOX：不占任务栏的窗口最小化后会缩成屏幕左下角一截小标题栏，所以不能最小化，也不能最大化
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_THICKFRAME.0 | WS_SYSMENU.0);
/// 四边四角可拖动改尺寸的宽度（DIP）
const EDGE: f32 = 6.0;
/// 首次启动的窗口宽（DIP）
const DEFAULT_W: f32 = 580.0;
/// 最窄宽度（DIP）
const MIN_W: f32 = 300.0;
/// 最矮高度（DIP）：放得下顶栏、额度微条、筛选栏（按窄窗口里搜索框折到第二行算）、底栏和一行（再矮底栏就会盖到顶栏的按钮上），
/// 也放得下整个设置弹层，弹层下面和上面一样留一道缝
const MIN_H: f32 = (BAND_TOP + TOOLBAR_H + TOOLBAR_WRAP_H + STATUS_H + ROW_H).max(view::POP_BOTTOM + POP_GAP);
/// 每分钟刷新相对时间、跑一遍托管策略、更新底栏占用的定时器编号和间隔（毫秒）
const MINUTE_TIMER: usize = 1;
const MINUTE_MS: u32 = 60_000;
/// 已合并分支自动隐藏多久查一次（要 Orca 每个工作树跑一次 Git）
const SCAN_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// 托管抽屉里最多列出多少条最近操作（放不下的不排）
const LOG_SHOWN: usize = 40;
/// 鼠标离开窗口客户区的消息（申请跟踪后才会收到）
const WM_MOUSELEAVE: u32 = 0x02A3;
/// 点了底栏的清理报告路径：窗口过程放开界面状态后再用默认程序打开它（打开时系统可能把消息同步送回本窗口）
const WM_APP_OPEN: u32 = WM_APP + 3;
/// 吸顶的窗口要改高（滑出前长到展开时的高、收起后缩成触发条）：窗口过程放开界面状态后再做（改尺寸时系统会把消息同步送回本窗口）
const WM_APP_DOCK: u32 = WM_APP + 4;
/// 吸顶着：鼠标停在触发条上等着滑出的定时器，和展开后鼠标不在窗口客户区里时、每隔一会儿看它是不是离开了的定时器（编号、间隔毫秒）
const HOVER_TIMER: usize = 2;
const LEAVE_TIMER: usize = 3;
const LEAVE_POLL_MS: u32 = 100;
/// 窗口事件来了之后过多久重扫编辑器窗口（编号、毫秒）：一串事件（开窗口时连着几个）只扫一次
const SCAN_TIMER: usize = 4;
const SCAN_DELAY_MS: u32 = 60;
/// 底部块里有本地目录的编辑器窗口时，每隔多久重扫一次（编号、毫秒）：在终端里切分支没有窗口事件，靠它跟上块里显示的分支
const POLL_TIMER: usize = 5;
const POLL_MS: u32 = 2000;
/// 窗口事件：投递给窗口过程，由它判断要不要重扫编辑器窗口（wParam 是事件，lParam 是窗口）
const WM_APP_EDITOR: u32 = WM_APP + 5;
/// 把一个编辑器窗口切到前台（wParam 是窗口）：切前台会把失活消息同步送回本窗口，不能借着界面状态做
const WM_APP_RAISE: u32 = WM_APP + 6;
/// 托盘图标上的鼠标消息（lParam 的低位是哪种消息）
const WM_APP_TRAY: u32 = WM_APP + 7;
/// 再次启动的 Deckline 请已开着的这个显示并置前（窗口可能藏在托盘里）
const WM_APP_SHOW: u32 = WM_APP + 8;
/// 托盘右键菜单各项的编号
const MENU_SHOW: usize = 1;
const MENU_AUTOSTART: usize = 2;
const MENU_QUIT: usize = 3;
const MENU_LOCK: usize = 4;
/// 外部要它退出（量测脚本）：和托盘菜单的「退出」一样
const WM_APP_QUIT: u32 = WM_APP + 9;
/// 点了顶栏的锁：窗口过程放开界面状态后再锁定、解除贴合 Orca（解除吸顶、挪窗口会把消息同步送回本窗口）
const WM_APP_LOCK: u32 = WM_APP + 10;
/// 贴合着 Orca 时 Deckline 换了缩放比例（宽跟着变了）：放开这一次摆放之后再按新的宽重新摆好（WM_APP + 11 是 `pair::WM_APP_ORCA`）
const WM_APP_SETTLE: u32 = WM_APP + 12;
/// 托盘图标放不上时（开机自启时通知区域可能还没准备好）隔一会儿再放的定时器（编号、间隔毫秒）
const TRAY_TIMER: usize = 6;
const TRAY_RETRY_MS: u32 = 2000;
/// 资源管理器重启后广播的消息编号（启动时向系统要）：收到时重新放托盘图标
static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 窗口该用的样式：吸顶着时去掉拖边缘缩放（吸顶着本来就不能改尺寸）。带着它时系统不让窗口比缩放边框还矮（100% 缩放下 14 像素），
/// 收不成触发条，多出来的看不见的一截还会挡住下面窗口的点击；去掉也让系统不对吸顶的窗口做贴靠。
/// `current` 是窗口现在的样式（可见与否等别的位照留）
fn style(current: WINDOW_STYLE, docked: bool) -> WINDOW_STYLE {
    if docked { WINDOW_STYLE(current.0 & !WS_THICKFRAME.0) } else { WINDOW_STYLE(current.0 | WS_THICKFRAME.0) }
}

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
    /// 改名（分组名、简短名）的输入框开着
    renaming: bool,
    /// 怎么开改名的输入框：正式运行是 `input::ask`（另起一个进程），测试里换成只记下请求的
    ask: fn(&input::Request, input::Done) -> bool,
    /// 怎么开边打边送的搜索框：正式运行是 `input::ask_live`，测试里换成只记下请求的
    ask_live: fn(&input::Request, input::Typed, input::Closed) -> bool,
    /// 怎么开通用对话栏的输入区：正式运行是 `compose::ask`，测试里换成只记下请求的
    ask_compose: fn(&compose::Request, compose::Done) -> bool,
    /// 往界面送结果的通道的另一头：输入框、输入区的结果从这里送回
    tx: Sender<Msg>,
    /// 列表的筛选和搜索（不存进设置）；筛选栏上的计数（全部卡片的，不随筛选变）
    filter: Filter,
    counts: Counts,
    /// 项目态势条上的芯片（按全部卡片，不随筛选变）
    radar: Vec<board::RadarChip>,
    /// 最近一帧里列表区的上沿：工作台上随态势条的高变，「用量」页在顶栏下面
    list_top: f32,
    /// 刚由芯片定位到的项目和定位的时刻：外面描一圈强调色，`LOCATE_SECS` 后去掉
    locate: Option<(String, Instant)>,
    /// 搜索框开着
    searching: bool,
    /// 开着的弹层（设置、窄窗口顶栏「⋯」的小菜单）
    pop: Option<Pop>,
    /// 抽屉开着：哪一种（详情抽屉带着工作树编号），和开始滑出的时刻
    drawer: Option<(Panel, Instant)>,
    /// 抽屉还在滑出：每次显示器刷新画一帧，滑到头为止
    drawer_moving: bool,
    /// 开着输入区的项目
    composing: Option<String>,
    /// 各项目输入区里没发出去的内容（不存进设置）
    drafts: HashMap<String, Draft>,
    /// 发话、开启工作树还没有结果的项目：结果回来之前这个项目的输入区不再打开
    sending: Vec<String>,
    /// Orca 在线与否（一启动先当作在线，第一次同步失败时后台会通知）
    online: bool,
    /// 已请后台跳转、结果还没回来；这期间单击行不再发请求
    jumping: bool,
    /// 上一下单击点在哪一行或哪个分组名上，它的时间（窗口消息的毫秒数）和位置（客户区像素），用来认出双击的第二下；上一下点在别处时为空
    last_click: Option<(Clicked, u32, POINT)>,
    /// 底栏提示，留到下一次单击（窗口内任何位置）或 Orca 断开；没有提示时为空
    notice: Option<String>,
    /// 画面现在的滚动量和要滚到的位置（DIP）
    scroll: f32,
    scroll_to: f32,
    /// 在不在滚只看它：在滚时是滚动动画上一步的时刻，这时正好有一拍要着、还没到；没在滚时为空，上面两个位置相等。
    /// 只有 `scroll_toward`（滚轮、芯片定位）让它有值（开始滚），只有 `tick_scroll` 让它变空（停下）
    scroll_at: Option<Instant>,
    /// 正按住滚动条的滑块拖：按下时鼠标离滑块上沿多远（DIP）；没在拖时为空
    thumb_grab: Option<f32>,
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
    /// 托管的审计日志（存在数据目录下的 audit.txt）
    log: manage::Log,
    /// 底栏「显示隐藏」开着（不存进设置）
    show_hidden: bool,
    /// Orca 里还在的工作树有几个是隐藏的（底栏「显示隐藏的 N」）
    hidden: usize,
    /// 等着回复的 `deckline` 命令：凭号码找回把回复交回管道线程的通道
    tickets: HashMap<u64, Sender<String>>,
    next_ticket: u64,
    /// 托管交给后台、还没有结果的工作树（休眠、查工作区、删除）：结果回来之前不再对它做别的
    tending: Vec<String>,
    /// 在等 Orca 查已合并；上次去查的时刻（还没查过为空）
    scanning: bool,
    scanned: Option<Instant>,
    /// 休眠过（成功、失败都算）的工作树和当时的最近活动时间，每个工作树只留最近一次：活动变了才再自动休眠它（见 `manage::idle`）
    tried: Vec<(String, i64)>,
    /// 上一次每分钟检查时，设置里记着、Orca 里已经没有了的工作树（见 `forget_gone`）
    gone_before: Vec<String>,
    /// 正在播的一闪而过的效果：工作树编号（第二项为真时是项目编号，效果在它的通用对话栏上）、种类、开始的时刻；每行只留最近一个
    flashes: Vec<(String, bool, FlashKind, Instant)>,
    /// 底栏右端的占用（每分钟更新）
    usage: String,
    /// 自动取名：记下的首轮提问、在取的这一批、没取成的
    namer: naming::Namer,
    /// 清理检查交给了后台、还没有结果
    cleaning: bool,
    /// 本机有没有 Claude Code：正式运行是去找它，测试里换成固定的回答
    has_claude: fn() -> bool,
    /// 「清理」旁边的提示（找不到 Claude Code），留到下一次单击
    top_hint: Option<&'static str>,
    /// 最近生成的清理报告和底栏显示的路径（在 %APPDATA% 下的写短），点了打开（打开后不再显示）
    report: Option<(PathBuf, String)>,
    /// 吸顶着：贴在哪、展开到哪；没吸顶时为空
    dock: Option<dock::Dock>,
    /// 吸顶的窗口等着改高（见 `WM_APP_DOCK`）：真是滑出前长高，假是收起后缩成触发条
    dock_grow: Option<bool>,
    /// 正在拖动或缩放窗口（在系统的移动循环里）：开始时的窗口矩形，这次是不是在缩放，和右缘最远能到哪（见 WM_SIZING，
    /// 没贴合 Orca 时不限）；不在时为空
    moving: Option<(RECT, bool, i32)>,
    /// 吸顶展开着、鼠标离开窗口的时刻；鼠标在窗口里，或有弹层、抽屉、输入框开着时为空
    outside_since: Option<Instant>,
    /// 鼠标停在触发条上、等着滑出的定时器开着；看鼠标是否离开了窗口的定时器开着
    hover_wait: bool,
    leave_wait: bool,
    /// 申请过跟踪鼠标离开非客户区（吸顶展开着时顶栏的拖动区），还没离开
    nc_tracking: bool,
    /// 扫描本机编辑器窗口的（记着扫过的进程、目录和分支位置）；最近一次扫到的编辑器窗口（z 序从前到后）
    scanner: editors::Scanner,
    wins: Vec<editors::Win>,
    /// 不属于任何工作树行的编辑器窗口（见 `place_cards`）；其中照筛选显示在列表底部块里的（见 `rebuild`）
    others: Vec<editors::Win>,
    listed: Vec<editors::Win>,
    /// 窗口事件来了、等着重扫的定时器开着（一串事件只扫一次）
    scan_due: bool,
    /// 怎么扫编辑器窗口：正式运行是 `Scanner::scan`，测试里换成一个窗口都没有
    scan: fn(&mut editors::Scanner, &HashMap<String, PathBuf>) -> Vec<editors::Win>,
    /// 「IDE」页签下「关掉空闲窗」能关几个（见 `rebuild`）
    idle: usize,
    /// 额度、唤醒和 Token 用量（见 `meter`）
    meter: meter::Meter,
    /// 现在是哪一页；热力图的视角和选中的那天（按周时是那周的周一，为空是今天或本周），都不存进设置
    page: view::Page,
    mix: tokens::Mix,
    sel: Option<i32>,
    /// 在「用量」页时，工作台停在的滚动位置：回工作台时滚回这里
    parked: f32,
    /// 开机自启开着没有：启动时、打开设置弹层和托盘菜单时从注册表读，开关后再读一次
    autostart: bool,
    /// 托盘图标刚收到双击：紧跟着的那次左键抬起不再切换
    tray_dbl: bool,
    /// 窗口显示着（没藏在托盘里）：启动显示后置真，之后由系统显示、藏起窗口时告诉；藏着时不画
    shown: bool,
    /// 锁定贴合时盯着的 Orca（见 `pair::Pair`）：锁定着、Orca 在线（或一时没回话、主窗口还在）时才有
    pair: Option<pair::Pair>,
    /// 窗口是跟着 Orca（最小化、藏起）藏起来的，Orca 回来时跟着出来；藏到托盘的不算
    tucked: bool,
}

/// 窗口要挪到的地方（左、上、宽、高，像素）、是不是吸顶（吸顶的置顶、不能拖边缘缩放），挪好之后接着做什么；在窗口过程里、放开界面状态之后挪
struct Placement {
    rect: (i32, i32, i32, i32),
    docked: bool,
    then: Then,
}

/// 挪好窗口之后接着做的
enum Then {
    /// 刚吸顶：记下来，向上收起
    Collapse,
    /// 刚解除吸顶：窗口留在放下的地方，记成普通时的位置
    Undocked,
}

/// 按 `p` 挪窗口，换样式、改置顶（不抢激活）
fn place(hwnd: HWND, p: &Placement) {
    let (x, y, w, h) = p.rect;
    unsafe {
        let current = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style(current, p.docked).0 as isize);
        let _ = SetWindowPos(hwnd, Some(if p.docked { HWND_TOPMOST } else { HWND_NOTOPMOST }), x, y, w, h, SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
}

/// 下面几个都会把消息同步送回本窗口（失活、激活、显示、挪动），在窗口过程里、放开界面状态之后调。
/// 藏起窗口：先记下位置；藏着时不画，丢掉交换链和动效图层、交回绘制攒下的缓冲，显示出来时重建
unsafe fn conceal(hwnd: HWND) {
    app().save_rect();
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    let a = app();
    (a.surf, a.motion) = (None, None);
    a.gfx.trim();
}

/// 藏到托盘（顶栏的 ×、Alt+F4、托盘）：贴合着 Orca 时 Orca 向左吃进 Deckline 的位置（见 `pair::cover`）
unsafe fn hide(hwnd: HWND) {
    let deck = sys::window_rect(hwnd);
    app().tucked = false;
    unsafe { conceal(hwnd) };
    let a = app();
    if let Some(p) = &mut a.pair
        && let Some(orca) = p.win()
    {
        p.covered = unsafe { !IsIconic(orca).as_bool() && !IsZoomed(orca).as_bool() };
        if p.covered {
            let to = pair::cover(p.heading(orca), deck);
            p.send(orca, to);
        }
    }
}

/// 显示并切到前台（吸顶收起着的随激活滑出）。贴合着 Orca 时当作跟着 Orca 回来：两窗摆好再显示（见 `settle`）；
/// Orca 最小化着就还原它、切到前台，Deckline 等它还原好了跟着出来
unsafe fn show(hwnd: HWND) {
    let a = app();
    if let Some(orca) = a.pair.as_ref().and_then(|p| p.win()) {
        a.tucked = true;
        if unsafe { IsIconic(orca).as_bool() } {
            sys::raise(orca);
            return;
        }
        unsafe { settle(hwnd) };
        app().tucked = false;
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    sys::raise(hwnd);
}

/// 贴合着 Orca、它的主窗口在：把两窗摆好。Orca 最小化或藏起来了，Deckline 跟着藏起；回来了跟着出来（不抢激活，紧挨在 Orca 后面），
/// 藏到托盘时 Orca 吃进了它的位置的，Orca 让回去（见 `pair::back`）。
/// Orca 最大化着先解除，等它还原好了铺满剩下的工作区；Orca 正被拖动、缩放时只让 Deckline 跟着（拖的是两窗的分界就改 Deckline 的宽，见 `pair::trail`）；
/// 别的时候 Orca 放不下 Deckline 就挪、收窄它（见 `pair::fit`），Deckline 贴到它左边、上下和它一样。
/// Deckline 藏在托盘里，或自己正被拖动、缩放（这时它带着 Orca 走，见 WM_WINDOWPOSCHANGED）时什么都不做
unsafe fn settle(hwnd: HWND) {
    let a = app();
    if a.moving.is_some() || !(a.shown || a.tucked) {
        return;
    }
    let Some(p) = &mut a.pair else { return };
    let Some(orca) = p.win() else { return };
    unsafe {
        if IsIconic(orca).as_bool() || !IsWindowVisible(orca).as_bool() {
            if a.shown {
                a.tucked = true;
                conceal(hwnd);
            }
            return;
        }
        if IsZoomed(orca).as_bool() {
            if !std::mem::replace(&mut p.fill, true) {
                let _ = ShowWindowAsync(orca, SW_RESTORE);
            }
            return;
        }
    }
    let now = sys::window_rect(hwnd);
    let w = now.2 - now.0;
    let mut at = p.heading(orca);
    if a.tucked && std::mem::take(&mut p.covered) {
        at = pair::back(at, now);
    }
    let (to, deck) = match p.moving {
        Some(from) => (at, pair::trail(now, from, at, min_size(scale(hwnd)).0)),
        None => {
            let (_, work) = sys::monitor_of(&RECT { left: at.0, top: at.1, right: at.2, bottom: at.3 });
            let to = pair::fit(if std::mem::take(&mut p.fill) { work } else { at }, work, w);
            (to, pair::beside(to, w))
        }
    };
    p.send(orca, to);
    let back = std::mem::take(&mut a.tucked);
    if deck != now {
        sys::put(hwnd, deck, true);
    }
    if back {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        sys::behind(hwnd, orca, true);
    }
}

/// 锁定着、Orca 在线、盯着的主窗口不在（还没盯，或主窗口没了）时：从 Orca 的运行时文件读进程号，
/// 没在盯这个进程（还没盯，或盯着的是退出了的旧 Orca）就换盯它（见 `pair::Pair::new`），主窗口在就贴过去
unsafe fn track_orca(hwnd: HWND) {
    let a = app();
    let watching = a.pair.as_ref().and_then(|p| p.win()).is_some_and(|w| unsafe { IsWindow(Some(w)).as_bool() });
    if a.cfg.unlocked || !a.online || watching {
        return;
    }
    let Some(rt) = orca::locate() else { return };
    let pid = orca::Call::pid(&rt);
    if a.pair.as_ref().is_some_and(|p| p.pid() == pid) {
        return;
    }
    // 先摘掉旧的：丢掉时清空回调里盯着的主窗口，后丢会清掉新盯上的
    a.pair = None;
    a.pair = Some(pair::Pair::new(pid, hwnd));
    unsafe { settle(hwnd) };
}

/// 跟着 Orca 藏起的显示出来（不抢激活）：Orca 没了，或不再盯着它时
unsafe fn untuck(hwnd: HWND) {
    if std::mem::take(&mut app().tucked) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

/// 锁定、解除贴合 Orca（顶栏的锁、托盘菜单），记进设置。锁定时吸顶着的先解除吸顶（回到展开时的样子），再盯上 Orca、贴过去；
/// 解除时不再盯着 Orca，两窗留在原地
unsafe fn lock(hwnd: HWND, on: bool) {
    let a = app();
    a.cfg.unlocked = !on;
    config::save(&a.data, &a.cfg);
    a.invalidate();
    if !on {
        a.pair = None;
        unsafe { untuck(hwnd) };
        return;
    }
    if let Some(rect) = a.dock.as_ref().map(|d| d.full_rect()) {
        let p = a.undock(rect);
        place(hwnd, &p);
        app().placed(p.then);
    }
    unsafe { track_orca(hwnd) };
}

/// Orca 主窗口的窗口事件（见 `pair`）。主窗口还没找到时，出来的是它就盯上、贴过去；它没了就不再贴（跟着它藏起的显示出来）。
/// 它被拖动、缩放时 Deckline 只跟着，松手后再把两窗摆好；它到了前台，Deckline 跟上来、紧挨在它后面（不抢键盘焦点；藏在托盘里的不跟）；
/// 挪了（不是请它挪的）、最小化、还原、藏起、显示都把两窗重新摆好（见 `settle`）。换过主窗口之前投递来的、别的窗口的事件不理
unsafe fn orca_event(hwnd: HWND, ev: u32, w: HWND) {
    let a = app();
    let Some(p) = &mut a.pair else { return };
    let Some(orca) = p.win() else {
        if p.adopt(w) {
            unsafe { settle(hwnd) };
        }
        return;
    };
    if w != orca {
        return;
    }
    match ev {
        EVENT_OBJECT_DESTROY => {
            p.set_win(None);
            unsafe { untuck(hwnd) };
        }
        EVENT_SYSTEM_MOVESIZESTART => p.dragging(true),
        EVENT_SYSTEM_MOVESIZEEND => {
            p.dragging(false);
            unsafe { settle(hwnd) };
        }
        EVENT_SYSTEM_FOREGROUND => {
            if a.shown {
                sys::behind(hwnd, orca, true);
            }
        }
        EVENT_OBJECT_LOCATIONCHANGE if p.ours(sys::visible(orca)) => {}
        _ => unsafe { settle(hwnd) },
    }
}

/// 托盘左键和菜单里的「显示 / 隐藏」：看得见时藏到托盘，藏着（吸顶收成细条也算）时显示并置前
unsafe fn toggle(hwnd: HWND) {
    if app().visible() {
        unsafe { hide(hwnd) }
    } else {
        unsafe { show(hwnd) }
    }
}

/// 放上托盘图标；放不上就每隔一会儿再试（见 TRAY_TIMER）
unsafe fn put_tray(hwnd: HWND) {
    unsafe {
        if !tray(hwnd, NIM_ADD) {
            SetTimer(Some(hwnd), TRAY_TIMER, TRAY_RETRY_MS, None);
        }
    }
}

/// 放上、改、拿掉托盘图标，成了返回真：应用图标的小尺寸，提示是应用名。从资源里共享载入的图标不用自己释放
unsafe fn tray(hwnd: HWND, msg: NOTIFY_ICON_MESSAGE) -> bool {
    unsafe {
        let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem());
        let module = GetModuleHandleW(None).ok().map(HINSTANCE::from);
        let icon = LoadImageW(module, PCWSTR(1 as _), IMAGE_ICON, size, size, LR_SHARED).map(|h| HICON(h.0)).unwrap_or_default();
        let mut nid = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_APP_TRAY, hIcon: icon, ..Default::default() };
        for (dst, src) in nid.szTip.iter_mut().zip("Deckline".encode_utf16()) {
            *dst = src;
        }
        Shell_NotifyIconW(msg, &nid).as_bool()
    }
}

/// 托盘右键菜单：显示或隐藏、锁定贴合 Orca 和开机自启（打勾）、退出，按 Deckline 的主题用深浅色。菜单挂在一个不显示的小窗口上：
/// 弹出前菜单的主人要拿到前台，点到菜单外菜单才会收起；主人是本窗口的话，它会被提到最前、吸顶收起的会滑出来。菜单开着时消息照转
unsafe fn tray_menu(hwnd: HWND) {
    unsafe {
        let a = app();
        a.autostart = sys::autostart();
        let (visible, locked, auto, dark) = (a.visible(), !a.cfg.unlocked, a.autostart, a.theme.dark);
        let Ok(menu) = CreatePopupMenu() else { return };
        let item = |flags: MENU_ITEM_FLAGS, id: usize, text: &str| AppendMenuW(menu, flags, id, &HSTRING::from(text));
        let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = item(MF_STRING, MENU_SHOW, if visible { tr("隐藏", "Hide") } else { tr("显示", "Show") });
        let _ = item(check(locked), MENU_LOCK, tr("锁定贴合 Orca", "Lock to Orca"));
        let _ = item(check(auto), MENU_AUTOSTART, tr("开机自启", "Start at sign-in"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = item(MF_STRING, MENU_QUIT, tr("退出", "Quit"));
        sys::menu_theme(dark);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut picked = 0;
        if let Ok(owner) = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, None, None) {
            let _ = SetForegroundWindow(owner);
            picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, owner, None).0 as usize;
            let _ = DestroyWindow(owner);
        }
        let _ = DestroyMenu(menu);
        match picked {
            MENU_SHOW => toggle(hwnd),
            MENU_LOCK => lock(hwnd, !locked),
            MENU_AUTOSTART => app().toggle(Opt::AutoStart),
            // 真正退出：销毁窗口 → 退出消息循环（位置在 WM_DESTROY 里记）
            MENU_QUIT => {
                let _ = DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

/// 双击要认的单击对象：一行（按工作树编号认）、一个项目的通用对话栏（按项目编号认）、一个分组名（按分组编号认），
/// 或打开、关上了详情抽屉的那一下（画面换了：双击的第二下落在换过的画面上，不算）
#[derive(Clone, Debug, PartialEq)]
enum Clicked {
    Row(String),
    Bar(String),
    Name(String),
    Overlay,
}

/// 从右边滑出的抽屉：一个工作树的详情（按工作树编号），或托管
#[derive(Clone, Debug, PartialEq)]
enum Panel {
    Detail(String),
    Manage,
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

/// 「清理」旁边的提示：本机找不到 Claude Code
fn no_claude() -> &'static str {
    tr("没找到 Claude Code", "Claude Code not found")
}

/// 托管的活交不出去时的说法：后台线程已经不在了
fn worker_gone() -> &'static str {
    tr("Deckline 的后台线程不在了", "Deckline's worker is gone")
}

/// 状态刚变的行该播的效果：变成待确认的播到达（`Confirm`），一轮刚结束、变成完成未看的播到达（`Done`），
/// 完成未看被看过（变成空闲或休眠）的播淡出（`Read`）。只比两次都在的行和通用对话栏；返回编号、是不是通用对话栏、种类
fn arrivals(old: &[Card], new: &[Card]) -> Vec<(String, bool, FlashKind)> {
    let kind = |was: RowState, now: RowState| match (was, now) {
        (w, RowState::Confirm) if w != RowState::Confirm => Some(FlashKind::Confirm),
        (w, RowState::Unseen) if w != RowState::Unseen => Some(FlashKind::Done),
        (RowState::Unseen, RowState::Idle | RowState::Asleep) => Some(FlashKind::Read),
        _ => None,
    };
    let mut out = Vec::new();
    for c in new {
        let Some(o) = old.iter().find(|o| o.id == c.id) else { continue };
        if let (Some(was), Some(now)) = (&o.bar, &c.bar)
            && let Some(k) = kind(was.state, now.state)
        {
            out.push((c.id.clone(), true, k));
        }
        for r in &c.rows {
            if let Some(w) = o.rows.iter().find(|w| w.id == r.id)
                && let Some(k) = kind(w.state, r.state)
            {
                out.push((r.id.clone(), false, k));
            }
        }
    }
    out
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

/// 底栏里显示的报告路径：在 %APPDATA% 下的写成 `%APPDATA%\…`，短一些
fn shown_path(path: &std::path::Path) -> String {
    let full = path.to_string_lossy().into_owned();
    let appdata = std::env::var("APPDATA").unwrap_or_default();
    match (full.get(..appdata.len()), full.get(appdata.len()..)) {
        (Some(head), Some(rest)) if !appdata.is_empty() && head.eq_ignore_ascii_case(&appdata) && rest.starts_with('\\') => format!("%APPDATA%{rest}"),
        _ => full,
    }
}

/// 颜色写成 0xRRGGBB（不透明度不算）
fn rgb(c: D2D1_COLOR_F) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
}

impl App {
    /// 看得见：显示着，也没有吸顶收成细条
    fn visible(&self) -> bool {
        self.shown && !self.dock.as_ref().is_some_and(|d| d.collapsed())
    }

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
    /// 藏着、最小化、客户区为空或图形设备出错时这一帧不画、不记
    fn paint(&mut self) {
        // 只在要记录时计时
        let started = self.trace.is_some().then(Instant::now);
        unsafe {
            let _ = ValidateRect(Some(self.hwnd), None);
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            // 藏在托盘里时不画（动画最后一帧会直接调这里）；最小化的窗口仍有一小块客户区，单看尺寸认不出来
            if !self.shown || IsIconic(self.hwnd).as_bool() || rc.right <= 0 || rc.bottom <= 0 {
                return;
            }
            // 吸顶着时画面不跟着窗口变：展开（滑动中也是）按展开时的大小画，收起后只画触发条
            let (cw, ch) = match &self.dock {
                Some(d) if d.collapsed() => (d.w, d.strip),
                Some(d) => (d.w, d.h),
                None => (rc.right, rc.bottom),
            };
            // 交换链新建时，挂在旧交换链上的动效图层一起换掉；吸顶展开着（滑动中也是）的画面挪到滑到的位置
            if self.surf.is_none() {
                self.motion = None;
                self.surf = self.gfx.surface(self.hwnd, cw as u32, ch as u32).ok();
                if let (Some(surf), Some(d)) = (&self.surf, self.dock.as_ref().filter(|d| !d.collapsed())) {
                    let _ = self.gfx.slide(surf, d.shift());
                }
            }
            let Some(surf) = self.surf.clone() else { return };
            let s = scale(self.hwnd);
            if self.gfx.bind(&surf.swap, s * 96.0).is_err() {
                return self.reset_gfx();
            }
            let size = (cw as f32 / s, ch as f32 / s);
            if self.dock.as_ref().is_some_and(|d| d.collapsed()) {
                return self.paint_strip(&surf, size, s);
            }
            // 鼠标在窗口里时，此刻的位置（DIP）
            let mut pt = POINT::default();
            let in_window = self.tracking && GetCursorPos(&mut pt).is_ok() && ScreenToClient(self.hwnd, &mut pt).as_bool();
            let cursor = in_window.then(|| (pt.x as f32 / s, pt.y as f32 / s));
            self.gfx.dc.BeginDraw();
            let p = view::P { dc: &self.gfx.dc, br: &self.gfx.brush, theme: &self.theme, fonts: &self.fonts };
            let dragging = self.dragging();
            let drawer = self.drawer_row().map(|(project, row)| Drawer { project, row, slide: self.drawer_slide() });
            let flashes: Vec<Flash> = self.flashes.iter().map(|(id, bar, kind, at)| Flash { id: id.clone(), bar: *bar, kind: *kind, secs: at.elapsed().as_secs_f32() }).collect();
            let scene = Scene {
                blocks: &self.blocks,
                tween: self.tween.as_ref().map(|t| (&t.from, t.progress())),
                drag: dragging.as_ref(),
                filter: &self.filter,
                counts: self.counts,
                pop: self.pop,
                calm: self.cfg.calm,
                auto_name: self.cfg.auto_name,
                autostart: self.autostart,
                locked: !self.cfg.unlocked,
                drawer,
                manage: self.manage_view(),
                hidden: self.hidden,
                show_hidden: self.show_hidden,
                usage: &self.usage,
                flashes: &flashes,
                thumb_held: self.thumb_grab.is_some(),
                cleaning: self.cleaning,
                top_hint: self.top_hint,
                report: self.report.as_ref().map(|(_, shown)| shown.as_str()),
                radar: &self.radar,
                locate: self.locate.as_ref().map(|(id, at)| (id.as_str(), at.elapsed().as_secs_f32())),
                editor: self.cfg.editor,
                others: &self.listed,
                editors_open: self.wins.len(),
                idle: self.idle,
                page: self.page,
                gauge: self.gauge(),
            };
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
                let paint = |dc: &ID2D1DeviceContext, art: gfx::Art| view::art(&view::P { dc, br, theme, fonts }, art);
                let _ = self.gfx.motion_art(m, self.theme.dark, s, &paint).and_then(|()| self.gfx.motion(m, &frame.spots, frame.list, s));
            }
            self.hits = frame.hits;
            // 「⋯」菜单开着时窗口变宽、它收回成文字按钮：菜单没再画，当它关了，滚轮、动效、吸顶自动收起照常
            if self.pop == Some(Pop::More) && !self.hits.iter().any(|(_, hit)| *hit == Hit::More) {
                self.pop = None;
                self.invalidate();
            }
            self.hover = frame.hover;
            self.content_h = frame.content_h;
            self.list_top = frame.list.0;
            // 正在滚的话，接着滚向收回后的目标。过渡动画中内容的高还没到终点（展开着的分组还在长高），这时不收回目标：
            // 由芯片定位时要滚到的地方可能在长高之后才有
            self.scroll = view::clamp_scroll(self.scroll, frame.content_h, frame.list);
            if self.tween.is_none() {
                self.scroll_to = view::clamp_scroll(self.scroll_to, frame.content_h, frame.list);
            }
            // 滚动动画先到了位、又因内容还没长高被收回：接着滚，等内容长高后滚到目标
            if self.scroll_at.is_none() && self.scroll != self.scroll_to {
                self.scroll_at = Some(Instant::now());
                self.want_beat();
            }
            if let (Some(trace), Some(start), Some(raster)) = (&mut self.trace, started, raster) {
                trace.frame(start, start.elapsed().as_secs_f64() * 1e3, raster.as_secs_f64() * 1e3, !self.blocks.is_empty());
            }
        }
        self.recheck_leave();
    }

    /// 吸顶收起着的一帧：只画触发条（有待确认、运行中的项时带小色段）；没有可点的地方，也不放动效。`size` 是触发条的大小（DIP），`s` 是缩放比例
    fn paint_strip(&mut self, surf: &gfx::Surface, size: (f32, f32), s: f32) {
        unsafe {
            self.gfx.dc.BeginDraw();
            let p = view::P { dc: &self.gfx.dc, br: &self.gfx.brush, theme: &self.theme, fonts: &self.fonts };
            view::strip(&p, size, self.counts.confirm > 0, self.counts.running > 0);
            if self.gfx.dc.EndDraw(None, None).is_err() {
                return self.reset_gfx();
            }
        }
        let _ = self.gfx.present(&surf.swap);
        if let Some(m) = &mut self.motion {
            let _ = self.gfx.motion(m, &[], (0.0, 0.0), s);
        }
        self.hits.clear();
        self.hover = None;
    }

    /// 详情抽屉里的那一行和它所在的项目名；抽屉没开、那个工作树已经不在时为空
    fn drawer_row(&self) -> Option<(&str, &model::Row)> {
        let Some((Panel::Detail(id), _)) = &self.drawer else { return None };
        self.cards.iter().find_map(|c| c.rows.iter().find(|r| r.id == *id).map(|r| (c.name.as_str(), r)))
    }

    /// 托管抽屉开着时它要显示的：策略、回收站（还剩几小时；正在删的不能撤销）、最近操作（从新到旧，最多 `LOG_SHOWN` 条）
    fn manage_view(&self) -> Option<Manage<'_>> {
        let Some((Panel::Manage, _)) = &self.drawer else { return None };
        let now = now_ms();
        let left = |b: &config::Binned| {
            let hours = manage::hours_left(b, now);
            if config::is_en() { format!("{hours} h left") } else { format!("剩 {hours} 小时") }
        };
        Some(Manage {
            slide: self.drawer_slide(),
            policy: &self.cfg.policy,
            bin: self
                .cfg
                .bin
                .iter()
                .map(|b| {
                    let removing = self.removing(&b.id);
                    BinLine { id: b.id.clone(), label: b.label.clone(), left: if removing { tr("正在删除", "removing").to_string() } else { left(b) }, undo: !removing }
                })
                .collect(),
            log: self
                .log
                .entries
                .iter()
                .rev()
                .take(LOG_SHOWN)
                .map(|e| {
                    let undo = manage::can_undo(e, &self.cfg) && !(e.act == Act::Bin && self.removing(&e.id));
                    LogLine { seq: e.seq, ago: model::ago(now, e.at), by: e.by.word(), label: e.label.clone(), summary: e.summary(), undo, undone: e.undone }
                })
                .collect(),
        })
    }

    /// 抽屉滑出到哪了（已缓动，0 到 1）；没开时为 0
    fn drawer_slide(&self) -> f32 {
        self.drawer.as_ref().map_or(0.0, |(_, at)| board::ease(at.elapsed().as_secs_f32() / DRAWER_SECS))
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

    /// 左键按下：记下按在哪个可点区域上（连同这一帧里它的跳转目标）。按在滚动条的滑块上就开始拖滑块；Orca 在线、按在项目头或分组头（含分组名）上时，
    /// 再记下这可能是一次拖动的开始。按在可点区域上时返回真，要捕获鼠标等它抬起
    fn press(&mut self, pt: POINT) -> bool {
        // 吸顶收起、滑动时没有可点的
        if self.dock.as_ref().is_some_and(|d| !d.expanded()) {
            self.pressed = None;
            return false;
        }
        self.pressed = self.hit_at(pt).cloned();
        self.drag = None;
        // 按在滚动条的滑块上：正在滚的停在画着的位置（下一拍滚动动画就停下），之后滑块跟着鼠标走
        if self.pressed == Some(Hit::Scrollbar) {
            let (list, s) = (self.list(), scale(self.hwnd));
            let shown = view::shown_scroll(self.scroll, self.content_h, list, s);
            self.thumb_grab = view::thumb_span(self.content_h, shown, list).map(|(top, _)| pt.y as f32 / s - top);
            self.scroll = shown;
            self.scroll_to = shown;
            self.invalidate();
            return true;
        }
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

    /// 左键抬起：正在拖滑块就松开它；正在拖动就放下；否则是一次单击，抬起时还在按下的那个可点区域上就是点到了它，否则算点在空白处。
    /// `at` 是抬起的时间（窗口消息的毫秒数）
    fn release(&mut self, pt: POINT, at: u32) {
        if self.thumb_grab.is_some() {
            self.pressed = None;
            return self.let_go_thumb();
        }
        if self.drag.as_ref().is_some_and(|d| d.active) {
            self.pressed = None;
            return self.drop_drag();
        }
        self.drag = None;
        let target = self.pressed.take().filter(|hit| self.hit_at(pt) == Some(hit));
        self.click(target, at, pt);
    }

    /// 一次单击：先清掉底栏提示；点在行上就请后台跳到它的终端，Orca 不在线、上一次跳转还没结束，或这是同一行在双击间隔内的第二下时不跳；
    /// 双击分组名就改名；点在折叠按钮、「拆分分组」「移出组」「新建分组」上就改编排（Orca 不在线时不改）；
    /// 对话栏、详情抽屉、设置弹层、筛选栏上的各处见各分支；点在关闭按钮上就藏到托盘；点在别处不做别的。
    /// `target` 是点到的可点区域，点在别处（空白处、底栏、顶栏拖动区、四边四角）为空；`at` 是这一下的时间（窗口消息的毫秒数），`pt` 是位置（客户区像素）
    fn click(&mut self, target: Option<Hit>, at: u32, pt: POINT) {
        let hinted = self.top_hint.take().is_some();
        if self.notice.take().is_some() || hinted {
            self.invalidate();
        }
        // 「⋯」小菜单：点了里面哪一项、或菜单以外，都先关掉它再照常做；点「⋯」本身是开关
        let menu_closed = self.pop == Some(Pop::More) && target != Some(Hit::More);
        if menu_closed {
            self.pop = None;
            self.invalidate();
        }
        // 每一下只和上一下比：这一下点在别处，下一下就不是哪一行、哪个分组名的第二下。第二下要在系统的双击间隔和双击范围之内：
        // 隔开点的两个「×」各算各的。消息时间约 49.7 天绕回一次，按差值比
        let previous = self.last_click.take();
        let (range_x, range_y) = unsafe { (GetSystemMetrics(SM_CXDOUBLECLK) / 2, GetSystemMetrics(SM_CYDOUBLECLK) / 2) };
        let second = |me: &Clicked| {
            previous.as_ref().is_some_and(|(it, t, p)| it == me && at.wrapping_sub(*t) <= unsafe { GetDoubleClickTime() } && (p.x - pt.x).abs() <= range_x && (p.y - pt.y).abs() <= range_y)
        };
        if second(&Clicked::Overlay) {
            return;
        }
        // 关掉菜单的这一下算点在弹层上：双击菜单里的一项，第二下不落到菜单底下的东西上
        if menu_closed {
            self.last_click = Some((Clicked::Overlay, at, pt));
        }
        match target {
            // 同一行按工作树认：Orca 回得快时，第二下之前这一行的跳转目标可能已经变了。请求送到了后台线程才算在跳转。
            // 行里的「确认」和单击这一行一样
            Some(Hit::Row(to) | Hit::Confirm(to)) => {
                let (Jump::Focus { worktree, .. } | Jump::Open { worktree, .. }) = &to;
                let me = Clicked::Row(worktree.clone());
                let again = second(&me);
                self.last_click = Some((me, at, pt));
                if !again {
                    self.jump(to);
                }
            }
            // 详情抽屉里的代理会话、「跳转到 Orca」：跳过去，抽屉关上
            Some(Hit::Term(to)) => {
                if self.jump(to) {
                    self.close_drawer();
                    self.last_click = Some((Clicked::Overlay, at, pt));
                }
            }
            // 通用对话栏：有专用终端就跳过去，还没有就打开输入区
            Some(Hit::Bar(pid)) => {
                let me = Clicked::Bar(pid.clone());
                let again = second(&me);
                self.last_click = Some((me, at, pt));
                let to = self.cards.iter().find(|c| c.id == pid).and_then(|c| c.bar.as_ref()).and_then(|b| b.jump.clone());
                match to {
                    Some(to) if !again => {
                        self.jump(to);
                    }
                    Some(_) => {}
                    None => self.compose(&pid),
                }
            }
            Some(Hit::Compose(pid) | Hit::HeadChat(pid)) => self.compose(&pid),
            // 定位之后列表会挪动、展开：双击的第二下不算，免得落到挪过来的东西上
            Some(Hit::Radar(pid) | Hit::Bleed(pid)) if self.online => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                self.locate(&pid);
            }
            Some(Hit::Detail(id)) if self.online => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                self.drawer = Some((Panel::Detail(id), Instant::now()));
                self.drawer_moving = true;
                self.cancel_drag();
                self.invalidate();
                self.want_beat();
            }
            Some(Hit::DrawerClose | Hit::Mask) => {
                self.close_drawer();
                self.last_click = Some((Clicked::Overlay, at, pt));
            }
            Some(Hit::NameField(id)) => self.edit_name(&id),
            // 清掉手动的简短名：之后自动取名可以再给它取
            Some(Hit::ClearName(id)) => {
                if self.cfg.set_name(&id, "") {
                    config::save(&self.data, &self.cfg);
                    self.refresh_cards();
                    self.name_due();
                }
            }
            // 打开时重读开机自启：可能在系统设置里改过
            Some(Hit::Settings) => {
                self.pop = (self.pop != Some(Pop::Settings)).then_some(Pop::Settings);
                if self.pop.is_some() {
                    self.autostart = sys::autostart();
                }
                self.invalidate();
            }
            Some(Hit::More) => {
                self.pop = (self.pop != Some(Pop::More)).then_some(Pop::More);
                self.invalidate();
            }
            Some(Hit::Dismiss) => {
                self.pop = None;
                self.invalidate();
            }
            Some(Hit::Opt(o)) => self.toggle(o),
            // 打开托管抽屉
            Some(Hit::Manage) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                self.pop = None;
                self.drawer = Some((Panel::Manage, Instant::now()));
                self.drawer_moving = true;
                self.cancel_drag();
                self.invalidate();
                self.want_beat();
            }
            Some(Hit::Cleanup) if self.online && !self.cleaning => self.start_cleanup(),
            // 打开报告要在借用之外做：投递给窗口过程
            Some(Hit::Report) => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_APP_OPEN, WPARAM(0), LPARAM(0));
            },
            Some(Hit::SleepAfter(hours)) => {
                self.cfg.policy.sleep_hours = hours;
                self.tried.clear();
                self.persist();
            }
            Some(Hit::HideMerged) => {
                self.cfg.policy.hide_merged = !self.cfg.policy.hide_merged;
                // 刚打开：下一分钟就去查
                self.scanned = None;
                self.persist();
            }
            Some(Hit::SafeDelete) => {
                self.cfg.policy.safe_delete = !self.cfg.policy.safe_delete;
                self.persist();
            }
            // 撤销、拿回、隐藏、取消隐藏之后列表或卡片会挪动：双击的第二下不算，免得落到挪过来的按钮或行上
            Some(Hit::Undo(seq)) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                self.undo(seq);
            }
            // 回收站里的「撤销」和详情抽屉里的「取消隐藏」：显示出来（回收站里的就不删了）
            Some(Hit::Restore(id) | Hit::Unhide(id)) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                self.by_hand(&Quick::Show, &id);
            }
            Some(Hit::Hide(id)) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                self.by_hand(&Quick::Hide, &id);
            }
            Some(Hit::ShowHidden) => {
                self.show_hidden = !self.show_hidden;
                self.refresh_cards();
                self.invalidate();
            }
            Some(Hit::Tab(scope)) => self.set_filter(Filter { scope, ..self.filter.clone() }),
            // 微条上点哪儿进「用量」页的哪一段；「‹ 工作台」回去
            Some(Hit::Meter(section)) => self.open_usage(section),
            Some(Hit::Back) => self.close_usage(),
            Some(Hit::Refresh) => self.meter.refresh(),
            Some(Hit::Mix(mix)) => {
                self.mix = mix;
                self.invalidate();
            }
            // 日、周换了：选中的那天（那周）不再对得上，回到今天（本周）
            Some(Hit::Weekly(weekly)) if weekly != self.cfg.weekly => {
                self.cfg.weekly = weekly;
                self.sel = None;
                config::save(&self.data, &self.cfg);
                self.invalidate();
            }
            Some(Hit::CacheRead) => {
                self.cfg.cache_read = !self.cfg.cache_read;
                config::save(&self.data, &self.cfg);
                self.invalidate();
            }
            Some(Hit::Day(day)) => {
                self.sel = Some(day);
                self.invalidate();
            }
            Some(Hit::Today) => {
                self.sel = None;
                self.invalidate();
            }
            // 切换之后卡片会换位置：双击的第二下不算
            // 切不成的原因在底栏说
            Some(Hit::Switch(dir)) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                if let Err(e) = self.meter.switch(&dir) {
                    self.notice = Some(e);
                }
                self.invalidate();
            }
            Some(Hit::AddAccount) => self.meter.add_account(),
            Some(Hit::SshConfig) => {
                if let Err(e) = self.meter.configure() {
                    self.notice = Some(e);
                    self.invalidate();
                }
            }
            Some(Hit::Ping) => self.toggle(Opt::Ping),
            // 编辑器控件：点完之后控件会变样（关掉的换成弱图标），双击的第二下不算，免得关掉又打开。
            // 句柄是画那一帧时的：先核对它还是编辑器窗口
            Some(Hit::EdFocus(_, hwnd)) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                if self.scanner.is_editor(hwnd) {
                    unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_APP_RAISE, WPARAM(hwnd as usize), LPARAM(0));
                    }
                }
            }
            Some(Hit::EdClose(_, hwnd)) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                if self.scanner.is_editor(hwnd) {
                    editors::close(hwnd);
                }
            }
            // 用编辑器（没指定时用默认的）打开工作树；起不来在底栏说
            Some(Hit::EdOpen(id, ed)) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                let ed = ed.unwrap_or(self.cfg.editor);
                let dir = self.worktree(&id).map(|(_, w)| PathBuf::from(&w.path));
                if !dir.is_some_and(|d| self.scanner.launch(ed, &d)) {
                    self.notice = Some(format!("{}{}", tr("打不开 ", "Could not start "), ed.label()));
                    self.invalidate();
                }
            }
            // 「IDE」页签下看得见的、空闲和休眠的工作树开着的编辑器窗口都关掉
            Some(Hit::CloseIdle) => {
                self.last_click = Some((Clicked::Overlay, at, pt));
                for hwnd in model::idle_editors(&self.cards, &model::filter_cards(&self.cards, &self.filter)) {
                    if self.scanner.is_editor(hwnd) {
                        editors::close(hwnd);
                    }
                }
            }
            Some(Hit::ClearSearch) => self.set_filter(Filter { query: String::new(), ..self.filter.clone() }),
            Some(Hit::ClearFilter) => self.set_filter(Filter::default()),
            Some(Hit::Search) => self.search(),
            // 第二下开始改名，之后重新数：紧接着的第三下不算又一次双击
            Some(Hit::Name(g)) => {
                let me = Clicked::Name(g.clone());
                if !second(&me) {
                    self.last_click = Some((me, at, pt));
                } else if self.online {
                    self.rename(&g);
                }
            }
            // 筛选或搜索时只收看得见的项目
            Some(Hit::NewGroup) if self.online => {
                let shown: Vec<String> = model::filter_cards(&self.cards, &self.filter).iter().map(|c| c.id.clone()).collect();
                if !self.reshape(|d| d.new_group(&|id| shown.iter().any(|s| s == id)).is_some()) {
                    let all = if self.filter.active() { tr("筛选出的项目都已在分组中", "Every project shown is already in a group") } else { tr("所有项目都已在分组中", "Every project is already in a group") };
                    self.notice = Some(all.to_string());
                    self.invalidate();
                }
            }
            // 「IDE」页签下折叠的都临时展开着，折叠按钮不改编排
            Some(Hit::Fold(key)) if self.online && self.filter.scope != Scope::Ide => {
                // 在吸顶的项目头上折叠：列表跟着滚，让折好的项目头留在列表顶（上面露出内边距），
                // 免得它缩回滚出去的原位、下一个项目滑到鼠标底下
                let pinned = self.pinned_top(&key);
                if self.reshape(|d| d.toggle(&key))
                    && let Some(y) = pinned
                {
                    let to = (y - theme::LIST_PAD).max(0.0);
                    (self.scroll, self.scroll_to, self.scroll_at) = (to, to, None);
                }
            }
            Some(Hit::Split(g)) if self.online => {
                self.reshape(|d| d.split(&g));
            }
            Some(Hit::Ungroup(p)) if self.online => {
                self.reshape(|d| d.ungroup(&p));
            }
            // 只投递关闭、不等它处理（和 Alt+F4 走同一条路，见 `hide`）：藏起窗口会把消息同步送回本窗口，不能在借着界面状态时直接做
            Some(Hit::Close) => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Some(Hit::Lock) => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_APP_LOCK, WPARAM(0), LPARAM(0));
            },
            // 头栏、托盘、空白处，和 Orca 不在线时的编排按钮
            _ => {}
        }
    }

    /// 开始一次清理检查：找不到 Claude Code 时在「清理」旁边说一声、不做；否则把 Git 项目里的附加工作树（连同它们在 Orca 和 Deckline 里的样子）
    /// 交给后台，按钮显示扫描中，上一份报告的路径不再显示
    fn start_cleanup(&mut self) {
        if !(self.has_claude)() {
            self.top_hint = Some(no_claude());
            return self.invalidate();
        }
        let Some(snap) = &self.snap else { return };
        let mut items = Vec::new();
        for p in snap.projects.iter().filter(|p| !p.folder) {
            let Some(main) = p.rows.iter().find(|w| w.main) else { continue };
            for w in p.rows.iter().filter(|w| !w.main) {
                items.push(cleanup::Item {
                    id: w.id.clone(),
                    project: p.name.clone(),
                    name: self.cfg.shown_name(&w.id).map_or_else(|| w.dir.clone(), |(name, _)| name.to_string()),
                    path: w.path.clone(),
                    branch: w.branch.clone(),
                    repo: main.path.clone(),
                    talk: model::row_state(w),
                    last_activity: w.last_activity,
                    hidden: self.cfg.hidden.contains(&w.id),
                    binned: self.cfg.bin.iter().any(|b| b.id == w.id),
                });
            }
        }
        let survey = cleanup::Survey { items, dir: self.data.clone(), now: now_ms(), en: config::is_en() };
        if self.cmd.send(Cmd::Work(Work::Cleanup(survey))).is_ok() {
            self.cleaning = true;
            self.report = None;
        } else {
            self.notice = Some(worker_gone().to_string());
        }
        self.invalidate();
    }

    /// 清理检查做完：写成了，底栏显示报告的路径；找不到 Claude Code 在「清理」旁边说；别的原因在底栏说
    fn cleaned_up(&mut self, result: std::result::Result<PathBuf, cleanup::Unwritten>) {
        self.cleaning = false;
        match result {
            Ok(path) => self.report = Some((path.clone(), shown_path(&path))),
            Err(cleanup::Unwritten::NoClaude) => self.top_hint = Some(no_claude()),
            Err(cleanup::Unwritten::Failed(why)) => self.notice = Some(format!("{}{}", tr("清理报告没有生成", "The cleanup report was not written"), config::paren(&why))),
        }
        self.invalidate();
    }

    /// 鼠标此刻在不在窗口的矩形里（吸顶时看要不要滑出、收回）
    fn cursor_inside(&self) -> bool {
        let (mut pt, mut r) = (POINT::default(), RECT::default());
        unsafe { GetCursorPos(&mut pt).is_ok() && GetWindowRect(self.hwnd, &mut r).is_ok() && pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom }
    }

    /// 吸顶收起着、鼠标移到了触发条上：开始等它停够（已经在等就不再开）
    fn hover_strip(&mut self) {
        if self.dock.as_ref().is_some_and(|d| d.collapsed()) && !self.hover_wait {
            self.hover_wait = unsafe { SetTimer(Some(self.hwnd), HOVER_TIMER, dock::HOVER_MS, None) } != 0;
        }
    }

    /// 等触发条的时间到了：鼠标还在上面就滑出
    fn hovered(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HOVER_TIMER);
        }
        self.hover_wait = false;
        if self.cursor_inside() {
            self.open_dock();
        }
    }

    /// 滑出：收起着的先请窗口过程把窗口长到展开时的高（见 `dock_resize`），正在收起的掉头
    fn open_dock(&mut self) {
        let Some(d) = &mut self.dock else { return };
        if d.collapsed() {
            // 正等着缩成触发条（消息已投递、还没缩）的改成长高，那条消息来了就长高；都没在等时投递一条
            if self.dock_grow.replace(true).is_none() {
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_APP_DOCK, WPARAM(0), LPARAM(0));
                }
            }
        } else if d.heading_open() == Some(false) {
            d.go(true, Instant::now());
            self.want_beat();
        }
    }

    /// 收起：向上滑，滑到头再把窗口缩成触发条（见 `tick_dock`）。展开着才收
    fn close_dock(&mut self) {
        if let Some(d) = &mut self.dock
            && d.expanded()
        {
            d.go(false, Instant::now());
            self.want_beat();
        }
    }

    /// 吸顶展开着、鼠标可能已经离开了窗口（移出客户区或顶栏的拖动区、窗口失去激活、刚滑出时）：开始每隔一会儿看一次（见 `check_leave`），已经在看就不再开
    fn watch_leave(&mut self) {
        if !self.leave_wait && self.dock.as_ref().is_some_and(|d| d.expanded()) {
            self.leave_wait = unsafe { SetTimer(Some(self.hwnd), LEAVE_TIMER, LEAVE_POLL_MS, None) } != 0;
        }
    }

    /// 不再看鼠标是否离开
    fn stop_leave(&mut self) {
        if self.leave_wait {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), LEAVE_TIMER);
            }
            self.leave_wait = false;
        }
        self.outside_since = None;
    }

    /// 每画一帧后：吸顶展开着、没有东西让它留着、鼠标已不在窗口里，却没在看（弹层、抽屉、输入框刚关上，拖动刚结束）：开始看
    fn recheck_leave(&mut self) {
        if !self.leave_wait && self.dock.as_ref().is_some_and(|d| d.expanded()) && !self.holding_open() && !self.cursor_inside() {
            self.watch_leave();
        }
    }

    /// 弹层、抽屉、输入框开着，或正在拖窗口、拖头栏、拖滚动条：吸顶展开着的不自动收回
    fn holding_open(&self) -> bool {
        self.pop.is_some() || self.drawer.is_some() || self.renaming || self.searching || self.composing.is_some() || self.moving.is_some() || self.drag.is_some() || self.thumb_grab.is_some()
    }

    /// 看一次鼠标：离开窗口够久、又没有东西让它留着（见 `holding_open`），就收起。鼠标回到窗口里（含顶栏的拖动区）、或有东西让它留着时不再看：
    /// 再离开时有鼠标离开客户区、非客户区的消息，留着的东西关掉后画下一帧时再看（见 `recheck_leave`）
    fn check_leave(&mut self) {
        if !self.dock.as_ref().is_some_and(|d| d.expanded()) || self.holding_open() || self.cursor_inside() {
            return self.stop_leave();
        }
        let since = *self.outside_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= dock::LEAVE {
            self.stop_leave();
            self.close_dock();
        }
    }

    /// 吸顶的滑动走一步：画面跟着挪（交给合成器，不重画）；滑出到头开始看鼠标离开，收起到头请窗口过程把窗口缩成触发条
    fn tick_dock(&mut self) {
        let Some(d) = &mut self.dock else { return };
        if !d.sliding() {
            return;
        }
        let going = d.step(Instant::now());
        let (shift, closed) = (d.shift(), d.collapsed());
        if let Some(surf) = &self.surf {
            let _ = self.gfx.slide(surf, shift);
        }
        if going {
            return self.want_beat();
        }
        if closed {
            self.dock_grow = Some(false);
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_APP_DOCK, WPARAM(0), LPARAM(0));
            }
        } else {
            self.watch_leave();
        }
    }

    /// 窗口过程改吸顶窗口的高之前：滑出的先开始滑，画面按展开时的大小画好、挪到只露出最下面触发条那么高，交回展开时的矩形；
    /// 收起的交回触发条的矩形。第一项为真是滑出。没有要改的为空
    fn dock_resize(&mut self) -> Option<(bool, (i32, i32, i32, i32))> {
        let grow = self.dock_grow.take()?;
        let d = self.dock.as_mut()?;
        if !grow {
            return d.collapsed().then(|| (false, d.strip_rect()));
        }
        if !d.collapsed() {
            return None;
        }
        d.go(true, Instant::now());
        let (w, h, shift, rect) = (d.w, d.h, d.shift(), d.full_rect());
        if let Some(surf) = &self.surf {
            let _ = self.gfx.resize(&surf.swap, w as u32, h as u32);
            let _ = self.gfx.slide(surf, shift);
        }
        self.paint();
        // 按展开时的大小画第一帧要花些时间，滑动从画好之后算起，头几步不至于一下跳过去
        if let Some(d) = &mut self.dock {
            d.restart(Instant::now());
        }
        Some((true, rect))
    }

    /// 窗口过程改好了吸顶窗口的高：滑出的接着滑；收起的交换链缩成触发条那么大、画面挪回原处，画触发条，交回连续绘制攒下的缓冲
    fn dock_resized(&mut self, grow: bool) {
        if grow {
            return self.want_beat();
        }
        let Some(d) = &self.dock else { return };
        if let Some(surf) = &self.surf {
            let _ = self.gfx.resize(&surf.swap, d.w as u32, d.strip as u32);
            let _ = self.gfx.slide(surf, 0.0);
        }
        self.paint();
        self.gfx.trim();
    }

    /// 拖动或缩放窗口结束：缩放的、锁定贴合 Orca 时（不吸顶）照常记住位置；拖动的看松手的地方，吸顶、解除吸顶或照常记住位置（见 `dock::on_drop`）。
    /// 要挪窗口时交回挪到哪，由窗口过程放开界面状态后挪
    fn end_move(&mut self) -> Option<Placement> {
        let (from, sized, _) = self.moving.take().unwrap_or_default();
        let (mut r, mut pt) = (RECT::default(), POINT::default());
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
            let _ = GetCursorPos(&mut pt);
        }
        if sized || !self.cfg.unlocked {
            self.save_rect();
            return None;
        }
        let (cursor_mon, cursor_work) = sys::monitor_at(pt.x, pt.y);
        let (win_mon, win_work) = sys::monitor_of(&r);
        let s = scale(self.hwnd);
        let edge = (dock::SNAP * s).round() as i32;
        match dock::on_drop(self.dock.is_some(), r != from, (pt.x, pt.y), (&cursor_mon, cursor_work), (r.left, r.top, r.right, r.bottom), (&win_mon, win_work), edge) {
            dock::Landing::Dock { mon, work, x, w, h } => {
                let d = dock::Dock::new(mon, work, (x, w, h), s);
                let rect = d.full_rect();
                self.dock = Some(d);
                Some(Placement { rect, docked: true, then: Then::Collapse })
            }
            dock::Landing::Undock => Some(self.undock((r.left, r.top, r.right - r.left, r.bottom - r.top))),
            dock::Landing::Nothing => {
                self.save_rect();
                None
            }
        }
    }

    /// 解除吸顶（向下拖离顶边、锁定贴合 Orca）：不再记着吸顶，画面按新大小重建；交回把窗口挪到 `rect`（左、上、宽、高，像素）、
    /// 换回普通样式的摆放，由窗口过程放开界面状态后挪
    fn undock(&mut self, rect: (i32, i32, i32, i32)) -> Placement {
        (self.dock, self.cfg.dock, self.surf) = (None, None, None);
        Placement { rect, docked: false, then: Then::Undocked }
    }

    /// 窗口挪好了：刚吸顶的记进设置（普通时的位置不动），画面按展开时的大小画好再收起；刚解除的记住放下的位置
    fn placed(&mut self, then: Then) {
        self.stop_leave();
        match then {
            Then::Collapse => {
                let Some(d) = &self.dock else { return };
                self.cfg.dock = Some(d.place());
                let (w, h) = (d.w, d.h);
                config::save(&self.data, &self.cfg);
                if let Some(surf) = &self.surf {
                    let _ = self.gfx.resize(&surf.swap, w as u32, h as u32);
                }
                self.paint();
                self.close_dock();
            }
            Then::Undocked => {
                self.save_rect();
                self.invalidate();
            }
        }
    }

    /// 显示器接上、拔下，分辨率、任务栏变了：吸顶着的按现在的显示器重新贴（见 `Dock::refit`）并记进设置，画面按新大小重建；
    /// 交回窗口要挪到的矩形，由窗口过程放开界面状态后挪。没吸顶时为空
    fn refit_dock(&mut self) -> Option<dock::Bounds> {
        let d = self.dock.as_mut()?;
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let here = sys::monitor_of(&r);
        let s = scale(self.hwnd);
        d.refit(&sys::monitors(), (&here.0, here.1), min_size(s), s);
        let rect = if d.collapsed() { d.strip_rect() } else { d.full_rect() };
        self.cfg.dock = Some(d.place());
        config::save(&self.data, &self.cfg);
        self.surf = None;
        self.invalidate();
        Some(rect)
    }

    /// 请后台跳到 `to`：Orca 不在线、上一次跳转还没结束时不跳。请求送到了后台线程返回真
    fn jump(&mut self, to: Jump) -> bool {
        if self.online && !self.jumping {
            self.jumping = self.cmd.send(Cmd::Jump(to)).is_ok();
            return self.jumping;
        }
        false
    }

    /// 关掉抽屉（开着时）
    fn close_drawer(&mut self) {
        self.drawer_moving = false;
        if self.drawer.take().is_some() {
            self.invalidate();
        }
    }

    /// Esc：关掉弹层、抽屉，放弃正在进行的拖动
    fn escape(&mut self) {
        if self.pop.take().is_some() {
            self.invalidate();
        }
        self.close_drawer();
        self.cancel_drag();
    }

    /// 设置弹层里的一项换成另一个值并存进设置：主题换成另一套（之后不再跟随系统），高亮在柔和呼吸和静默省电之间换，
    /// 语言在中文和英文之间换（列表里的文字随之重算），自动取名、本机空闲自动打卡、开机自启开、关，默认编辑器、时区、额度提醒线换下一个
    fn toggle(&mut self, o: Opt) {
        match o {
            Opt::Theme => self.cfg.theme = Some(!self.theme.dark),
            Opt::Motion => self.cfg.calm = !self.cfg.calm,
            Opt::Lang => {
                let en = !config::is_en();
                self.cfg.lang = Some(en);
                config::set_lang(Some(en));
                self.refresh_cards();
            }
            Opt::AutoName => self.cfg.auto_name = !self.cfg.auto_name,
            Opt::Editor => {
                self.cfg.editor = if self.cfg.editor == editors::Editor::Code { editors::Editor::Cursor } else { editors::Editor::Code };
            }
            Opt::Tz => self.cfg.tz = self.cfg.tz.next(),
            Opt::Alert => self.cfg.alert = self.cfg.alert.next(),
            // 配对了 VPS 时由 VPS 接管：点了没用
            Opt::Ping if self.meter.linked() => return,
            Opt::Ping => self.cfg.ping = !self.cfg.ping,
            // 开关后读回注册表里实际的样子（写不进时照旧）
            Opt::AutoStart => {
                sys::set_autostart(!self.autostart);
                self.autostart = sys::autostart();
            }
        }
        config::save(&self.data, &self.cfg);
        self.retheme();
        self.invalidate();
        // 刚打开：已经有对话、还没取过名的马上补取
        self.name_due();
    }

    /// 换一个筛选：列表照它重排，滚回顶上
    fn set_filter(&mut self, f: Filter) {
        if f == self.filter {
            return;
        }
        self.filter = f;
        self.cancel_drag();
        self.rebuild();
        (self.scroll, self.scroll_to, self.scroll_at) = (0.0, 0.0, None);
        self.invalidate();
    }

    /// 窗口客户区里 DIP 矩形 `rc` 换成屏幕像素的左、上、宽、高（整个窗口都是客户区）
    fn screen_rect(&self, rc: &D2D_RECT_F) -> (i32, i32, i32, i32) {
        let s = scale(self.hwnd);
        let mut origin = POINT::default();
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut origin);
        }
        let px = |v: f32| (v * s).round() as i32;
        (origin.x + px(rc.left), origin.y + px(rc.top), px(rc.right - rc.left), px(rc.bottom - rc.top))
    }

    /// 这一帧里 `want` 那个可点区域的位置；这一帧里没有它时为空
    fn rect_of(&self, want: &Hit) -> Option<D2D_RECT_F> {
        self.hits.iter().find(|(_, hit)| hit == want).map(|(rc, _)| *rc)
    }

    /// 打开搜索框：在搜索框里放大镜右边盖一个边打边送的输入框，打一个字筛一次；关掉时按回车、点到别处留着关键词，Esc 清掉。
    /// 已经开着、这一帧里看不到搜索框时什么都不做
    fn search(&mut self) {
        if self.searching {
            return;
        }
        let Some(rc) = self.rect_of(&Hit::Search) else { return };
        let s = scale(self.hwnd);
        let left = rc.left + SEARCH_PAD_X - input::text_inset(SIZE_SOFT);
        let inner = D2D_RECT_F { left, top: rc.top + 1.0, right: rc.right - 1.0, bottom: rc.bottom - 1.0 };
        let req = input::Request {
            rect: self.screen_rect(&inner),
            font_px: (SIZE_SOFT * s).round() as i32,
            bold: false,
            colors: [rgb(self.theme.surface), rgb(self.theme.text), rgb(self.theme.surface)],
            text: self.filter.query.clone(),
            live: true,
        };
        let (tx, hwnd) = (self.tx.clone(), self.hwnd.0 as usize);
        let tx2 = tx.clone();
        self.searching = (self.ask_live)(
            &req,
            Box::new(move |text| {
                sync::deliver(&tx, Msg::Typed(text), hwnd);
            }),
            Box::new(move |keep| {
                sync::deliver(&tx2, Msg::SearchClosed(keep), hwnd);
            }),
        );
    }

    /// 改工作树 `id` 的简短名：在详情抽屉的简短名那一格上盖一个输入框，里面是现在的简短名（手动的或自动取的，都没有时是空的）；
    /// 改好的名字经通道送回来再存；原样没改就关掉的不送（自动取的名字原样关掉不算手动改名，不锁定）。
    /// 输入框已经开着、这一帧里看不到那一格时什么都不做
    fn edit_name(&mut self, id: &str) {
        if self.renaming {
            return;
        }
        let Some(rc) = self.rect_of(&Hit::NameField(id.into())) else { return };
        let mid = (rc.top + rc.bottom) / 2.0;
        let cell = D2D_RECT_F { left: rc.left, top: mid - NAME_BOX_H / 2.0, right: rc.right, bottom: mid + NAME_BOX_H / 2.0 };
        let s = scale(self.hwnd);
        let req = input::Request {
            rect: self.screen_rect(&D2D_RECT_F { left: cell.left + ROW_BTN_PAD_X - input::text_inset(SIZE_INFO), ..cell }),
            font_px: (SIZE_INFO * s).round() as i32,
            bold: false,
            colors: [rgb(self.theme.raised), rgb(self.theme.text), rgb(self.theme.accent)],
            text: self.cfg.shown_name(id).map(|(name, _)| name.to_string()).unwrap_or_default(),
            live: false,
        };
        let (tx, hwnd, wid, before) = (self.tx.clone(), self.hwnd.0 as usize, id.to_string(), req.text.clone());
        self.renaming = (self.ask)(
            &req,
            Box::new(move |text| {
                sync::deliver(&tx, Msg::Named(wid, text.filter(|t| t.trim() != before.trim())), hwnd);
            }),
        );
    }

    /// 打开项目 `pid` 的通用对话栏输入区：盖在展开着的对话栏上，对话栏收进了项目头时盖在项目头下面（底下放不下时往上挪），
    /// 带上上次没发出去的内容和此刻不能聊天的代理。
    /// Orca 不在线、输入区已经开着、这个项目上一次发话还没结果、这一帧里看不到对话栏和项目头时什么都不做
    fn compose(&mut self, pid: &str) {
        if !self.online || self.composing.is_some() || self.sending.iter().any(|p| p == pid) {
            return;
        }
        let Some(card) = self.cards.iter().find(|c| c.id == pid) else { return };
        let under_head = || self.rect_of(&Hit::Head(Key::Project(pid.into()))).map(|head| D2D_RECT_F { top: head.bottom, ..head });
        let Some(bar) = self.rect_of(&Hit::Bar(pid.into())).or_else(under_head) else { return };
        let h = if card.folder { compose::H_FOLDER } else { compose::H_GIT };
        let (list_top, bottom) = self.list();
        let top = bar.top.min(bottom - h).max(list_top);
        let area = D2D_RECT_F { left: bar.left, top, right: bar.right, bottom: top + h };
        let busy = card.bar.as_ref().map_or(Vec::new(), |b| b.busy.iter().map(|k| model::agent_id(*k).to_string()).collect());
        let draft = self.drafts.get(pid).cloned().unwrap_or_else(|| Draft { agent: card.bar.as_ref().and_then(|b| b.agent).map_or("claude", model::agent_id).to_string(), ..Draft::default() });
        let t = &self.theme;
        let req = compose::Request {
            rect: self.screen_rect(&area),
            scale: scale(self.hwnd),
            colors: [rgb(t.surface), rgb(t.text), rgb(t.border_strong), rgb(t.accent), rgb(t.muted), rgb(t.raised)],
            en: config::is_en(),
            folder: card.folder,
            agent: draft.agent,
            busy,
            name: draft.name,
            text: draft.text,
        };
        let (tx, hwnd, id) = (self.tx.clone(), self.hwnd.0 as usize, pid.to_string());
        if (self.ask_compose)(
            &req,
            Box::new(move |out| {
                sync::deliver(&tx, Msg::Composed(id, out), hwnd);
            }),
        ) {
            self.composing = Some(pid.to_string());
        }
    }

    /// 输入区交回了结果：草稿留着下次接着写；轻量聊天发给专用终端（没有就新开）；开启工作树交给 Orca。
    /// 发出去的那个项目在结果回来之前不再打开输入区
    fn composed(&mut self, pid: String, out: Option<Outcome>) {
        self.composing = None;
        let Some(out) = out else {
            self.drafts.remove(&pid);
            return;
        };
        let (work, draft) = match out {
            Outcome::Draft(draft) => {
                self.drafts.insert(pid, draft);
                return;
            }
            Outcome::Chat { agent, text } => {
                let Some(card) = self.cards.iter().find(|c| c.id == pid) else { return };
                let Some(worktree) = card.main_wt.clone() else { return };
                let at = self.snap.as_ref().map_or(model::ChatAt::Gone, |snap| model::chat_at(snap, &pid, self.cfg.chat_pane(&pid, &agent)));
                let draft = Draft { agent: agent.clone(), name: String::new(), text: text.clone() };
                (Work::Say(sync::Say { project: pid.clone(), worktree, agent, text, at, pane: sync::fresh_pane() }), draft)
            }
            Outcome::Tree { agent, name, text } => {
                let draft = Draft { agent: agent.clone(), name: name.clone(), text: text.clone() };
                (Work::Branch(sync::Branch { project: pid.clone(), agent, name, text }), draft)
            }
        };
        // 有结果之前草稿留着：没发出去时再打开输入区，话还在（发出去了、或已放进代理的输入框时才去掉）
        self.drafts.insert(pid.clone(), draft);
        if self.cmd.send(Cmd::Work(work)).is_ok() {
            self.sending.push(pid);
            self.notice = Some(tr("正在发给 Orca…", "Sending to Orca…").to_string());
            self.invalidate();
        }
    }

    /// 项目 `key` 展开着、项目头此刻吸在列表顶（项目块的上沿已经滚出列表顶）时，项目块在内容里的上沿；否则为空
    fn pinned_top(&self, key: &Key) -> Option<f32> {
        let Key::Project(_) = key else { return None };
        let span = board::place(&self.blocks, None).into_iter().find(|p| p.key == *key)?.span;
        (span.h > board::CARD_FOLDED_H + board::OPEN_SLACK && span.y + theme::HAIRLINE < self.scroll).then_some(span.y)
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

    /// 按卡片、筛选和编排重排各块（「IDE」页签时折叠的临时展开），按筛选定底部块里的编辑器窗口，重数筛选栏上的计数和「关掉空闲窗」能关几个，
    /// 重排项目态势条（按全部卡片：筛选不改变它）；变了返回真
    fn rebuild(&mut self) -> bool {
        let counts = model::counts(&self.cards);
        let shown = model::filter_cards(&self.cards, &self.filter);
        let ide = self.filter.scope == Scope::Ide;
        let idle = if ide { model::idle_editors(&self.cards, &shown).len() } else { 0 };
        let mut blocks = board::arrange(&shown, &self.cfg.deck);
        if ide {
            board::unfold(&mut blocks);
        }
        let radar = if self.filter.active() { board::radar(&board::arrange(&self.cards, &self.cfg.deck)) } else { board::radar(&blocks) };
        let listed = model::filter_wins(&self.others, &self.filter).into_owned();
        let changed = blocks != self.blocks || counts != self.counts || radar != self.radar || idle != self.idle || listed != self.listed;
        self.blocks = blocks;
        self.counts = counts;
        self.radar = radar;
        self.idle = idle;
        self.listed = listed;
        changed
    }

    /// 重算卡片和底部的编辑器窗口块（简短名、专用终端、语言、时间、编辑器窗口变了之后，见 `place_cards`），重排各块，变了就重画
    fn refresh_cards(&mut self) {
        if self.place_cards() | self.rebuild() {
            self.invalidate();
        }
    }

    /// 由 Orca 最近一次交来的状态算出卡片（简短名、专用终端、各行开着的编辑器窗口、隐藏都算上）和其中隐藏的工作树有几个，
    /// 再定列表底部块里的编辑器窗口：不属于任何工作树的那些（隐藏的工作树的窗口跟着它藏起来，不进块里）。
    /// Orca 断开时没有卡片，块里是全部编辑器窗口；刚启动还没拿到状态时块先空着，免得窗口先进块里、状态到了再跳回各行。
    /// 块里有本地目录的窗口时开着定时重扫（`POLL_TIMER`），没有了就停。块里变了返回真
    fn place_cards(&mut self) -> bool {
        let mut cards = match self.snap.as_ref().filter(|_| self.online) {
            Some(snap) => model::build_cards(snap, now_ms(), &|id| self.cfg.shown_name(id), &self.cfg.chats),
            None => Vec::new(),
        };
        let others = model::attach_editors(&mut cards, &self.wins);
        let others = if self.online && self.snap.is_none() { Vec::new() } else { others };
        self.hidden = model::hide_rows(&mut cards, &self.cfg.hidden, self.show_hidden);
        self.cards = cards;
        let local = |wins: &[editors::Win]| wins.iter().any(|w| w.path.is_some());
        if local(&others) != local(&self.others) {
            unsafe {
                if local(&others) {
                    SetTimer(Some(self.hwnd), POLL_TIMER, POLL_MS, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), POLL_TIMER);
                }
            }
        }
        let moved = others != self.others;
        self.others = others;
        moved
    }

    /// 重扫本机的编辑器窗口（认文件夹名时先认 Orca 工作树的目录名）；变了返回真
    fn scan_wins(&mut self) -> bool {
        let dirs = self.snap.as_ref().map(model::worktree_dirs).unwrap_or_default();
        let wins = (self.scan)(&mut self.scanner, &dirs);
        let changed = wins != self.wins;
        self.wins = wins;
        changed
    }

    /// 重扫本机的编辑器窗口；变了就重新挂到各行、重排底部块，重画（底栏的总窗数也跟着变）
    fn rescan(&mut self) {
        if self.scan_wins() {
            self.refresh_cards();
            self.invalidate();
        }
    }

    /// 系统的窗口事件：和编辑器窗口有关时（编辑器窗口到了前台、出现或改了标题，扫到过的窗口关了或藏了）稍后重扫。
    /// 浏览器等别的 Electron 程序的窗口不算：它们的标题一直在变
    fn editor_event(&mut self, ev: u32, w: HWND) {
        let relevant = match ev {
            // 窗口没了时问不到它是谁：只看是不是扫到过的
            EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE => self.wins.iter().any(|x| x.hwnd == w.0 as isize),
            _ => self.scanner.is_editor(w.0 as isize),
        };
        if relevant && !self.scan_due {
            self.scan_due = true;
            unsafe {
                SetTimer(Some(self.hwnd), SCAN_TIMER, SCAN_DELAY_MS, None);
            }
        }
    }

    /// 托管改了设置或日志：存下来，重算卡片，重画（抽屉里的内容也跟着变）；详情抽屉里的工作树被藏起来了就关上抽屉。
    /// 简短名可能清掉了：看有没有该自动取名的
    fn persist(&mut self) {
        config::save(&self.data, &self.cfg);
        self.log.save(&self.data);
        self.refresh_cards();
        self.close_gone_drawer();
        self.invalidate();
        self.name_due();
    }

    /// 详情抽屉里的工作树不在列表里了（被藏起来，或从 Orca 删掉了）：关上抽屉。托管抽屉不受影响
    fn close_gone_drawer(&mut self) {
        if matches!(self.drawer, Some((Panel::Detail(_), _))) && self.drawer_row().is_none() {
            self.close_drawer();
        }
    }

    /// Orca 最近一次交来的状态里已经没有的工作树：休眠过的记录不留
    fn forget_untried(&mut self) {
        let Some(snap) = &self.snap else { return };
        self.tried.retain(|(id, _)| snap.projects.iter().any(|p| p.rows.iter().any(|w| w.id == *id)));
    }

    /// 每分钟一次：设置里记着、Orca 里已经没有了的工作树（在 Deckline 之外删掉的，见 `manage::vanished`），连着两次都没有的，
    /// 清掉设置里关于它的一切（回收站、隐藏、手动的和自动取的简短名）。只看一次的话，Orca 重启时一时没列全的也会被当成删掉了。
    /// 正交给后台处理的不动（删完自有结果）；Orca 不在线、还没有状态时不看
    fn forget_gone(&mut self) {
        let Some(snap) = self.snap.as_ref().filter(|_| self.online) else { return };
        let missing: Vec<String> = manage::vanished(snap, &self.cfg).into_iter().filter(|id| !self.tending.contains(id)).collect();
        let (forget, wait): (Vec<String>, Vec<String>) = missing.into_iter().partition(|id| self.gone_before.contains(id));
        self.gone_before = wait;
        if forget.is_empty() {
            return;
        }
        for id in &forget {
            manage::forget(&mut self.cfg, id);
        }
        self.persist();
    }

    /// 回收站里的这个工作树正在从 Orca 删除（到期了，或关了删除安全保护）：这时不能再拿回
    fn removing(&self, id: &str) -> bool {
        self.tending.iter().any(|t| t == id) && self.cfg.bin.iter().any(|b| b.id == id)
    }

    /// 正在删、拿不回来了：底栏说一声，返回真
    fn refuse_removing(&mut self, id: &str) -> bool {
        if !self.removing(id) {
            return false;
        }
        self.notice = Some(manage::about(&self.label_of(id), tr("正在从 Orca 删除，拿不回来了", "being removed from Orca; it can no longer be taken back")));
        self.invalidate();
        true
    }

    /// 托管抽屉里撤销日志里的一条（正在删的回收站条目不撤）
    fn undo(&mut self, seq: u64) {
        let binned = self.log.entries.iter().find(|e| e.seq == seq && e.act == Act::Bin).map(|e| e.id.clone());
        if binned.is_some_and(|id| self.refuse_removing(&id)) {
            return;
        }
        if manage::undo(&mut self.log, &mut self.cfg, seq) {
            self.persist();
        }
    }

    /// 编号为 `id` 的工作树和它所在的项目（在 Orca 最近一次交来的状态里）
    fn worktree(&self, id: &str) -> Option<(&model::Project, &model::Worktree)> {
        self.snap.as_ref()?.projects.iter().find_map(|p| p.rows.iter().find(|w| w.id == id).map(|w| (p, w)))
    }

    /// 日志、回复里的名字；工作树已经不在 Orca 里时用编号
    fn label_of(&self, id: &str) -> String {
        self.worktree(id).map_or_else(|| id.to_string(), |(p, w)| manage::label(p, w, &self.cfg))
    }

    /// 用户在界面里隐藏、显示一个工作树（显示回收站里的就是拿回来；正在删的拿不回来）
    fn by_hand(&mut self, act: &Quick, id: &str) {
        if self.refuse_removing(id) {
            return;
        }
        let label = self.cfg.bin.iter().find(|b| b.id == id).map_or_else(|| self.label_of(id), |b| b.label.clone());
        manage::apply(act, id, &label, By::User, now_ms(), &mut self.cfg, &mut self.log);
        self.persist();
    }

    /// 编号 `id` 的行（`bar` 为真时是这个项目的通用对话栏）播一次 `kind` 效果，顶掉它正在播的
    fn flash(&mut self, id: &str, bar: bool, kind: FlashKind) {
        self.flashes.retain(|(i, b, ..)| !(i == id && *b == bar));
        self.flashes.push((id.to_string(), bar, kind, Instant::now()));
        self.invalidate();
        self.want_beat();
    }

    /// 刚取过名的行播一次扫光
    fn sweep(&mut self, id: &str) {
        self.flash(id, false, FlashKind::Named);
    }

    /// 有一闪而过的效果在播：行和对话栏上的，或芯片定位后项目块外的描边
    fn flashing(&self) -> bool {
        !self.flashes.is_empty() || self.locate.is_some()
    }

    /// 一闪而过的效果（连同定位后的描边）的一步：播完的拿掉，重画；还有在播的就要下一拍。都播完了、也没有别的动画时画完最后一帧，
    /// 交回绘图设备为连续绘制留着的缓冲（同 `tick_tween`）
    fn tick_flashes(&mut self) {
        if !self.flashing() {
            return;
        }
        self.flashes.retain(|(_, _, kind, at)| at.elapsed().as_secs_f32() < kind.secs());
        if self.locate.as_ref().is_some_and(|(_, at)| at.elapsed().as_secs_f32() >= LOCATE_SECS) {
            self.locate = None;
        }
        self.invalidate();
        if self.flashing() {
            self.want_beat();
        } else if self.tween.is_none() && self.scroll_at.is_none() && !self.drag_active() && !self.drawer_moving {
            self.paint();
            self.gfx.trim();
        }
    }

    /// `deckline` 命令（一行请求，回复交给 `reply`）：判断能不能做，取名、隐藏、显示当场做完回复；休眠、删除交给后台，结果回来再回复
    fn command(&mut self, line: &str, reply: Sender<String>) {
        let say = |reply: &Sender<String>, ok: bool, text: &str| {
            let _ = reply.send(link::reply(ok, text));
        };
        let (req, want, cwd) = match manage::parse(line) {
            Ok(req) => req,
            Err(usage) => return say(&reply, false, &usage),
        };
        let Some(snap) = self.snap.as_ref().filter(|_| self.online) else {
            return say(&reply, false, tr("Orca 未运行", "Orca is not running"));
        };
        let cmd = match req {
            Request::List => return say(&reply, true, &manage::list(snap, &self.cfg, &cwd)),
            Request::On(cmd) => cmd,
        };
        match manage::plan(cmd, want.as_deref(), &cwd, snap, &self.cfg) {
            Plan::Reply(Ok(text)) => say(&reply, true, &text),
            Plan::Reply(Err(text)) => say(&reply, false, &text),
            Plan::Do { id, label, .. } if self.tending.contains(&id) => say(&reply, false, &manage::in_hand(&label)),
            Plan::Do { cmd: Command::Sleep, id, label } => self.tend(Work::Sleep, id, label, Some(reply)),
            Plan::Do { cmd: Command::Delete, id, label } => self.tend(Work::Clean, id, label, Some(reply)),
            Plan::Do { cmd: Command::Now(act), id, label } => {
                let text = manage::apply(&act, &id, &label, By::Cli, now_ms(), &mut self.cfg, &mut self.log);
                if matches!(act, Quick::Name(_)) {
                    self.sweep(&id);
                }
                self.persist();
                say(&reply, true, &text);
            }
        }
    }

    /// 交给后台托管一个工作树（休眠、查工作区、删除）；`reply` 是等着回复的命令（Deckline 按策略自己做的为空）
    fn tend(&mut self, make: fn(Tend) -> Work, id: String, label: String, reply: Option<Sender<String>>) {
        let ticket = reply.map(|r| {
            self.next_ticket += 1;
            self.tickets.insert(self.next_ticket, r);
            self.next_ticket
        });
        let t = Tend { id: id.clone(), label, ticket };
        if self.cmd.send(Cmd::Work(make(t))).is_ok() {
            self.tending.push(id);
        } else {
            self.answer(ticket, false, worker_gone());
        }
    }

    /// 回复等着的命令（没有等着的不回）
    fn answer(&mut self, ticket: Option<u64>, ok: bool, text: &str) {
        if let Some(reply) = ticket.and_then(|t| self.tickets.remove(&t)) {
            let _ = reply.send(link::reply(ok, text));
        }
    }

    /// 一件托管做完：不再算在做；是命令做的算命令，否则算自动
    fn done(&mut self, t: &Tend) -> By {
        self.tending.retain(|id| *id != t.id);
        if t.ticket.is_some() { By::Cli } else { By::Auto }
    }

    /// 记一条托管日志并存下来，重画（设置没变、不用重算卡片时用；变了的用 `persist`）
    fn record(&mut self, by: By, act: Act, t: &Tend, text: &str) {
        self.log.add(now_ms(), New { by, act, id: &t.id, label: &t.label, text, before: None });
        self.log.save(&self.data);
        self.invalidate();
    }

    /// 休眠完：记日志、回复命令、马上同步。成功失败都记下它当时的最近活动，活动变了才再自动休眠它
    /// （没成的不至于每分钟再试；Orca 说休眠了而它的状态还没跟上时，也不至于再休眠一次）
    fn slept(&mut self, t: Tend, result: std::result::Result<(), String>) {
        let by = self.done(&t);
        if let Some((_, w)) = self.worktree(&t.id) {
            let at = w.last_activity;
            self.tried.retain(|(id, _)| *id != t.id);
            self.tried.push((t.id.clone(), at));
        }
        match result {
            Ok(()) => {
                self.record(by, Act::Sleep, &t, "");
                self.answer(t.ticket, true, &manage::about(&t.label, tr("已休眠", "slept")));
                let _ = self.cmd.send(Cmd::Sync);
            }
            Err(why) => self.answer(t.ticket, false, &manage::about(&t.label, &why)),
        }
    }

    /// 删除前查完工作区：干净的进回收站（关了删除安全保护时直接删）；有改动的不删，记下来等用户处理。
    /// 查的那几秒里又有代理动起来了的也不删
    fn checked(&mut self, t: Tend, result: std::result::Result<bool, String>) {
        let busy = self.worktree(&t.id).is_some_and(|(_, w)| !manage::deletable(w));
        match result {
            Ok(true) if busy => {
                self.done(&t);
                self.answer(t.ticket, false, &manage::about(&t.label, manage::busy_not_deleted()));
            }
            // 还算在做：删完（`removed`）才放手
            Ok(true) if !self.cfg.policy.safe_delete => {
                if self.cmd.send(Cmd::Work(Work::Remove(t.clone()))).is_err() {
                    self.done(&t);
                    self.answer(t.ticket, false, worker_gone());
                }
            }
            Ok(true) => {
                let by = self.done(&t);
                let text = manage::bin(&t.id, &t.label, by, now_ms(), &mut self.cfg, &mut self.log);
                self.persist();
                self.answer(t.ticket, true, &text);
            }
            Ok(false) => {
                let by = self.done(&t);
                let why = manage::dirty(false);
                self.record(by, Act::Refused, &t, why);
                self.notice = Some(manage::about(&t.label, why));
                self.answer(t.ticket, false, &manage::about(&t.label, why));
            }
            Err(why) => {
                self.done(&t);
                self.answer(t.ticket, false, &manage::about(&t.label, &why));
            }
        }
    }

    /// 删除结束：删掉了，设置里不再留它；连不上 Orca 的留在回收站下次再删；Orca 不肯删的记下原因，
    /// 原来在回收站里的拿出来、显示出来（关了删除安全保护直接删的，原来隐藏着就还隐藏着）
    fn removed(&mut self, t: Tend, result: std::result::Result<(), Unremoved>) {
        let by = self.done(&t);
        let binned = self.cfg.bin.iter().any(|b| b.id == t.id);
        let why = match result {
            Ok(()) => {
                manage::forget(&mut self.cfg, &t.id);
                self.log.add(now_ms(), New { by, act: Act::Delete, id: &t.id, label: &t.label, text: "", before: None });
                self.persist();
                self.answer(t.ticket, true, &manage::about(&t.label, tr("已从 Orca 删除，分支保留", "removed from Orca; branch kept")));
                let _ = self.cmd.send(Cmd::Sync);
                return;
            }
            Err(Unremoved::Offline) => return self.answer(t.ticket, false, &manage::about(&t.label, tr("连不上 Orca，没有删除", "Orca is unreachable; not deleted"))),
            Err(Unremoved::Dirty) => manage::dirty(binned).to_string(),
            Err(Unremoved::Failed(w)) => {
                let taken = if binned { tr("，已拿出回收站", "; taken out of the bin") } else { "" };
                format!("{}{}{taken}", tr("Orca 没删掉", "Orca did not remove it"), config::paren(&w))
            }
        };
        if binned {
            manage::restore(&mut self.cfg, &t.id);
        }
        self.log.add(now_ms(), New { by, act: Act::Refused, id: &t.id, label: &t.label, text: &why, before: None });
        self.notice = Some(manage::about(&t.label, &why));
        self.persist();
        self.answer(t.ticket, false, &manage::about(&t.label, &why));
    }

    /// Orca 查出分支里没有要合并的东西的工作树：现在还能自动隐藏的隐藏起来，记成自动的
    fn merged(&mut self, ids: &[String]) {
        self.scanning = false;
        let Some(snap) = &self.snap else { return };
        let hide: Vec<(String, String)> = manage::still_hideable(snap, &self.cfg, ids, now_ms()).into_iter().map(|(p, w)| (w.id.clone(), manage::label(p, w, &self.cfg))).collect();
        for (id, label) in &hide {
            self.cfg.hidden.insert(id.clone());
            self.log.add(now_ms(), New { by: By::Auto, act: Act::Hide, id, label, text: tr("分支已合并", "branch merged"), before: None });
        }
        if !hide.is_empty() {
            self.persist();
        }
    }

    /// 每分钟一次：按策略自动休眠闲置的、到时查已合并的、真删回收站里到期的。Orca 不在线、还没有状态时不做
    fn tend_policies(&mut self) {
        let Some(snap) = self.snap.as_ref().filter(|_| self.online) else { return };
        let now = now_ms();
        let idle: Vec<String> = manage::idle(snap, &self.cfg, now, &self.tried).into_iter().map(|(id, _)| id).filter(|id| !self.tending.contains(id)).collect();
        let due: Vec<config::Binned> = manage::expired(snap, &self.cfg, now).into_iter().filter(|b| !self.tending.contains(&b.id)).collect();
        let scan = (!self.scanning && self.scanned.is_none_or(|t| t.elapsed() >= SCAN_EVERY)).then(|| manage::merge_candidates(snap, &self.cfg, now)).filter(|ids| !ids.is_empty());
        for id in idle {
            let label = self.label_of(&id);
            self.tend(Work::Sleep, id, label, None);
        }
        for b in due {
            self.tend(Work::Remove, b.id, b.label, None);
        }
        if let Some(ids) = scan
            && self.cmd.send(Cmd::Work(Work::Scan(ids))).is_ok()
        {
            self.scanning = true;
            self.scanned = Some(Instant::now());
        }
    }

    /// 看有没有该自动取名的（Orca 每次交来新状态、每分钟、刚打开开关时）：记下首轮提问，有该取的就交给后台取一批。
    /// Orca 不在线、还没有状态、开关关着、上一批没回来时不交
    fn name_due(&mut self) {
        let Some(snap) = self.snap.as_ref().filter(|_| self.online) else { return };
        if let Some(job) = self.namer.next(snap, &self.cfg, now_ms())
            && self.cmd.send(Cmd::Work(Work::Name(job))).is_err()
        {
            self.namer.abandon();
        }
    }

    /// 一个工作树的自动取名回来了：取到的记进设置，名字变了的记日志、播扫光（这期间手动取过名的不记日志也不播）；
    /// 这期间它从 Orca 没了、进了回收站的不记。找不到 Claude Code 时底栏说一次。之后看下一个
    fn auto_named(&mut self, job: naming::Job, took: naming::Took) {
        let now = now_ms();
        match took {
            naming::Took::Named { name, orca } => {
                self.namer.finish(&job.id, true, now);
                let gone = self.worktree(&job.id).is_none() || self.cfg.bin.iter().any(|b| b.id == job.id);
                if !gone {
                    if naming::record(&mut self.cfg, &job, &name, orca, now) && !self.cfg.names.contains_key(&job.id) {
                        let label = self.label_of(&job.id);
                        self.log.add(now, New { by: By::Auto, act: Act::Name, id: &job.id, label: &label, text: &name, before: None });
                        self.sweep(&job.id);
                    }
                    // 存下来、重算卡片，接着看下一个
                    return self.persist();
                }
            }
            naming::Took::NoClaude => {
                self.namer.finish(&job.id, false, now);
                if self.namer.warn_once() {
                    self.notice = Some(tr("没找到 Claude Code，自动取名没做", "Claude Code was not found; auto naming did nothing").to_string());
                    self.invalidate();
                }
            }
            naming::Took::Failed(_) => self.namer.finish(&job.id, false, now),
        }
        self.name_due();
    }

    /// 底栏右端的占用：Deckline 自己的私有工作集
    fn update_usage(&mut self) {
        let usage = format!("{:.1} MB", sys::memory().private_working_set as f64 / 1_048_576.0);
        if usage != self.usage {
            self.usage = usage;
            self.invalidate();
        }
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
        self.tick_drawer();
        self.tick_flashes();
        self.tick_dock();
        if self.drag_active() {
            self.invalidate();
        }
    }

    /// 详情抽屉滑出的一步：重画；还没滑到头就要下一拍。滑到头就停：最后一帧当场画掉，没有别的动画时交回连续绘制攒下的缓冲
    fn tick_drawer(&mut self) {
        let Some((_, at)) = &self.drawer else { return };
        if !self.drawer_moving {
            return;
        }
        self.invalidate();
        if at.elapsed().as_secs_f32() < DRAWER_SECS {
            return self.want_beat();
        }
        self.drawer_moving = false;
        self.paint();
        if self.tween.is_none() && self.scroll_at.is_none() && !self.drag_active() && !self.flashing() {
            self.gfx.trim();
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
        if self.scroll_at.is_none() && !self.drag_active() && !self.flashing() {
            self.paint();
            self.gfx.trim();
        }
    }

    /// 拖动中鼠标靠近列表区上下边时自动滚动的一步：越靠边越快；滚动了就重算落点、重画。还能接着滚就要下一拍，滚到头或离开边上就停
    fn tick_edge(&mut self) {
        let list = self.list();
        let Some(d) = self.drag.as_mut().filter(|d| d.active) else { return };
        let speed = edge_speed(d.cursor_y, list);
        let now = Instant::now();
        let secs = d.edge_at.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        d.edge_at = (speed != 0.0).then_some(now);
        if speed == 0.0 {
            return;
        }
        let to = view::clamp_scroll(self.scroll + speed * secs, self.content_h, list);
        if to != self.scroll {
            (self.scroll, self.scroll_to) = (to, to);
            self.retarget();
            self.invalidate();
        }
        if view::clamp_scroll(to + speed.signum(), self.content_h, list) != to {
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

    /// 按住滚动条的滑块移动：滑块跟着鼠标上下走（按下时抓在滑块的哪一点就一直是那一点），列表直接滚到对应的位置，不走滚动动画；
    /// 画面上的位置变了才重画。在拖滑块时返回真（这时没有悬停）
    fn thumb_move(&mut self, pt: POINT) -> bool {
        let Some(grab) = self.thumb_grab else { return false };
        let (list, s) = (self.list(), scale(self.hwnd));
        let to = view::thumb_scroll(self.content_h, pt.y as f32 / s - grab, list);
        if view::shown_scroll(to, self.content_h, list, s) != view::shown_scroll(self.scroll, self.content_h, list, s) {
            self.invalidate();
        }
        self.scroll = to;
        self.scroll_to = to;
        true
    }

    /// 松开滚动条的滑块（左键抬起、鼠标被别的窗口抢走）：滑块回到平时的样子；没有别的动画时画完这一帧，
    /// 交回这一阵连续绘制攒下的缓冲（同 `tick_scroll`）
    fn let_go_thumb(&mut self) {
        if self.thumb_grab.take().is_none() {
            return;
        }
        self.invalidate();
        if self.scroll_at.is_none() && self.tween.is_none() && !self.drag_active() && !self.flashing() {
            self.paint();
            self.gfx.trim();
        }
    }

    /// 按鼠标此刻的位置重算拖动的落点（编排不会变的落点不算）；落点变了，插入处的空隙就从此刻画着的位置滑过去
    fn retarget(&mut self) {
        let list = self.list();
        let s = scale(self.hwnd);
        let Some(d) = &self.drag else { return };
        let y = d.cursor_y - list.0 + view::shown_scroll(self.scroll, self.content_h, list, s);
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
            let list = self.list();
            self.content_h = view::content_height(&placed, self.listed.len());
            self.scroll = view::clamp_scroll(self.scroll, self.content_h, list);
            self.scroll_to = view::clamp_scroll(self.scroll_to, self.content_h, list);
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
        let (Some(name), Some(split)) = (self.rect_of(&Hit::Name(id.into())), self.rect_of(&Hit::Split(id.into()))) else { return };
        let Some(group) = self.cfg.deck.groups().find(|g| g.id == id) else { return };
        let mid = (name.top + name.bottom) / 2.0;
        let area = D2D_RECT_F { left: name.left - RENAME_PAD, top: mid - RENAME_H / 2.0, right: split.left - RENAME_PAD, bottom: mid + RENAME_H / 2.0 };
        let req = input::Request {
            rect: self.screen_rect(&area),
            font_px: (SIZE_GROUP * scale(self.hwnd)).round() as i32,
            bold: true,
            colors: [rgb(self.theme.raised), rgb(self.theme.text), rgb(self.theme.accent)],
            text: group.name.clone(),
            live: false,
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
                // 工作树变了，编辑器窗口标题里的文件夹名可能认得出新的了：先重扫
                Msg::Data(snap) => {
                    let ids: Vec<&str> = snap.projects.iter().map(|p| p.id.as_str()).collect();
                    self.cfg.deck.adopt(&ids);
                    // 头一次拿到状态时、断开后重连拿到的第一份状态不播：断开期间变的不是刚变的，一起播会闪一片
                    let fresh = self.snap.is_some() && self.online;
                    changed |= !self.online;
                    self.online = true;
                    self.snap = Some(snap);
                    changed |= self.scan_wins();
                    let old = std::mem::take(&mut self.cards);
                    changed |= self.place_cards();
                    let came = if fresh { arrivals(&old, &self.cards) } else { Vec::new() };
                    for (id, bar, kind) in came {
                        self.flash(&id, bar, kind);
                    }
                    changed |= self.rebuild();
                    self.redrag();
                    self.forget_untried();
                    self.close_gone_drawer();
                    self.name_due();
                }
                // 断线后列表只剩本机全部编辑器窗口（见 `place_cards`），详情抽屉关上；底栏提示随断开消失，只显示「Orca 未运行」。正在拖的放弃。
                // Orca 退出了（盯着的主窗口不在了）就不再盯着它，重启后的新 Orca 再盯上；只是一时没回话、主窗口还在的照旧贴着
                Msg::Offline => {
                    changed |= self.online || self.notice.is_some();
                    self.online = false;
                    self.notice = None;
                    self.cancel_drag();
                    changed |= self.place_cards() | self.rebuild();
                    self.close_gone_drawer();
                    if !self.pair.as_ref().and_then(|p| p.win()).is_some_and(|w| unsafe { IsWindow(Some(w)).as_bool() }) {
                        self.pair = None;
                    }
                }
                // 改名的输入框关了：改好了就改编排
                Msg::Renamed(id, text) => {
                    self.renaming = false;
                    if let Some(text) = text {
                        self.reshape(|d| d.rename(&id, &text));
                    }
                }
                // 改简短名的输入框关了：改了就存成手动的名字（锁定），行和抽屉里的标题随之换；
                // 改成空的就清掉手动的名字，回到自动取的名字（没有时是提问首句或目录名），自动取名可以再给它取
                Msg::Named(id, text) => {
                    self.renaming = false;
                    if let Some(text) = text
                        && self.cfg.set_name(&id, &text)
                    {
                        config::save(&self.data, &self.cfg);
                        self.refresh_cards();
                        self.sweep(&id);
                        self.name_due();
                    }
                }
                Msg::Typed(text) => self.set_filter(Filter { query: text, ..self.filter.clone() }),
                // 搜索框关了：Esc 清掉关键词
                Msg::SearchClosed(keep) => {
                    self.searching = false;
                    if !keep {
                        self.set_filter(Filter { query: String::new(), ..self.filter.clone() });
                    }
                }
                Msg::Composed(pid, out) => self.composed(pid, out),
                // 发完一句话：新开了专用终端就记下它（它的会话从此归通用对话栏）；成功了马上同步一次，失败在底栏说原因
                Msg::Said { project, agent, result } => {
                    self.sending.retain(|p| *p != project);
                    match result {
                        Ok(pane) => {
                            self.drafts.remove(&project);
                            if let Some(pane) = pane {
                                self.cfg.set_chat(&project, &agent, &pane);
                                config::save(&self.data, &self.cfg);
                                self.refresh_cards();
                            }
                            self.notice = None;
                            let _ = self.cmd.send(Cmd::Sync);
                        }
                        Err(unsaid) => {
                            if unsaid.typed {
                                self.drafts.remove(&project);
                            }
                            self.notice = Some(unsaid.hint);
                        }
                    }
                    changed = true;
                }
                Msg::Branched { project, name, result } => {
                    self.sending.retain(|p| *p != project);
                    self.notice = Some(match result {
                        Ok(()) => {
                            self.drafts.remove(&project);
                            format!("{}{name}", tr("已开启工作树 ", "Started worktree "))
                        }
                        Err(hint) => hint,
                    });
                    let _ = self.cmd.send(Cmd::Sync);
                    changed = true;
                }
                Msg::Jumped(result) => {
                    if let Some(pid) = self.jumped(result) {
                        raise = Some(pid);
                    }
                }
                Msg::Cli(line, reply) => self.command(&line, reply),
                Msg::Slept(t, result) => self.slept(t, result),
                Msg::Checked(t, result) => self.checked(t, result),
                Msg::Removed(t, result) => self.removed(t, result),
                Msg::Merged(ids) => self.merged(&ids),
                Msg::AutoNamed(job, took) => self.auto_named(job, took),
                Msg::CleanedUp(result) => self.cleaned_up(result),
                // 额度、唤醒、用量的结果：工作台上微条看得见的变了才重画，「用量」页上有变化就重画
                Msg::Meter(got) => {
                    let before = view::face(&self.gauge());
                    let fresh = self.meter.got(got, self.cfg.ping);
                    changed |= match self.page {
                        view::Page::Desk => view::face(&self.gauge()) != before,
                        view::Page::Usage => fresh,
                    };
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

    /// 滚轮滚动列表：定下要滚到的位置，不超出内容两端，由滚动动画平滑滚过去（见 `scroll_toward`）。`notches` 是滚轮格数，为正是向上滚
    fn wheel(&mut self, notches: f32) {
        // 连滚几格时从上一个目标接着算；过渡动画中目标可能还在内容之外（等着内容长高），先收回来，免得这一格白滚
        let list = self.list();
        let from = view::clamp_scroll(self.scroll_to, self.content_h, list);
        let to = view::clamp_scroll(from - notches * WHEEL_STEP, self.content_h, list);
        self.scroll_toward(to);
    }

    /// 让滚动动画平滑滚到 `to`；已经是这个目标时什么都不做。停着时滚动动画从这里开始：记下起点的时刻，要显示器刷新的第一拍；已经在滚就只改目标
    fn scroll_toward(&mut self, to: f32) {
        if to != self.scroll_to {
            if self.scroll_at.is_none() {
                self.scroll_at = Some(Instant::now());
                self.want_beat();
            }
            self.scroll_to = to;
        }
    }

    /// 定位到项目 `pid`（态势条上的芯片、折叠分组头上的项目标签）：它被筛选或搜索整个筛掉时先清掉筛选和搜索，否则筛选不动；
    /// 它折叠着、或在折叠的分组里时展开（各块滑到新位置）；列表滚到它整个露出来（见 `view::reveal_scroll`），外面描一圈强调色
    fn locate(&mut self, pid: &str) {
        // 芯片还在画面上、项目刚从 Orca 里没了：什么都不动，筛选也不清
        if !self.cards.iter().any(|c| c.id == pid) {
            return;
        }
        if self.filter.active() && !model::filter_cards(&self.cards, &self.filter).iter().any(|c| c.id == pid) {
            self.set_filter(Filter::default());
        }
        let project = Key::Project(pid.to_string());
        let group = self.cfg.deck.group_of(pid).map(|g| Key::Group(g.to_string()));
        self.reshape(|d| {
            let mut changed = false;
            for key in std::iter::once(&project).chain(group.as_ref()) {
                if d.is_folded(key) {
                    changed |= d.toggle(key);
                }
            }
            changed
        });
        let placed = board::place(&self.blocks, None);
        if let Some(span) = placed.iter().find(|p| p.key == project).map(|p| p.span) {
            let to = view::reveal_scroll(span, self.scroll_to, view::content_height(&placed, self.listed.len()), self.list());
            self.scroll_toward(to);
        }
        self.locate = Some((pid.to_string(), Instant::now()));
        self.invalidate();
        self.want_beat();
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
        let (list, s) = (self.list(), scale(self.hwnd));
        if view::shown_scroll(next, self.content_h, list, s) != view::shown_scroll(self.scroll, self.content_h, list, s) {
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
        if self.tween.is_none() && !self.drag_active() && !self.flashing() {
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

    /// 列表区的上沿和下沿（DIP，窗口坐标）：上沿取最近一帧的
    fn list(&self) -> (f32, f32) {
        (self.list_top, self.client_h() - STATUS_H)
    }

    /// 画额度、唤醒和用量要的（见 `view::Gauge`）
    fn gauge(&self) -> view::Gauge<'_> {
        let c = &self.cfg;
        view::Gauge { meter: &self.meter, tz: c.tz, alert: c.alert, cache_read: c.cache_read, weekly: c.weekly, ping: c.ping, mix: self.mix, sel: self.sel }
    }

    /// 进「用量」页，滚到 `section` 那一段（已经在这一页时只滚过去）：先记下工作台的滚动位置，收起拖动、抽屉和弹层，马上扫一次对话记录
    fn open_usage(&mut self, section: view::Section) {
        if self.page == view::Page::Desk {
            self.parked = self.scroll_to;
            self.page = view::Page::Usage;
            self.cancel_drag();
            self.close_drawer();
            self.meter.scan();
        }
        self.pop = None;
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let to = view::section_top(&self.gauge(), rc.right as f32 / scale(self.hwnd), section);
        (self.scroll, self.scroll_to, self.scroll_at) = (to, to, None);
        self.invalidate();
    }

    /// 回工作台，滚回进「用量」页之前的地方
    fn close_usage(&mut self) {
        self.page = view::Page::Desk;
        (self.scroll, self.scroll_to, self.scroll_at) = (self.parked, self.parked, None);
        self.invalidate();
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

    /// 记住窗口现在在哪块显示器上、占它工作区的哪一部分，写进设置文件。吸顶着时不记：普通时的位置留着，吸顶另有记录
    fn save_rect(&mut self) {
        if self.dock.is_some() {
            return;
        }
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

    /// 鼠标（屏幕坐标 `lp`）在窗口的哪个部位：八个方向的缩放边、顶栏空白处的拖动区，或普通内容。
    /// 滚动条的滑块贴着右边，压在右边的缩放边上：按在滑块上是拖滑块，右边别处照样能缩放
    fn nc_hit(&self, lp: LPARAM) -> LRESULT {
        let p = lparam_pt(lp);
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let s = scale(self.hwnd);
        // 整个窗口都是客户区，窗口左上角就是客户区原点
        let c = POINT { x: p.x - r.left, y: p.y - r.top };
        // 吸顶着不能改尺寸；收起、滑动时也不能拖，展开后能按住顶栏空白处拖（向下拖离就解除）
        if let Some(d) = &self.dock {
            let caption = d.expanded() && (c.y as f32) < TOPBAR_H * s && self.hit_at(c).is_none();
            return LRESULT(if caption { HTCAPTION } else { HTCLIENT } as isize);
        }
        let code = match edge_of((p.x, p.y), (r.left, r.top, r.right, r.bottom), (EDGE * s) as i32) {
            Edge::Right if self.hit_at(c) == Some(&Hit::Scrollbar) => HTCLIENT,
            Edge::TopLeft => HTTOPLEFT,
            Edge::TopRight => HTTOPRIGHT,
            Edge::BottomLeft => HTBOTTOMLEFT,
            Edge::BottomRight => HTBOTTOMRIGHT,
            Edge::Left => HTLEFT,
            Edge::Right => HTRIGHT,
            Edge::Top => HTTOP,
            Edge::Bottom => HTBOTTOM,
            Edge::None => {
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
            // 有跳转成功：把 Orca 的窗口切到前台（最小化的先还原），本窗口随之失去激活；Deckline 自己的窗口不动。
            // Orca 在线时（锁定着）盯上它、贴过去；Orca 退出了、不再盯着时，跟着它藏起的显示出来
            WM_APP_WAKE => {
                let raise = app().drain();
                if let Some(pid) = raise
                    && let Some(orca) = sys::orca_window(pid)
                {
                    sys::raise(orca);
                }
                track_orca(hwnd);
                if app().pair.is_none() {
                    untuck(hwnd);
                }
            }
            pair::WM_APP_ORCA => orca_event(hwnd, wp.0 as u32, HWND(lp.0 as _)),
            WM_APP_LOCK => lock(hwnd, app().cfg.unlocked),
            WM_APP_SETTLE => settle(hwnd),
            // 每分钟重算一次相对时间，文字变了才重画
            WM_TIMER if wp.0 == HOVER_TIMER => app().hovered(),
            WM_TIMER if wp.0 == LEAVE_TIMER => app().check_leave(),
            WM_TIMER if wp.0 == SCAN_TIMER => {
                let _ = KillTimer(Some(hwnd), SCAN_TIMER);
                let a = app();
                a.scan_due = false;
                a.rescan();
            }
            WM_TIMER if wp.0 == POLL_TIMER => app().rescan(),
            WM_APP_EDITOR => app().editor_event(wp.0 as u32, HWND(lp.0 as _)),
            WM_APP_RAISE => {
                sys::raise(HWND(wp.0 as _));
            }
            WM_TIMER if wp.0 == MINUTE_TIMER => {
                let a = app();
                a.refresh_cards();
                a.forget_gone();
                a.tend_policies();
                a.name_due();
                a.update_usage();
                // 额度、唤醒和打卡藏在托盘里时照常；对话记录只在窗口看得见时扫
                a.meter.tick(a.cfg.ping);
                if a.visible() {
                    a.meter.scan();
                }
            }
            gfx::WM_APP_FRAME => app().beat(wp.0 != 0),
            // 用默认程序打开清理报告：打开了就不再显示它的路径，打不开在底栏说
            WM_APP_OPEN => {
                let path = app().report.as_ref().map(|(path, _)| path.clone());
                if let Some(path) = path {
                    let opened = sys::open(&path);
                    let a = app();
                    if opened {
                        a.report = None;
                    } else {
                        a.notice = Some(format!("{}{}", tr("打不开报告", "Could not open the report"), config::paren(&path.to_string_lossy())));
                    }
                    a.invalidate();
                }
            }
            // 弹层、抽屉开着时列表被盖住，不滚
            WM_MOUSEWHEEL if app().pop.is_none() && app().drawer.is_none() => app().wheel((wp.0 >> 16) as i16 as f32 / 120.0),
            WM_MOUSEMOVE => {
                let a = app();
                // 要收到鼠标离开窗口的消息，得先申请跟踪（每次离开后失效）；离开的消息是投递来的，不会嵌套
                if !a.tracking {
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut track);
                    a.tracking = true;
                }
                // 拖滑块、拖动时没有悬停
                let pt = lparam_pt(lp);
                let hit = if a.thumb_move(pt) || a.drag_move(pt) { None } else { a.hit_at(pt).cloned() };
                a.hover(hit);
                // 吸顶着：收起时停在触发条上等着滑出；展开时鼠标在客户区里，不用看它离开没有
                a.hover_strip();
                if a.dock.as_ref().is_some_and(|d| d.expanded()) {
                    a.stop_leave();
                }
            }
            // 吸顶展开着、鼠标在顶栏的拖动区上（非客户区）：申请跟踪它离开，从这里移出窗口时也知道（离开客户区的跟踪管不到这里）
            WM_NCMOUSEMOVE => {
                let a = app();
                if !a.nc_tracking && a.dock.as_ref().is_some_and(|d| d.expanded()) {
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
                    a.nc_tracking = TrackMouseEvent(&mut track).is_ok();
                }
            }
            WM_NCMOUSELEAVE => {
                let a = app();
                a.nc_tracking = false;
                a.watch_leave();
            }
            // Esc 关掉弹层、抽屉，放弃正在进行的拖动
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => app().escape(),
            // 鼠标离开客户区（到了窗口外，或顶栏的拖动区上）：吸顶展开着就开始看它是不是离开了窗口
            WM_MOUSELEAVE => {
                let a = app();
                a.tracking = false;
                a.hover(None);
                a.watch_leave();
            }
            // 吸顶收起着被激活（点了托盘图标、再次启动 Deckline）：滑出；失去激活：展开着就看鼠标是不是已经离开了。
            // 贴合着 Orca 时被激活：Orca 跟上来、紧挨在 Deckline 后面
            WM_ACTIVATE => {
                let a = app();
                if wp.0 & 0xFFFF == 0 {
                    a.watch_leave();
                } else {
                    a.open_dock();
                    if let Some(orca) = a.pair.as_ref().and_then(|p| p.win()) {
                        sys::behind(orca, hwnd, false);
                    }
                }
            }
            // 贴合着 Orca、自己正被拖动或缩放：Orca 跟着（见 `pair::follow`）；接着交给系统的默认处理（它再送来 WM_SIZE、WM_MOVE）
            WM_WINDOWPOSCHANGED => {
                let a = app();
                if let (Some((_, sizing, _)), Some(p)) = (a.moving, &mut a.pair)
                    && let Some(orca) = p.win()
                {
                    let to = pair::follow(sys::window_rect(hwnd), p.heading(orca), sizing);
                    p.send(orca, to);
                }
            }
            // 吸顶的窗口改高（滑出前长高、收起后缩成触发条）：先在借用里准备好，放开后再改，改好了接着做
            WM_APP_DOCK => {
                let resize = app().dock_resize();
                if let Some((grow, (x, y, w, h))) = resize {
                    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                    app().dock_resized(grow);
                }
            }
            // 藏到托盘时后台放慢同步，显示出来时立即同步一次
            WM_SHOWWINDOW => {
                let a = app();
                a.shown = wp.0 != 0;
                let _ = a.cmd.send(Cmd::Pace(a.shown));
            }
            WM_SIZE => {
                let a = app();
                let minimized = wp.0 as u32 == SIZE_MINIMIZED;
                // 最小化时尺寸是 0x0，不改交换链，还原后再按新尺寸重画。吸顶着时交换链的大小由吸顶自己管（见 `dock_resize`），
                // 滑动中不重画；从最小化还原成展开的，看鼠标是不是已经离开了
                if !minimized {
                    if a.dock.is_none()
                        && let Some(s) = &a.surf
                    {
                        let _ = a.gfx.resize(&s.swap, (lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
                    }
                    if !a.dock.as_ref().is_some_and(|d| d.sliding()) {
                        a.invalidate();
                    }
                    a.watch_leave();
                }
            }
            // 换到缩放比例不同的显示器：交换链按新尺寸重建。先丢掉旧的，再按系统给的矩形移动窗口，
            // 移动时同步送回的 WM_SIZE 就不会再去改旧的。
            // 吸顶着、正被拖着：宽、高按新比例换，照系统给的矩形（松手时再看吸顶到哪）；没在拖（改了缩放比例、显示器拔掉了）：不用系统给的矩形，
            // 按在工作区里的比例重新贴在顶边（见 `Dock::refit`）。贴合着 Orca 的，放开这一次摆放之后按新的宽重新摆好：缩放比例可能就是摆放时
            // 挪窗口换的，接着在里面摆会在两块显示器之间来回换；Orca 正被拖着时不摆，它下一次挪动时 Deckline 自然跟上
            WM_DPICHANGED => {
                let a = app();
                a.surf = None;
                let r = &*(lp.0 as *const RECT);
                let mut rect = (r.left, r.top, r.right - r.left, r.bottom - r.top);
                let s = (wp.0 & 0xFFFF) as f32 / 96.0;
                if let Some(d) = &mut a.dock {
                    if a.moving.is_some() {
                        d.rescale(s);
                    } else {
                        let here = sys::monitor_of(r);
                        d.refit(&sys::monitors(), (&here.0, here.1), min_size(s), s);
                        rect = if d.collapsed() { d.strip_rect() } else { d.full_rect() };
                    }
                }
                let _ = SetWindowPos(hwnd, None, rect.0, rect.1, rect.2, rect.3, SWP_NOZORDER | SWP_NOACTIVATE);
                if !app().pair.as_ref().is_some_and(|p| p.moving.is_some()) {
                    let _ = PostMessageW(Some(hwnd), WM_APP_SETTLE, WPARAM(0), LPARAM(0));
                }
            }
            // 显示器接上、拔下，分辨率变了：吸顶着的重新贴到顶边（见 `refit_dock`），贴合着 Orca 的重新摆好
            WM_DISPLAYCHANGE => {
                let moved = app().refit_dock();
                if let Some((x, y, w, h)) = moved {
                    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                settle(hwnd);
            }
            // 拖动或缩放开始：记下窗口原来在哪；贴合着 Orca 时右缘最远到 Orca 收到最窄时的左缘（Orca 缩放时右缘不动）
            WM_ENTERSIZEMOVE => {
                let a = app();
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                let reach = a.pair.as_ref().and_then(|p| p.win().map(|orca| p.heading(orca).2 - sys::min_width(orca)));
                a.moving = Some((r, false, reach.unwrap_or(i32::MAX)));
            }
            // 缩放时记一笔；拖右缘时不越过记下的最远处：Orca 不肯再窄，会被挤出工作区
            WM_SIZING => {
                if let Some(m) = &mut app().moving {
                    m.1 = true;
                    if matches!(wp.0 as u32, WMSZ_RIGHT | WMSZ_TOPRIGHT | WMSZ_BOTTOMRIGHT) {
                        let r = &mut *(lp.0 as *mut RECT);
                        r.right = r.right.min(m.2);
                    }
                }
            }
            // 拖动或缩放结束：记住位置和尺寸，拖到屏幕上缘的吸顶、向下拖离顶边的解除（见 `end_move`）。最小化不发这条消息，记下的总是正常显示时的矩形。
            // 贴合着 Orca 的，按松手的地方把两窗摆好（Orca 放不下就挪、收窄它）
            WM_EXITSIZEMOVE => {
                let moved = app().end_move();
                if let Some(p) = moved {
                    place(hwnd, &p);
                    app().placed(p.then);
                }
                settle(hwnd);
            }
            // 顶栏的 ×、Alt+F4：只藏到托盘，不销毁窗口（退出走托盘菜单）
            WM_CLOSE => {
                hide(hwnd);
                return LRESULT(0);
            }
            WM_APP_SHOW => show(hwnd),
            // 托盘图标：左键显示、藏起，右键弹菜单。双击送来两次左键抬起，第二次不算：双击和单击一样只切一次
            WM_APP_TRAY => match (lp.0 & 0xFFFF) as u32 {
                WM_LBUTTONDBLCLK => app().tray_dbl = true,
                WM_LBUTTONUP => {
                    if !std::mem::take(&mut app().tray_dbl) {
                        toggle(hwnd);
                    }
                }
                WM_RBUTTONUP => tray_menu(hwnd),
                _ => {}
            },
            // 资源管理器重启了：托盘图标要重新放
            _ if msg == TASKBAR_CREATED.load(Relaxed) => put_tray(hwnd),
            // 上次其实放上了、只是没等到回话时，再放会失败：先试着改它
            WM_TIMER if wp.0 == TRAY_TIMER => {
                if tray(hwnd, NIM_MODIFY) || tray(hwnd, NIM_ADD) {
                    let _ = KillTimer(Some(hwnd), TRAY_TIMER);
                }
            }
            // 外部要它退出（量测脚本），或注销、关机、安装包升级（Restart Manager 先发 WM_ENDSESSION，不退才强制结束）：
            // 和托盘菜单的「退出」一样销毁窗口，托盘图标随之拿掉
            WM_APP_QUIT => {
                let _ = DestroyWindow(hwnd);
            }
            WM_ENDSESSION if wp.0 != 0 => {
                let _ = DestroyWindow(hwnd);
            }
            // 系统设置变了，可能是深浅色：没有手动选过主题时跟着换。这条广播会连发很多次，主题没变就什么都不做
            // 任务栏挪了、改了大小（工作区变了）：吸顶着的也重新贴到顶边，贴合着 Orca 的重新摆好
            WM_SETTINGCHANGE => {
                app().retheme();
                if wp.0 == SPI_SETWORKAREA.0 as usize {
                    let moved = app().refit_dock();
                    if let Some((x, y, w, h)) = moved {
                        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    settle(hwnd);
                }
            }
            WM_NCHITTEST => return app().nc_hit(lp),
            // 吸顶收起后窗口只有触发条那么高：吸顶着时不设最小尺寸
            WM_GETMINMAXINFO => {
                let mm = &mut *(lp.0 as *mut MINMAXINFO);
                (mm.ptMinTrackSize.x, mm.ptMinTrackSize.y) = if app().dock.is_some() { (1, 1) } else { min_size(scale(hwnd)) };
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
            WM_NCLBUTTONDOWN => {
                let mut pt = lparam_pt(lp);
                let _ = ScreenToClient(hwnd, &mut pt);
                app().click(None, GetMessageTime() as u32, pt);
            }
            // 按住期间鼠标被别的窗口抢走（弹窗、Alt+Tab）：放弃这次单击或拖动，松开滑块（列表留在拖到的位置）
            WM_CAPTURECHANGED if lp.0 != hwnd.0 as isize => {
                let a = app();
                a.pressed = None;
                a.cancel_drag();
                a.let_go_thumb();
            }
            // 后台同步线程可能正在等管道：只通知它退出，不等它；等刷新的线程没人要节拍时停着不醒。
            // 消息循环结束后进程直接退出，两个线程随之结束；带 --trace 启动时先写下占用记录
            WM_DESTROY => {
                tray(hwnd, NIM_DELETE);
                let _ = KillTimer(Some(hwnd), MINUTE_TIMER);
                let a = app();
                a.save_rect();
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
    let mut dirs = HashMap::new();
    let code = match msg {
        Some(Msg::Data(snap)) => {
            dirs = model::worktree_dirs(&snap);
            let t = Instant::now();
            let cards = model::build_cards(&snap, now_ms(), &|_| None, &[]);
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
    // 本机的编辑器窗口：扫一次花多久，每个窗口的编辑器、文件夹名、目录、分支，最前面的标「最前」
    let t = Instant::now();
    let wins = editors::Scanner::default().scan(&dirs);
    s += &format!("\n编辑器窗口 {} 个，扫描 {:.2} ms\n", wins.len(), t.elapsed().as_secs_f64() * 1e3);
    for w in &wins {
        let path = w.path.as_ref().map_or("（查不到目录）".to_string(), |p| p.display().to_string());
        s += &format!("  {} | {} | {path} | {}{}\n", w.editor.label(), w.name, w.branch, if w.active { " | 最前" } else { "" });
    }
    if std::fs::write(out, s).is_err() {
        return 1;
    }
    code
}

/// 主窗口，给窗口事件的回调投递消息用（回调里不碰界面状态）
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

/// 系统的窗口事件（在界面线程上回调）：只要窗口本身的（OBJID_WINDOW、CHILDID_SELF 都是 0），不要窗口里控件的，投递给窗口过程
unsafe extern "system" fn win_event(_: HWINEVENTHOOK, ev: u32, w: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if obj == 0 && child == 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(MAIN_HWND.load(Relaxed) as _)), WM_APP_EDITOR, WPARAM(ev as usize), LPARAM(w.0 as isize));
        }
    }
}

/// 程序入口：只允许一个实例，已经开着时把已开的窗口切到前台后退出；读回上次的窗口位置、尺寸和主题，建窗口，启动后台同步，进入消息循环
fn main() {
    // 没有控制台，崩溃信息写到 %TEMP%\deckline-crash.txt
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(std::env::temp_dir().join("deckline-crash.txt"), format!("{info}\n{}", std::backtrace::Backtrace::force_capture()));
    }));
    let args: Vec<String> = std::env::args().collect();
    // 改名、搜索用的输入框进程（见 `input`）和通用对话栏的输入区进程（见 `compose`）：不建主界面、不关输入法，放在单实例检查之前
    if args.get(1).map(String::as_str) == Some(input::ARG) {
        std::process::exit(input::run(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some(compose::ARG) {
        std::process::exit(compose::run(&args[2..]));
    }
    // 不开窗口的验证：--dump <文件>。放在单实例检查之前，窗口开着时也能用
    if let Some(out) = config::arg(&args, "--dump") {
        std::process::exit(dump(out));
    }
    unsafe {
        let _guard = CreateMutexW(None, true, w!("Deckline-single-instance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // 已经开着：按窗口类名找到那个窗口，请它显示并置前（可能藏在托盘里），自己不开第二个窗口。
            // 置前要前台的许可：用户刚启动的这个进程有，先让给那个进程。那个实例还在启动、窗口还没建好时找不到，直接退出
            if let Ok(open) = FindWindowW(CLASS, PCWSTR::null()) {
                let mut pid = 0;
                GetWindowThreadProcessId(open, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let _ = PostMessageW(Some(open), WM_APP_SHOW, WPARAM(0), LPARAM(0));
            }
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // 界面线程进单线程套间：用默认程序打开清理报告（ShellExecuteW）时，文件关联的处理程序可能是要 COM 的外壳扩展
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED | windows::Win32::System::Com::COINIT_DISABLE_OLE1DDE);
        // 界面没有输入框：关掉本线程的输入法。否则窗口一拿到焦点，系统就把输入法（如搜狗拼音）加载进本进程，私有内存约 +34 MB
        let _ = windows::Win32::UI::Input::Ime::ImmDisableIME(windows::Win32::System::Threading::GetCurrentThreadId());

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
        let mut cfg = config::load(&data);
        // 第一次正式启动（没带 --data）：搬来 ClaudeTile 的数据和设置，只搬这边还没有的
        if config::arg(&args, "--data").is_none() && !cfg.migrated {
            if let Some(old) = migrate::run(&migrate::source(), &data) {
                (cfg.cache_read, cfg.alert, cfg.ping) = (old.cache_read, meter::Alert::from_pct(old.alert), old.ping);
            }
            cfg.migrated = true;
            config::save(&data, &cfg);
        }
        // 界面语言：手动选过就用选的，没选过跟随系统界面语言
        config::set_lang(cfg.lang);
        let s = GetDpiForSystem() as f32 / 96.0;
        let mut wa = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let monitors = sys::monitors();
        // 上次关的时候吸顶着：那块显示器还在就照旧吸顶收起，只露触发条；不在了、或锁定贴合 Orca（锁定时不吸顶）就按普通时的位置开，也不再记着吸顶
        let docked = cfg.dock.as_ref().filter(|_| cfg.unlocked).and_then(|p| {
            // 触发条的高、最小尺寸按吸顶那块显示器的缩放比例算（可能和主屏不同）
            let (_, work) = monitors.iter().find(|(mon, _)| *mon == p.mon)?;
            let s = sys::scale_at(work.0, work.1);
            dock::Dock::restore(p, &monitors, min_size(s), s)
        });
        if docked.is_none() {
            cfg.dock = None;
        }
        let (x, y, w, h) = match &docked {
            Some(d) => d.strip_rect(),
            None => start_rect(cfg.place.as_ref(), &monitors, (wa.left, wa.top, wa.right, wa.bottom), s),
        };
        // 工具窗口：不占任务栏按钮、不进 Alt+Tab，入口是托盘图标；没有所有者，吸顶着时置顶；样式见 STYLE。
        // WS_EX_NOREDIRECTIONBITMAP 因为内容由 DirectComposition 交换链呈现
        let topmost = if docked.is_some() { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | topmost,
            CLASS,
            w!("Deckline"),
            style(STYLE, docked.is_some()),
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
        pipe::spawn(tx.clone(), hwnd.0 as usize);
        let log = manage::Log::load(&data);
        let meter = meter::Meter::new(data.clone(), tx.clone(), hwnd.0 as usize);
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
            ask_live: input::ask_live,
            ask_compose: compose::ask,
            tx,
            filter: Filter::default(),
            counts: Counts::default(),
            radar: Vec::new(),
            list_top: BAND_TOP + TOOLBAR_H,
            locate: None,
            searching: false,
            pop: None,
            drawer: None,
            drawer_moving: false,
            composing: None,
            drafts: HashMap::new(),
            sending: Vec::new(),
            online: true,
            jumping: false,
            last_click: None,
            notice: None,
            scroll: 0.0,
            scroll_to: 0.0,
            scroll_at: None,
            thumb_grab: None,
            pacer: gfx::Pacer::new(hwnd.0 as usize),
            content_h: 0.0,
            hover: None,
            tracking: false,
            cmd,
            rx,
            // 量占用用：带 --trace <文件> 时记下每一帧开始的时刻、耗时和其中等光栅化的时间，以及列表出现的时刻，退出时写进那个文件；不带时什么都不记
            trace: config::arg(&args, "--trace").map(|path| Trace::new(path.into())),
            log,
            show_hidden: false,
            hidden: 0,
            tickets: HashMap::new(),
            next_ticket: 0,
            tending: Vec::new(),
            scanning: false,
            scanned: None,
            tried: Vec::new(),
            gone_before: Vec::new(),
            flashes: Vec::new(),
            usage: String::new(),
            namer: naming::Namer::default(),
            cleaning: false,
            has_claude: || claude::find().is_some(),
            top_hint: None,
            report: None,
            dock: docked,
            dock_grow: None,
            moving: None,
            outside_since: None,
            hover_wait: false,
            leave_wait: false,
            nc_tracking: false,
            scanner: editors::Scanner::default(),
            wins: Vec::new(),
            others: Vec::new(),
            listed: Vec::new(),
            scan_due: false,
            scan: editors::Scanner::scan,
            idle: 0,
            meter,
            page: view::Page::Desk,
            mix: tokens::Mix::Both,
            sel: None,
            parked: 0.0,
            autostart: sys::autostart(),
            tray_dbl: false,
            shown: false,
            pair: None,
            tucked: false,
        }));
        app().update_usage();
        app().meter.tick(app().cfg.ping);
        app().meter.scan();
        SetTimer(Some(hwnd), MINUTE_TIMER, MINUTE_MS, None);
        // 编辑器窗口开关、改标题、前台切换都有事件，行里的编辑器状态随之跟上；不往别的进程里注入（OUTOFCONTEXT），自己的窗口不报
        MAIN_HWND.store(hwnd.0 as isize, Relaxed);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        for (lo, hi) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE), (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE)] {
            SetWinEventHook(lo, hi, None, Some(win_event), 0, 0, flags);
        }
        app().rescan();
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        put_tray(hwnd);
        // 吸顶收起着开：不抢激活（激活会让它滑出）。按 SW_SHOWNORMAL 显示时系统不发 WM_SHOWWINDOW，显示着要自己记
        let _ = ShowWindow(hwnd, if app().dock.is_some() { SW_SHOWNOACTIVATE } else { SW_SHOWNORMAL });
        app().shown = true;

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
    fn each_one_off_effect_ends_after_its_own_length_and_then_no_more_beats_are_asked_for() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 400));
        show(&mut app, &tx, &[2]);
        let ago = |secs: f32| Instant::now() - std::time::Duration::from_secs_f32(secs);
        // 待确认 0.72 秒（扫光比轻弹长），完成未看 0.85 秒，取名的扫光 0.9 秒，点过之后的淡出 0.32 秒
        app.flashes = vec![
            ("a".into(), false, FlashKind::Confirm, ago(0.6)),
            ("b".into(), false, FlashKind::Done, ago(0.8)),
            ("c".into(), false, FlashKind::Named, ago(0.95)),
            ("d".into(), true, FlashKind::Read, ago(0.35)),
        ];
        app.tick_flashes();
        assert_eq!(app.flashes.iter().map(|(id, ..)| id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(gfx::next_beat(app.hwnd).is_some(), "还有在播的却没要下一拍");
        // 都播完了：拿掉，画完最后一帧，不再要节拍
        app.flashes = vec![("a".into(), false, FlashKind::Confirm, ago(0.73)), ("b".into(), false, FlashKind::Done, ago(0.86))];
        app.tick_flashes();
        assert!(app.flashes.is_empty());
        assert!(!app.redraw_pending());
        assert!(gfx::no_beat(app.hwnd), "播完了还在要节拍");
        // 同一行再来一个效果：顶掉它正在播的那个
        app.flash("a", false, FlashKind::Confirm);
        app.flash("a", false, FlashKind::Read);
        app.flash("a", true, FlashKind::Done);
        assert_eq!(app.flashes.iter().map(|(id, bar, kind, _)| (id.as_str(), *bar, *kind)).collect::<Vec<_>>(), [("a", false, FlashKind::Read), ("a", true, FlashKind::Done)]);
    }

    #[test]
    fn after_orca_comes_back_the_first_state_plays_no_arrivals() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 400));
        show(&mut app, &tx, &[2]);
        // 断开期间一行变成了待确认：重连后的第一份状态里它已经是待确认，不播；之后再变才播
        tx.send(Msg::Offline).unwrap();
        app.drain();
        let waiting = || model::Agent { state: model::AgentState::Waiting, ..claude_at("1", "h1") };
        let mut s = snap(&[&["wt-0-0", "wt-0-1"]]);
        s.projects[0].rows[0].agents = vec![waiting()];
        tx.send(Msg::Data(s)).unwrap();
        app.drain();
        assert_eq!(app.cards[0].rows[0].state, model::RowState::Confirm);
        assert!(app.flashes.is_empty(), "{:?}", app.flashes.iter().map(|(id, ..)| id).collect::<Vec<_>>());
        let mut s = snap(&[&["wt-0-0", "wt-0-1"]]);
        s.projects[0].rows[0].agents = vec![waiting()];
        s.projects[0].rows[1].agents = vec![waiting()];
        tx.send(Msg::Data(s)).unwrap();
        app.drain();
        assert_eq!(app.flashes.iter().map(|(id, _, kind, _)| (id.as_str(), *kind)).collect::<Vec<_>>(), [("wt-0-1", FlashKind::Confirm)]);
    }

    #[test]
    fn a_row_that_just_turned_confirm_or_unseen_arrives_and_an_unseen_row_that_was_read_fades() {
        use RowState::*;
        // 一张卡片：通用对话栏和两行，状态依次给出
        let card = |bar: RowState, rows: [RowState; 2]| {
            let mut c = Card::sample("p", "p", rows.iter().enumerate().map(|(i, _)| model::Row::sample(&format!("w{i}"))).collect());
            for (r, s) in c.rows.iter_mut().zip(rows) {
                r.state = s;
            }
            c.bar = Some(model::Bar { state: bar, agent: None, summary: String::new(), summary_weak: true, ago: String::new(), jump: None, busy: Vec::new() });
            c
        };
        let came = |old: Card, new: Card| arrivals(&[old], &[new]);
        assert_eq!(came(card(Running, [Running, Idle]), card(Confirm, [Unseen, Confirm])), [("p".to_string(), true, FlashKind::Confirm), ("w0".to_string(), false, FlashKind::Done), ("w1".to_string(), false, FlashKind::Confirm)]);
        assert_eq!(came(card(Unseen, [Unseen, Unseen]), card(Idle, [Asleep, Running])), [("p".to_string(), true, FlashKind::Read), ("w0".to_string(), false, FlashKind::Read)]);
        // 没变的、待确认变成别的（运行中、空闲）都不播
        assert_eq!(came(card(Confirm, [Confirm, Running]), card(Running, [Idle, Running])), []);
        // 新出现的行、新出现的项目不播：那不是刚变的
        assert_eq!(arrivals(&[], &[card(Confirm, [Confirm, Unseen])]), []);
    }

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
        assert_eq!(start_rect(Some(&small), &displays(), PRIMARY, 1.0), (-640, 492, 300, 322));
        assert_eq!(start_rect(Some(&small), &displays(), PRIMARY, 1.5), (-640, 492, 450, 483));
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
    fn the_shortest_window_still_holds_the_whole_settings_popover() {
        // 最窄 300、最矮 322：设置弹层（顶栏 36 + 缝 4 + 上下内边距 8 + 九项 270）下面再留一道缝 4，
        // 比顶栏、额度微条、搜索框折到第二行的筛选栏、底栏加一行（227）高。按缩放换算成像素，不足一像素的进位
        assert_eq!(min_size(1.0), (300, 322));
        assert_eq!(min_size(1.5), (450, 483));
        assert_eq!(min_size(1.25), (375, 403));
    }

    #[test]
    fn window_cannot_be_minimized_or_maximized() {
        // 没有最大化、最小化：双击顶栏、Win+↑ 不会把窗口变大，Win+↓ 不会把它缩成左下角的小标题栏（入口是托盘图标）
        assert!(!STYLE.contains(WS_MAXIMIZEBOX) && !STYLE.contains(WS_MINIMIZEBOX));
        // 仍能拖边缘改尺寸，Alt+F4 照样送来关闭（藏到托盘）
        assert!(STYLE.contains(WS_THICKFRAME) && STYLE.contains(WS_SYSMENU));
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
            let data = config::temp_path();
            let meter = meter::Meter::off(data.clone(), tx.clone(), 0, tokens::Days::new(), data.clone());
            let app = App {
                hwnd,
                d2d,
                gfx,
                fonts: Fonts::new(&dw),
                theme: Theme::new(true),
                cfg: Config::default(),
                // 单击主题按钮、拖动结束会写设置：写到一个临时目录，写了的用例用完删掉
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
                ask: fake_ask,
                ask_live: fake_ask_live,
                ask_compose: fake_ask_compose,
                filter: Filter::default(),
                counts: Counts::default(),
                radar: Vec::new(),
                list_top: BAND_TOP + TOOLBAR_H,
                locate: None,
                searching: false,
                pop: None,
                drawer: None,
                drawer_moving: false,
                composing: None,
                drafts: HashMap::new(),
                sending: Vec::new(),
                tx: tx.clone(),
                online: true,
                jumping: false,
                last_click: None,
                notice: None,
                scroll: 0.0,
                scroll_to: 0.0,
                scroll_at: None,
            thumb_grab: None,
                pacer: gfx::Pacer::new(hwnd.0 as usize),
                content_h: 0.0,
                hover: None,
                tracking: false,
                cmd,
                rx,
                trace: None,
                log: manage::Log::default(),
                show_hidden: false,
            hidden: 0,
                tickets: HashMap::new(),
                next_ticket: 0,
                tending: Vec::new(),
                scanning: false,
                scanned: None,
                tried: Vec::new(),
                gone_before: Vec::new(),
                flashes: Vec::new(),
                usage: String::new(),
                namer: naming::Namer::default(),
                cleaning: false,
                has_claude: || true,
                top_hint: None,
                report: None,
                dock: None,
                dock_grow: None,
                moving: None,
                outside_since: None,
                hover_wait: false,
            leave_wait: false,
            nc_tracking: false,
                scanner: editors::Scanner::default(),
                wins: Vec::new(),
                others: Vec::new(),
                listed: Vec::new(),
                scan_due: false,
                scan: |_, _| Vec::new(),
                idle: 0,
                meter,
                page: view::Page::Desk,
                mix: tokens::Mix::Both,
                sel: None,
                parked: 0.0,
                autostart: false,
                tray_dbl: false,
                shown: true,
                pair: None,
                tucked: false,
            };
            (app, cmd_rx, tx)
        }
    }

    /// 后台送来一份完整状态：一个个项目，各行是 `ids` 里的工作树，都没有代理会话（单击时只打开工作树）
    fn snap(projects: &[&[&str]]) -> Snapshot {
        let worktree = |id: &&str| model::Worktree { id: id.to_string(), dir: id.to_string(), path: format!(r"C:\src\{id}"), branch: "main".into(), main: false, inactive: false, last_activity: 0, agents: Vec::new() };
        let project = |(i, ids): (usize, &&[&str])| model::Project { id: format!("p-{i}"), name: format!("demo-app-{i}"), folder: false, rows: ids.iter().map(worktree).collect() };
        Snapshot { projects: projects.iter().enumerate().map(project).collect(), ..Default::default() }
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
            session: "s-1".into(),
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

    /// 测试用：句柄 `hwnd`、打开目录 `path` 的 VS Code 窗口（文件夹名是路径最后一段）
    fn ed_win(hwnd: isize, path: &str) -> editors::Win {
        let name = path.rsplit(std::path::MAIN_SEPARATOR).next().unwrap_or(path).to_string();
        editors::Win { hwnd, editor: editors::Editor::Code, name, path: Some(PathBuf::from(path)), branch: String::new(), active: hwnd == 1 }
    }

    #[test]
    fn editor_windows_sit_on_their_rows_the_rest_go_to_the_bottom_block_and_without_orca_all_of_them_do() {
        let (mut app, _cmds, tx) = test_app();
        app.scan = |_, _| vec![ed_win(1, r"C:\src\wt-a"), ed_win(2, r"C:\src\wt-b"), ed_win(3, r"C:\elsewhere\notes")];
        // 还没拿到 Orca 的状态：块先空着，底栏照样数全部窗口
        app.rescan();
        assert_eq!(app.wins.len(), 3);
        assert!(app.others.is_empty());
        app.cfg.hidden.insert("wt-b".into());
        tx.send(Msg::Data(snap(&[&["wt-a", "wt-b"]]))).unwrap();
        app.drain();
        // wt-a 那行挂着窗口 1；隐藏的 wt-b 连同它的窗口一起藏起来，不进块里；不在 Orca 里的进块
        assert_eq!(app.cards[0].rows.iter().map(|r| (r.id.as_str(), r.editors.len())).collect::<Vec<_>>(), [("wt-a", 1)]);
        assert_eq!(app.others.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [3]);
        assert_eq!(app.counts.ide, 1);
        // Orca 断开：列表里没有项目了，块里是全部编辑器窗口
        tx.send(Msg::Offline).unwrap();
        app.drain();
        assert!(app.blocks.is_empty());
        assert_eq!(app.others.len(), 3);
        // 回来后照旧
        tx.send(Msg::Data(snap(&[&["wt-a", "wt-b"]]))).unwrap();
        app.drain();
        assert_eq!(app.others.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn the_bottom_block_follows_the_filter_so_a_filter_with_no_match_leaves_the_list_empty() {
        let (mut app, _cmds, tx) = test_app();
        app.scan = |_, _| vec![ed_win(1, r"C:\src\wt-a"), ed_win(3, r"C:\elsewhere\notes")];
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        assert_eq!(app.listed.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [3]);
        // 只看待确认：块不显示，列表空着（出「没有匹配」和「清除筛选」）
        app.set_filter(Filter { scope: Scope::State(RowState::Confirm), ..Default::default() });
        assert!(app.blocks.is_empty() && app.listed.is_empty());
        // 搜文件夹名：块里留对得上的那个窗口
        app.set_filter(Filter { query: "note".into(), ..Default::default() });
        assert!(app.blocks.is_empty());
        assert_eq!(app.listed.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [3]);
        // IDE 页签照常显示
        app.set_filter(Filter { scope: Scope::Ide, ..Default::default() });
        assert_eq!(app.listed.len(), 1);
    }

    #[test]
    fn the_ide_tab_shows_only_rows_with_an_editor_and_opens_folded_projects_for_the_moment() {
        let (mut app, _cmds, tx) = test_app();
        app.scan = |_, _| vec![ed_win(1, r"C:\src\wt-1-0")];
        tx.send(Msg::Data(snap(&[&["wt-0-0"], &["wt-1-0", "wt-1-1"]]))).unwrap();
        app.drain();
        app.cfg.deck.toggle(&project("p-1"));
        app.click(Some(Hit::Tab(Scope::Ide)), apart(0), POINT::default());
        assert_eq!(app.filter.scope, Scope::Ide);
        // 只剩 p-1，折叠着的临时展开，只剩开着编辑器的那一行；那一行空闲，「关掉空闲窗」能关它
        let [Block::Card(c)] = &app.blocks[..] else { panic!("只剩一个项目块：{:?}", keys(&app)) };
        assert!(!c.folded);
        assert_eq!(c.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["wt-1-0"]);
        assert_eq!(app.idle, 1);
        assert!(app.cfg.deck.folded.contains(&"p-1".to_string()), "编排里照旧折叠着");
        // 点回状态页签：不再只看开着编辑器的，折叠的照旧折叠
        app.click(Some(Hit::Tab(Scope::All)), apart(1), POINT::default());
        assert_eq!(app.filter.scope, Scope::All);
        assert_eq!(app.idle, 0);
        assert!(app.blocks.iter().any(|b| matches!(b, Block::Card(c) if c.id == "p-1" && c.folded)));
    }

    #[test]
    fn rows_cannot_be_clicked_while_orca_is_offline() {
        let (mut app, cmds, tx) = test_app();
        tx.send(Msg::Data(snap(&[&["wt-a"]]))).unwrap();
        app.drain();
        app.hits = frame(&app.cards);
        tx.send(Msg::Offline).unwrap();
        app.drain();
        // 断开后列表里没有行了；断开前那一帧里的行点了也不发，也不算在跳转
        assert!(app.cards.is_empty() && app.blocks.is_empty());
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
        let (theme, settings) = (POINT { x: 270, y: 20 }, POINT { x: 320, y: 20 });
        app.hits.push((D2D_RECT_F { left: 250.0, top: 0.0, right: 290.0, bottom: 40.0 }, Hit::Opt(Opt::Theme)));
        app.hits.push((D2D_RECT_F { left: 300.0, top: 0.0, right: 340.0, bottom: 40.0 }, Hit::Settings));
        // 点主题一项、设置按钮、Orca 不在线时点行、上一次跳转没结束时点行：提示都清掉，都不发跳转
        let cases = [(theme, true, false), (settings, true, false), (row_point(0), false, false), (row_point(0), true, true)];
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
        app.click(None, apart(2), POINT::default());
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
        app.hits.push((D2D_RECT_F { left: 250.0, top: 0.0, right: 290.0, bottom: 40.0 }, Hit::Opt(Opt::Theme)));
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
        // 设置、关闭断开时照样会亮：移上去、移开都重画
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
    fn dragging_the_scrollbar_thumb_scrolls_the_list_along_and_letting_go_is_no_click() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 400));
        show(&mut app, &tx, &[16]);
        let (list, s) = (app.list(), scale(app.hwnd));
        let most = view::clamp_scroll(f32::MAX, app.content_h, list);
        assert!(most > 100.0, "16 行时能滚 {most}");
        let grab = rect_of(&app, &Hit::Scrollbar);
        let from = POINT { x: (((grab.left + grab.right) / 2.0) * s).round() as i32, y: (((grab.top + grab.bottom) / 2.0) * s).round() as i32 };
        assert!(app.press(from));
        // 往下拖：滑块抓着的那一点跟着鼠标走，列表直接滚到对应的位置，不走滚动动画
        let dy = (30.0 * s).round() as i32;
        assert!(app.thumb_move(POINT { x: from.x, y: from.y + dy }));
        let want = view::thumb_scroll(app.content_h, grab.top + dy as f32 / s, list);
        assert!(want > 0.0 && (app.scroll - want).abs() < 1e-3, "滚到 {}，应为 {want}", app.scroll);
        assert_eq!((app.scroll_to, app.scroll_at), (app.scroll, None));
        assert!(app.redraw_pending());
        // 鼠标横着离开滑块、拖过底：照样跟着，停在底
        assert!(app.thumb_move(POINT { x: from.x - (200.0 * s) as i32, y: from.y + (10_000.0 * s) as i32 }));
        assert_eq!(app.scroll, most);
        // 松开不算单击：底栏提示还在；之后移动鼠标不再滚
        app.notice = Some("提示".into());
        app.release(POINT { x: from.x, y: from.y + dy }, 0);
        assert_eq!((app.thumb_grab, app.notice.as_deref()), (None, Some("提示")));
        assert!(!app.thumb_move(from));
        assert_eq!(app.scroll, most);
        // 拖着时鼠标被别的窗口抢走：同样松开，列表留在拖到的位置
        app.paint();
        assert!(app.press(spot(&app, &Hit::Scrollbar)));
        app.let_go_thumb();
        assert_eq!((app.thumb_grab, app.scroll), (None, most));
    }

    #[test]
    fn on_the_right_edge_the_scrollbar_thumb_is_grabbed_and_the_rest_of_the_edge_still_resizes() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(400, 400));
        show(&mut app, &tx, &[16]);
        let s = scale(app.hwnd);
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(app.hwnd, &mut r);
        }
        let grab = rect_of(&app, &Hit::Scrollbar);
        // 最右一列像素（缩放边里），屏幕坐标
        let at = |y: f32| {
            let (x, y) = (r.right - 1, r.top + (y * s).round() as i32);
            app.nc_hit(LPARAM((((y as u16) as isize) << 16) | (x as u16) as isize)).0 as u32
        };
        assert_eq!(at((grab.top + grab.bottom) / 2.0), HTCLIENT);
        assert_eq!(at(grab.bottom + 40.0), HTRIGHT);
    }

    #[test]
    fn wheel_notches_add_up_to_where_the_list_is_heading_and_stay_inside_the_content() {
        let (mut app, _cmds, _tx) = test_app();
        app.hwnd = hidden_window((0, 0, 400, 600));
        // 内容比列表区（窗口高减去顶栏、额度微条、筛选栏和底栏）高出 100
        app.content_h = 600.0 - BAND_TOP - TOOLBAR_H - STATUS_H + 100.0;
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
    fn the_usage_page_opens_at_the_clicked_section_and_back_restores_the_desk_scroll() {
        let (mut app, _cmds, _tx) = test_app();
        put_on(&mut app, offscreen_window(420, 900));
        (app.scroll, app.scroll_to, app.pop) = (120.0, 120.0, Some(Pop::Settings));
        app.open_usage(view::Section::Accounts);
        let want = view::section_top(&app.gauge(), 420.0 / scale(app.hwnd), view::Section::Accounts);
        assert_eq!((app.page, app.scroll, app.scroll_to, app.pop), (view::Page::Usage, want, want, None));
        // 已经在这一页：只滚到那一段，停放的工作台位置不变
        app.open_usage(view::Section::Top);
        assert_eq!(app.scroll, 0.0);
        app.close_usage();
        assert_eq!((app.page, app.scroll, app.scroll_to), (view::Page::Desk, 120.0, 120.0));
    }

    #[test]
    fn a_list_that_fits_does_not_scroll_and_starts_no_animation() {
        let (mut app, _cmds, _tx) = test_app();
        put_on(&mut app, offscreen_window(400, 300));
        // 窗口高 300，列表区 186；内容只有 100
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
        // 列表区（窗口去掉顶栏、一行的筛选栏、一行雷达条和底栏）高 111；项目没有主工作区，没有对话栏，行都空闲（压成一行）：
        // 2 行的项目（上内边距 8 + 边框 1 + 项目头 38 + 2 行 64 + 底部留白 20）比列表区高 20
        let radar_h = theme::RADAR_PAD_Y * 2.0 + theme::CHIP_H + theme::HAIRLINE;
        let h = 111.0 + BAND_TOP + TOOLBAR_H + radar_h + STATUS_H;
        put_on(&mut app, offscreen_window(580, h as i32));
        // 后台送来一个有 10 行的项目，画一帧
        show(&mut app, &tx, &[10]);
        let list_h = app.list().1 - app.list().0;
        assert_eq!(list_h, 111.0);
        let bottom = app.content_h - list_h;
        assert!(bottom > 200.0, "10 行时能滚 {bottom}");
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
    fn with_a_trace_each_drawn_frame_is_recorded_and_a_minimized_or_hidden_window_draws_none() {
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
        // 藏在托盘里（交换链已经丢掉）：不画，也不重建交换链
        unsafe {
            SetWindowPos(app.hwnd, None, 0, 0, 400, 300, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
        }
        (app.shown, app.surf) = (false, None);
        app.paint();
        assert_eq!(recorded(&app), Some((2, Some(at))));
        assert!(app.surf.is_none());
    }

    thread_local! {
        /// 这个测试线程里要过的改名输入框
        static ASKED: std::cell::RefCell<Vec<input::Request>> = const { std::cell::RefCell::new(Vec::new()) };
        /// 这个测试线程里开过的改名输入框交回结果的办法（关框时调它）
        static BOX_DONE: std::cell::RefCell<Vec<input::Done>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// 测试用的「开改名输入框」：不开进程，只记下请求，当作开成了。结果由用例自己经通道送回
    fn fake_ask(req: &input::Request, done: input::Done) -> bool {
        ASKED.with(|a| a.borrow_mut().push(req.clone()));
        BOX_DONE.with(|d| d.borrow_mut().push(done));
        true
    }

    /// 上次取过以来要过的改名输入框
    fn asked() -> Vec<input::Request> {
        ASKED.with(|a| a.take())
    }

    thread_local! {
        /// 这个测试线程里开过的搜索框、对话框
        static LIVE: std::cell::RefCell<Vec<input::Request>> = const { std::cell::RefCell::new(Vec::new()) };
        static COMPOSED: std::cell::RefCell<Vec<compose::Request>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// 测试用的「开搜索框」：只记下请求，当作开成了。打的字、关掉由用例自己经通道送回
    fn fake_ask_live(req: &input::Request, _typed: input::Typed, _closed: input::Closed) -> bool {
        LIVE.with(|a| a.borrow_mut().push(req.clone()));
        true
    }

    /// 测试用的「开对话框」：只记下请求，当作开成了
    fn fake_ask_compose(req: &compose::Request, _done: compose::Done) -> bool {
        COMPOSED.with(|a| a.borrow_mut().push(req.clone()));
        true
    }

    /// 上次取过以来开过的搜索框
    fn searched() -> Vec<input::Request> {
        LIVE.with(|a| a.take())
    }

    /// 上次取过以来开过的对话框
    fn composed() -> Vec<compose::Request> {
        COMPOSED.with(|a| a.take())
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
            // 之后抬起不放下，也不算单击；断开时列表里没有项目块，重新连上再看编排
            app.release(below, apart(offline as u32));
            if offline {
                tx.send(Msg::Data(app.snap.clone().unwrap())).unwrap();
                app.drain();
            }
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
        // 断开时列表里没有项目块（按的是断开前那一帧里的位置）；重新连上后编排照旧
        assert!(app.blocks.is_empty());
        tx.send(Msg::Data(app.snap.clone().unwrap())).unwrap();
        app.drain();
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
    fn new_group_while_filtering_takes_the_first_project_that_is_shown() {
        let (mut app, _cmds, _tx) = board_app(&[1, 1]);
        let _data = config::TempDir(app.data.clone());
        // 搜第二个项目：新建分组收的是它，不是看不见的第一个
        app.set_filter(Filter { query: "demo-app-1".into(), ..Filter::default() });
        app.paint();
        click_on(&mut app, &Hit::NewGroup, apart(0));
        let members: Vec<Vec<String>> = app.cfg.deck.groups().map(|g| g.members.clone()).collect();
        assert_eq!(members, [["p-1"]]);
        // 看得见的都在分组里了：说明说的是筛选出的项目
        settle(&mut app);
        click_on(&mut app, &Hit::NewGroup, apart(1));
        assert_eq!(app.cfg.deck.groups().count(), 1);
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("筛选出的项目")), "{:?}", app.notice);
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
    fn tabs_and_search_narrow_the_list_while_the_counts_stay_whole_and_clear_filter_brings_it_back() {
        let (mut app, _cmds, tx) = board_app(&[2, 1]);
        let all = keys(&app);
        let counts = app.counts;
        assert_eq!(counts.all, 3);
        // 搜索框：开一个边打边送的输入框，里面是现在的关键词；开着时再点不开第二个
        click_on(&mut app, &Hit::Search, apart(0));
        let req = searched();
        assert_eq!(req.len(), 1);
        assert!(req[0].live);
        assert_eq!(req[0].text, "");
        click_on(&mut app, &Hit::Search, apart(1));
        assert!(searched().is_empty());
        // 打一个字筛一次：只剩有匹配的卡片，计数不变，滚回顶上
        (app.scroll, app.scroll_to) = (30.0, 30.0);
        tx.send(Msg::Typed("wt-1".into())).unwrap();
        app.drain();
        assert_eq!(keys(&app), [project("p-1")]);
        assert_eq!(app.counts, counts);
        assert_eq!((app.scroll, app.scroll_to), (0.0, 0.0));
        // 回车或点到别处关掉：关键词留着；清除按钮清掉
        tx.send(Msg::SearchClosed(true)).unwrap();
        app.drain();
        assert!(!app.searching);
        assert_eq!(app.filter.query, "wt-1");
        app.paint();
        click_on(&mut app, &Hit::ClearSearch, apart(2));
        assert_eq!(keys(&app), all);
        // Esc 关掉：关键词清掉
        app.paint();
        click_on(&mut app, &Hit::Search, apart(3));
        assert_eq!(searched().len(), 1);
        tx.send(Msg::Typed("zzz".into())).unwrap();
        tx.send(Msg::SearchClosed(false)).unwrap();
        app.drain();
        assert_eq!(app.filter, Filter::default());
        assert_eq!(keys(&app), all);
        // 页签：一个待确认的也没有，列表空了，中间给出「清除筛选」；点它回到全部
        app.paint();
        click_on(&mut app, &Hit::Tab(Scope::State(model::RowState::Confirm)), apart(4));
        assert_eq!(app.filter.scope, Scope::State(model::RowState::Confirm));
        assert!(app.blocks.is_empty());
        app.paint();
        click_on(&mut app, &Hit::ClearFilter, apart(5));
        assert_eq!(app.filter, Filter::default());
        assert_eq!(keys(&app), all);
    }

    #[test]
    fn the_settings_popover_switches_highlight_and_language_remembers_them_and_blocks_the_list() {
        let (mut app, cmds, _tx) = board_app(&[1]);
        let _data = config::TempDir(app.data.clone());
        let row = spot(&app, &Hit::Row(open("wt-0-0")));
        click_on(&mut app, &Hit::Settings, apart(0));
        assert_eq!(app.pop, Some(Pop::Settings));
        app.paint();
        // 高亮：柔和呼吸换成静默省电，存进设置；弹层还开着，可以接着换
        click_on(&mut app, &Hit::Opt(Opt::Motion), apart(1));
        assert!(app.cfg.calm && app.pop == Some(Pop::Settings));
        assert_eq!(config::load(&app.data), app.cfg);
        // 语言：换成英文，列表里的文字跟着换
        let summary = |app: &App| app.cards[0].rows[0].summary.clone();
        let before = summary(&app);
        click_on(&mut app, &Hit::Opt(Opt::Lang), apart(2));
        assert!(config::is_en());
        assert_eq!(app.cfg.lang, Some(true));
        assert_ne!(summary(&app), before);
        assert_eq!(config::load(&app.data), app.cfg);
        // 弹层开着时点列表里的行：只收起弹层，不跳
        app.paint();
        click_at(&mut app, row, apart(3));
        assert_eq!(app.pop, None);
        assert!(jumps_sent(&cmds).is_empty());
        // 再点设置按钮也收起；Esc 也收起
        click_on(&mut app, &Hit::Settings, apart(4));
        app.paint();
        click_on(&mut app, &Hit::Settings, apart(5));
        assert_eq!(app.pop, None);
        app.pop = Some(Pop::Settings);
        app.escape();
        assert_eq!(app.pop, None);
    }

    #[test]
    fn on_a_narrow_window_the_more_menu_opens_runs_the_item_clicked_and_closes() {
        let (mut app, cmds, tx) = test_app();
        put_on(&mut app, hidden_window((0, 0, 300, 900)));
        show(&mut app, &tx, &[1]);
        let row = spot(&app, &Hit::Row(open("wt-0-0")));
        // 点「⋯」开、再点关；开着时点列表里的行只收起菜单，不跳；Esc 也收起
        click_on(&mut app, &Hit::More, apart(0));
        assert_eq!(app.pop, Some(Pop::More));
        app.paint();
        click_on(&mut app, &Hit::More, apart(1));
        assert_eq!(app.pop, None);
        app.paint();
        click_on(&mut app, &Hit::More, apart(2));
        app.paint();
        click_at(&mut app, row, apart(3));
        assert_eq!(app.pop, None);
        assert!(jumps_sent(&cmds).is_empty());
        app.pop = Some(Pop::More);
        app.escape();
        assert_eq!(app.pop, None);
        // 点菜单里的「托管」：收起菜单，打开托管抽屉
        app.paint();
        click_on(&mut app, &Hit::More, apart(4));
        app.paint();
        click_on(&mut app, &Hit::Manage, apart(5));
        assert_eq!(app.pop, None);
        assert!(matches!(app.drawer, Some((Panel::Manage, _))));
    }

    #[test]
    fn a_double_click_on_a_more_menu_item_runs_it_once_and_widening_the_window_closes_the_menu() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, hidden_window((0, 0, 300, 900)));
        show(&mut app, &tx, &[1, 1]);
        // 双击菜单里的「新建分组」：第一下收起菜单、建分组；第二下落在菜单原来的地方，不点到底下的东西
        click_on(&mut app, &Hit::More, apart(0));
        app.paint();
        let item = spot(&app, &Hit::NewGroup);
        click_at(&mut app, item, apart(1));
        assert_eq!((app.pop, app.cfg.deck.groups().count()), (None, 1));
        app.paint();
        let under = app.hit_at(item).cloned();
        assert!(under.is_some(), "菜单底下要有东西才测得出");
        click_at(&mut app, item, apart(1) + 50);
        assert!(!app.searching && app.drawer.is_none() && jumps_sent(&cmds).is_empty(), "第二下点到了底下的 {under:?}");
        // 菜单开着时窗口变宽、「⋯」收回成文字按钮：画一帧后当它关了，滚轮照常
        click_on(&mut app, &Hit::More, apart(2));
        assert_eq!(app.pop, Some(Pop::More));
        unsafe {
            SetWindowPos(app.hwnd, None, 0, 0, 580, 900, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
        }
        app.paint();
        assert_eq!(app.pop, None);
    }

    /// 一个项目 p-0：主工作区 wt-main 上有这些代理会话，另有一个工作树 wt-feat
    fn main_snap(agents: Vec<model::Agent>) -> Snapshot {
        let mut s = snap(&[&["wt-main", "wt-feat"]]);
        let w = &mut s.projects[0].rows[0];
        w.main = true;
        w.agents = agents;
        s
    }

    /// 开在面板 `pane` 的终端（句柄 `handle`）里的 Claude 会话，一轮结束
    fn claude_at(pane: &str, handle: &str) -> model::Agent {
        model::Agent {
            kind: model::AgentKind::Claude,
            state: model::AgentState::Done,
            live: true,
            chat: false,
            unread: false,
            prompt: "你好".into(),
            reply: String::new(),
            since: 0,
            handle: Some(handle.into()),
            pane: pane.into(),
            session: pane.into(),
        }
    }

    /// 上次取过以来交给后台的发话、开启工作树
    fn work_sent(cmds: &Receiver<Cmd>) -> Vec<Work> {
        cmds.try_iter().filter_map(|c| if let Cmd::Work(w) = c { Some(w) } else { None }).collect()
    }

    /// 附加工作树 wt-feat（分支 feat/cache）里一个 Claude 会话 `session`：问过 `prompt`，状态 `state`
    fn feat_with(session: &str, state: model::AgentState, prompt: &str) -> Snapshot {
        let mut s = main_snap(vec![]);
        let w = &mut s.projects[0].rows[1];
        w.branch = "feat/cache".into();
        w.agents = vec![model::Agent { state, prompt: prompt.into(), reply: "好了".into(), session: session.into(), ..claude_at("t1:l1", "term_1") }];
        s
    }

    /// 上次取过以来交给后台的自动取名
    fn name_jobs(cmds: &Receiver<Cmd>) -> Vec<naming::Job> {
        work_sent(cmds).into_iter().filter_map(|w| if let Work::Name(job) = w { Some(job) } else { None }).collect()
    }

    #[test]
    fn auto_naming_names_a_finished_worktree_records_logs_and_sweeps_and_a_manual_name_locks_it() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        // 开关关着：一轮结束了也不取
        tx.send(Msg::Data(feat_with("s1", model::AgentState::Done, "加一层缓存"))).unwrap();
        app.drain();
        assert!(name_jobs(&cmds).is_empty());
        // 打开开关：马上补取，开关存进设置；主工作区不取
        app.toggle(Opt::AutoName);
        assert!(config::load(&app.data).auto_name);
        let jobs = name_jobs(&cmds);
        assert_eq!(jobs.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["wt-feat"]);
        assert_eq!((jobs[0].first.as_str(), jobs[0].branch.as_str()), ("加一层缓存", "feat/cache"));
        // 这一批没回来：再来新状态也不再交
        tx.send(Msg::Data(feat_with("s1", model::AgentState::Done, "再看看"))).unwrap();
        app.drain();
        assert!(name_jobs(&cmds).is_empty());
        // 取到了：记进设置；行里和手动名一样不弱化，详情抽屉标「自动」；记一条「自动」的日志（不能撤销），播扫光
        tx.send(Msg::AutoNamed(jobs[0].clone(), naming::Took::Named { name: "缓存层".into(), orca: Some("缓存层".into()) })).unwrap();
        app.drain();
        let row = app.cards[0].rows.iter().find(|r| r.id == "wt-feat").unwrap();
        assert_eq!((row.title.as_str(), row.named, row.auto), ("缓存层", true, true));
        assert_eq!(config::load(&app.data).autos["wt-feat"].orca.as_deref(), Some("缓存层"));
        let e = app.log.entries.last().unwrap();
        assert_eq!((e.by, e.act, e.text.as_str(), e.label.as_str()), (By::Auto, Act::Name, "缓存层", "demo-app-0 · 缓存层"));
        assert!(!manage::can_undo(e, &app.cfg));
        assert!(app.flashes.iter().any(|(id, _, kind, _)| id == "wt-feat" && *kind == FlashKind::Named));
        // 依据没变：不再取
        assert!(name_jobs(&cmds).is_empty());
        // 输入框里原样留着自动取的名字关掉：不送回来，不算手动改名
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        app.paint();
        click_on(&mut app, &Hit::Detail("wt-feat".into()), apart(0));
        slid(&mut app);
        click_on(&mut app, &Hit::NameField("wt-feat".into()), apart(1));
        assert_eq!(asked()[0].text, "缓存层");
        let done = BOX_DONE.with(|d| d.borrow_mut().pop()).expect("开了输入框");
        done(Some(" 缓存层 ".into()));
        app.drain();
        assert!(app.cfg.names.is_empty() && !app.renaming);
        // 手动改名：锁定，分支变了也不重取
        tx.send(Msg::Named("wt-feat".into(), Some("我的名字".into()))).unwrap();
        app.drain();
        let mut moved = feat_with("s1", model::AgentState::Done, "加一层缓存");
        moved.projects[0].rows[1].branch = "feat/other".into();
        tx.send(Msg::Data(moved)).unwrap();
        app.drain();
        assert!(name_jobs(&cmds).is_empty());
        // 命令清掉手动名：解锁，分支变了的马上重取
        let (_, r) = cli(&mut app, &tx, &["name", "--clear", "-w", "wt-feat"], "");
        assert!(r.is_some_and(|(ok, _)| ok));
        let again = name_jobs(&cmds);
        assert_eq!((again.len(), again[0].branch.as_str(), again[0].orca.as_deref()), (1, "feat/other", Some("缓存层")));
    }

    #[test]
    fn without_claude_code_auto_naming_says_so_once_and_waits_before_trying_again() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        app.cfg.auto_name = true;
        tx.send(Msg::Data(feat_with("s1", model::AgentState::Done, "加一层缓存"))).unwrap();
        app.drain();
        let jobs = name_jobs(&cmds);
        tx.send(Msg::AutoNamed(jobs[0].clone(), naming::Took::NoClaude)).unwrap();
        app.drain();
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("Claude Code")), "{:?}", app.notice);
        assert!(app.cfg.autos.is_empty() && app.log.entries.is_empty());
        // 过一阵才再试
        app.name_due();
        assert!(name_jobs(&cmds).is_empty());
    }

    #[test]
    fn a_name_that_comes_back_for_a_worktree_removed_meanwhile_is_not_recorded() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        app.cfg.auto_name = true;
        tx.send(Msg::Data(feat_with("s1", model::AgentState::Done, "加一层缓存"))).unwrap();
        app.drain();
        let jobs = name_jobs(&cmds);
        // 取名期间它从 Orca 没了
        let mut gone = main_snap(vec![]);
        gone.projects[0].rows.retain(|w| w.id != "wt-feat");
        tx.send(Msg::Data(gone)).unwrap();
        app.drain();
        tx.send(Msg::AutoNamed(jobs[0].clone(), naming::Took::Named { name: "缓存层".into(), orca: None })).unwrap();
        app.drain();
        assert!(app.cfg.autos.is_empty() && app.log.entries.is_empty());
    }

    /// 往界面送一条 `deckline` 命令（参数、当前目录）：返回等回复的那一头，和界面当场给的回复（要等 Orca 的当场没有）
    fn cli(app: &mut App, tx: &Sender<Msg>, args: &[&str], cwd: &str) -> (Receiver<String>, Option<(bool, String)>) {
        let (reply_tx, reply_rx) = mpsc::channel();
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        tx.send(Msg::Cli(link::request(&args, cwd), reply_tx)).unwrap();
        app.drain();
        let now = reply_rx.try_recv().ok().and_then(|line| link::read_reply(&line));
        (reply_rx, now)
    }

    /// 等着的命令收到的回复
    fn replied(reply_rx: &Receiver<String>) -> Option<(bool, String)> {
        reply_rx.try_recv().ok().and_then(|line| link::read_reply(&line))
    }

    #[test]
    fn the_deckline_command_names_hides_and_shows_at_once_and_the_log_can_undo_it() {
        let (mut app, _cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        tx.send(Msg::Data(main_snap(vec![]))).unwrap();
        app.drain();
        // 当前目录在 wt-feat 里：取名，存进设置和日志，那一行播扫光
        let (_, r) = cli(&mut app, &tx, &["name", "缓存层"], r"C:\src\wt-feat\src");
        assert!(r.as_ref().is_some_and(|(ok, text)| *ok && text.contains("缓存层")), "{r:?}");
        assert_eq!(app.cfg.names.get("wt-feat").map(String::as_str), Some("缓存层"));
        assert_eq!(config::load(&app.data).names, app.cfg.names);
        assert_eq!(app.flashes.iter().map(|(id, bar, kind, _)| (id.as_str(), *bar, *kind)).collect::<Vec<_>>(), [("wt-feat", false, FlashKind::Named)]);
        // 按简短名指定、隐藏：列表里没有它了；底栏「显示隐藏」打开后它回来，标着隐藏
        let (_, r) = cli(&mut app, &tx, &["hide", "-w", "缓存层"], "");
        assert!(r.is_some_and(|(ok, _)| ok));
        assert!(app.cards[0].rows.iter().all(|r| r.id != "wt-feat"));
        app.paint();
        click_on(&mut app, &Hit::ShowHidden, apart(0));
        assert!(app.cards[0].rows.iter().any(|r| r.id == "wt-feat" && r.hidden));
        // 主工作区不能隐藏；认不出的命令回用法；Orca 不在线时什么都不做
        let (_, r) = cli(&mut app, &tx, &["hide"], r"C:\src\wt-main");
        assert!(r.is_some_and(|(ok, _)| !ok));
        let (_, r) = cli(&mut app, &tx, &["fly"], "");
        assert!(r.is_some_and(|(ok, text)| !ok && text.contains("deckline")));
        // 托管抽屉里撤销隐藏：显示出来
        assert_eq!(app.log.entries.iter().map(|e| e.act).collect::<Vec<_>>(), [Act::Name, Act::Hide]);
        let hide = app.log.entries[1].seq;
        app.paint();
        click_on(&mut app, &Hit::Manage, apart(1));
        assert_eq!(app.drawer.as_ref().map(|(panel, _)| panel), Some(&Panel::Manage));
        slid(&mut app);
        click_on(&mut app, &Hit::Undo(hide), apart(2));
        assert!(app.cfg.hidden.is_empty() && app.log.entries[1].undone);
        assert_eq!(manage::Log::load(&app.data).entries.len(), 2);
        app.online = false;
        let (_, r) = cli(&mut app, &tx, &["list"], "");
        assert!(r.is_some_and(|(ok, _)| !ok));
    }

    #[test]
    fn sleep_and_delete_from_the_command_wait_for_orca_and_delete_goes_through_the_bin() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        tx.send(Msg::Data(main_snap(vec![]))).unwrap();
        app.drain();
        let feat = r"C:\src\wt-feat";
        // 休眠：交给后台，Orca 做完才回复，记进日志
        let (reply, r) = cli(&mut app, &tx, &["sleep"], feat);
        assert!(r.is_none(), "休眠要等 Orca");
        let Some(Work::Sleep(t)) = work_sent(&cmds).pop() else { panic!("没有交给后台") };
        assert_eq!((t.id.as_str(), t.label.as_str()), ("wt-feat", "demo-app-0 · wt-feat"));
        tx.send(Msg::Slept(t, Ok(()))).unwrap();
        app.drain();
        assert!(replied(&reply).is_some_and(|(ok, _)| ok));
        assert_eq!(app.log.entries.last().map(|e| (e.act, e.by)), Some((Act::Sleep, By::Cli)));
        // 删除：先查工作区；结果回来之前对它的别的命令不交给后台
        let (reply, _) = cli(&mut app, &tx, &["delete"], feat);
        let Some(Work::Clean(t)) = work_sent(&cmds).pop() else { panic!("没有先查工作区") };
        let (_, r) = cli(&mut app, &tx, &["sleep"], feat);
        assert!(r.is_some_and(|(ok, _)| !ok));
        assert!(work_sent(&cmds).is_empty());
        // 干净：进回收站、隐藏起来
        tx.send(Msg::Checked(t, Ok(true))).unwrap();
        app.drain();
        assert!(replied(&reply).is_some_and(|(ok, text)| ok && text.contains("回收站")));
        assert!(app.cfg.bin.iter().any(|b| b.id == "wt-feat") && app.cfg.hidden.contains("wt-feat"));
        // 24 小时后 Deckline 自己去删；删掉了设置里不再留它
        app.cfg.bin[0].at -= manage::BIN_MS;
        app.tend_policies();
        let Some(Work::Remove(t)) = work_sent(&cmds).pop() else { panic!("到期没去删") };
        assert_eq!(t.ticket, None);
        // 正在删的时候拿不回来，抽屉里也没有它的「撤销」
        app.by_hand(&Quick::Show, "wt-feat");
        assert!(app.cfg.bin.iter().any(|b| b.id == "wt-feat") && app.notice.is_some());
        app.drawer = Some((Panel::Manage, Instant::now()));
        assert!(app.manage_view().is_some_and(|m| !m.bin[0].undo && m.log.iter().all(|l| !l.undo || l.seq != app.log.entries.last().unwrap().seq)));
        app.drawer = None;
        tx.send(Msg::Removed(t, Ok(()))).unwrap();
        app.drain();
        assert!(app.cfg.bin.is_empty() && app.cfg.hidden.is_empty());
        assert_eq!(app.log.entries.last().map(|e| (e.act, e.by)), Some((Act::Delete, By::Auto)));
        // 有改动的不删：回复说明，底栏也说，记进日志
        let (reply, _) = cli(&mut app, &tx, &["delete"], feat);
        let Some(Work::Clean(t)) = work_sent(&cmds).pop() else { panic!() };
        tx.send(Msg::Checked(t, Ok(false))).unwrap();
        app.drain();
        assert!(replied(&reply).is_some_and(|(ok, text)| !ok && text.contains("未提交")));
        assert!(app.notice.is_some() && app.cfg.bin.is_empty());
        assert_eq!(app.log.entries.last().map(|e| e.act), Some(Act::Refused));
        // 到期时 Orca 因为有改动不肯删：拿出回收站、显示出来
        app.cfg.bin.push(config::Binned { id: "wt-feat".into(), label: "x".into(), at: 0 });
        app.cfg.hidden.insert("wt-feat".into());
        app.tend_policies();
        let Some(Work::Remove(t)) = work_sent(&cmds).pop() else { panic!() };
        tx.send(Msg::Removed(t, Err(Unremoved::Dirty))).unwrap();
        app.drain();
        assert!(app.cfg.bin.is_empty() && app.cfg.hidden.is_empty());
    }

    #[test]
    fn the_policies_turned_on_in_the_drawer_sleep_idle_worktrees_and_hide_merged_ones() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        let mut s = main_snap(vec![]);
        s.projects[0].rows[1].last_activity = now_ms() - manage::MERGED_IDLE_MS - 3_600_000;
        tx.send(Msg::Data(s)).unwrap();
        app.drain();
        // 策略关着：什么都不做
        app.tend_policies();
        assert!(work_sent(&cmds).is_empty());
        // 在托管抽屉里打开：闲置 2 小时休眠、已合并自动隐藏（wt-feat 一天多没动，两样都轮得到），存进设置
        app.paint();
        click_on(&mut app, &Hit::Manage, apart(0));
        slid(&mut app);
        // 同步交来新的状态：托管抽屉照样开着
        let mut again = main_snap(vec![]);
        again.projects[0].rows[1].last_activity = now_ms() - manage::MERGED_IDLE_MS - 3_600_000;
        tx.send(Msg::Data(again)).unwrap();
        app.drain();
        assert_eq!(app.drawer.as_ref().map(|(panel, _)| panel), Some(&Panel::Manage));
        click_on(&mut app, &Hit::SleepAfter(Some(2)), apart(1));
        click_on(&mut app, &Hit::HideMerged, apart(2));
        assert_eq!(config::load(&app.data).policy, config::Policy { sleep_hours: Some(2), hide_merged: true, safe_delete: true });
        app.tend_policies();
        let works = work_sent(&cmds);
        assert!(works.iter().any(|w| matches!(w, Work::Sleep(t) if t.id == "wt-feat" && t.ticket.is_none())), "{works:?}");
        assert!(works.contains(&Work::Scan(vec!["wt-feat".into()])), "{works:?}");
        // 已合并：隐藏起来，记一条自动的
        tx.send(Msg::Merged(vec!["wt-feat".into()])).unwrap();
        app.drain();
        assert!(app.cfg.hidden.contains("wt-feat"));
        let auto = app.log.entries.last().cloned().unwrap();
        assert_eq!((auto.act, auto.by), (Act::Hide, By::Auto));
        // 十分钟之内不再去查；撤销自动隐藏：显示出来，之后不再自动隐藏
        app.tend_policies();
        assert!(!work_sent(&cmds).iter().any(|w| matches!(w, Work::Scan(_))));
        app.paint();
        click_on(&mut app, &Hit::Undo(auto.seq), apart(3));
        assert!(!app.cfg.hidden.contains("wt-feat") && app.cfg.kept.contains("wt-feat"));
    }

    #[test]
    fn records_of_a_worktree_deleted_outside_deckline_are_cleared_after_two_minute_checks_in_a_row() {
        let (mut app, _cmds, tx) = test_app();
        let _dir = config::TempDir(app.data.clone());
        let id = |dir: &str| format!(r"p-0::C:\src\{dir}");
        let wt = |dir: &str, main: bool| model::Worktree { id: id(dir), dir: dir.into(), path: format!(r"C:\src\{dir}"), branch: "main".into(), main, inactive: false, last_activity: 0, agents: Vec::new() };
        let with = |rows: Vec<model::Worktree>| Snapshot { projects: vec![model::Project { id: "p-0".into(), name: "demo-app".into(), folder: false, rows }], ..Default::default() };
        let show = |app: &mut App, rows: Vec<model::Worktree>| {
            tx.send(Msg::Data(with(rows))).unwrap();
            app.drain();
        };
        app.cfg.set_name(&id("feat"), "手动名");
        app.cfg.hidden.insert(id("feat"));
        show(&mut app, vec![wt("demo-app", true), wt("feat", false)]);
        app.forget_gone();
        assert!(app.cfg.names.contains_key(&id("feat")));
        // 在 Orca 里删掉了：第一次看到没有先不清，下一分钟还没有才清，并存下来
        show(&mut app, vec![wt("demo-app", true)]);
        app.forget_gone();
        assert!(app.cfg.names.contains_key(&id("feat")) && app.cfg.hidden.contains(&id("feat")));
        app.forget_gone();
        assert!(app.cfg.names.is_empty() && app.cfg.hidden.is_empty());
        assert!(config::load(&app.data).names.is_empty());
        // 中间回来过一次的重新数
        app.cfg.set_name(&id("tmp"), "临时");
        app.forget_gone();
        show(&mut app, vec![wt("demo-app", true), wt("tmp", false)]);
        app.forget_gone();
        show(&mut app, vec![wt("demo-app", true)]);
        app.forget_gone();
        assert!(app.cfg.names.contains_key(&id("tmp")));
        // Orca 断开时不看
        tx.send(Msg::Offline).unwrap();
        app.drain();
        app.forget_gone();
        app.forget_gone();
        assert!(app.cfg.names.contains_key(&id("tmp")));
    }

    /// 当作详情抽屉已经滑到头，画一帧
    fn slid(app: &mut App) {
        if let Some((_, at)) = &mut app.drawer {
            *at -= std::time::Duration::from_secs(1);
        }
        app.drawer_moving = false;
        app.paint();
    }

    #[test]
    fn the_dialog_bar_opens_the_form_keeps_a_draft_and_sends_a_chat_to_a_fresh_terminal_then_reuses_it() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        tx.send(Msg::Data(main_snap(vec![]))).unwrap();
        app.drain();
        app.paint();
        let (bar, compose, chat) = (Hit::Bar("p-0".into()), Hit::Compose("p-0".into()), Hit::HeadChat("p-0".into()));
        // 还没有专用终端：对话栏空闲，收进项目头的「+ 快聊」。点它打开输入区，盖在项目头下面（窗口不缩放、贴在屏幕原点），默认 Claude，没有草稿
        assert!(!app.hits.iter().any(|(_, h)| *h == bar));
        click_on(&mut app, &chat, apart(0));
        let req = composed();
        assert_eq!(req.len(), 1);
        assert_eq!((req[0].agent.as_str(), req[0].folder, req[0].text.as_str(), req[0].busy.len()), ("claude", false, "", 0));
        let rc = rect_of(&app, &Hit::Head(project("p-0")));
        assert_eq!((req[0].rect.0, req[0].rect.1, req[0].rect.2), (rc.left.round() as i32, rc.bottom.round() as i32, (rc.right - rc.left).round() as i32));
        // 开着时再点不开第二个
        click_on(&mut app, &chat, apart(1));
        assert!(composed().is_empty());
        // 点到别处：没写完的留作草稿，下次带上
        tx.send(Msg::Composed("p-0".into(), Some(Outcome::Draft(Draft { agent: "antigravity".into(), name: String::new(), text: "半句".into() })))).unwrap();
        app.drain();
        click_on(&mut app, &chat, apart(2));
        let req = composed();
        assert_eq!((req[0].agent.as_str(), req[0].text.as_str()), ("antigravity", "半句"));
        // 发一句话：交给后台，新开终端时用一个新的面板标识；结果回来之前这个项目不再打开输入区，草稿换成这句话留着
        tx.send(Msg::Composed("p-0".into(), Some(Outcome::Chat { agent: "claude".into(), text: "你好".into() }))).unwrap();
        app.drain();
        let Some(Work::Say(say)) = work_sent(&cmds).pop() else { panic!("没有发话") };
        assert_eq!((say.project.as_str(), say.worktree.as_str(), say.agent.as_str(), say.text.as_str(), &say.at), ("p-0", "wt-main", "claude", "你好", &model::ChatAt::Gone));
        assert_eq!(app.drafts.get("p-0").map(|d| d.text.as_str()), Some("你好"));
        assert!(app.notice.is_some());
        click_on(&mut app, &chat, apart(3));
        assert!(composed().is_empty());
        // 新开了终端：记下它（存进设置），马上同步
        tx.send(Msg::Said { project: "p-0".into(), agent: "claude".into(), result: Ok(Some(say.pane.clone())) }).unwrap();
        app.drain();
        assert!(app.drafts.is_empty());
        assert_eq!(app.cfg.chat_pane("p-0", "claude"), Some(say.pane.as_str()));
        assert_eq!(config::load(&app.data).chats, app.cfg.chats);
        assert!(cmds.try_iter().any(|c| matches!(c, Cmd::Sync)));
        assert_eq!(app.notice, None);
        // 同步回来那个终端里的会话，一轮结束还没看：归对话栏（展开成一行），不算进主工作区那一行；单击对话栏改成跳到它
        tx.send(Msg::Data(main_snap(vec![model::Agent { unread: true, ..claude_at(&say.pane, "term-9") }]))).unwrap();
        app.drain();
        app.paint();
        let card = &app.cards[0];
        assert_eq!(card.bar.as_ref().and_then(|b| b.agent), Some(model::AgentKind::Claude));
        assert!(card.rows.iter().find(|r| r.id == "wt-main").is_some_and(|r| r.terminals.is_empty()));
        click_on(&mut app, &bar, apart(4));
        assert_eq!(jumps_sent(&cmds), [Jump::Focus { handle: "term-9".into(), worktree: "wt-main".into() }]);
        assert!(composed().is_empty());
        // 下一句直接发给这个终端
        tx.send(Msg::Composed("p-0".into(), Some(Outcome::Chat { agent: "claude".into(), text: "再来".into() }))).unwrap();
        app.drain();
        let Some(Work::Say(say)) = work_sent(&cmds).pop() else { panic!("没有发话") };
        assert_eq!(say.at, model::ChatAt::Live { handle: "term-9".into(), pane: app.cfg.chat_pane("p-0", "claude").unwrap().to_string() });
        // 没发出去：底栏说原因，输入区又能打开，那句话还在
        let unsaid = |hint: &str, typed: bool| Msg::Said { project: "p-0".into(), agent: "claude".into(), result: Err(sync::Unsaid { hint: hint.into(), typed }) };
        tx.send(unsaid("代理正忙", false)).unwrap();
        app.drain();
        assert_eq!(app.notice.as_deref(), Some("代理正忙"));
        click_on(&mut app, &compose, apart(5));
        assert_eq!(composed().iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["再来"]);
        // Esc 取消：草稿也不留
        tx.send(Msg::Composed("p-0".into(), None)).unwrap();
        app.drain();
        assert!(app.composing.is_none() && app.drafts.is_empty());
        // 话已放进代理的输入框、只是没提交：不留草稿，免得再发一遍
        tx.send(Msg::Composed("p-0".into(), Some(Outcome::Chat { agent: "claude".into(), text: "第三句".into() }))).unwrap();
        app.drain();
        tx.send(unsaid("请在 Orca 里按回车", true)).unwrap();
        app.drain();
        assert!(app.drafts.is_empty());
    }

    #[test]
    fn opening_a_worktree_from_the_dialog_bar_goes_to_orca_and_says_how_it_went() {
        let (mut app, cmds, tx) = test_app();
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        tx.send(Msg::Data(main_snap(vec![]))).unwrap();
        app.drain();
        app.paint();
        tx.send(Msg::Composed("p-0".into(), Some(Outcome::Tree { agent: "antigravity".into(), name: "缓存层".into(), text: "加缓存".into() }))).unwrap();
        app.drain();
        let want = sync::Branch { project: "p-0".into(), agent: "antigravity".into(), name: "缓存层".into(), text: "加缓存".into() };
        assert_eq!(work_sent(&cmds), [Work::Branch(want)]);
        assert_eq!(app.sending, ["p-0"]);
        tx.send(Msg::Branched { project: "p-0".into(), name: "缓存层".into(), result: Ok(()) }).unwrap();
        app.drain();
        assert_eq!(app.notice.as_deref(), Some("已开启工作树 缓存层"));
        assert!(app.sending.is_empty() && app.drafts.is_empty());
        assert!(cmds.try_iter().any(|c| matches!(c, Cmd::Sync)));
        // 没开成：底栏说原因，名字和任务留作草稿
        tx.send(Msg::Composed("p-0".into(), Some(Outcome::Tree { agent: "claude".into(), name: "缓存层".into(), text: "加缓存".into() }))).unwrap();
        app.drain();
        tx.send(Msg::Branched { project: "p-0".into(), name: "缓存层".into(), result: Err("Orca 没能开启工作树（worktree_exists）".into()) }).unwrap();
        app.drain();
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("worktree_exists")));
        assert_eq!(app.drafts.get("p-0").map(|d| (d.agent.as_str(), d.name.as_str(), d.text.as_str())), Some(("claude", "缓存层", "加缓存")));
        // Orca 不在线：输入区不开
        app.online = false;
        click_on(&mut app, &Hit::HeadChat("p-0".into()), apart(0));
        assert!(composed().is_empty());
    }

    #[test]
    fn the_cleanup_button_hands_the_worktrees_over_shows_scanning_and_then_the_report_path_or_why_not() {
        let (mut app, cmds, tx) = test_app();
        let wt = |id: &str, main: bool| model::Worktree { id: format!("p-0::C:/src/{id}"), dir: id.into(), path: format!(r"C:\src\{id}"), branch: format!("feat/{id}"), main, inactive: false, last_activity: 7, agents: Vec::new() };
        let mut snap = snap(&[]);
        snap.projects.push(model::Project { id: "p-0".into(), name: "demo-app".into(), folder: false, rows: vec![wt("demo-app", true), wt("feat", false), wt("old", false)] });
        snap.projects.push(model::Project { id: "p-notes".into(), name: "notes".into(), folder: true, rows: vec![wt("notes", true)] });
        tx.send(Msg::Data(snap)).unwrap();
        app.drain();
        app.cfg.set_name("p-0::C:/src/feat", "缓存层");
        app.cfg.hidden.insert("p-0::C:/src/old".into());
        let _ = cmds.try_iter().count();
        // 没有 Claude Code：「清理」旁边说一声，不交给后台；下一次单击清掉
        app.has_claude = || false;
        app.click(Some(Hit::Cleanup), apart(1), POINT::default());
        assert_eq!(app.top_hint, Some("没找到 Claude Code"));
        assert!(!app.cleaning && work_sent(&cmds).is_empty());
        app.click(None, apart(2), POINT::default());
        assert_eq!(app.top_hint, None);
        // 有：Git 项目里的附加工作树交给后台（主工作区、文件夹项目不算），按钮显示扫描中，这期间再点不再交
        app.has_claude = || true;
        app.click(Some(Hit::Cleanup), apart(3), POINT::default());
        app.click(Some(Hit::Cleanup), apart(4), POINT::default());
        let sent = work_sent(&cmds);
        let [Work::Cleanup(survey)] = &sent[..] else { panic!("{sent:?}") };
        assert!(app.cleaning);
        let shown: Vec<(&str, &str, &str, bool)> = survey.items.iter().map(|i| (i.id.as_str(), i.name.as_str(), i.repo.as_str(), i.hidden)).collect();
        assert_eq!(shown, [("p-0::C:/src/feat", "缓存层", r"C:\src\demo-app", false), ("p-0::C:/src/old", "old", r"C:\src\demo-app", true)]);
        assert_eq!((survey.dir.clone(), survey.en), (app.data.clone(), false));
        // 写成了：底栏有报告的路径，可以点
        let path = app.data.join("reports").join("cleanup-20261201-031500.md");
        tx.send(Msg::CleanedUp(Ok(path.clone()))).unwrap();
        app.drain();
        assert!(!app.cleaning && app.report.as_ref().map(|(p, _)| p) == Some(&path));
        app.hwnd = offscreen_window(600, 500);
        painted(&app);
        app.paint();
        assert!(app.hits.iter().any(|(_, h)| *h == Hit::Report));
        // 有提示时提示占着那里，路径不能点
        app.notice = Some("别的提示".into());
        app.paint();
        assert!(!app.hits.iter().any(|(_, h)| *h == Hit::Report));
        // 没写成：找不到 Claude Code 在「清理」旁边说，别的原因在底栏说
        app.notice = None;
        tx.send(Msg::CleanedUp(Err(cleanup::Unwritten::NoClaude))).unwrap();
        app.drain();
        assert_eq!(app.top_hint, Some("没找到 Claude Code"));
        tx.send(Msg::CleanedUp(Err(cleanup::Unwritten::Failed("timed out".into())))).unwrap();
        app.drain();
        assert_eq!(app.notice.as_deref(), Some("清理报告没有生成（timed out）"));
        unsafe {
            let _ = DestroyWindow(app.hwnd);
        }
    }

    /// 吸顶在一块假的显示器（工作区 0,0 到 1920,1032）上：左边 100、宽 580、展开时高 1000，缩放 1
    fn docked(app: &mut App) {
        app.dock = Some(dock::Dock::new(r"\\.\DISPLAY9".into(), (0, 0, 1920, 1032), (100, 580, 1000), 1.0));
    }

    #[test]
    fn a_docked_window_slides_up_into_the_strip_takes_no_clicks_there_and_slides_out_again() {
        let (mut app, _cmds, tx) = test_app();
        let _dir = config::TempDir(app.data.clone());
        show(&mut app, &tx, &[2]);
        app.hwnd = offscreen_window(580, 1000);
        docked(&mut app);
        // 刚吸顶：记进设置（普通时的位置不动），收起
        app.cfg.place = Some(Place { mon: r"\\.\DISPLAY1".into(), frac: [0.5, 0.0, 0.8, 1.0] });
        app.placed(Then::Collapse);
        assert_eq!(config::load(&app.data).dock, Some(app.dock.as_ref().unwrap().place()));
        assert_eq!(config::load(&app.data).place, app.cfg.place);
        assert_eq!(app.dock.as_ref().unwrap().heading_open(), Some(false));
        // 吸顶着不记普通时的位置
        app.save_rect();
        assert_eq!(config::load(&app.data).place, app.cfg.place);
        // 滑到头：请窗口过程缩成触发条
        std::thread::sleep(std::time::Duration::from_secs_f32(dock::CLOSE_SECS + 0.05));
        app.tick_dock();
        assert!(app.dock.as_ref().unwrap().collapsed());
        assert_eq!(app.dock_resize(), Some((false, (100, 0, 580, 5))));
        // 收起后：只画触发条，没有可点的地方，按下不算
        app.paint();
        assert!(app.hits.is_empty());
        assert!(!app.press(POINT { x: 10, y: 2 }));
        // 滑出：先请窗口过程长到展开时的高，同时开始滑
        app.open_dock();
        app.open_dock();
        assert_eq!(app.dock_grow, Some(true), "只请一次");
        assert_eq!(app.dock_resize(), Some((true, (100, 0, 580, 1000))));
        assert_eq!(app.dock.as_ref().unwrap().heading_open(), Some(true));
        std::thread::sleep(std::time::Duration::from_secs_f32(dock::OPEN_SECS + 0.05));
        app.tick_dock();
        assert!(app.dock.as_ref().unwrap().expanded());
        // 展开后照常能点
        app.paint();
        assert!(!app.hits.is_empty());
        unsafe {
            let _ = DestroyWindow(app.hwnd);
        }
    }

    #[test]
    fn a_docked_window_folds_away_only_after_the_mouse_has_been_out_a_while_and_nothing_holds_it_open() {
        let (mut app, _cmds, _tx) = test_app();
        // 测试窗口不在屏幕上，鼠标总在它外面
        app.hwnd = offscreen_window(580, 1000);
        docked(&mut app);
        app.watch_leave();
        assert!(app.leave_wait);
        // 有东西让它留着时不收，也不再每隔一会儿看
        app.pop = Some(Pop::Settings);
        app.check_leave();
        std::thread::sleep(dock::LEAVE + std::time::Duration::from_millis(20));
        app.check_leave();
        assert!(app.dock.as_ref().unwrap().expanded(), "设置弹层开着不收");
        assert!(!app.leave_wait);
        app.recheck_leave();
        assert!(!app.leave_wait, "弹层还开着，画一帧也不重新看");
        app.pop = None;
        app.renaming = true;
        app.check_leave();
        assert!(app.dock.as_ref().unwrap().expanded(), "输入框开着不收");
        app.renaming = false;
        // 留着的东西关了、鼠标在外面：画下一帧时重新开始看
        app.recheck_leave();
        assert!(app.leave_wait);
        // 离开：第一次看到先计时，够久才收
        app.check_leave();
        assert!(app.dock.as_ref().unwrap().expanded());
        std::thread::sleep(dock::LEAVE + std::time::Duration::from_millis(20));
        app.check_leave();
        assert_eq!(app.dock.as_ref().unwrap().heading_open(), Some(false));
        assert!(!app.leave_wait);
        unsafe {
            let _ = DestroyWindow(app.hwnd);
        }
    }

    #[test]
    fn docking_drops_only_the_resize_border_and_coming_off_puts_it_back() {
        let shown = WINDOW_STYLE(STYLE.0 | WS_VISIBLE.0);
        assert_eq!(style(shown, true), WINDOW_STYLE(shown.0 & !WS_THICKFRAME.0), "还可见，只是不能拖边缘缩放");
        assert_eq!(style(style(shown, true), false), shown);
    }

    #[test]
    fn a_report_path_under_appdata_is_shown_short() {
        let appdata = std::env::var("APPDATA").unwrap();
        assert_eq!(shown_path(&std::path::Path::new(&appdata).join("Deckline").join("reports").join("a.md")), r"%APPDATA%\Deckline\reports\a.md");
        assert_eq!(shown_path(std::path::Path::new(r"D:\data\reports\a.md")), r"D:\data\reports\a.md");
    }

    #[test]
    fn the_detail_drawer_renames_its_worktree_jumps_to_a_session_and_closes_on_mask_close_escape_or_when_it_is_gone() {
        let (mut app, cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        tx.send(Msg::Data(main_snap(vec![claude_at("t1:l1", "term-1")]))).unwrap();
        app.drain();
        app.paint();
        let (detail, name) = (Hit::Detail("wt-main".into()), Hit::NameField("wt-main".into()));
        // 「详情」只开抽屉，不跳
        click_on(&mut app, &detail, apart(0));
        assert_eq!(app.drawer.as_ref().map(|(panel, _)| panel), Some(&Panel::Detail("wt-main".into())));
        assert!(jumps_sent(&cmds).is_empty());
        slid(&mut app);
        // 改简短名：输入框盖在简短名那一格上，里面是空的（没改过）；改好了存进设置，行的标题随之换
        click_on(&mut app, &name, apart(1));
        let req = asked();
        assert_eq!(req.len(), 1);
        assert_eq!(req[0].text, "");
        tx.send(Msg::Named("wt-main".into(), Some(" 缓存层 \r\n".into()))).unwrap();
        app.drain();
        assert_eq!(app.cfg.names.get("wt-main").map(String::as_str), Some("缓存层"));
        assert_eq!(config::load(&app.data).names, app.cfg.names);
        let row = |app: &App| app.cards[0].rows.iter().find(|r| r.id == "wt-main").cloned().unwrap();
        assert!(row(&app).named && row(&app).title == "缓存层");
        // 再开输入框时里面是现在的简短名；清除简短名回到自动的标题
        app.paint();
        click_on(&mut app, &name, apart(2));
        assert_eq!(asked()[0].text, "缓存层");
        tx.send(Msg::Named("wt-main".into(), None)).unwrap();
        app.drain();
        app.paint();
        click_on(&mut app, &Hit::ClearName("wt-main".into()), apart(3));
        assert!(app.cfg.names.is_empty());
        assert!(!row(&app).named);
        // 点代理会话：跳到它的终端，抽屉关上
        app.paint();
        let term = Hit::Term(Jump::Focus { handle: "term-1".into(), worktree: "wt-main".into() });
        click_on(&mut app, &term, apart(4));
        assert_eq!(jumps_sent(&cmds).len(), 1);
        assert!(app.drawer.is_none());
        // 暗罩、「关闭」、Esc 都关上
        for how in 0..3 {
            app.paint();
            click_on(&mut app, &detail, apart(5 + how));
            slid(&mut app);
            match how {
                0 => click_on(&mut app, &Hit::Mask, apart(10)),
                1 => click_on(&mut app, &Hit::DrawerClose, apart(10)),
                _ => app.escape(),
            }
            assert!(app.drawer.is_none(), "第 {how} 种");
        }
        // 那个工作树没了：抽屉关上
        app.paint();
        click_on(&mut app, &detail, apart(11));
        tx.send(Msg::Data(snap(&[&["wt-feat"]]))).unwrap();
        app.drain();
        assert!(app.drawer.is_none());
    }

    #[test]
    fn two_quick_clicks_on_buttons_apart_both_count_and_only_a_second_press_on_the_same_spot_is_dropped() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(580, 1032));
        show(&mut app, &tx, &[3]);
        let half = double_click_ms() / 2;
        let (first, second) = (POINT { x: 500, y: 300 }, POINT { x: 500, y: 340 });
        // 双击间隔之内先后点两行的「隐藏」，隔开一行：各算各的
        app.click(Some(Hit::Hide("wt-0-0".into())), apart(1), first);
        app.click(Some(Hit::Hide("wt-0-1".into())), apart(1) + half, second);
        assert!(app.cfg.hidden.contains("wt-0-0") && app.cfg.hidden.contains("wt-0-1"));
        // 落在同一处的第二下是双击的第二下：画面换过了，不算
        app.click(Some(Hit::Hide("wt-0-2".into())), apart(1) + 2 * half, second);
        assert!(!app.cfg.hidden.contains("wt-0-2"));
    }

    #[test]
    fn on_the_ide_tab_folded_projects_stay_open_and_the_fold_button_leaves_the_layout_alone() {
        let (mut app, _cmds, tx) = test_app();
        put_on(&mut app, offscreen_window(580, 1032));
        show(&mut app, &tx, &[2, 2]);
        app.set_filter(Filter { scope: Scope::Ide, ..Filter::default() });
        app.click(Some(Hit::Fold(project("p-0"))), apart(1), POINT::default());
        assert!(!app.cfg.deck.is_folded(&project("p-0")), "IDE 页签下点折叠不改编排");
        app.set_filter(Filter::default());
        app.click(Some(Hit::Fold(project("p-0"))), apart(2), POINT::default());
        assert!(app.cfg.deck.is_folded(&project("p-0")));
    }

    #[test]
    fn the_second_click_of_a_double_click_that_opened_or_closed_the_drawer_does_nothing_and_offline_details_stay_shut() {
        let (mut app, cmds, tx) = test_app();
        put_on(&mut app, hidden_window((0, 0, 400, 900)));
        tx.send(Msg::Data(main_snap(vec![claude_at("t1:l1", "term-1")]))).unwrap();
        app.drain();
        app.paint();
        let (detail, half) = (Hit::Detail("wt-main".into()), double_click_ms() / 2);
        // 双击「详情」：第一下开抽屉，第二下落在同一处（换成了抽屉），抽屉不关
        let at_detail = spot(&app, &detail);
        click_at(&mut app, at_detail, apart(1));
        slid(&mut app);
        click_at(&mut app, at_detail, apart(1) + half);
        assert!(app.drawer.is_some());
        // 双击抽屉里的代理会话：第一下跳过去、抽屉关上，第二下落在同一处（换成了列表），不再跳
        let term = Hit::Term(Jump::Focus { handle: "term-1".into(), worktree: "wt-main".into() });
        let at_term = spot(&app, &term);
        click_at(&mut app, at_term, apart(2));
        assert!(app.drawer.is_none());
        assert_eq!(jumps_sent(&cmds).len(), 1);
        answer(&mut app, &tx);
        app.paint();
        let row = app.cards[0].rows.iter().find(|r| r.id == "wt-main").map(|r| Hit::Row(r.jump.clone())).unwrap();
        click_at(&mut app, at_term, apart(2) + half);
        assert!(jumps_sent(&cmds).is_empty());
        // 之后照常：再点这一行就跳
        click_on(&mut app, &row, apart(3));
        assert_eq!(jumps_sent(&cmds).len(), 1);
        // Orca 不在线时「详情」不开抽屉
        answer(&mut app, &tx);
        app.online = false;
        click_on(&mut app, &detail, apart(4));
        assert!(app.drawer.is_none());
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
    fn a_radar_chip_unfolds_its_project_and_group_scrolls_just_far_enough_and_rings_it_briefly() {
        let (mut app, _cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, offscreen_window(400, 500));
        show(&mut app, &tx, &[12, 12, 2, 2]);
        // p-2、p-3 成组，分组折叠，p-3 自己也折叠
        assert!(app.cfg.deck.move_project("p-3", &Target::Merge("p-2".into())));
        let g = Key::Group(app.cfg.deck.group_of("p-2").unwrap().to_string());
        assert!(app.cfg.deck.toggle(&g) && app.cfg.deck.toggle(&project("p-3")));
        app.rebuild();
        settle(&mut app);
        // 单击 p-3 的芯片：分组和它都展开，列表滚到它整块刚好露出（下面留一个内边距），高亮一圈
        app.click(Some(Hit::Radar("p-3".into())), apart(0), POINT::default());
        assert!(!app.cfg.deck.is_folded(&g) && !app.cfg.deck.is_folded(&project("p-3")));
        assert_eq!(app.locate.as_ref().map(|(id, _)| id.as_str()), Some("p-3"));
        settle(&mut app);
        while app.scroll_at.is_some() {
            step_after(&mut app, 16.0);
        }
        app.paint();
        let span = board::place(&app.blocks, None).into_iter().find(|p| p.key == project("p-3")).unwrap().span;
        let (top, bottom) = app.list();
        assert_eq!(top + span.bottom() - app.scroll, bottom - theme::LIST_PAD);
        // 高亮只亮一会儿
        if let Some((_, at)) = &mut app.locate {
            *at -= std::time::Duration::from_secs_f32(theme::LOCATE_SECS);
        }
        app.tick_flashes();
        assert!(app.locate.is_none());
    }

    #[test]
    fn a_radar_chip_clears_the_filter_only_when_its_project_is_filtered_out_and_a_vanished_project_changes_nothing() {
        let (mut app, _cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, offscreen_window(400, 500));
        show(&mut app, &tx, &[1, 1]);
        // 只看运行中：两个项目都被筛掉了，单击芯片先清掉筛选和搜索
        app.set_filter(Filter { scope: Scope::State(RowState::Running), query: "demo".into() });
        app.click(Some(Hit::Radar("p-0".into())), apart(0), POINT::default());
        assert_eq!(app.filter, Filter::default());
        // 搜索留着 p-1：单击它的芯片不动搜索
        app.set_filter(Filter { query: "demo-app-1".into(), ..Filter::default() });
        app.click(Some(Hit::Radar("p-1".into())), apart(2), POINT::default());
        assert_eq!(app.filter.query, "demo-app-1");
        // 芯片还在画面上、项目刚从 Orca 里没了：筛选不清，也不高亮
        app.locate = None;
        app.click(Some(Hit::Radar("p-9".into())), apart(4), POINT::default());
        assert_eq!((app.filter.query.as_str(), app.locate.is_none()), ("demo-app-1", true));
    }

    #[test]
    fn folding_a_project_from_its_pinned_head_keeps_that_head_at_the_top_of_the_list() {
        let (mut app, _cmds, tx) = test_app();
        let _data = config::TempDir(app.data.clone());
        put_on(&mut app, offscreen_window(400, 500));
        // 第三个项目也长：第二个折起来后列表照样能滚
        show(&mut app, &tx, &[2, 30, 30]);
        let y1 = board::place(&app.blocks, None)[1].span.y;
        let top = app.list().0;
        // 滚进第二个项目：它的项目头吸在列表顶
        (app.scroll, app.scroll_to) = (y1 + 200.0, y1 + 200.0);
        app.paint();
        assert_eq!(rect_of(&app, &Hit::Head(project("p-1"))).top, top);
        // 在吸顶的项目头上折叠：列表跟着滚，折好的项目头留在列表顶（上面露出内边距）
        click_on(&mut app, &Hit::Fold(project("p-1")), apart(0));
        assert_eq!((app.scroll, app.scroll_to, app.scroll_at), (y1 - theme::LIST_PAD, y1 - theme::LIST_PAD, None));
        settle(&mut app);
        assert_eq!(rect_of(&app, &Hit::Head(project("p-1"))).top, top + theme::LIST_PAD + theme::HAIRLINE);
        // 没吸顶的项目头上折叠、展开：滚动不动
        click_on(&mut app, &Hit::Fold(project("p-1")), apart(2));
        settle(&mut app);
        click_on(&mut app, &Hit::Fold(project("p-1")), apart(4));
        assert_eq!(app.scroll, y1 - theme::LIST_PAD);
    }

    #[test]
    fn a_wheel_notch_while_the_target_waits_beyond_the_content_still_moves_the_list() {
        let (mut app, _cmds, _tx) = test_app();
        app.hwnd = hidden_window((0, 0, 400, 600));
        app.content_h = 600.0 - BAND_TOP - TOOLBAR_H - STATUS_H + 100.0;
        // 过渡动画中芯片定位的目标还在内容之外（等内容长高），列表停在底：向上一格从底往回算
        (app.scroll, app.scroll_to) = (100.0, 180.0);
        app.wheel(1.0);
        assert_eq!(app.scroll_to, 60.0);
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
        while app.scroll < view::clamp_scroll(f32::MAX, app.content_h, app.list()) {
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
        sys::memory().private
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
        // 之后不再滚，走到位停下。连着来三回，每回停下以后 5 秒之内回到不比滚动之前多出 1 MB 以上。
        // 要等：清单开了段堆（用例程序也嵌着），段堆在后台把放掉的内存交回系统，停下后约 0.5–2 秒才降下来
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
            let settle = std::time::Instant::now();
            let mut after = private_bytes();
            while after > before + 1048576 && settle.elapsed() < std::time::Duration::from_secs(5) {
                std::thread::sleep(std::time::Duration::from_millis(100));
                after = private_bytes();
            }
            println!("第 {round} 回：滚动之前 {:.2} MB，停下以后 {:.2} MB（等了 {} 毫秒）", mb(before), mb(after), settle.elapsed().as_millis());
            assert!(after <= before + 1048576, "第 {round} 回：滚动之前 {:.2} MB，停下以后 {:.2} MB", mb(before), mb(after));
        }
    }
}
