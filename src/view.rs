//! 界面的排版和绘制。尺寸都是 DIP，绘制时由渲染目标按窗口 DPI 缩放。
//! 窗口四周一圈细边线，最顶上 2 DIP 是近 7 天两个代理的 Token 配比细条。工作台从上到下：顶栏（应用名和副标题，清理、托管、新建分组、锁定贴合 Orca 的锁、设置、关闭按钮，
//! 空白处是窗口的拖动区）、额度·唤醒微条、筛选栏（状态页签、竖线隔开的「IDE」页签和搜索框；IDE 页签下多一条「关掉空闲窗」）、可滚动的列表（顶层的项目卡片和分组，
//! 分组的托盘里是组内的项目卡片；卡片里项目头之下是通用对话栏，再是各个工作树行，行的右端是编辑器控件；最下面是没加入 Orca 的
//! 编辑器窗口块）、底栏（Orca 的连接状态和提示，右端是编辑器窗口数、「显示隐藏」和占用）。Orca 未运行时列表换成「Orca 未运行」
//! 的头和本机全部编辑器窗口。设置弹层、详情抽屉、托管抽屉开着时浮在最上面，这时只有它们可点。
//! 隐藏的行在「显示隐藏」打开时整行变淡、标「已隐藏」；刚取过名的行播一次扫光。
//! 「用量」页（热力图、项目消耗、账号与额度、后台服务）和微条、配比细条在 `gauge`。
//! 这里只负责把排好的块（见 `board`）画出来，算出可点区域、要呼吸旋转的位置和滚动动画每一步的位置，不判定状态，不排序。
//! 拖动时画插入处的空隙和插入线、聚合和放进分组的提示、被拖那一块变淡，以及跟着鼠标的影子（它的头栏）。
//! Orca 在线、没选静默省电、没开弹层和抽屉时，持续的动效由叠在上面的动效图层显示（见 `gfx`）：待确认的竖轨和菱形呼吸、
//! 完成未看圆点外的微环、运行中竖轨上的光段和旋转的圆环，以及这两种待处理状态的外框流光和内缘微光呼吸。这里给出它们的位置
//! （`spots`）和各块图的画法（`art`），主画面上不画会动的那部分；被拖着的、隐藏的、没整个露在卡片里的行没有图层，主画面静止地画。
//! 排好的文字由 `Fonts` 留到下一帧再用，每画完一帧丢掉这一帧没用到的。
//! 绘制函数都接收同一个绘制上下文 `P`（画布、画刷、主题、字体）；位置按左、上、宽分开传，卡片叫 `c`，行叫 `r`。

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::{Matrix3x2, Vector2};
use windows::core::*;

use crate::board::{self, Block, GroupView, Placed, RadarChip, Span};
use crate::config::{Policy, SLEEP_CHOICES, is_en, paren, tr};
use crate::deck::{Key, Target};
use crate::editors::{Editor, Win};
use crate::gfx::{Art, Side, Spot, SpotKind, Tone};
use crate::model::{AgentKind, Bar, Card, Counts, Filter, Jump, Row, RowState, Scope, Term};
use crate::theme::*;

mod gauge;
pub use gauge::{Gauge, Page, Section, face, section_top};

/// 顶栏上的应用名
const APP_NAME: &str = "Deckline";
/// 顶栏上应用名的左缘：强调色小方块右边隔一道间距
const NAME_LEFT: f32 = TOPBAR_PAD + BRAND_MARK + BRAND_GAP;
/// 第二行里工作树名和分支之间的分隔点
const DOT: &str = "·";
/// 没有代理时代理标那里的一道
const NO_AGENT: &str = "—";

/// 一闪而过的效果：取过名的扫光，变成待确认、完成未看时的到达（扫光、图形轻弹，完成未看还有竖轨灌满），点过完成未看之后外框和竖轨淡出
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FlashKind {
    Named,
    Confirm,
    Done,
    Read,
}

/// 从主题里取哪种颜色
type ColorOf = fn(&Theme) -> D2D1_COLOR_F;

impl FlashKind {
    /// 这种效果的扫光：扫一遍多久（秒），光带用主题里的哪种颜色；点过之后的淡出没有扫光
    fn sweep(self) -> Option<(f32, ColorOf)> {
        match self {
            FlashKind::Named => Some((SWEEP_SECS, |t| t.accent_sweep)),
            FlashKind::Confirm => Some((CONFIRM_SWEEP_SECS, |t| t.confirm_sweep)),
            FlashKind::Done => Some((DONE_SWEEP_SECS, |t| t.done_sweep)),
            FlashKind::Read => None,
        }
    }

    /// 这种效果一共播多久（秒）：扫光、轻弹、竖轨灌满里最长的那个，淡出是淡出的时长
    pub fn secs(self) -> f32 {
        let sweep = self.sweep().map_or(0.0, |(secs, _)| secs);
        match self {
            FlashKind::Named => sweep,
            FlashKind::Confirm => sweep.max(POP_SECS),
            FlashKind::Done => sweep.max(POP_SECS).max(FILL_SECS),
            FlashKind::Read => FADE_SECS,
        }
    }
}

/// 正在播的一个一闪而过的效果：工作树编号（`bar` 为真时是项目编号，效果在它的通用对话栏上）、种类、开始以来的秒数
#[derive(Clone, PartialEq, Debug)]
pub struct Flash {
    pub id: String,
    pub bar: bool,
    pub kind: FlashKind,
    pub secs: f32,
}

/// 设置弹层里的一项
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Opt {
    Theme,
    Motion,
    Lang,
    AutoName,
    Editor,
    /// 时间显示时区、额度提醒阈值、空闲自动打卡（配对了 VPS 时变灰、点了没用）
    Tz,
    Alert,
    Ping,
    /// 开机自启（和托盘菜单里的同一个开关）
    AutoStart,
}

/// 顶栏下面浮着的弹层
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pop {
    /// 设置按钮的设置弹层
    Settings,
    /// 窄窗口顶栏「⋯」的小菜单：清理、托管、新建分组
    More,
}

/// 可点击的区域
#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    /// 顶栏的设置按钮：开、关设置弹层
    Settings,
    /// 窄窗口顶栏的「⋯」：开、关清理、托管、新建分组的小菜单
    More,
    /// 顶栏的锁：锁定、解除贴合 Orca
    Lock,
    /// 设置弹层里的一项：点一下换成另一个值
    Opt(Opt),
    /// 弹层（设置、「⋯」）开着时弹层以外的地方：点一下只关掉弹层
    Dismiss,
    /// 顶栏的关闭：只把窗口藏到托盘
    Close,
    /// 顶栏的「新建分组」
    NewGroup,
    /// 筛选栏的页签：全部、某种状态或「IDE」
    Tab(Scope),
    /// 搜索框：打开输入框
    Search,
    /// 搜索框里的清除按钮
    ClearSearch,
    /// 筛选后什么都没有时的「清除筛选」
    ClearFilter,
    /// 项目的通用对话栏（按项目编号）：单击跳到专用终端，还没有专用终端时打开输入区
    Bar(String),
    /// 通用对话栏上的「快聊 / 转树」：打开输入区
    Compose(String),
    /// 项目头上收起的通用对话栏的「+ 快聊」（按项目编号）：打开输入区（盖在项目头下面）
    HeadChat(String),
    /// 一行，带着画它时的跳转目标：单击跳到按下时画着的那一行，之后到达的新内容不改变它
    Row(Jump),
    /// 待确认行里的「确认」：和单击这一行一样
    Confirm(Jump),
    /// 行里的「详情」（按工作树编号）：滑出详情抽屉
    Detail(String),
    /// 详情抽屉的「关闭」
    DrawerClose,
    /// 详情抽屉开着时抽屉以外的地方：点一下关掉抽屉
    Mask,
    /// 详情抽屉里的简短名（那一格和「修改简短名」按钮，按工作树编号）：打开输入框改它
    NameField(String),
    /// 详情抽屉里的「清除简短名」
    ClearName(String),
    /// 详情抽屉里的一个代理会话、「跳转到 Orca」：跳过去
    Term(Jump),
    /// 项目头、分组头上的折叠按钮
    Fold(Key),
    /// 分组头上的「拆分分组」
    Split(String),
    /// 组内项目头上的「移出组」
    Ungroup(String),
    /// 分组名：双击改名，按住也能拖动分组
    Name(String),
    /// 项目头、分组头的其余地方：按住拖动
    Head(Key),
    /// 分组的托盘里没有别的区域的地方：只用来让鼠标进出分组时重画（「拆分分组」随之变实、变淡）
    Tray(String),
    /// 顶栏的「托管」：打开托管抽屉
    Manage,
    /// 托管抽屉里闲置自动休眠的一档（小时数，为空是关）
    SleepAfter(Option<u32>),
    /// 托管抽屉里的「已合并分支自动隐藏」：开关
    HideMerged,
    /// 托管抽屉里的「删除安全保护」：开关
    SafeDelete,
    /// 托管抽屉里最近操作的「撤销」（按日志序号）
    Undo(u64),
    /// 托管抽屉里回收站的「撤销」（按工作树编号）：拿回来，不删了
    Restore(String),
    /// 底栏的「显示隐藏」：开关
    ShowHidden,
    /// 详情抽屉里的「隐藏」「取消隐藏」（按工作树编号）
    Hide(String),
    Unhide(String),
    /// 列表右边滚动条的滑块：按住上下拖，列表跟着滚
    Scrollbar,
    /// 顶栏的「清理」：只读地检查各工作树，生成清理建议报告
    Cleanup,
    /// 底栏里清理报告的路径：用默认程序打开它
    Report,
    /// 项目态势条上的芯片（按项目编号）：展开它（和它所在的分组），滚到它并短暂描边
    Radar(String),
    /// 折叠分组头上透出的项目标签（按项目编号）：和态势条上的芯片一样
    Bleed(String),
    /// 编辑器控件的主体、「其他编辑器窗口」块里的一行、详情抽屉里的「切到」（所在工作树编号，块里为空；窗口句柄）：把那个窗口切到前台
    EdFocus(String, isize),
    /// 编辑器控件上的「×」、详情抽屉里的「关闭」（同上）：安全关闭那个窗口
    EdClose(String, isize),
    /// 没开编辑器的行右端的弱图标、详情抽屉里的「打开」（工作树编号，用哪个编辑器，为空是默认的）：用编辑器打开这个工作树
    EdOpen(String, Option<Editor>),
    /// 「IDE」页签下的「关掉空闲窗」
    CloseIdle,
    /// 额度·唤醒微条上的一处：进「用量」页的那一段
    Meter(Section),
    /// 「用量」页顶栏的「‹ 工作台」「刷新」
    Back,
    Refresh,
    /// 热力图的视角（双色 / Claude / AGY）、日或周（为真是周）、「缓存」开关
    Mix(crate::tokens::Mix),
    Weekly(bool),
    CacheRead,
    /// 热力图的一格（天号）或一根柱子（那周周一的天号）：选中它
    Day(i32),
    /// 项目消耗标题行的「回到今日」
    Today,
    /// 其他本机 Claude 账号的卡片（账号目录）：切换过去
    Switch(std::path::PathBuf),
    /// 「+ 添加账号」、唤醒框的「SSH 配置」、本机打卡的开关
    AddAccount,
    SshConfig,
    Ping,
}

impl Hit {
    /// 不在列表里的：顶栏的按钮、弹层、筛选栏、项目态势条、详情抽屉和暗罩、滚动条（它们的悬停不受 Orca 断开影响，也不让列表里的东西亮）
    pub fn outside_list(&self) -> bool {
        matches!(
            self,
            Hit::NewGroup
                | Hit::Settings
                | Hit::More
                | Hit::Lock
                | Hit::Opt(_)
                | Hit::Dismiss
                | Hit::Close
                | Hit::Tab(_)
                | Hit::Search
                | Hit::ClearSearch
                | Hit::DrawerClose
                | Hit::Mask
                | Hit::NameField(_)
                | Hit::ClearName(_)
                | Hit::Term(_)
                | Hit::Manage
                | Hit::SleepAfter(_)
                | Hit::HideMerged
                | Hit::SafeDelete
                | Hit::Undo(_)
                | Hit::Restore(_)
                | Hit::ShowHidden
                | Hit::Hide(_)
                | Hit::Unhide(_)
                | Hit::Scrollbar
                | Hit::Cleanup
                | Hit::Report
                | Hit::Radar(_)
                | Hit::CloseIdle
                | Hit::Meter(_)
                | Hit::Back
                | Hit::Refresh
                | Hit::Mix(_)
                | Hit::Weekly(_)
                | Hit::CacheRead
                | Hit::Day(_)
                | Hit::Today
                | Hit::Switch(_)
                | Hit::AddAccount
                | Hit::SshConfig
                | Hit::Ping
        )
    }

    /// Orca 断开时还能点、悬停还会亮的：设置、「⋯」、锁、关闭、筛选和搜索、抽屉的关闭和简短名、托管里只改本地设置的那些、滚动条、清理报告的路径、
    /// 编辑器窗口的切换和关闭、额度微条和「用量」页里的一切（列表、「新建分组」「清理」和跳转要等 Orca 连上）
    pub fn works_offline(&self) -> bool {
        matches!(
            self,
            Hit::Settings
                | Hit::More
                | Hit::Lock
                | Hit::Opt(_)
                | Hit::Dismiss
                | Hit::Close
                | Hit::Tab(_)
                | Hit::Search
                | Hit::ClearSearch
                | Hit::ClearFilter
                | Hit::DrawerClose
                | Hit::Mask
                | Hit::NameField(_)
                | Hit::ClearName(_)
                | Hit::Manage
                | Hit::SleepAfter(_)
                | Hit::HideMerged
                | Hit::SafeDelete
                | Hit::Undo(_)
                | Hit::Restore(_)
                | Hit::ShowHidden
                | Hit::Hide(_)
                | Hit::Unhide(_)
                | Hit::Scrollbar
                | Hit::Report
                | Hit::EdFocus(..)
                | Hit::EdClose(..)
                | Hit::CloseIdle
                | Hit::Meter(_)
                | Hit::Back
                | Hit::Refresh
                | Hit::Mix(_)
                | Hit::Weekly(_)
                | Hit::CacheRead
                | Hit::Day(_)
                | Hit::Today
                | Hit::Switch(_)
                | Hit::AddAccount
                | Hit::SshConfig
                | Hit::Ping
        )
    }

    /// 这个区域在哪一块的头栏上；顶栏的按钮、行、对话栏等不在头栏上，为空
    pub fn head(&self) -> Option<Key> {
        match self {
            Hit::Fold(k) | Hit::Head(k) => Some(k.clone()),
            Hit::Split(g) | Hit::Name(g) => Some(Key::Group(g.clone())),
            Hit::Ungroup(p) | Hit::HeadChat(p) => Some(Key::Project(p.clone())),
            Hit::Settings
            | Hit::More
            | Hit::Lock
            | Hit::Opt(_)
            | Hit::Dismiss
            | Hit::Close
            | Hit::NewGroup
            | Hit::Tab(_)
            | Hit::Search
            | Hit::ClearSearch
            | Hit::ClearFilter
            | Hit::Bar(_)
            | Hit::Compose(_)
            | Hit::Row(_)
            | Hit::Confirm(_)
            | Hit::Detail(_)
            | Hit::DrawerClose
            | Hit::Mask
            | Hit::NameField(_)
            | Hit::ClearName(_)
            | Hit::Term(_)
            | Hit::Tray(_)
            | Hit::Manage
            | Hit::SleepAfter(_)
            | Hit::HideMerged
            | Hit::SafeDelete
            | Hit::Undo(_)
            | Hit::Restore(_)
            | Hit::ShowHidden
            | Hit::Hide(_)
            | Hit::Unhide(_)
            | Hit::Scrollbar
            | Hit::Cleanup
            | Hit::Report
            | Hit::Radar(_)
            | Hit::Bleed(_)
            | Hit::EdFocus(..)
            | Hit::EdClose(..)
            | Hit::EdOpen(..)
            | Hit::CloseIdle
            | Hit::Meter(_)
            | Hit::Back
            | Hit::Refresh
            | Hit::Mix(_)
            | Hit::Weekly(_)
            | Hit::CacheRead
            | Hit::Day(_)
            | Hit::Today
            | Hit::Switch(_)
            | Hit::AddAccount
            | Hit::SshConfig
            | Hit::Ping => None,
        }
    }

    /// 这个区域在哪一行上（行本身和行里的按钮、编辑器控件，按工作树编号）；不在行上为空
    pub fn row_id(&self) -> Option<&str> {
        match self {
            Hit::Row(Jump::Focus { worktree, .. } | Jump::Open { worktree, .. }) | Hit::Confirm(Jump::Focus { worktree, .. } | Jump::Open { worktree, .. }) => Some(worktree),
            Hit::Detail(id) => Some(id),
            Hit::EdFocus(id, _) | Hit::EdClose(id, _) | Hit::EdOpen(id, _) => Some(id.as_str()).filter(|id| !id.is_empty()),
            _ => None,
        }
    }

    /// 这个区域在哪个项目的通用对话栏上（对话栏本身和它的按钮）；不在对话栏上为空
    pub fn bar_id(&self) -> Option<&str> {
        match self {
            Hit::Bar(p) | Hit::Compose(p) => Some(p),
            _ => None,
        }
    }
}

/// 滑出的详情抽屉：哪个项目里的哪一行，和滑出的进度（已缓动，0 到 1）
pub struct Drawer<'a> {
    pub project: &'a str,
    pub row: &'a Row,
    pub slide: f32,
}

/// 滑出的托管抽屉要显示的：滑出进度（已缓动，0 到 1）、三条策略、回收站里的、最近操作（从新到旧）
pub struct Manage<'a> {
    pub slide: f32,
    pub policy: &'a Policy,
    pub bin: Vec<BinLine>,
    pub log: Vec<LogLine>,
}

/// 回收站里的一个：工作树编号、名字、还剩多久
pub struct BinLine {
    pub id: String,
    pub label: String,
    pub left: String,
    /// 能拿回（正在从 Orca 删的不能）
    pub undo: bool,
}

/// 最近操作的一条：日志序号、多久以前、谁做的、对哪个、做了什么、现在能不能撤销、撤销过没有
pub struct LogLine {
    pub seq: u64,
    pub ago: String,
    pub by: &'static str,
    pub label: String,
    pub summary: String,
    pub undo: bool,
    pub undone: bool,
}

/// 这一帧要画的东西：列表，和列表之外的筛选栏、设置弹层、详情抽屉、托管抽屉、底栏右端
pub struct Scene<'a> {
    pub blocks: &'a [Block],
    /// 过渡动画：各块在动画开始时的位置，和走到的进度（已缓动，0 到 1）
    pub tween: Option<(&'a HashMap<Key, Span>, f32)>,
    /// 正在拖动
    pub drag: Option<&'a Dragging>,
    /// 现在的筛选和搜索，和筛选栏上的计数（全部的，不随筛选变）
    pub filter: &'a Filter,
    pub counts: Counts,
    /// 开着的弹层
    pub pop: Option<Pop>,
    /// 静默省电：高亮都静止地画，不放动效图层
    pub calm: bool,
    /// 自动取名、开机自启开着（设置弹层里显示）
    pub auto_name: bool,
    pub autostart: bool,
    /// 锁定贴合 Orca（顶栏的锁扣着）
    pub locked: bool,
    pub drawer: Option<Drawer<'a>>,
    pub manage: Option<Manage<'a>>,
    /// 隐藏了几个工作树（为 0 时底栏没有「显示隐藏」），和「显示隐藏」开着没有
    pub hidden: usize,
    pub show_hidden: bool,
    /// 底栏右端的占用（为空不显示）
    pub usage: &'a str,
    /// 正在播的一闪而过的效果
    pub flashes: &'a [Flash],
    /// 正按住滚动条的滑块拖：滑块一直是悬停的样子，列表里没有悬停
    pub thumb_held: bool,
    /// 清理检查正在做（「清理」按钮显示扫描中）；「清理」旁边的提示（如找不到 Claude Code，没有为空）
    pub cleaning: bool,
    pub top_hint: Option<&'a str>,
    /// 底栏里清理报告的路径（没有报告为空）
    pub report: Option<&'a str>,
    /// 项目态势条上的芯片（为空时不显示态势条）
    pub radar: &'a [RadarChip],
    /// 刚由芯片定位到的项目：项目编号和定位以来的秒数（外面描一圈强调色，然后淡出）
    pub locate: Option<(&'a str, f32)>,
    /// 默认打开编辑器（设置弹层里显示，没开编辑器的行里弱图标画它）
    pub editor: Editor,
    /// 列表底部块里的编辑器窗口：Orca 在线时是不属于任何工作树的那些，断开时是全部；为空时没有这一块
    pub others: &'a [Win],
    /// 本机开着的编辑器窗口一共几个（底栏），和「关掉空闲窗」能关几个（为 0 时「IDE」页签下没有这个按钮）
    pub editors_open: usize,
    pub idle: usize,
    /// 哪一页；额度、唤醒、用量和它们的设置（微条、「用量」页、设置弹层里的时区、提醒线和打卡）
    pub page: Page,
    pub gauge: Gauge<'a>,
}

impl<'a> Scene<'a> {
    /// 没有动画、没在拖动、没在筛选、弹层和抽屉都没开的列表
    #[cfg(test)]
    pub fn still(blocks: &'a [Block]) -> Scene<'a> {
        static NO_FILTER: std::sync::LazyLock<Filter> = std::sync::LazyLock::new(Filter::default);
        static NO_METER: std::sync::LazyLock<crate::meter::Meter> = std::sync::LazyLock::new(|| {
            let dir = crate::config::temp_path();
            crate::meter::Meter::off(dir.clone(), std::sync::mpsc::channel().0, 0, Default::default(), dir)
        });
        Scene {
            blocks,
            tween: None,
            drag: None,
            filter: &NO_FILTER,
            counts: Counts::default(),
            pop: None,
            calm: false,
            auto_name: false,
            autostart: false,
            locked: true,
            drawer: None,
            manage: None,
            hidden: 0,
            show_hidden: false,
            usage: "",
            flashes: &[],
            thumb_held: false,
            cleaning: false,
            top_hint: None,
            report: None,
            radar: &[],
            locate: None,
            editor: Editor::Code,
            others: &[],
            editors_open: 0,
            idle: 0,
            page: Page::Desk,
            gauge: Gauge { meter: &NO_METER, tz: Default::default(), alert: Default::default(), cache_read: false, weekly: false, ping: false, mix: Default::default(), sel: None },
        }
    }
}

/// 正在拖动的样子：被拖的那一块、跟着鼠标的影子的上沿（窗口坐标），和现在松手会放到哪（编排不会变的落点不算，为空）
#[derive(Clone, Debug, PartialEq)]
pub struct Dragging {
    pub key: Key,
    pub ghost_top: f32,
    pub target: Option<Target>,
}

/// 一帧画完后留下的信息
pub struct Frame {
    /// 这一帧里各个可点区域的位置（DIP，窗口客户区坐标）
    pub hits: Vec<(D2D_RECT_F, Hit)>,
    /// 列表内容的总高（DIP），滚动范围由它算
    pub content_h: f32,
    /// 这一帧的悬停：画它时鼠标下的可点区域；鼠标不在窗口里或不在任何区域上时为空
    pub hover: Option<Hit>,
    /// 这一帧里要呼吸、要旋转的位置（窗口坐标）；Orca 不在线时为空
    pub spots: Vec<Spot>,
    /// 列表区的上沿和下沿（窗口坐标）：项目态势条之下、底栏之上
    pub list: (f32, f32),
}

/// 界面用到的文字格式，和最近一帧里排好的文字。格式全部不换行、超宽以省略号截断，垂直居中；汉字回退到微软雅黑 UI
pub struct Fonts {
    /// 排文字用
    dw: IDWriteFactory,
    /// 排好的文字，按文字内容分组：同一段文字用同一种格式排进同样大的框，结果总是一样，下一帧直接拿来画。
    /// 每画完一帧丢掉这一帧没用到的（见 `forget_unused`），所以只留着最近一帧画到、量过的文字
    laid: RefCell<HashMap<String, Vec<Laid>>>,
    /// 顶栏应用名
    pub brand: IDWriteTextFormat,
    /// 顶栏副标题
    pub sub: IDWriteTextFormat,
    /// 抽屉标题
    pub drawer_title: IDWriteTextFormat,
    /// 项目头里的项目名（大一号、加粗的高对比主色）
    pub proj_name: IDWriteTextFormat,
    /// 头栏里名字后面的「4 树」「2 项目」（等宽）
    pub meta: IDWriteTextFormat,
    /// 等宽的数（页签里的数、抽屉里的计数、底栏的占用）
    pub count: IDWriteTextFormat,
    /// 头栏右端的状态计数（等宽、加粗）
    pub badge: IDWriteTextFormat,
    /// 行主标题：还没取名的、取过名的（加粗）；压成一行的行的主标题
    pub title: IDWriteTextFormat,
    pub title_bold: IDWriteTextFormat,
    pub compact_title: IDWriteTextFormat,
    /// 行第二行：工作树名 · 分支名
    pub line2: IDWriteTextFormat,
    /// 对话摘要
    pub summary: IDWriteTextFormat,
    /// 状态文字（加粗）
    pub state: IDWriteTextFormat,
    /// 「主」「已隐藏」小标记
    pub tag: IDWriteTextFormat,
    /// 代理标文字（等宽、加粗）
    pub agent: IDWriteTextFormat,
    /// 等宽相对时间，右对齐
    pub age: IDWriteTextFormat,
    /// 底栏文字
    pub status: IDWriteTextFormat,
    /// 居中的提示文字（列表区空白时）
    pub center: IDWriteTextFormat,
    /// 分组名
    pub group: IDWriteTextFormat,
    /// 小按钮上的字：平常、加粗（行里的「确认」）
    pub tool: IDWriteTextFormat,
    pub tool_bold: IDWriteTextFormat,
    /// 顶栏的文字按钮、弹层和抽屉里的字
    pub soft: IDWriteTextFormat,
    /// 聚合提示条
    pub merge: IDWriteTextFormat,
    /// 筛选栏的页签：平常、选中
    pub tab: IDWriteTextFormat,
    pub tab_on: IDWriteTextFormat,
    /// 通用对话栏的「通用对话」
    pub bar_title: IDWriteTextFormat,
    /// 详情抽屉里的文字：平常、加粗（段标题）
    pub info: IDWriteTextFormat,
    pub info_bold: IDWriteTextFormat,
}

/// 一段排好的文字：用的哪种格式（格式对象的地址，格式和字体同生同灭）、框的宽和高（DIP）、排好的结果，
/// 以及上次清理以来用到过没有。颜色和位置不在里面，画的时候才给，所以换主题、换缩放、滚动都照样能用
struct Laid {
    fmt: usize,
    w: f32,
    h: f32,
    layout: IDWriteTextLayout,
    used: bool,
}

/// 文字转成系统要的以 0 结尾的 UTF-16
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// 系统里有这个字体族就用它，没有就用备选
fn family<'a>(dw: &IDWriteFactory, want: &'a str, fallback: &'a str) -> &'a str {
    unsafe {
        let mut coll = None;
        let _ = dw.GetSystemFontCollection(&mut coll, false);
        let (mut idx, mut found) = (0u32, BOOL(0));
        if let Some(coll) = coll {
            let _ = coll.FindFamilyName(PCWSTR(wide(want).as_ptr()), &mut idx, &mut found);
        }
        if found.as_bool() { want } else { fallback }
    }
}

/// 汉字、部首、标点、全角、兼容区、扩展 B 及以后先落到微软雅黑 UI，其余交给系统的后备链
fn cjk_fallback(dw: &IDWriteFactory) -> Option<IDWriteFontFallback> {
    unsafe {
        let dw2: IDWriteFactory2 = dw.cast().ok()?;
        let b = dw2.CreateFontFallbackBuilder().ok()?;
        let ranges = [(0x2E80, 0x2FDF), (0x3000, 0x303F), (0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0xF900, 0xFAFF), (0xFF00, 0xFFEF), (0x20000, 0x2FA1F)]
            .map(|(first, last)| DWRITE_UNICODE_RANGE { first, last });
        let name = wide(FONT_CJK);
        b.AddMapping(&ranges, &[name.as_ptr()], None, None, PCWSTR::null(), 1.0).ok()?;
        if let Ok(sys) = dw2.GetSystemFontFallback() {
            let _ = b.AddMappings(&sys);
        }
        b.CreateFontFallback().ok()
    }
}

impl Fonts {
    /// 建好界面用到的几种文字格式：不换行，超宽以省略号截断，中文回退到微软雅黑
    pub fn new(dw: &IDWriteFactory) -> Fonts {
        let fallback = cjk_fallback(dw);
        let mono = family(dw, FONT_MONO, FONT_MONO_FALLBACK);
        let mk = |name: &str, size: f32, weight: DWRITE_FONT_WEIGHT| unsafe {
            let f = dw
                .CreateTextFormat(PCWSTR(wide(name).as_ptr()), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("zh-CN"))
                .expect("创建字体失败");
            if let (Some(fb), Ok(f1)) = (&fallback, f.cast::<IDWriteTextFormat1>()) {
                let _ = f1.SetFontFallback(fb);
            }
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            if let Ok(sign) = dw.CreateEllipsisTrimmingSign(&f) {
                let _ = f.SetTrimming(&trim, &sign);
            }
            f
        };
        let (n, b) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_BOLD);
        let age = mk(mono, SIZE_AGE, n);
        unsafe {
            let _ = age.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        }
        let center = mk(FONT_UI, SIZE_TITLE, n);
        unsafe {
            let _ = center.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        Fonts {
            dw: dw.clone(),
            laid: RefCell::default(),
            brand: mk(FONT_DISPLAY, SIZE_BRAND, b),
            sub: mk(FONT_UI, SIZE_SUB, n),
            drawer_title: mk(FONT_DISPLAY, SIZE_PROJECT, b),
            proj_name: mk(FONT_DISPLAY, SIZE_PROJECT_NAME, b),
            meta: mk(mono, SIZE_META, n),
            count: mk(mono, SIZE_COUNT, n),
            badge: mk(mono, SIZE_COUNT, b),
            title: mk(FONT_UI, SIZE_TITLE, n),
            title_bold: mk(FONT_UI, SIZE_TITLE, b),
            compact_title: mk(FONT_UI, SIZE_COMPACT_TITLE, n),
            line2: mk(mono, SIZE_LINE2, n),
            summary: mk(FONT_UI, SIZE_SUMMARY, n),
            state: mk(FONT_UI, SIZE_STATE, b),
            tag: mk(FONT_UI, SIZE_TAG, n),
            agent: mk(mono, SIZE_AGENT, b),
            age,
            status: mk(FONT_UI, SIZE_STATUS, n),
            center,
            group: mk(FONT_DISPLAY, SIZE_GROUP, b),
            tool: mk(FONT_UI, SIZE_TOOL, n),
            tool_bold: mk(FONT_UI, SIZE_TOOL, b),
            soft: mk(FONT_UI, SIZE_SOFT, n),
            merge: mk(FONT_UI, SIZE_MERGE, b),
            tab: mk(FONT_UI, SIZE_TAB, n),
            tab_on: mk(FONT_UI, SIZE_TAB, b),
            bar_title: mk(FONT_UI, SIZE_BAR_TITLE, b),
            info: mk(FONT_UI, SIZE_INFO, n),
            info_bold: mk(FONT_UI, SIZE_INFO, b),
        }
    }

    /// 一段文字按格式 `fmt` 排进 `w`×`h` 的框（DIP）的结果：最近一帧排过一模一样的（文字、格式、框的宽高都相同）就拿来用，
    /// 否则新排一次留着。排不出来时为空
    fn layout(&self, text: &str, fmt: &IDWriteTextFormat, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        let fmt_id = fmt.as_raw() as usize;
        let mut laid = self.laid.borrow_mut();
        if let Some(same) = laid.get_mut(text).and_then(|all| all.iter_mut().find(|l| l.fmt == fmt_id && l.w == w && l.h == h)) {
            same.used = true;
            return Some(same.layout.clone());
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.dw.CreateTextLayout(&wide, fmt, w, h) }.ok()?;
        laid.entry(text.to_string()).or_default().push(Laid { fmt: fmt_id, w, h, layout: layout.clone(), used: true });
        Some(layout)
    }

    /// 一帧画完：丢掉上次清理以来没用到的排好的文字（内容换了、窗口宽度变了，旧的那些就不再用到），留下的等下一帧再看
    fn forget_unused(&self) {
        self.laid.borrow_mut().retain(|_, all| {
            all.retain_mut(|l| std::mem::take(&mut l.used));
            !all.is_empty()
        });
    }

    /// 一段文字按格式排成一行的宽度（DIP，向上取整再多留 1，免得刚好放下的文字被截成省略号）
    pub fn width(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        let Some(layout) = self.layout(text, fmt, TEXT_MEASURE_W, TEXT_MEASURE_H) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut m);
        }
        m.widthIncludingTrailingWhitespace.ceil() + 1.0
    }
}

/// 绘制上下文：画布和那支反复换色的画刷，加上主题和字体；每个绘制函数的第一个参数都是它
pub struct P<'a> {
    pub dc: &'a ID2D1DeviceContext,
    pub br: &'a ID2D1SolidColorBrush,
    pub theme: &'a Theme,
    pub fonts: &'a Fonts,
}

impl P<'_> {
    /// 用一种颜色填满矩形
    fn fill(&self, rc: &D2D_RECT_F, color: D2D1_COLOR_F) {
        unsafe {
            self.br.SetColor(&color);
            self.dc.FillRectangle(rc, self.br);
        }
    }

    /// 从 `from` 到 `to` 画一条线
    fn line(&self, from: (f32, f32), to: (f32, f32), color: D2D1_COLOR_F, width: f32) {
        unsafe {
            self.br.SetColor(&color);
            self.dc.DrawLine(point(from), point(to), self.br, width, None);
        }
    }

    /// 用一种颜色填满圆角矩形
    fn fill_round(&self, rc: &D2D_RECT_F, radius: f32, color: D2D1_COLOR_F) {
        unsafe {
            self.br.SetColor(&color);
            self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: *rc, radiusX: radius, radiusY: radius }, self.br);
        }
    }

    /// 细边框的圆角矩形；边线内缩半个线宽，让 1 DIP 的线落在整像素上
    fn stroke_round(&self, rc: &D2D_RECT_F, radius: f32, color: D2D1_COLOR_F) {
        self.stroke_round_w(rc, radius, color, HAIRLINE);
    }

    /// 线宽 `width` 的圆角矩形边框，整条线在矩形里面
    fn stroke_round_w(&self, rc: &D2D_RECT_F, radius: f32, color: D2D1_COLOR_F, width: f32) {
        let inner = inset(rc, width / 2.0);
        unsafe {
            self.br.SetColor(&color);
            self.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: inner, radiusX: radius, radiusY: radius }, self.br, width, None);
        }
    }

    /// 虚线的圆角矩形边框，整条线在矩形里面；`dashes` 是线段和间隔的长度（DIP）
    fn stroke_dashed_round(&self, rc: &D2D_RECT_F, radius: f32, color: D2D1_COLOR_F, width: f32, dashes: [f32; 2]) {
        let inner = inset(rc, width / 2.0);
        // 尖角上限用 Direct2D 的默认值
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_FLAT,
            endCap: D2D1_CAP_STYLE_FLAT,
            dashCap: D2D1_CAP_STYLE_FLAT,
            lineJoin: D2D1_LINE_JOIN_MITER,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            dashOffset: 0.0,
        };
        unsafe {
            let Ok(factory) = self.dc.GetFactory() else { return };
            // 虚线的长度按线宽的倍数给
            let Ok(style) = factory.CreateStrokeStyle(&props, Some(&dashes.map(|d| d / width))) else { return };
            self.br.SetColor(&color);
            self.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: inner, radiusX: radius, radiusY: radius }, self.br, width, &style);
        }
    }

    /// 依次连起 `points` 的折线，`closed` 为真时首尾相连
    fn stroke_poly(&self, points: &[(f32, f32)], closed: bool, color: D2D1_COLOR_F, width: f32) {
        let Some((first, rest)) = points.split_first() else { return };
        unsafe {
            let Ok(factory) = self.dc.GetFactory() else { return };
            let Ok(path) = factory.CreatePathGeometry() else { return };
            let Ok(sink) = path.Open() else { return };
            sink.BeginFigure(point(*first), D2D1_FIGURE_BEGIN_HOLLOW);
            for &pt in rest {
                sink.AddLine(point(pt));
            }
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            if sink.Close().is_ok() {
                self.br.SetColor(&color);
                self.dc.DrawGeometry(&path, self.br, width, None);
            }
        }
    }

    /// 依次连起 `points` 围成的实心多边形
    fn fill_poly(&self, points: &[(f32, f32)], color: D2D1_COLOR_F) {
        let Some((first, rest)) = points.split_first() else { return };
        unsafe {
            let Ok(factory) = self.dc.GetFactory() else { return };
            let Ok(path) = factory.CreatePathGeometry() else { return };
            let Ok(sink) = path.Open() else { return };
            sink.BeginFigure(point(*first), D2D1_FIGURE_BEGIN_FILLED);
            for &pt in rest {
                sink.AddLine(point(pt));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.br.SetColor(&color);
                self.dc.FillGeometry(&path, self.br, None);
            }
        }
    }

    /// 以 `center` 为圆心、`radius` 为半径的实心圆
    fn fill_circle(&self, center: (f32, f32), radius: f32, color: D2D1_COLOR_F) {
        unsafe {
            self.br.SetColor(&color);
            self.dc.FillEllipse(&circle(center, radius), self.br);
        }
    }

    /// 以 `center` 为圆心的圆环；`radius` 量到线宽的中间
    fn stroke_circle(&self, center: (f32, f32), radius: f32, color: D2D1_COLOR_F, width: f32) {
        unsafe {
            self.br.SetColor(&color);
            self.dc.DrawEllipse(&circle(center, radius), self.br, width, None);
        }
    }

    /// 在矩形 `rc` 里画一行文字；超宽时按文字格式截断成省略号。排好的文字由字体留着，下一帧照样的文字不再重排
    fn put(&self, text: &str, fmt: &IDWriteTextFormat, rc: &D2D_RECT_F, color: D2D1_COLOR_F) {
        let Some(layout) = self.fonts.layout(text, fmt, rc.right - rc.left, rc.bottom - rc.top) else { return };
        unsafe {
            self.br.SetColor(&color);
            self.dc.DrawTextLayout(point((rc.left, rc.top)), &layout, self.br, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }

    /// 一 DIP 合多少个设备像素（按画布的 DPI）
    fn scale(&self) -> f32 {
        let (mut dpi, mut _y) = (0.0, 0.0);
        unsafe {
            self.dc.GetDpi(&mut dpi, &mut _y);
        }
        dpi / 96.0
    }

    /// 从 `from` 起画一条不封口的线，线的形状由 `segment` 加进路径（弧、贝塞尔曲线）
    fn stroke_path(&self, from: (f32, f32), segment: impl FnOnce(&ID2D1GeometrySink), color: D2D1_COLOR_F, width: f32) {
        unsafe {
            let Ok(factory) = self.dc.GetFactory() else { return };
            let Ok(path) = factory.CreatePathGeometry() else { return };
            let Ok(sink) = path.Open() else { return };
            sink.BeginFigure(point(from), D2D1_FIGURE_BEGIN_HOLLOW);
            segment(&sink);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.br.SetColor(&color);
                self.dc.DrawGeometry(&path, self.br, width, None);
            }
        }
    }

    /// 把后面的绘制限在矩形 `rc` 里，裁成形状 `mask`（为空时不裁），整体乘上不透明度 `opacity`，直到 `PopLayer`
    fn push_layer(&self, rc: &D2D_RECT_F, mask: Option<ID2D1Geometry>, opacity: f32) {
        let params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: *rc,
            geometricMask: std::mem::ManuallyDrop::new(mask),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        unsafe {
            self.dc.PushLayer(&params, None::<&ID2D1Layer>);
        }
        // 绘制目标已经自己持有了遮罩，这里的引用用完释放
        drop(std::mem::ManuallyDrop::into_inner(params.geometricMask));
    }
}

/// 坐标对 `(x, y)` 转成绘制接口要的点
fn point((x, y): (f32, f32)) -> Vector2 {
    Vector2 { X: x, Y: y }
}

/// 左、上、右、下围成的矩形
fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

/// 点 `(x, y)` 在不在矩形里（含左上边，不含右下边）
fn inside(rc: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

/// 点 `(x, y)`（DIP，窗口客户区坐标）落在 `hits` 里的哪个可点区域上：按先后找第一个（头栏上的按钮排在头栏之前）
pub fn hit_at(hits: &[(D2D_RECT_F, Hit)], x: f32, y: f32) -> Option<&Hit> {
    hits.iter().find(|(rc, _)| inside(rc, x, y)).map(|(_, hit)| hit)
}

/// 以 `center` 为圆心、`radius` 为半径的圆
fn circle(center: (f32, f32), radius: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE { point: point(center), radiusX: radius, radiusY: radius }
}

/// 同一颜色换一个不透明度
fn faded(color: D2D1_COLOR_F, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { a: alpha, ..color }
}

/// 设置、关闭两个按钮的位置：从顶栏右内边距起向左排，垂直居中；`w` 是窗口宽
fn button_rects(w: f32) -> (D2D_RECT_F, D2D_RECT_F) {
    let top = (TOPBAR_H - BTN_H) / 2.0;
    let left_of = |right: f32| rect(right - BTN_W, top, right, top + BTN_H);
    let close = left_of(w - TOPBAR_PAD);
    let settings = left_of(close.left - BTN_GAP);
    (settings, close)
}

/// 图标按钮的位置：按钮 `next` 左边隔一个按钮间距，同样大（锁在设置左边，「⋯」在锁左边）
fn icon_left_of(next: &D2D_RECT_F) -> D2D_RECT_F {
    let right = next.left - BTN_GAP;
    rect(right - BTN_W, next.top, right, next.bottom)
}

/// 锁上的图形：锁身一个圆角框，上面一道锁梁；扣着（`locked`）时锁梁两脚都插进锁身，开着时锁梁抬起、右脚离开锁身；`center` 是按钮中心
fn lock_glyph(p: &P, (cx, cy): (f32, f32), locked: bool, color: D2D1_COLOR_F) {
    let (half, top, bottom) = LOCK_BODY;
    p.stroke_round_w(&rect(cx - half, cy + top, cx + half, cy + bottom), LOCK_R, color, BTN_GLYPH_STROKE);
    let r = LOCK_SHACKLE;
    let arc_y = cy + top - LOCK_RISE - if locked { 0.0 } else { LOCK_OPEN };
    let right_end = if locked { cy + top } else { arc_y };
    let arc = D2D1_ARC_SEGMENT {
        point: point((cx + r, arc_y)),
        size: D2D_SIZE_F { width: r, height: r },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    let shackle = |sink: &ID2D1GeometrySink| unsafe {
        sink.AddLine(point((cx - r, arc_y)));
        sink.AddArc(&arc);
        sink.AddLine(point((cx + r, right_end)));
    };
    p.stroke_path((cx - r, cy + top), shackle, color, BTN_GLYPH_STROKE);
}

/// 矩形的中心
fn center_of(rc: &D2D_RECT_F) -> (f32, f32) {
    ((rc.left + rc.right) / 2.0, (rc.top + rc.bottom) / 2.0)
}

/// 宽 `widths` 的一串块（高 `h`）从 `left`、`top` 起一个接一个往右排，隔 `gap`；一行放不下（过了 `right`）就折到下一行，行距也是 `gap`。
/// 返回各块的位置
fn flow(widths: impl IntoIterator<Item = f32>, (left, right): (f32, f32), top: f32, h: f32, gap: f32) -> Vec<D2D_RECT_F> {
    let (mut x, mut y) = (left, top);
    let mut out = Vec::new();
    for w in widths {
        if x > left && x + w > right {
            (x, y) = (left, y + h + gap);
        }
        out.push(rect(x, y, x + w, y + h));
        x += w + gap;
    }
    out
}

/// 「⋯」按钮上的图形：横排三个小圆点；`center` 是按钮中心
fn more_glyph(p: &P, (cx, cy): (f32, f32), color: D2D1_COLOR_F) {
    for i in [-1.0, 0.0, 1.0] {
        p.fill_circle((cx + i * MORE_DOT_GAP, cy), MORE_DOT_R, color);
    }
}

/// 设置按钮上的图形：一个小圆圈，外面一圈八道短线；`center` 是按钮中心
fn gear_glyph(p: &P, center: (f32, f32), color: D2D1_COLOR_F) {
    let k = GEAR_ICON / ICON_GRID;
    p.stroke_circle(center, GEAR_R * k, color, GEAR_STROKE);
    for i in 0..8 {
        let (sin, cos) = (i as f32 * std::f32::consts::TAU / 8.0).sin_cos();
        let at = |reach: f32| (center.0 + cos * reach * k, center.1 + sin * reach * k);
        p.line(at(GEAR_RAY.0), at(GEAR_RAY.1), color, GEAR_STROKE);
    }
}

/// 「新建分组」按钮上的字
fn new_group_word() -> &'static str {
    tr("新建分组", "New group")
}

/// 顶栏的文字按钮在 `right` 左边多宽：字宽加左右内边距
fn word_button_rect(p: &P, word: &str, right: f32, top: f32, bottom: f32) -> D2D_RECT_F {
    let w = 2.0 * SOFT_PAD_X + p.fonts.width(word, &p.fonts.soft);
    rect(right - w, top, right, bottom)
}

/// 顶栏「新建分组」按钮的位置：锁 `lock` 左边隔一个按钮间距，同样高
fn new_group_rect(p: &P, lock: &D2D_RECT_F) -> D2D_RECT_F {
    word_button_rect(p, new_group_word(), lock.left - BTN_GAP, lock.top, lock.bottom)
}

/// 「托管」按钮上的字
fn manage_word() -> &'static str {
    tr("托管", "Auto")
}

/// 顶栏「托管」按钮的位置：「新建分组」`new_group` 左边隔一个按钮间距，同样高
fn manage_rect(p: &P, new_group: &D2D_RECT_F) -> D2D_RECT_F {
    word_button_rect(p, manage_word(), new_group.left - BTN_GAP, new_group.top, new_group.bottom)
}

/// 「清理」按钮上的字：检查中是「扫描中…」
fn cleanup_word(cleaning: bool) -> &'static str {
    if cleaning { tr("扫描中…", "Scanning…") } else { tr("清理", "Cleanup") }
}

/// 顶栏「清理」按钮的位置：「托管」`manage` 左边隔一个按钮间距，同样高
fn cleanup_rect(p: &P, manage: &D2D_RECT_F, cleaning: bool) -> D2D_RECT_F {
    word_button_rect(p, cleanup_word(cleaning), manage.left - BTN_GAP, manage.top, manage.bottom)
}

/// 工作台顶栏上清理、托管、新建分组（文字按钮和「⋯」菜单里都是）的字
fn desk_word(hit: &Hit, cleaning: bool) -> &'static str {
    match hit {
        Hit::Cleanup => cleanup_word(cleaning),
        Hit::Manage => manage_word(),
        _ => new_group_word(),
    }
}

/// 工作台顶栏锁 `lock` 左边的按钮：应用名右边放得下时是清理、托管、新建分组三个文字按钮，放不下时收成一个「⋯」（点开是这三项的小菜单）。
/// 量的时候「清理」按「扫描中…」算，点了清理顶栏不会在两种排法之间跳
fn desk_buttons(p: &P, lock: &D2D_RECT_F, cleaning: bool) -> Vec<(D2D_RECT_F, Hit)> {
    let new_group = new_group_rect(p, lock);
    let manage = manage_rect(p, &new_group);
    let widest = cleanup_rect(p, &manage, true);
    if NAME_LEFT + p.fonts.width(APP_NAME, &p.fonts.brand) + BTN_GAP <= widest.left {
        vec![(cleanup_rect(p, &manage, cleaning), Hit::Cleanup), (manage, Hit::Manage), (new_group, Hit::NewGroup)]
    } else {
        vec![(icon_left_of(lock), Hit::More)]
    }
}

/// 控件的框：透明底、细边框；`lit`（悬停、或它的弹层开着）时铺控件悬停色、边框加深。返回上面的字和图形该用的颜色
fn control(p: &P, rc: &D2D_RECT_F, lit: bool) -> D2D1_COLOR_F {
    if lit {
        p.fill_round(rc, R_CTRL, p.theme.hover_ctrl);
    }
    p.stroke_round(rc, R_CTRL, if lit { p.theme.border_strong } else { p.theme.border });
    if lit { p.theme.hover_ctrl_text } else { p.theme.text_2 }
}

/// 顶栏的文字按钮（托管、新建分组）：控件的框里一个词
fn word_button(p: &P, rc: &D2D_RECT_F, word: &str, hovered: bool) {
    let color = control(p, rc, hovered);
    p.put(word, &p.fonts.soft, &rect(rc.left + SOFT_PAD_X, rc.top, rc.right - SOFT_PAD_X + TEXT_SLACK, rc.bottom), color);
}

/// 「用量」页顶栏左端、右端的按钮上的字
fn back_word() -> &'static str {
    tr("‹ 工作台", "‹ Workbench")
}
fn refresh_word() -> &'static str {
    tr("刷新", "Refresh")
}

/// 「‹ 工作台」的位置：从顶栏左内边距起，和设置按钮 `settings` 一样高
fn back_rect(p: &P, settings: &D2D_RECT_F) -> D2D_RECT_F {
    let r = word_button_rect(p, back_word(), 0.0, settings.top, settings.bottom);
    rect(TOPBAR_PAD, r.top, TOPBAR_PAD + r.right - r.left, r.bottom)
}

/// 「刷新」的位置：锁 `lock` 左边隔一个按钮间距
fn refresh_rect(p: &P, lock: &D2D_RECT_F) -> D2D_RECT_F {
    word_button_rect(p, refresh_word(), lock.left - BTN_GAP, lock.top, lock.bottom)
}

/// 顶栏的按钮和点了是什么：工作台是清理、托管、新建分组或收起它们的「⋯」（见 `desk_buttons`），「用量」页是「‹ 工作台」和刷新，再是锁、设置、关闭
fn topbar_hits(p: &P, scene: &Scene, w: f32) -> Vec<(D2D_RECT_F, Hit)> {
    let (settings, close) = button_rects(w);
    let lock = icon_left_of(&settings);
    let mut hits = match scene.page {
        Page::Desk => desk_buttons(p, &lock, scene.cleaning),
        Page::Usage => vec![(back_rect(p, &settings), Hit::Back), (refresh_rect(p, &lock), Hit::Refresh)],
    };
    hits.extend([(lock, Hit::Lock), (settings, Hit::Settings), (close, Hit::Close)]);
    hits
}

/// 顶栏。工作台：强调色小方块、应用名和副标题（副标题整段放不下时不显示），右端是清理、托管、新建分组，窄窗口里收成一个「⋯」；
/// 「用量」页：左端「‹ 工作台」和这一页的名字，右端「刷新」。再是锁、设置、关闭（位置来自 `topbar_hits` 用的那几个函数）。
/// 悬停的按钮铺上悬停色，弹层开着时打开它的设置或「⋯」也是，清理检查正在做时「清理」（字换成扫描中）或「⋯」也是；
/// 锁定贴合 Orca 时锁扣着，解除时开着；关闭是一个叉。「清理」旁边有提示时，它占副标题的位置。`w` 是窗口宽，`hover` 是这一帧的悬停区域
fn topbar(p: &P, scene: &Scene, w: f32, hover: Option<&Hit>) {
    p.fill(&rect(0.0, 0.0, w, TOPBAR_H), p.theme.chrome);
    p.fill(&rect(0.0, TOPBAR_H - HAIRLINE, w, TOPBAR_H), p.theme.border);
    let (settings, close) = button_rects(w);
    let lock = icon_left_of(&settings);
    let mid = TOPBAR_H / 2.0;
    // 一个图标按钮：控件的框，中心画图形 `mark`
    let button = |rc: D2D_RECT_F, hit: Hit, lit: bool, mark: &dyn Fn((f32, f32), D2D1_COLOR_F)| {
        let color = control(p, &rc, lit || hover == Some(&hit));
        mark(center_of(&rc), color);
    };
    match scene.page {
        Page::Desk => {
            let buttons = desk_buttons(p, &lock, scene.cleaning);
            let first = buttons[0].0;
            p.fill_round(&rect(TOPBAR_PAD, mid - BRAND_MARK / 2.0, TOPBAR_PAD + BRAND_MARK, mid + BRAND_MARK / 2.0), R_MARK, p.theme.accent);
            let name_end = NAME_LEFT + p.fonts.width(APP_NAME, &p.fonts.brand);
            p.put(APP_NAME, &p.fonts.brand, &rect(NAME_LEFT, 0.0, name_end, TOPBAR_H), p.theme.text);
            // 副标题前有一道竖线隔开应用名
            let sub = tr("Claude & AGY 工作树", "Claude & AGY Worktrees");
            let sep = name_end + BRAND_GAP;
            let sub_left = sep + HAIRLINE + BRAND_GAP;
            let sub_right = sub_left + p.fonts.width(sub, &p.fonts.sub);
            for (rc, hit) in buttons {
                if hit == Hit::More {
                    button(rc, hit, scene.cleaning || scene.pop == Some(Pop::More), &|center, color| more_glyph(p, center, color));
                } else {
                    let lit = (hit == Hit::Cleanup && scene.cleaning) || hover == Some(&hit);
                    word_button(p, &rc, desk_word(&hit, scene.cleaning), lit);
                }
            }
            if let Some(hint) = scene.top_hint {
                // 提示放不下时以省略号截断
                p.put(hint, &p.fonts.sub, &rect(sep, 0.0, (first.left - BRAND_GAP).max(sep), TOPBAR_H), p.theme.confirm);
            } else if sub_right <= first.left - BRAND_GAP {
                p.fill(&rect(sep, mid - BRAND_SEP_H / 2.0, sep + HAIRLINE, mid + BRAND_SEP_H / 2.0), p.theme.border_strong);
                p.put(sub, &p.fonts.sub, &rect(sub_left, 0.0, sub_right, TOPBAR_H), p.theme.muted);
            }
        }
        Page::Usage => {
            let back = back_rect(p, &settings);
            let refresh = refresh_rect(p, &lock);
            word_button(p, &back, back_word(), hover == Some(&Hit::Back));
            word_button(p, &refresh, refresh_word(), hover == Some(&Hit::Refresh));
            // 页名和工作台的副标题一样：整段放不下就不显示
            let (left, title) = (back.right + BRAND_GAP, tr("用量与额度", "Usage & quota"));
            let right = left + p.fonts.width(title, &p.fonts.sub);
            if right <= refresh.left - BRAND_GAP {
                p.put(title, &p.fonts.sub, &rect(left, 0.0, right, TOPBAR_H), p.theme.muted);
            }
        }
    }
    button(lock, Hit::Lock, false, &|center, color| lock_glyph(p, center, scene.locked, color));
    button(settings, Hit::Settings, scene.pop == Some(Pop::Settings), &|center, color| gear_glyph(p, center, color));
    button(close, Hit::Close, false, &|(cx, cy), color| {
        p.line((cx - BTN_GLYPH, cy - BTN_GLYPH), (cx + BTN_GLYPH, cy + BTN_GLYPH), color, BTN_GLYPH_STROKE);
        p.line((cx - BTN_GLYPH, cy + BTN_GLYPH), (cx + BTN_GLYPH, cy - BTN_GLYPH), color, BTN_GLYPH_STROKE);
    });
}

/// 设置弹层里的各项，从上到下：界面主题、高亮模式、语言、自动取名、默认编辑器、时间显示时区、额度提醒阈值、空闲自动打卡、开机自启
const OPTS: [Opt; 9] = [Opt::Theme, Opt::Motion, Opt::Lang, Opt::AutoName, Opt::Editor, Opt::Tz, Opt::Alert, Opt::Ping, Opt::AutoStart];

/// 设置弹层的下沿（DIP）：顶栏下面隔一道缝，各项一行。窗口最矮也放得下它
pub const POP_BOTTOM: f32 = TOPBAR_H + POP_GAP + 2.0 * POP_PAD + OPTS.len() as f32 * POP_ITEM_H;

/// 设置弹层的位置：顶栏下面，右缘和设置按钮对齐；`w` 是窗口宽
fn popover_rect(w: f32) -> D2D_RECT_F {
    let (settings, _) = button_rects(w);
    rect(settings.right - POP_W, TOPBAR_H + POP_GAP, settings.right, POP_BOTTOM)
}

/// 弹层里第 `i` 项的位置
fn opt_rect(pop: &D2D_RECT_F, i: usize) -> D2D_RECT_F {
    let top = pop.top + POP_PAD + i as f32 * POP_ITEM_H;
    rect(pop.left + POP_PAD, top, pop.right - POP_PAD, top + POP_ITEM_H)
}

/// 弹层里一项的名字和现在的值（`dark` 是暗色主题）。语言一项的名字在两种语言下都是「语言/Language」，值总是本来的写法，换到看不懂的语言也找得回来；
/// 配对了 VPS 时空闲自动打卡的值是「由 VPS 接管」
fn opt_words(o: Opt, scene: &Scene, dark: bool) -> (&'static str, &'static str) {
    let on_off = |on: bool| if on { tr("开", "On") } else { tr("关", "Off") };
    let g = &scene.gauge;
    match o {
        Opt::Theme => (tr("界面主题", "Theme"), if dark { tr("暗色", "Dark") } else { tr("亮色", "Light") }),
        Opt::Motion => (tr("高亮模式", "Highlight"), if scene.calm { tr("静默省电", "Still") } else { tr("柔和呼吸", "Breathing") }),
        Opt::Lang => ("语言/Language", if crate::config::is_en() { "English" } else { "中文/Chinese" }),
        Opt::AutoName => (tr("自动取名", "Auto names"), on_off(scene.auto_name)),
        Opt::Editor => (tr("默认编辑器", "Default editor"), scene.editor.label()),
        Opt::Tz => (tr("时间显示时区", "Time zone"), g.tz.label()),
        Opt::Alert => (tr("额度提醒阈值", "Quota alert at"), g.alert.label()),
        Opt::Ping => (tr("空闲自动打卡", "Idle auto-ping"), if g.meter.linked() { tr("由 VPS 接管", "Run by the VPS") } else { on_off(g.ping) }),
        Opt::AutoStart => (tr("开机自启", "Start at sign-in"), on_off(scene.autostart)),
    }
}

/// 设置弹层开着时的可点区域：各项、设置按钮，和弹层以外（点了只关弹层）
fn popover_hits(w: f32, h: f32) -> Vec<(D2D_RECT_F, Hit)> {
    let pop = popover_rect(w);
    let (settings, _) = button_rects(w);
    let mut hits: Vec<(D2D_RECT_F, Hit)> = OPTS.iter().enumerate().map(|(i, o)| (opt_rect(&pop, i), Hit::Opt(*o))).collect();
    hits.push((settings, Hit::Settings));
    hits.push((rect(0.0, 0.0, w, h), Hit::Dismiss));
    hits
}

/// 浮在窗口上的东西（弹层）的投影：往下偏一点、一圈圈往外淡开的几层（Direct2D 不做模糊）
fn shadow(p: &P, rc: &D2D_RECT_F) {
    for i in (1..=SHADOW_STEPS).rev() {
        let spread = i as f32 * 2.0;
        let alpha = p.theme.shadow.a * (SHADOW_STEPS + 1 - i) as f32 / (SHADOW_STEPS * (SHADOW_STEPS + 1) / 2) as f32;
        let at = rect(rc.left - spread, rc.top - spread + SHADOW_Y, rc.right + spread, rc.bottom + spread + SHADOW_Y);
        p.fill_round(&at, R_POP + spread, faded(p.theme.shadow, alpha));
    }
}

/// 弹层的面板：投影、底色和边框
fn pop_panel(p: &P, rc: &D2D_RECT_F) {
    shadow(p, rc);
    p.fill_round(rc, R_POP, p.theme.popover);
    p.stroke_round(rc, R_POP, p.theme.border_strong);
}

/// 设置弹层：浮在列表上的小面板，各项各占一行，左边是名字，右边是现在的值（次要色）；悬停的那项抬亮。
/// 配对了 VPS 时空闲自动打卡整行变灰、悬停不亮（点了没用）
fn popover(p: &P, scene: &Scene, w: f32, hover: Option<&Hit>) {
    let pop = popover_rect(w);
    pop_panel(p, &pop);
    for (i, o) in OPTS.into_iter().enumerate() {
        let rc = opt_rect(&pop, i);
        let off = o == Opt::Ping && scene.gauge.meter.linked();
        if hover == Some(&Hit::Opt(o)) && !off {
            p.fill_round(&rc, R_CTRL, p.theme.raised);
        }
        let (name, value) = opt_words(o, scene, p.theme.dark);
        let value_w = p.fonts.width(value, &p.fonts.soft);
        let value_left = rc.right - POP_ITEM_PAD_X - value_w;
        let (name_color, value_color) = if off { (p.theme.faint, p.theme.faint) } else { (p.theme.text, p.theme.muted) };
        p.put(name, &p.fonts.soft, &rect(rc.left + POP_ITEM_PAD_X, rc.top, value_left - ITEM_GAP, rc.bottom), name_color);
        p.put(value, &p.fonts.soft, &rect(value_left, rc.top, rc.right - POP_ITEM_PAD_X + TEXT_SLACK, rc.bottom), value_color);
    }
}

/// 「⋯」小菜单里的项，从上到下
const MORE_ITEMS: [Hit; 3] = [Hit::Cleanup, Hit::Manage, Hit::NewGroup];

/// 工作台顶栏收起时「⋯」的位置（见 `desk_buttons`）；放得下三个文字按钮时为空
fn more_button(p: &P, scene: &Scene, w: f32) -> Option<D2D_RECT_F> {
    let (settings, _) = button_rects(w);
    desk_buttons(p, &icon_left_of(&settings), scene.cleaning).into_iter().find_map(|(rc, hit)| (hit == Hit::More).then_some(rc))
}

/// 「⋯」小菜单的位置：顶栏下面，右缘和「⋯」`more` 对齐，每项一行
fn more_rect(more: &D2D_RECT_F) -> D2D_RECT_F {
    let top = TOPBAR_H + POP_GAP;
    rect(more.right - MORE_W, top, more.right, top + 2.0 * POP_PAD + MORE_ITEMS.len() as f32 * POP_ITEM_H)
}

/// 「⋯」小菜单开着时的可点区域：各项、「⋯」，和菜单以外（点了只关菜单）
fn more_hits(more: &D2D_RECT_F, w: f32, h: f32) -> Vec<(D2D_RECT_F, Hit)> {
    let menu = more_rect(more);
    let mut hits: Vec<(D2D_RECT_F, Hit)> = MORE_ITEMS.iter().enumerate().map(|(i, hit)| (opt_rect(&menu, i), hit.clone())).collect();
    hits.push((*more, Hit::More));
    hits.push((rect(0.0, 0.0, w, h), Hit::Dismiss));
    hits
}

/// 「⋯」小菜单：和设置弹层一样的小面板，清理（检查中是「扫描中…」）、托管、新建分组各占一行；悬停的那项抬亮
fn more_menu(p: &P, scene: &Scene, more: &D2D_RECT_F, hover: Option<&Hit>) {
    let menu = more_rect(more);
    pop_panel(p, &menu);
    for (i, hit) in MORE_ITEMS.iter().enumerate() {
        let rc = opt_rect(&menu, i);
        if hover == Some(hit) {
            p.fill_round(&rc, R_CTRL, p.theme.raised);
        }
        p.put(desk_word(hit, scene.cleaning), &p.fonts.soft, &rect(rc.left + POP_ITEM_PAD_X, rc.top, rc.right - POP_ITEM_PAD_X, rc.bottom), p.theme.text);
    }
}

/// 筛选栏的五个页签：全部、待确认、完成未看、运行中，隔开后是「IDE」（开着编辑器的），各自点了是什么、字和数
fn tabs(counts: Counts) -> [(Hit, &'static str, usize); 5] {
    [
        (Hit::Tab(Scope::All), tr("全部", "All"), counts.all),
        (Hit::Tab(Scope::State(RowState::Confirm)), tr("待确认", "Confirm"), counts.confirm),
        (Hit::Tab(Scope::State(RowState::Unseen)), tr("完成未看", "Unread"), counts.unseen),
        (Hit::Tab(Scope::State(RowState::Running)), tr("运行中", "Running"), counts.running),
        (Hit::Tab(Scope::Ide), "IDE", counts.ide),
    ]
}

/// 页签 `hit` 是不是筛选 `f` 选中的那个
fn tab_on(hit: &Hit, f: &Filter) -> bool {
    *hit == Hit::Tab(f.scope)
}

/// 筛选栏里排好的一个页签：点了是什么、字（只留状态图形时为空）、数、左右内边距、位置
type Tab = (Hit, &'static str, String, f32, D2D_RECT_F);

/// 还没排位置的一个页签：点了是什么、字（只留状态图形时为空）、数、前面空出的距离、内容（圆点或状态图形、字、数）的宽
type TabSlot = (Hit, &'static str, String, f32, f32);

/// 排好的筛选栏（见 `toolbar_lay`）
struct Toolbar {
    /// 各页签，从左到右
    tabs: Vec<Tab>,
    /// 状态页签只留图形和数
    glyphs: bool,
    /// 搜索框：一行时在页签右边，折行时占满第二行
    search: D2D_RECT_F,
    /// 筛选栏的下沿：折行时多出 `TOOLBAR_WRAP_H`
    bottom: f32,
}

/// 只留图形和数时这个页签的状态（待确认、完成未看、运行中）；全部和「IDE」照常写字，为空
fn tab_glyph(hit: &Hit, glyphs: bool) -> Option<RowState> {
    match hit {
        Hit::Tab(Scope::State(state)) if glyphs => Some(*state),
        _ => None,
    }
}

/// 排筛选栏。页签从左内边距起一个接一个，宽度按字和数（选中的字加粗）算，在第一行里垂直居中；「IDE」和前面隔开一道分隔，名字前多一个小圆点。
/// 搜索框在页签右边，宽 `SEARCH_W`，放不下时变窄：页签的左右内边距一起收窄（最窄 `TAB_PAD_MIN`），尽量给它留出 `SEARCH_MIN_W`。
/// 窗口宽 `w` 窄到这样也放不下时，搜索框折到第二行、占满整行；页签一整行还放不下时，状态页签只留状态图形和数。
/// 折不折行、留不留图形只看窗口宽和语言：判断时页签一律按加粗、数至少按两位量，数变了、换了选中的页签，搜索框不会上下跳
fn toolbar_lay(p: &P, counts: Counts, filter: &Filter, w: f32) -> Toolbar {
    let mid = BAND_TOP + TOOLBAR_H / 2.0;
    // 各页签（见 `TabSlot`）；`fit` 是只为判断折不折行而量
    let measure = |glyphs: bool, fit: bool| -> Vec<TabSlot> {
        tabs(counts)
            .into_iter()
            .map(|(hit, word, n)| {
                let num = n.to_string();
                let digits = p.fonts.width(&num, &p.fonts.count);
                let num_w = TAB_NUM_GAP + if fit { digits.max(p.fonts.width("88", &p.fonts.count)) } else { digits };
                let font = if fit || tab_on(&hit, filter) { &p.fonts.tab_on } else { &p.fonts.tab };
                if let Some(state) = tab_glyph(&hit, glyphs) {
                    return (hit, "", num, TAB_GAP, glyph_w(state) + num_w);
                }
                let (gap, dot) = if hit == Hit::Tab(Scope::Ide) { (IDE_TAB_SEP, IDE_TAB_DOT + TAB_NUM_GAP) } else { (TAB_GAP, 0.0) };
                (hit, word, num, gap, dot + p.fonts.width(word, font) + num_w)
            })
            .collect()
    };
    let fixed = |items: &[TabSlot]| items.iter().skip(1).map(|it| it.3).sum::<f32>() + items.iter().map(|it| it.4).sum::<f32>();
    let words = measure(false, true);
    let squeezed = fixed(&words) + 2.0 * TAB_PAD_MIN * words.len() as f32;
    let line = w - 2.0 * TOOLBAR_PAD_X;
    let beside = line - SEARCH_GAP - SEARCH_MIN_W;
    let (room, wrap, glyphs) = if squeezed <= beside {
        (beside, false, false)
    } else if squeezed <= line {
        (line, true, false)
    } else {
        (line, true, true)
    };
    let items = measure(glyphs, false);
    let pad = ((room - fixed(&items)) / (2.0 * items.len() as f32)).clamp(TAB_PAD_MIN, TAB_PAD_X);
    let mut left = TOOLBAR_PAD_X - items[0].3;
    let mut tabs = Vec::new();
    for (hit, word, num, gap, content) in items {
        left += gap;
        let right = left + 2.0 * pad + content;
        tabs.push((hit, word, num, pad, rect(left, mid - TAB_H / 2.0, right, mid + TAB_H / 2.0)));
        left = right;
    }
    let right = w - TOOLBAR_PAD_X;
    let (search, bottom) = if wrap {
        let top = BAND_TOP + TOOLBAR_H;
        (rect(TOOLBAR_PAD_X, top, right, top + SEARCH_H), top + TOOLBAR_WRAP_H)
    } else {
        let width = (right - left - SEARCH_GAP).min(SEARCH_W);
        (rect(right - width, mid - SEARCH_H / 2.0, right, mid + SEARCH_H / 2.0), BAND_TOP + TOOLBAR_H)
    };
    Toolbar { tabs, glyphs, search, bottom }
}

/// 搜索框里清除按钮的位置：右端，垂直居中
fn clear_rect(search: &D2D_RECT_F) -> D2D_RECT_F {
    let (_, cy) = center_of(search);
    square((search.right - SEARCH_PAD_X / 2.0 - SEARCH_CLEAR / 2.0, cy), SEARCH_CLEAR)
}

/// 筛选栏，照 `bar` 的排法（见 `toolbar_lay`）：五个页签（选中的铺强调色浅底、描强调色边、字加粗；悬停的抬亮；只留图形时是静止的状态图形），
/// 搜索框（关键词或占位提示，有关键词时末尾是清除按钮）。`w` 是窗口宽，`hover` 是这一帧的悬停区域
fn toolbar(p: &P, bar: &Toolbar, w: f32, filter: &Filter, hover: Option<&Hit>) {
    let band = rect(0.0, BAND_TOP, w, bar.bottom);
    p.fill(&band, p.theme.toolbar);
    p.fill(&rect(0.0, band.bottom - HAIRLINE, w, band.bottom), p.theme.border);
    for (hit, word, num, pad, rc) in &bar.tabs {
        let on = tab_on(hit, filter);
        let hot = hover == Some(hit);
        if on {
            p.fill_round(rc, R_CTRL, p.theme.tab_on_bg);
            p.stroke_round(rc, R_CTRL, p.theme.tab_on_border);
        } else if hot {
            p.fill_round(rc, R_CTRL, p.theme.raised);
        }
        let color = if on {
            p.theme.tab_on_text
        } else if hot {
            p.theme.text
        } else {
            p.theme.muted
        };
        let font = if on { &p.fonts.tab_on } else { &p.fonts.tab };
        let mut left = rc.left + pad;
        if let Some(state) = tab_glyph(hit, bar.glyphs) {
            glyph(p, state, (left + glyph_w(state) / 2.0, (rc.top + rc.bottom) / 2.0), p.theme.toolbar, 1.0);
            left += glyph_w(state);
        }
        // 「IDE」：左边一道分隔线，名字前一个灰白小圆点
        if *hit == Hit::Tab(Scope::Ide) {
            let x = rc.left - IDE_TAB_SEP / 2.0;
            p.fill(&rect(x, rc.top + 4.0, x + HAIRLINE, rc.bottom - 4.0), p.theme.border_strong);
            p.fill_circle((left + IDE_TAB_DOT / 2.0, (rc.top + rc.bottom) / 2.0), IDE_TAB_DOT / 2.0, color);
            left += IDE_TAB_DOT + TAB_NUM_GAP;
        }
        let word_w = p.fonts.width(word, font);
        p.put(word, font, &rect(left, rc.top, left + word_w, rc.bottom), color);
        let num_left = left + word_w + TAB_NUM_GAP;
        p.put(num, &p.fonts.count, &rect(num_left, rc.top, rc.right - pad + TEXT_SLACK, rc.bottom), faded(color, TAB_NUM_ALPHA));
    }
    let search = bar.search;
    let lit = hover == Some(&Hit::Search);
    p.fill_round(&search, R_CTRL, p.theme.input);
    p.stroke_round(&search, R_CTRL, if lit { p.theme.border_strong } else { p.theme.border });
    let text_left = search.left + SEARCH_PAD_X;
    let query = filter.query.trim();
    if query.is_empty() {
        p.put(tr("搜索项目 / 分支 / 对话", "Search projects, branches, chats"), &p.fonts.soft, &rect(text_left, search.top, search.right - SEARCH_PAD_X, search.bottom), p.theme.faint);
    } else {
        let clear = clear_rect(&search);
        p.put(query, &p.fonts.soft, &rect(text_left, search.top, clear.left, search.bottom), p.theme.text);
        if hover == Some(&Hit::ClearSearch) {
            p.fill_round(&clear, R_CTRL, p.theme.raised);
        }
        let (cx, cy) = center_of(&clear);
        let g = SEARCH_CLEAR_GLYPH;
        p.line((cx - g, cy - g), (cx + g, cy + g), p.theme.muted, BTN_GLYPH_STROKE);
        p.line((cx - g, cy + g), (cx + g, cy - g), p.theme.muted, BTN_GLYPH_STROKE);
    }
}

/// 筛选栏的可点区域（照 `bar` 的排法）：页签，有关键词时的清除按钮，搜索框
fn toolbar_hits(bar: &Toolbar, filter: &Filter, out: &mut Vec<(D2D_RECT_F, Hit)>) {
    out.extend(bar.tabs.iter().map(|(hit, .., rc)| (*rc, hit.clone())));
    if !filter.query.trim().is_empty() {
        out.push((clear_rect(&bar.search), Hit::ClearSearch));
    }
    out.push((bar.search, Hit::Search));
}

/// 一行里各个元素的位置（DIP）
struct RowGeom {
    /// 左边的状态竖轨（行的下边线之上）
    rail: D2D_RECT_F,
    /// 状态图形的中心：竖轨右边那个图标位的正中，和主标题那一行垂直居中
    glyph: (f32, f32),
    /// 行里三行文字共用的左缘
    left: f32,
    /// 代理标、相对时间和文字右端共用的右缘
    right: f32,
}

/// 一行里各个元素的位置；`(x, y)` 是行的左上角，`w` 是行宽
fn row_geom(x: f32, y: f32, w: f32) -> RowGeom {
    let rail = rect(x, y, x + RAIL_W, y + ROW_H - HAIRLINE);
    let slot_left = rail.right;
    let glyph = (slot_left + SLOT_W / 2.0, y + ROW_PAD_T + TITLE_H / 2.0);
    RowGeom { rail, glyph, left: slot_left + SLOT_W, right: x + w - ROW_PAD_R }
}

/// 顶层块的左缘和宽度：窗口宽 `w` 两边各让出列表的内边距（露出槽底）
fn card_span(w: f32) -> (f32, f32) {
    (LIST_PAD, w - 2.0 * LIST_PAD)
}

/// 项目块里子行（通用对话栏、工作树行）的左缘和右缘：项目块左缘 `x`、宽 `w` 让出边框，左边再让出缩进槽
fn child_span(x: f32, w: f32) -> (f32, f32) {
    (x + HAIRLINE + CHILD_INDENT, x + w - HAIRLINE)
}

/// 项目块里子行区的上沿：项目块上沿 `y` 往下让出上边框和项目头
fn body_top(y: f32) -> f32 {
    y + HAIRLINE + HEAD_H
}

/// 项目块里展开着的通用对话栏占的矩形（含它的下边线）：项目头之下、缩进的子行区里；`(x, y)` 是项目块的左上角，`w` 是项目块宽
fn bar_rect(x: f32, y: f32, w: f32) -> D2D_RECT_F {
    let (left, right) = child_span(x, w);
    let top = body_top(y);
    rect(left, top, right, top + BAR_H)
}

/// 项目块里各工作树行占的矩形（含各自的下边线）：项目头和展开着的通用对话栏之下一行接一行（活跃的三行高，空闲、休眠的一行高）；
/// `(x, y)` 是项目块的左上角，`w` 是项目块宽
fn row_rects(c: &Card, x: f32, y: f32, w: f32) -> Vec<(&Row, D2D_RECT_F)> {
    let (left, right) = child_span(x, w);
    let mut top = body_top(y) + board::bar_h(c);
    c.rows
        .iter()
        .map(|r| {
            let h = board::row_h(r);
            let rc = rect(left, top, right, top + h);
            top += h;
            (r, rc)
        })
        .collect()
}

/// 组内项目块的左缘和宽度：分组块的左缘 `x`、宽 `w` 让出边框和托盘的左右内边距
fn member_span(x: f32, w: f32) -> (f32, f32) {
    let inset = HAIRLINE + TRAY_PAD_X;
    (x + inset, w - 2.0 * inset)
}

/// 工作台列表区的上沿和下沿（窗口坐标）：从 `top`（筛选栏、项目态势条、「IDE」页签下那一行之下）到底栏之上；`win_h` 是窗口高
pub fn list_area(win_h: f32, top: f32) -> (f32, f32) {
    (top, win_h - STATUS_H)
}

/// 列表区 `list`（上沿、下沿）的高
fn list_h(list: (f32, f32)) -> f32 {
    (list.1 - list.0).max(0.0)
}

/// 最大滚动量：内容比列表区 `list` 高出的部分
fn max_scroll(content_h: f32, list: (f32, f32)) -> f32 {
    (content_h - list_h(list)).max(0.0)
}

/// 把一个位置（DIP）取整到最近的整个设备像素；`scale` 是一 DIP 合多少个像素
fn snap_to_pixel(v: f32, scale: f32) -> f32 {
    (v * scale).round() / scale
}

/// 把滚动量夹在内容两端之内；`list` 是列表区
pub fn clamp_scroll(scroll: f32, content_h: f32, list: (f32, f32)) -> f32 {
    scroll.clamp(0.0, max_scroll(content_h, list))
}

/// 列表画在哪个位置：滚动量先收回到内容之内，再取整到整个设备像素。画面、可点区域、要呼吸旋转的位置都按它，
/// 滚动动画也拿它判断这一步画面动没动。`list` 是列表区，`scale` 是一 DIP 合多少个像素
pub fn shown_scroll(scroll: f32, content_h: f32, list: (f32, f32), scale: f32) -> f32 {
    snap_to_pixel(clamp_scroll(scroll, content_h, list), scale)
}

/// 滚动条的滑块在哪（窗口坐标）：上沿和长度，长度按列表区占内容的比例（不短于 `SCROLLBAR_MIN`），在列表区里走的比例就是滚动量占最大滚动量的比例。
/// 内容放得下时没有滚动条，为空。`scroll` 是画面的滚动量，`list` 是列表区
pub fn thumb_span(content_h: f32, scroll: f32, list: (f32, f32)) -> Option<(f32, f32)> {
    let view_h = list_h(list);
    if content_h <= view_h || view_h <= 0.0 {
        return None;
    }
    let len = (view_h * view_h / content_h).max(SCROLLBAR_MIN);
    Some((list.0 + (view_h - len) * scroll / (content_h - view_h), len))
}

/// 滑块的上沿被拖到 `thumb_top`（窗口坐标）时列表滚到哪（`thumb_span` 反过来），不超出内容两端；没有滚动条时是 0
pub fn thumb_scroll(content_h: f32, thumb_top: f32, list: (f32, f32)) -> f32 {
    let Some((_, len)) = thumb_span(content_h, 0.0, list) else { return 0.0 };
    let room = list_h(list) - len;
    let k = if room > 0.0 { (thumb_top - list.0) / room } else { 0.0 };
    clamp_scroll(k * max_scroll(content_h, list), content_h, list)
}

/// 定位到内容里 `span` 那一块时列表滚到哪：已经整块露在列表区里就不动；在上面、或比列表区还高时让它的上沿停在列表顶下一个内边距处，
/// 在下面时让它的下沿刚好露出来（再留一个内边距）。`scroll` 是现在要滚到的位置，`content_h` 是排好之后内容的总高
pub fn reveal_scroll(span: Span, scroll: f32, content_h: f32, list: (f32, f32)) -> f32 {
    let view_h = list_h(list);
    let to = if span.y < scroll || span.h + 2.0 * LIST_PAD > view_h {
        span.y - LIST_PAD
    } else if span.bottom() > scroll + view_h {
        span.bottom() + LIST_PAD - view_h
    } else {
        scroll
    };
    clamp_scroll(to, content_h, list)
}

/// 滚动动画的一步：越接近目标越慢，约 0.12 秒走完。`from` 是现在的滚动量，`to` 是要滚到的位置，`ms` 是距上一步的毫秒数；
/// 离目标不足半个 DIP 时就是目标
pub fn scroll_step(from: f32, to: f32, ms: f32) -> f32 {
    // 余下的距离每过同样长的时间缩小同样的比例：走到哪只看过了多久，与一帧多长无关。
    // 缩小的快慢定成：一格滚轮的距离缩到不足半个 DIP，正好用掉一次滚动的时长
    let tau_ms = SCROLL_SECS * 1000.0 / (WHEEL_STEP / SCROLL_SNAP).ln();
    let left = (to - from) * (-ms / tau_ms).exp();
    if left.abs() < SCROLL_SNAP { to } else { to - left }
}

/// 纵向从 `top` 到 `bottom` 的一段（窗口坐标）有没有露在列表区 `area`（上沿、下沿）里
fn shows(top: f32, bottom: f32, area: (f32, f32)) -> bool {
    bottom > area.0 && top < area.1
}

/// 把内容坐标里的可点区域换到窗口坐标，并裁在列表区 `list` 里；完全滚出去的丢掉
fn to_window(local: Vec<(D2D_RECT_F, Hit)>, scroll: f32, list: (f32, f32)) -> Vec<(D2D_RECT_F, Hit)> {
    let (top, bottom) = list;
    let shift = top - scroll;
    let mut out = Vec::new();
    for (rc, hit) in local {
        let (t, b) = (rc.top + shift, rc.bottom + shift);
        if shows(t, b, (top, bottom)) {
            out.push((rect(rc.left, t.max(top), rc.right, b.min(bottom)), hit));
        }
    }
    out
}

/// 菱形：边长 `side`、圆角 `radius` 的正方形绕中心 `center` 转 45 度，画完还原变换
fn diamond(p: &P, center: (f32, f32), side: f32, radius: f32, color: D2D1_COLOR_F) {
    unsafe {
        let mut old = Matrix3x2::identity();
        p.dc.GetTransform(&mut old);
        p.dc.SetTransform(&(Matrix3x2::rotation_around(45.0, point(center)) * old));
        let half = side / 2.0;
        p.fill_round(&rect(center.0 - half, center.1 - half, center.0 + half, center.1 + half), radius, color);
        p.dc.SetTransform(&old);
    }
}

/// 一段直线渐变铺满 `rc`：从 `from` 到 `to`，`stops` 是（位置 0–1，颜色）。只在画动效的图和一闪而过的扫光时建
fn gradient(p: &P, rc: &D2D_RECT_F, from: (f32, f32), to: (f32, f32), stops: &[(f32, D2D1_COLOR_F)]) {
    let stops: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, color)| D2D1_GRADIENT_STOP { position, color }).collect();
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: point(from), endPoint: point(to) };
    unsafe {
        // 用 ID2D1RenderTarget 那个简单的版本：设备上下文的同名方法要多给色彩空间、精度
        let rt: &ID2D1RenderTarget = p.dc;
        let Ok(stops) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
        let Ok(brush) = p.dc.CreateLinearGradientBrush(&props, None, &stops) else { return };
        p.dc.FillRectangle(rc, &brush);
    }
}

/// 运行中圆环的样子：一圈淡色，加顶上正中左右各 45 度的四分之一圈亮色；画在边长 `RING_ART` 的方块正中，`(x, y)` 是方块的左上角
fn ring_art(p: &P, x: f32, y: f32) {
    let center = (x + RING_ART / 2.0, y + RING_ART / 2.0);
    let radius = (GLYPH_RING - GLYPH_RING_STROKE) / 2.0;
    p.stroke_circle(center, radius, faded(p.theme.running, RING_BASE_ALPHA), GLYPH_RING_STROKE);
    // 角度从右边起顺时针量，顶上是 -90 度
    let at = |degrees: f32| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        (center.0 + cos * radius, center.1 + sin * radius)
    };
    let arc = D2D1_ARC_SEGMENT {
        point: point(at(-45.0)),
        size: D2D_SIZE_F { width: radius, height: radius },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    p.stroke_path(at(-135.0), |sink| unsafe { sink.AddArc(&arc) }, p.theme.running, GLYPH_RING_STROKE);
}

/// 沿边那块图里离外缘 `from` 到 `to` 的一条，沿边画满（图沿边只有一两个像素）；`thick` 是图的厚度
fn strip_rect(side: Side, thick: f32, from: f32, to: f32) -> D2D_RECT_F {
    match side {
        Side::Top => rect(0.0, from, STRIP_OVERDRAW, to),
        Side::Bottom => rect(0.0, thick - to, STRIP_OVERDRAW, thick - from),
        Side::Left => rect(from, 0.0, to, STRIP_OVERDRAW),
        Side::Right => rect(thick - to, 0.0, thick - from, STRIP_OVERDRAW),
    }
}

/// 动效图层用的一块图，从画布左上角画起（尺寸见 `Art::size`）
pub fn art(p: &P, art: Art) {
    match art {
        Art::Rail => p.fill(&rect(0.0, 0.0, RAIL_W, ROW_H), p.theme.confirm),
        Art::Ring => ring_art(p, 0.0, 0.0),
        Art::Diamond => diamond(p, (RING_ART / 2.0, RING_ART / 2.0), GLYPH_DIAMOND, GLYPH_DIAMOND_R, p.theme.confirm),
        Art::Halo => p.stroke_circle((HALO_ART / 2.0, HALO_ART / 2.0), (HALO_D - HALO_STROKE) / 2.0, p.theme.done, HALO_STROKE),
        Art::Flow(_) => {
            // 上下两头透明，中间偏下最亮
            let (w, h) = art.size();
            let (c, hi) = (p.theme.running, p.theme.running_bright);
            gradient(p, &rect(0.0, 0.0, w, h), (0.0, 0.0), (0.0, h), &[(0.0, faded(c, 0.0)), (0.45, c), (0.68, hi), (1.0, faded(hi, 0.0))]);
        }
        Art::Beam(tone, side) => {
            // 光晕和亮芯都以离外缘 1 DIP 的那条线为中心，静止的细框也在这条线上
            let c = tone_color(p.theme, tone);
            p.fill(&strip_rect(side, BEAM_ART, 0.0, HAIRLINE + BEAM_GLOW_W / 2.0), faded(c, BEAM_GLOW_ALPHA));
            p.fill(&strip_rect(side, BEAM_ART, HAIRLINE - BEAM_CORE_W / 2.0, HAIRLINE + BEAM_CORE_W / 2.0), faded(c, BEAM_CORE_ALPHA));
        }
        Art::Glow(tone, side) => {
            // 呼吸到最浓时比平常多出的那层：从外缘往里一像素一像素地变淡
            let (glow, hi) = tone_glow(p.theme, tone);
            let extra = (hi.a - glow.a).max(0.0);
            for i in 0..GLOW_HI_DEPTH as usize {
                let d = i as f32;
                let k = 1.0 - (d + 0.5) / GLOW_HI_DEPTH;
                p.fill(&strip_rect(side, GLOW_HI_DEPTH, d, d + 1.0), faded(hi, extra * k * k));
            }
        }
    }
}

/// 色调的颜色：待确认是琥珀橙，完成未看是翡翠绿
fn tone_color(theme: &Theme, tone: Tone) -> D2D1_COLOR_F {
    match tone {
        Tone::Confirm => theme.confirm,
        Tone::Done => theme.done,
    }
}

/// 色调的内缘微光：平常的、呼吸到最浓时的
fn tone_glow(theme: &Theme, tone: Tone) -> (D2D1_COLOR_F, D2D1_COLOR_F) {
    match tone {
        Tone::Confirm => (theme.confirm_glow, theme.confirm_glow_hi),
        Tone::Done => (theme.done_glow, theme.done_glow_hi),
    }
}

/// 有外框和内缘微光的状态：待确认、完成未看
fn tone_of(state: RowState) -> Option<Tone> {
    match state {
        RowState::Confirm => Some(Tone::Confirm),
        RowState::Unseen => Some(Tone::Done),
        RowState::Running | RowState::Idle | RowState::Asleep => None,
    }
}

/// 状态图形：待确认是菱形，完成未看是实心圆，运行中是带一段亮色的圆环，休眠是半月，空闲是空心小圆；
/// `center` 是图形中心，`bg` 是图形后面的底色，`k` 是缩放（到达时轻弹一下；平常是 1）
fn glyph(p: &P, state: RowState, center: (f32, f32), bg: D2D1_COLOR_F, k: f32) {
    let mut old = Matrix3x2::identity();
    let scaled = (k - 1.0).abs() > f32::EPSILON;
    if scaled {
        unsafe {
            p.dc.GetTransform(&mut old);
            let around = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: center.0 * (1.0 - k), M32: center.1 * (1.0 - k) };
            p.dc.SetTransform(&(around * old));
        }
    }
    match state {
        RowState::Confirm => diamond(p, center, GLYPH_DIAMOND, GLYPH_DIAMOND_R, p.theme.confirm),
        RowState::Unseen => p.fill_circle(center, GLYPH_DOT / 2.0, p.theme.done),
        RowState::Running => ring_art(p, center.0 - RING_ART / 2.0, center.1 - RING_ART / 2.0),
        RowState::Idle => p.stroke_circle(center, (GLYPH_IDLE - GLYPH_RING_STROKE) / 2.0, p.theme.faint, GLYPH_RING_STROKE),
        // 半月：实心圆上用底色挖掉偏向右上的一块
        RowState::Asleep => {
            p.fill_circle(center, GLYPH_MOON_R, p.theme.sleep);
            p.fill_circle((center.0 + GLYPH_MOON_CUT_DX, center.1 + GLYPH_MOON_CUT_DY), GLYPH_MOON_CUT_R, bg);
        }
    }
    if scaled {
        unsafe {
            p.dc.SetTransform(&old);
        }
    }
}

/// 分支图形（三个小圆、一条主干、一条分叉的曲线）；`(x, y)` 是边长 `BRANCH_GLYPH` 的方块的左上角
fn branch_glyph(p: &P, x: f32, y: f32, color: D2D1_COLOR_F) {
    let k = BRANCH_GLYPH / BRANCH_GRID;
    let at = |(gx, gy): (f32, f32)| (x + gx * k, y + gy * k);
    for dot in BRANCH_DOTS {
        p.stroke_circle(at(dot), BRANCH_DOT_R * k, color, BRANCH_STROKE);
    }
    p.line(at(BRANCH_TRUNK[0]), at(BRANCH_TRUNK[1]), color, BRANCH_STROKE);
    let [from, c1, c2, to] = BRANCH_FORK.map(at);
    let fork = D2D1_BEZIER_SEGMENT { point1: point(c1), point2: point(c2), point3: point(to) };
    p.stroke_path(from, |sink| unsafe { sink.AddBezier(&fork) }, color, BRANCH_STROKE);
}

/// 状态的文字和颜色；空闲没有状态文字
fn state_word(theme: &Theme, state: RowState) -> Option<(&'static str, D2D1_COLOR_F)> {
    match state {
        RowState::Confirm => Some((tr("待确认", "Confirm"), theme.confirm)),
        RowState::Unseen => Some((tr("完成未看", "Unread"), theme.done)),
        RowState::Running => Some((tr("运行中", "Running"), theme.running)),
        RowState::Asleep => Some((tr("休眠", "Asleep"), theme.sleep)),
        RowState::Idle => None,
    }
}

/// 状态文字占的宽；空闲没有，为空
fn state_w(p: &P, state: RowState) -> Option<f32> {
    let (word, _) = state_word(p.theme, state)?;
    Some(p.fonts.width(word, &p.fonts.state))
}

/// 状态文字：左缘在 `left`，在 `top` 到 `bottom` 这一行里垂直居中；加粗的状态色，不带底色
fn state_text(p: &P, state: RowState, left: f32, top: f32, bottom: f32) {
    let Some((word, color)) = state_word(p.theme, state) else { return };
    let w = p.fonts.width(word, &p.fonts.state);
    p.put(word, &p.fonts.state, &rect(left, top, left + w + TEXT_SLACK, bottom), color);
}

/// 铺一行（或通用对话栏）`rc` 的底色：中性底，悬停时抬亮一档；待确认、完成未看再叠一层淡淡的状态底（代理不铺底，只靠右侧的代理标区分）。
/// 返回中性底的颜色（休眠的半月拿它挖缺口）
fn ground(p: &P, state: RowState, hot: bool, rc: &D2D_RECT_F) -> D2D1_COLOR_F {
    let color = if hot { p.theme.raised } else { p.theme.row };
    p.fill(rc, color);
    match state {
        RowState::Confirm => p.fill(rc, p.theme.confirm_bg),
        RowState::Unseen => p.fill(rc, p.theme.done_bg),
        RowState::Running | RowState::Idle | RowState::Asleep => {}
    }
    color
}

/// 宽 `w` 的行、对话栏或项目头窄不窄：窄的行代理标只写首字母，压成一行的「详情」和项目头的「+ 快聊」「移出组」不再占位
fn narrow(w: f32) -> bool {
    w < ROW_NARROW_W
}

/// 代理标的文字和颜色：Claude 和 AGY 各有颜色（`short` 时只写首字母，和额度微条的 C、A 一样），其他类型用中性色
fn agent_label(theme: &Theme, kind: AgentKind, short: bool) -> (&'static str, D2D1_COLOR_F) {
    match kind {
        AgentKind::Claude => (if short { "C" } else { "Claude" }, theme.agent_claude),
        AgentKind::Agy => (if short { "A" } else { "AGY" }, theme.agent_agy),
        AgentKind::Other => (tr("代理", "Agent"), theme.muted),
    }
}

/// 代理标，从右缘 `right` 往左排，在 `top` 到 `bottom` 这一行里垂直居中：圆点和名字（`short` 时是首字母）都是代理的颜色，弱化的变淡；
/// 没有代理时是一道淡色的「—」。返回排完后的左缘
fn agent_marks(p: &P, marks: &[(AgentKind, bool)], short: bool, right: f32, top: f32, bottom: f32) -> f32 {
    let mid = (top + bottom) / 2.0;
    if marks.is_empty() {
        let w = p.fonts.width(NO_AGENT, &p.fonts.agent);
        p.put(NO_AGENT, &p.fonts.agent, &rect(right - w, top, right, bottom), p.theme.faint);
        return right - w;
    }
    let mut edge = right;
    for (i, (kind, weak)) in marks.iter().enumerate().rev() {
        let (label, color) = agent_label(p.theme, *kind, short);
        let color = faded(color, if *weak { MARK_WEAK_ALPHA } else { 1.0 });
        let text_w = p.fonts.width(label, &p.fonts.agent);
        edge -= MARK_DOT + MARK_GAP + text_w;
        p.fill_circle((edge + MARK_DOT / 2.0, mid), MARK_DOT / 2.0, color);
        let text_left = edge + MARK_DOT + MARK_GAP;
        p.put(label, &p.fonts.agent, &rect(text_left, top, text_left + text_w, bottom), color);
        if i > 0 {
            edge -= ITEM_GAP;
        }
    }
    edge
}

/// 「主」「已隐藏」小标记：左缘在 `left`、以 `mid` 为垂直中线，细边框、次要色的小字；返回右缘
fn small_tag(p: &P, word: &str, left: f32, mid: f32) -> f32 {
    let w = p.fonts.width(word, &p.fonts.tag) + 2.0 * TAG_PAD_X;
    let rc = rect(left, mid - TAG_H / 2.0, left + w, mid + TAG_H / 2.0);
    p.stroke_round(&rc, R_TAG, p.theme.border_strong);
    p.put(word, &p.fonts.tag, &rect(rc.left + TAG_PAD_X, rc.top, rc.right - TAG_PAD_X + TEXT_SLACK, rc.bottom), p.theme.muted);
    rc.right
}

/// 「确认」「详情」按钮上的字
fn confirm_word() -> &'static str {
    tr("确认", "Confirm")
}
fn detail_word() -> &'static str {
    tr("详情", "Details")
}

/// 摘要那一行的上沿：`y` 是行的上沿
fn summary_top(y: f32) -> f32 {
    y + ROW_PAD_T + TITLE_H + LINE_GAP + LINE2_H + LINE_GAP
}

/// 行里摘要那一行右端的控件：待确认的行最右是「确认」，再往左（或最右）是「详情」，一直露着，再往左是编辑器控件（`ed` 是默认编辑器）。
/// `geom` 是这一行的排法，`y` 是行的上沿；返回（确认，详情，编辑器控件）
fn row_buttons(p: &P, r: &Row, ed: Editor, geom: &RowGeom, y: f32) -> (Option<D2D_RECT_F>, D2D_RECT_F, EdCtl) {
    let mid = summary_top(y) + SUMMARY_H / 2.0;
    let mut right = geom.right;
    let mut button = |word: &str, font: &IDWriteTextFormat| {
        let w = p.fonts.width(word, font) + 2.0 * ROW_BTN_PAD_X;
        let rc = rect(right - w, mid - ROW_BTN_H / 2.0, right, mid + ROW_BTN_H / 2.0);
        right = rc.left - ROW_BTN_GAP;
        rc
    };
    let confirm = (r.state == RowState::Confirm).then(|| button(confirm_word(), &p.fonts.tool_bold));
    let detail = button(detail_word(), &p.fonts.tool);
    (confirm, detail, ed_ctl(p, &r.editors, ed, right, mid))
}

/// 小按钮：透明底、细边框、字；悬停时铺控件悬停色、边框加深。`urgent` 的（行里的「确认」）字和边框是待确认色、字加粗，
/// 悬停时整块铺满待确认色。`alpha` 是整个按钮的不透明度
fn mini_button(p: &P, rc: &D2D_RECT_F, word: &str, urgent: bool, hovered: bool, alpha: f32) {
    let t = p.theme;
    let (fill, line, fg, font) = if urgent {
        (hovered.then_some(t.confirm), t.confirm, if hovered { t.on_status } else { t.confirm }, &p.fonts.tool_bold)
    } else {
        (hovered.then_some(t.hover_ctrl), if hovered { t.border_strong } else { t.border }, if hovered { t.hover_ctrl_text } else { t.text_2 }, &p.fonts.tool)
    };
    if let Some(fill) = fill {
        p.fill_round(rc, R_CTRL, faded(fill, fill.a * alpha));
    }
    p.stroke_round(rc, R_CTRL, faded(line, line.a * alpha));
    p.put(word, font, &rect(rc.left + ROW_BTN_PAD_X, rc.top, rc.right - ROW_BTN_PAD_X + TEXT_SLACK, rc.bottom), faded(fg, fg.a * alpha));
}

/// 画好的编辑器图形，连同画它们的设备和缩放：只能在同一设备上用，换了设备（正式运行时不换，测试里每次新建）或缩放就全部重画
struct Marks {
    device: Option<ID2D1Device>,
    scale: f32,
    /// 编辑器、颜色（RGBA）、画好的图。颜色只有主题里固定的几种（常驻弱图标、悬停、控件上），每种画一张
    drawn: Vec<(Editor, [f32; 4], ID2D1Bitmap)>,
}

thread_local! {
    /// 画好的编辑器图形（见 `Marks`）
    static ED_MARKS: RefCell<Marks> = const { RefCell::new(Marks { device: None, scale: 0.0, drawn: Vec::new() }) };
}

/// 在 `dc` 的设备上用 `color` 画一张编辑器 `ed` 的图形：边长 `ED_MARK`，图形居中、边长 `ED_GLYPH`、线宽 `ED_STROKE`，
/// 拐角和线头是圆的。VS Code 是旗形加左边的折角，Cursor 是六边形加从中心出去的三条棱
fn ed_mark(dc: &ID2D1DeviceContext, ed: Editor, color: D2D1_COLOR_F) -> Option<ID2D1Bitmap> {
    let edges = ED_CURSOR_EDGES.map(|end| [(ICON_GRID / 2.0, ICON_GRID / 2.0), end]);
    let figures: Vec<(&[(f32, f32)], bool)> = match ed {
        Editor::Code => vec![(&ED_CODE_FLAG, true), (&ED_CODE_HOOK, true)],
        Editor::Cursor => std::iter::once((&ED_CURSOR_HEX[..], true)).chain(edges.iter().map(|e| (&e[..], false))).collect(),
    };
    let k = ED_GLYPH / ICON_GRID;
    let at = |(gx, gy): (f32, f32)| point((ED_MARK / 2.0 + (gx - ICON_GRID / 2.0) * k, ED_MARK / 2.0 + (gy - ICON_GRID / 2.0) * k));
    unsafe {
        let factory = dc.GetFactory().ok()?;
        let path = factory.CreatePathGeometry().ok()?;
        let sink = path.Open().ok()?;
        for (points, closed) in figures {
            let (first, rest) = points.split_first()?;
            sink.BeginFigure(at(*first), D2D1_FIGURE_BEGIN_HOLLOW);
            for &pt in rest {
                sink.AddLine(at(pt));
            }
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
        }
        sink.Close().ok()?;
        let round = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            ..Default::default()
        };
        let style = factory.CreateStrokeStyle(&round, None).ok()?;
        let size = D2D_SIZE_F { width: ED_MARK, height: ED_MARK };
        let rt = dc.CreateCompatibleRenderTarget(Some(&size), None, None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE).ok()?;
        let brush = rt.CreateSolidColorBrush(&color, None).ok()?;
        rt.BeginDraw();
        rt.Clear(None);
        rt.DrawGeometry(&path, &brush, ED_STROKE, &style);
        rt.EndDraw(None, None).ok()?;
        rt.GetBitmap().ok()
    }
}

/// 编辑器的图形（见 `ed_mark`），中心在 `center`。每行每帧都画，所以每种颜色只画一次成图、之后直接贴：
/// 每帧现描或者贴透明度遮罩，滚动时 WARP 占的内存都会多出 1–3 MB
fn editor_glyph(p: &P, ed: Editor, center: (f32, f32), color: D2D1_COLOR_F) {
    unsafe {
        let Ok(device) = p.dc.GetDevice() else { return };
        let scale = p.scale();
        let rgba = [color.r, color.g, color.b, color.a];
        let mark = ED_MARKS.with_borrow_mut(|marks| {
            if marks.device.as_ref() != Some(&device) || marks.scale != scale {
                *marks = Marks { device: Some(device), scale, drawn: Vec::new() };
            }
            if let Some((_, _, mark)) = marks.drawn.iter().find(|(e, c, _)| *e == ed && *c == rgba) {
                return Some(mark.clone());
            }
            let mark = ed_mark(p.dc, ed, color)?;
            marks.drawn.push((ed, rgba, mark.clone()));
            Some(mark)
        });
        let Some(mark) = mark else { return };
        // 图的左上角落在整个像素上，贴上去才不发虚
        let (x, y) = (snap_to_pixel(center.0 - ED_MARK / 2.0, scale), snap_to_pixel(center.1 - ED_MARK / 2.0, scale));
        let to = D2D_RECT_F { left: x, top: y, right: x + ED_MARK, bottom: y + ED_MARK };
        p.dc.DrawBitmap(&mark, Some(&to), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
    }
}

/// 编辑器控件上的简称：开着的是最前面那个窗口的编辑器，还开着别的窗口时后面标「+N」；没开的是默认编辑器 `ed`
fn ed_word(wins: &[Win], ed: Editor) -> String {
    match wins {
        [] => ed.short().to_string(),
        [w] => w.editor.short().to_string(),
        [w, rest @ ..] => format!("{} +{}", w.editor.short(), rest.len()),
    }
}

/// 编辑器控件两格的位置
struct EdCtl {
    /// 主体：开着时是存活圆点、图形、简称，没开时是弱图标（简称不显示时也留着位置，悬停时文字不跳）
    main: D2D_RECT_F,
    /// 「×」那一格；没开编辑器时为空
    close: Option<D2D_RECT_F>,
}

/// 排出编辑器控件（`wins` 是这一行开着的窗口，`ed` 是默认编辑器）：开着时是主体和「×」两格，没开时只有弱图标一格；右缘在 `right`，以 `mid` 为垂直中线
fn ed_ctl(p: &P, wins: &[Win], ed: Editor, right: f32, mid: f32) -> EdCtl {
    let (top, bottom) = (mid - ROW_BTN_H / 2.0, mid + ROW_BTN_H / 2.0);
    let text_w = p.fonts.width(&ed_word(wins, ed), &p.fonts.agent);
    if wins.is_empty() {
        let w = ED_PAD_X + ED_GLYPH + ED_GAP + text_w + ED_PAD_X;
        return EdCtl { main: rect(right - w, top, right, bottom), close: None };
    }
    let close = rect(right - ED_CLOSE_W, top, right, bottom);
    let w = ED_PAD_X + ED_DOT + ED_GAP + ED_GLYPH + ED_GAP + text_w + ED_PAD_X;
    EdCtl { main: rect(close.left - w, top, close.left, bottom), close: Some(close) }
}

/// 编辑器控件两格的可点区域：开着时主体切到最前面那个窗口、「×」关掉它，没开时弱图标用默认编辑器打开。`id` 是所在工作树（「其他编辑器窗口」块里为空）
fn ed_hits(id: &str, wins: &[Win]) -> (Hit, Option<Hit>) {
    match wins.first() {
        Some(w) => (Hit::EdFocus(id.into(), w.hwnd), Some(Hit::EdClose(id.into(), w.hwnd))),
        None => (Hit::EdOpen(id.into(), None), None),
    }
}

/// 画编辑器控件（位置见 `ed_ctl`，可点区域见 `ed_hits`），全用中性灰阶，不占状态色。开着时：浅底、细边框（最前面那个编辑器窗口的边框用高对比色），
/// 灰白的存活圆点、图形、简称，「×」一格；悬停的那格抬亮。没开时：只有一个淡淡的图形，鼠标在这一行（`hot`）上时提亮、描边、露出简称
fn ed_draw(p: &P, wins: &[Win], ed: Editor, c: &EdCtl, (id, hot, hover): (&str, bool, Option<&Hit>)) {
    let t = p.theme;
    let (focus, close_hit) = ed_hits(id, wins);
    let main_hot = hover == Some(&focus);
    let mid = (c.main.top + c.main.bottom) / 2.0;
    let mut x = c.main.left + ED_PAD_X;
    let Some(close) = c.close else {
        if !hot && !main_hot {
            editor_glyph(p, ed, (x + ED_GLYPH / 2.0, mid), t.faint);
            return;
        }
        if main_hot {
            p.fill_round(&c.main, R_CTRL, t.hover_ctrl);
        }
        p.stroke_round(&c.main, R_CTRL, t.border_strong);
        let fg = if main_hot { t.hover_ctrl_text } else { t.text_2 };
        editor_glyph(p, ed, (x + ED_GLYPH / 2.0, mid), fg);
        x += ED_GLYPH + ED_GAP;
        p.put(ed.short(), &p.fonts.agent, &rect(x, c.main.top, c.main.right - ED_PAD_X + TEXT_SLACK, c.main.bottom), fg);
        return;
    };
    let whole = rect(c.main.left, c.main.top, close.right, c.main.bottom);
    p.fill_round(&whole, R_CTRL, t.raised);
    if main_hot {
        p.fill_round(&c.main, R_CTRL, t.hover_ctrl);
    }
    let close_hot = close_hit.as_ref().is_some_and(|h| hover == Some(h));
    if close_hot {
        p.fill_round(&close, R_CTRL, t.hover_ctrl);
    }
    p.fill(&rect(close.left, close.top + 1.0, close.left + HAIRLINE, close.bottom - 1.0), t.border);
    p.stroke_round(&whole, R_CTRL, if wins[0].active { t.text_hi } else { t.border_strong });
    p.fill_circle((x + ED_DOT / 2.0, mid), ED_DOT / 2.0, t.text_2);
    x += ED_DOT + ED_GAP;
    editor_glyph(p, wins[0].editor, (x + ED_GLYPH / 2.0, mid), t.text);
    x += ED_GLYPH + ED_GAP;
    p.put(&ed_word(wins, ed), &p.fonts.agent, &rect(x, c.main.top, c.main.right - ED_PAD_X + TEXT_SLACK, c.main.bottom), t.text_hi);
    let (cx, cy) = center_of(&close);
    let g = SEARCH_CLEAR_GLYPH;
    let color = if close_hot { t.hover_ctrl_text } else { t.muted };
    p.line((cx - g, cy - g), (cx + g, cy + g), color, BTN_GLYPH_STROKE);
    p.line((cx - g, cy + g), (cx + g, cy - g), color, BTN_GLYPH_STROKE);
}

/// 编辑器控件的可点区域（位置见 `ed_ctl`）加进 `out`，「×」在前；`clip` 是能点的纵向范围
fn ed_add(id: &str, wins: &[Win], c: &EdCtl, clip: (f32, f32), out: &mut Vec<(D2D_RECT_F, Hit)>) {
    let (focus, close) = ed_hits(id, wins);
    if let (Some(rc), Some(hit)) = (c.close, close) {
        out.extend(clip_to(rc, clip).map(|rc| (rc, hit)));
    }
    out.extend(clip_to(c.main, clip).map(|rc| (rc, focus)));
}

/// 一行的样子：鼠标在不在这一行上、这一帧的悬停区域（行里的按钮悬停时抬亮）、
/// 会动的部分是否留给动效图层画、选没选静默省电、正在播的一闪而过的效果（种类和开始以来的秒数），以及默认打开编辑器（弱图标画它）
#[derive(Clone, Copy)]
struct RowLook<'a> {
    hot: bool,
    hover: Option<&'a Hit>,
    animated: bool,
    calm: bool,
    flash: Option<(FlashKind, f32)>,
    editor: Editor,
}

/// 一闪而过的效果走到哪：`secs` 是开始以来的秒数，`dur` 是这一段多长；返回缓动后的 0 到 1，过了这一段为空
fn phase(secs: f32, dur: f32) -> Option<f32> {
    (secs < dur).then(|| board::ease(secs / dur))
}

/// 轻弹的缩放：先从小放大过头，再落回原大；`secs` 是开始以来的秒数
fn pop_scale(secs: f32) -> f32 {
    let u = (secs / POP_SECS).clamp(0.0, 1.0);
    if u < POP_PEAK_AT { POP_FROM + (POP_PEAK - POP_FROM) * board::ease(u / POP_PEAK_AT) } else { POP_PEAK + (1.0 - POP_PEAK) * (u - POP_PEAK_AT) / (1.0 - POP_PEAK_AT) }
}

/// 从左扫到右的一道光带：中间浓（`color` 自带的不透明度）、两边淡，`t` 是走到的进度；只画在 `full` 里
fn sweep_band(p: &P, full: &D2D_RECT_F, t: f32, color: D2D1_COLOR_F) {
    let w = full.right - full.left;
    let center = full.left - SWEEP_W + t * (w + 2.0 * SWEEP_W);
    let band = rect((center - SWEEP_W).max(full.left), full.top, (center + SWEEP_W).min(full.right), full.bottom);
    if band.right > band.left {
        let clear = faded(color, 0.0);
        gradient(p, &band, (center - SWEEP_W, full.top), (center + SWEEP_W, full.top), &[(0.0, clear), (0.5, color), (1.0, clear)]);
    }
}

/// 待确认、完成未看的整行外框和内缘微光（静止的那部分）：从边往里一道道变淡的细框叠出往里晕开的光，外缘里面 1 DIP 处一道细框
/// （静默省电时粗一些、浓一些）。`alpha` 是整体的浓淡（点过之后淡出时小于 1）
fn state_frame(p: &P, rc: &D2D_RECT_F, tone: Tone, calm: bool, alpha: f32) {
    let (glow, _) = tone_glow(p.theme, tone);
    let depth = GLOW_STEPS as f32 * GLOW_STEP_W;
    for i in 0..GLOW_STEPS {
        let d = GLOW_STEP_W * (i as f32 + 0.5);
        let k = 1.0 - d / depth;
        p.stroke_round_w(&inset(rc, d), 0.0, faded(glow, glow.a * GLOW_STEP_ALPHA * k * k * alpha), GLOW_STEP_W);
    }
    let (w, a) = if calm { (FRAME_CALM_W, FRAME_CALM_ALPHA) } else { (FRAME_W, FRAME_ALPHA) };
    p.stroke_round_w(&inset(rc, HAIRLINE), 0.0, faded(tone_color(p.theme, tone), a * alpha), w);
}

/// 行（或通用对话栏）上表示状态的部分：一闪而过的扫光，待确认、完成未看的外框和内缘微光，竖轨，状态图形，以及点过之后外框和竖轨的淡出。
/// `full` 是行（下边线之上），`rail` 是竖轨，`glyph_at` 是状态图形的中心（对话栏空闲时不画图形，为空），`ground` 是底色。
/// 会动的部分（待确认的竖轨和菱形、运行中的圆环）在 `look.animated` 时留给动效图层（见 `spots`），运行中的竖轨这时只画淡色的底
fn state_marks(p: &P, state: RowState, full: &D2D_RECT_F, rail: &D2D_RECT_F, glyph_at: Option<(f32, f32)>, ground: D2D1_COLOR_F, look: &RowLook) {
    let secs_of = |kind: FlashKind| look.flash.filter(|(k, _)| *k == kind).map(|(_, secs)| secs);
    if let Some((kind, secs)) = look.flash
        && let Some((dur, color)) = kind.sweep()
        && let Some(t) = phase(secs, dur)
    {
        sweep_band(p, full, t, color(p.theme));
    }
    if let Some(tone) = tone_of(state) {
        state_frame(p, full, tone, look.calm, 1.0);
    } else if let Some(t) = secs_of(FlashKind::Read).and_then(|secs| phase(secs, FADE_SECS)) {
        state_frame(p, full, Tone::Done, look.calm, 1.0 - t);
        p.fill(rail, faded(p.theme.done, 1.0 - t));
    }
    match state {
        RowState::Confirm if !look.animated => p.fill(rail, p.theme.confirm),
        RowState::Unseen => {
            // 刚完成时自上而下灌满
            let fill = secs_of(FlashKind::Done).map_or(1.0, |secs| board::ease(secs / FILL_SECS));
            p.fill(&rect(rail.left, rail.top, rail.right, rail.top + (rail.bottom - rail.top) * fill), p.theme.done);
        }
        RowState::Running => p.fill(rail, if look.animated { p.theme.running_rail } else { p.theme.running }),
        RowState::Asleep => p.fill(rail, faded(p.theme.sleep, ASLEEP_RAIL_ALPHA)),
        RowState::Confirm | RowState::Idle => {}
    }
    if let Some(center) = glyph_at {
        let pop = match state {
            RowState::Confirm => secs_of(FlashKind::Confirm),
            RowState::Unseen => secs_of(FlashKind::Done),
            _ => None,
        }
        .filter(|secs| *secs < POP_SECS);
        let left_to_layers = look.animated && (state == RowState::Running || (state == RowState::Confirm && pop.is_none()));
        if !left_to_layers {
            glyph(p, state, center, ground, pop.map_or(1.0, pop_scale));
        }
    }
}

/// 行首的小标记：主工作区是「主」，隐藏的是「已隐藏」，都不是为空
fn row_tag(r: &Row) -> Option<&'static str> {
    if r.main {
        Some(tr("主", "Main"))
    } else if r.hidden {
        Some(tr("已隐藏", "Hidden"))
    } else {
        None
    }
}

/// 一个工作树行：空闲、休眠的压成一行（见 `compact_row`），其余是完整的三行（见 `full_row`）。
/// 休眠的、隐藏的行画在一个降低了不透明度的图层里，整行一起变淡（悬停时淡得少些）。`(x, y)` 是行的左上角，`w` 是行宽
fn row(p: &P, r: &Row, x: f32, y: f32, w: f32, look: RowLook) {
    let whole = rect(x, y, x + w, y + board::row_h(r));
    let dim = r.state == RowState::Asleep || r.hidden;
    if dim {
        p.push_layer(&whole, None, if look.hot { ASLEEP_HOVER_ALPHA } else { ASLEEP_ALPHA });
    }
    if r.compact() {
        compact_row(p, r, &whole, look);
    } else {
        full_row(p, r, x, y, w, look);
    }
    if dim {
        unsafe {
            p.dc.PopLayer();
        }
    }
}

/// 压成一行时右端各元素的位置，从右往左：相对时间（返回它的宽）、代理标、编辑器控件（`ed` 是默认编辑器）、「详情」，都垂直居中；
/// `rc` 是这一行（含下边线），`narrow` 是它窄（见 `narrow`）。返回（编辑器控件，详情，相对时间的宽）
fn compact_right(p: &P, r: &Row, ed: Editor, rc: &D2D_RECT_F, narrow: bool) -> (EdCtl, D2D_RECT_F, f32) {
    let right = rc.right - ROW_PAD_R;
    let mid = (rc.top + rc.bottom - HAIRLINE) / 2.0;
    let age_w = p.fonts.width(&r.ago, &p.fonts.age).max(AGE_W);
    let marks_w = agent_marks_w(p, &r.marks, narrow);
    let ctl = ed_ctl(p, &r.editors, ed, right - age_w - ITEM_GAP - marks_w - ITEM_GAP, mid);
    let detail_right = ctl.main.left - ITEM_GAP;
    let w = p.fonts.width(detail_word(), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    (ctl, rect(detail_right - w, mid - ROW_BTN_H / 2.0, detail_right, mid + ROW_BTN_H / 2.0), age_w)
}

/// 代理标排成一行的宽（见 `agent_marks`）
fn agent_marks_w(p: &P, marks: &[(AgentKind, bool)], short: bool) -> f32 {
    if marks.is_empty() {
        return p.fonts.width(NO_AGENT, &p.fonts.agent);
    }
    let labels: f32 = marks.iter().map(|(kind, _)| MARK_DOT + MARK_GAP + p.fonts.width(agent_label(p.theme, *kind, short).0, &p.fonts.agent)).sum();
    labels + ITEM_GAP * (marks.len() - 1) as f32
}

/// 空闲、休眠的工作树行压成的一行：状态图形、「主」或「已隐藏」、主标题（常规字重、次要色）、「· 分支名」（等宽、淡色），
/// 右端是「详情」（只在鼠标停在这一行上时浮现）、编辑器控件、代理标和相对时间；单击照常跳转。`rc` 是这一行（含下边线）。
/// 「详情」不显示时也给它留着位置，鼠标移上来时文字不跳；窄的行（见 `narrow`）不留，它浮现时铺上行的底色盖住下面的字，
/// 主标题也先占满，分支名要整个放得下才显示
fn compact_row(p: &P, r: &Row, rc: &D2D_RECT_F, look: RowLook) {
    let full = rect(rc.left, rc.top, rc.right, rc.bottom - HAIRLINE);
    let ground = ground(p, r.state, look.hot, rc);
    p.fill(&rect(rc.left, full.bottom, rc.right, rc.bottom), p.theme.border_soft);
    let rail = rect(rc.left, rc.top, rc.left + RAIL_W, full.bottom);
    let mid = (full.top + full.bottom) / 2.0;
    state_marks(p, r.state, &full, &rail, Some((rail.right + SLOT_W / 2.0, mid)), ground, &look);

    let right = rc.right - ROW_PAD_R;
    let narrow = narrow(rc.right - rc.left);
    let (ctl, detail, age_w) = compact_right(p, r, look.editor, rc, narrow);
    p.put(&r.ago, &p.fonts.age, &rect(right - age_w, full.top, right, full.bottom), p.theme.muted);
    agent_marks(p, &r.marks, narrow, right - age_w - ITEM_GAP, full.top, full.bottom);
    ed_draw(p, &r.editors, look.editor, &ctl, (&r.id, look.hot, look.hover));
    let end = if narrow { ctl.main.left } else { detail.left } - ITEM_GAP;

    let mut left = rail.right + SLOT_W;
    if let Some(word) = row_tag(r) {
        left = small_tag(p, word, left, mid) + ITEM_GAP;
    }
    let room = (end - left).max(0.0);
    let title_w = p.fonts.width(&r.title, &p.fonts.compact_title);
    let branch = r.branch.as_ref().map(|b| format!("{DOT} {b}"));
    let branch_w = branch.as_ref().map_or(0.0, |b| p.fonts.width(b, &p.fonts.line2) + ITEM_GAP);
    // 放不下时分支名先让，主标题至少留一半多；窄的行整段都给主标题，分支名要整个放得下才显示
    let fits = title_w + branch_w <= room;
    let title_room = match (fits, narrow) {
        (true, _) => title_w,
        (false, true) => title_w.min(room),
        (false, false) => title_w.min((room - branch_w).max(room * COMPACT_TITLE_SHARE)),
    };
    p.put(&r.title, &p.fonts.compact_title, &rect(left, full.top, left + title_room, full.bottom), p.theme.text_2);
    if let Some(b) = branch.as_ref().filter(|_| fits || !narrow) {
        let from = left + title_room + ITEM_GAP;
        p.put(b, &p.fonts.line2, &rect(from, full.top, end.max(from), full.bottom), p.theme.faint);
    }
    if look.hot {
        if narrow {
            p.fill_round(&detail, R_CTRL, ground);
        }
        mini_button(p, &detail, detail_word(), false, look.hover == Some(&Hit::Detail(r.id.clone())), 1.0);
    }
}

/// 一个活跃的工作树行（完整三行）：状态（见 `state_marks`）、第一行的「主」或「已隐藏」、主标题（取过名的加粗）、状态文字、代理标、相对时间，
/// 第二行的工作树名与分支名（分支名前有分支图形），第三行的对话摘要和右端的「详情」「确认」（见 `row_buttons`）。
/// `(x, y)` 是行的左上角，`w` 是行宽
fn full_row(p: &P, r: &Row, x: f32, y: f32, w: f32, look: RowLook) {
    let geom = row_geom(x, y, w);
    let whole = rect(x, y, x + w, y + ROW_H);
    let full = rect(x, y, x + w, y + ROW_H - HAIRLINE);
    let ground = ground(p, r.state, look.hot, &whole);
    p.fill(&rect(x, full.bottom, x + w, whole.bottom), p.theme.border_soft);
    state_marks(p, r.state, &full, &geom.rail, Some(geom.glyph), ground, &look);

    // 第一行：右端是相对时间和代理标；左起是「主」或「已隐藏」、主标题、状态文字，主标题用掉剩下的宽度
    let (t0, t1) = (y + ROW_PAD_T, y + ROW_PAD_T + TITLE_H);
    let age_w = p.fonts.width(&r.ago, &p.fonts.age).max(AGE_W);
    p.put(&r.ago, &p.fonts.age, &rect(geom.right - age_w, t0, geom.right, t1), p.theme.muted);
    let end = agent_marks(p, &r.marks, narrow(w), geom.right - age_w - ITEM_GAP, t0, t1) - ITEM_GAP;
    let mut left = geom.left;
    if let Some(word) = row_tag(r) {
        left = small_tag(p, word, left, geom.glyph.1) + ITEM_GAP;
    }
    let state_w = state_w(p, r.state);
    let font = if r.named { &p.fonts.title_bold } else { &p.fonts.title };
    let room = end - left - state_w.map_or(0.0, |w| w + ITEM_GAP);
    let title_right = left + p.fonts.width(&r.title, font).min(room.max(0.0));
    p.put(&r.title, font, &rect(left, t0, title_right, t1), if r.named { p.theme.text } else { p.theme.text_2 });
    if state_w.is_some() {
        state_text(p, r.state, title_right + ITEM_GAP, t0, t1);
    }

    // 第二行（等宽、次要色）：工作树名（最宽 DIR_MAX_W）、分隔点、分支图形和分支名
    let l2 = t1 + LINE_GAP;
    let line2 = |a: f32, b: f32| rect(a, l2, b.max(a), l2 + LINE2_H);
    let dir_end = (geom.left + p.fonts.width(&r.dir, &p.fonts.line2).min(DIR_MAX_W)).min(geom.right);
    p.put(&r.dir, &p.fonts.line2, &line2(geom.left, dir_end), p.theme.muted);
    if let Some(branch) = &r.branch {
        let dot_left = dir_end + LINE2_GAP;
        let dot_end = dot_left + p.fonts.width(DOT, &p.fonts.line2);
        p.put(DOT, &p.fonts.line2, &line2(dot_left, dot_end), p.theme.muted);
        let glyph_left = dot_end + LINE2_GAP;
        branch_glyph(p, glyph_left, l2 + (LINE2_H - BRANCH_GLYPH) / 2.0, faded(p.theme.muted, BRANCH_ALPHA));
        p.put(branch, &p.fonts.line2, &line2(glyph_left + BRANCH_GLYPH + BRANCH_GAP, geom.right), p.theme.muted);
    }

    // 第三行：对话摘要，右端让出编辑器控件、「详情」「确认」；没有对话时更淡
    let top = summary_top(y);
    let (confirm, detail, ctl) = row_buttons(p, r, look.editor, &geom, y);
    let summary_color = if r.summary_weak { p.theme.muted } else { p.theme.text_2 };
    p.put(&r.summary, &p.fonts.summary, &rect(geom.left, top, (ctl.main.left - ITEM_GAP).max(geom.left), top + SUMMARY_H), summary_color);
    ed_draw(p, &r.editors, look.editor, &ctl, (&r.id, look.hot, look.hover));
    mini_button(p, &detail, detail_word(), false, look.hover == Some(&Hit::Detail(r.id.clone())), if look.hot { 1.0 } else { DETAIL_ALPHA });
    if let Some(rc) = confirm {
        mini_button(p, &rc, confirm_word(), true, look.hover == Some(&Hit::Confirm(r.jump.clone())), 1.0);
    }
}

/// 「通用对话」，和输入区按钮上的字（文件夹项目只能快聊）
fn bar_word() -> &'static str {
    tr("通用对话", "General")
}
fn compose_word(folder: bool) -> &'static str {
    if folder { tr("快聊", "Chat") } else { tr("快聊 / 转树", "Chat / New tree") }
}

/// 通用对话栏右端「快聊 / 转树」按钮的位置：最右，垂直居中；`rc` 是对话栏（含下边线）
fn compose_rect(p: &P, folder: bool, rc: &D2D_RECT_F) -> D2D_RECT_F {
    let geom = row_geom(rc.left, rc.top, rc.right - rc.left);
    let mid = (rc.top + rc.bottom - HAIRLINE) / 2.0;
    let w = p.fonts.width(compose_word(folder), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    rect(geom.right - w, mid - ROW_BTN_H / 2.0, geom.right, mid + ROW_BTN_H / 2.0)
}

/// 通用对话栏的图标位什么时候画状态图形：运行中、待确认、完成未看；其余时候画聊天气泡
fn bar_glyph(state: RowState) -> bool {
    matches!(state, RowState::Running | RowState::Confirm | RowState::Unseen)
}

/// 通用对话栏的状态图形中心：图标位正中，对话栏（下边线之上）垂直居中；`rc` 是对话栏（含下边线）
fn bar_glyph_at(rc: &D2D_RECT_F) -> (f32, f32) {
    (rc.left + RAIL_W + SLOT_W / 2.0, (rc.top + rc.bottom - HAIRLINE) / 2.0)
}

/// 展开着的通用对话栏：底色和状态跟行一样（见 `ground`、`state_marks`），图标位运行中、待确认、完成未看时是状态图形，其余是聊天气泡；
/// 左起「通用对话」、状态文字（空闲不显示）、摘要，右端从右往左是「快聊 / 转树」、相对时间、代理标。`rc` 是对话栏（含下边线），
/// `folder` 是文件夹项目（按钮只写快聊），`look.hot` 是鼠标在对话栏上
fn bar(p: &P, b: &Bar, folder: bool, pid: &str, rc: &D2D_RECT_F, look: RowLook) {
    let geom = row_geom(rc.left, rc.top, rc.right - rc.left);
    let full = rect(rc.left, rc.top, rc.right, rc.bottom - HAIRLINE);
    let ground = ground(p, b.state, look.hot, rc);
    p.fill(&rect(rc.left, full.bottom, rc.right, rc.bottom), p.theme.border_soft);
    let rail = rect(rc.left, rc.top, rc.left + RAIL_W, full.bottom);
    let center = bar_glyph_at(rc);
    state_marks(p, b.state, &full, &rail, bar_glyph(b.state).then_some(center), ground, &look);
    if !bar_glyph(b.state) {
        let k = BAR_ICON / ICON_GRID;
        let (ix, iy) = (center.0 - BAR_ICON / 2.0, center.1 - BAR_ICON / 2.0);
        p.stroke_poly(&BAR_BUBBLE.map(|(gx, gy)| (ix + gx * k, iy + gy * k)), true, p.theme.muted, ICON_STROKE);
    }

    let line = |left: f32, right: f32| rect(left, full.top, right.max(left), full.bottom);
    let button = compose_rect(p, folder, rc);
    mini_button(p, &button, compose_word(folder), false, look.hover == Some(&Hit::Compose(pid.to_string())), 1.0);
    let age_w = p.fonts.width(&b.ago, &p.fonts.age).max(AGE_W);
    let age_right = button.left - ITEM_GAP;
    p.put(&b.ago, &p.fonts.age, &line(age_right - age_w, age_right), p.theme.muted);
    let mut end = age_right - age_w - ITEM_GAP;
    if let Some(kind) = b.agent {
        end = agent_marks(p, &[(kind, false)], narrow(rc.right - rc.left), end, full.top, full.bottom) - ITEM_GAP;
    }
    let mut left = geom.left;
    let title_w = p.fonts.width(bar_word(), &p.fonts.bar_title);
    p.put(bar_word(), &p.fonts.bar_title, &line(left, (left + title_w).min(end)), p.theme.text);
    left += title_w + ITEM_GAP;
    if let Some(w) = state_w(p, b.state) {
        if left + w <= end {
            state_text(p, b.state, left, full.top, full.bottom);
        }
        left += w + ITEM_GAP;
    }
    p.put(&b.summary, &p.fonts.summary, &line(left, end), if b.summary_weak { p.theme.muted } else { p.theme.text_2 });
}

/// 项目头名字后面的工作树数
fn trees_word(c: &Card) -> String {
    let n = c.rows.len();
    format!("{n} {}", tr("树", if n == 1 { "tree" } else { "trees" }))
}

/// 项目头右端状态标签上的短词
fn badge_word(state: RowState) -> &'static str {
    match state {
        RowState::Confirm => tr("待确认", "Confirm"),
        RowState::Unseen => tr("完成", "Done"),
        _ => tr("运行", "Running"),
    }
}

/// 项目头上收起的通用对话栏的按钮
fn head_chat_word() -> &'static str {
    tr("+ 快聊", "+ Chat")
}

/// 状态图形占的宽：运行中的圆环比菱形、圆点大
fn glyph_w(state: RowState) -> f32 {
    if state == RowState::Running { GLYPH_RING } else { GLYPH_DOT }
}

/// 态势条芯片、头栏标签上的状态色：待确认琥珀橙、完成未看翡翠绿、运行中湖青
fn state_color(theme: &Theme, state: RowState) -> D2D1_COLOR_F {
    match state {
        RowState::Confirm => theme.confirm,
        RowState::Unseen => theme.done,
        RowState::Running => theme.running,
        RowState::Idle | RowState::Asleep => theme.muted,
    }
}

/// 以 `center` 为中心、边长 `side` 的正方形
fn square(center: (f32, f32), side: f32) -> D2D_RECT_F {
    let half = side / 2.0;
    rect(center.0 - half, center.1 - half, center.0 + half, center.1 + half)
}

/// 矩形 `rc` 四边各往里收 `d`
fn inset(rc: &D2D_RECT_F, d: f32) -> D2D_RECT_F {
    rect(rc.left + d, rc.top + d, rc.right - d, rc.bottom - d)
}

/// 矩形 `rc` 纵向裁在 `clip`（上、下）里；裁没了为空
fn clip_to(rc: D2D_RECT_F, clip: (f32, f32)) -> Option<D2D_RECT_F> {
    let (t, b) = (rc.top.max(clip.0), rc.bottom.min(clip.1));
    (b > t).then(|| rect(rc.left, t, rc.right, b))
}

/// 一个项目块这一帧画在哪（内容坐标）
struct CardAt<'a> {
    c: &'a Card,
    x: f32,
    y: f32,
    w: f32,
    /// 项目块此刻的高：折叠的只有项目头，折叠、展开的动画中介于两者之间；超出的部分被裁掉
    h: f32,
    /// 纵向露出来的范围（上、下）：项目块自己的高，组内的项目块还要被分组的托盘裁
    clip: (f32, f32),
    /// 项目头画在哪（上沿）：平常在上边框之下；展开着的项目块上沿滚出列表顶时，项目头吸在列表顶，
    /// 项目块快滚完时跟着它的下沿一起离开
    head_y: f32,
    /// 子行纵向露出来的范围：`clip` 再去掉吸顶的项目头盖住的那一截
    rows_clip: (f32, f32),
    /// 所在分组的编号；顶层的项目块为空
    group: Option<&'a str>,
    /// 正被拖着
    dragged: bool,
}

impl CardAt<'_> {
    /// 项目头的排法（见 `project_head`）
    fn head(&self, p: &P) -> Head {
        project_head(p, self.c, (self.x + HAIRLINE, self.head_y, self.w - 2.0 * HAIRLINE), self.group.is_some())
    }
}

/// 一个分组这一帧画在哪（内容坐标），连同组内的卡片
struct GroupAt<'a> {
    g: &'a GroupView,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    dragged: bool,
    cards: Vec<CardAt<'a>>,
}

/// 列表里的一块这一帧画在哪
enum At<'a> {
    Card(CardAt<'a>),
    Group(GroupAt<'a>),
}

impl At<'_> {
    /// 这一块纵向占的范围（上、下，内容坐标）
    fn extent(&self) -> (f32, f32) {
        match self {
            At::Card(c) => (c.y, c.y + c.h),
            At::Group(g) => (g.y, g.y + g.h),
        }
    }
}

/// 项目块（内容坐标 `span`，露出的范围 `clip`）的项目头画在哪：平常在上边框之下；展开着、没被拖着的项目块，上沿滚出列表顶
/// （内容坐标 `view_top`）时项目头吸在列表顶，但不出项目块的下沿（快滚完时跟着下沿一起离开）
fn sticky_head(span: Span, clip: (f32, f32), view_top: f32, open: bool) -> f32 {
    let natural = span.y + HAIRLINE;
    if !open {
        return natural;
    }
    let lowest = (clip.1 - HAIRLINE - HEAD_H).max(natural);
    view_top.clamp(natural, lowest)
}

/// 给排好的纵向位置 `placed`（和 `blocks` 对应：每块之后紧跟它的组内项目块）配上横向位置：顶层的块在窗口宽 `w` 两边让出内边距，
/// 组内项目块在托盘里，纵向露出的部分被托盘裁；再算出吸顶的项目头（见 `sticky_head`，`view_top` 是列表顶的内容坐标）。
/// `dragged` 是正被拖着的那一块
fn lay_out<'a>(blocks: &'a [Block], placed: &[Placed], w: f32, dragged: Option<&Key>, view_top: f32) -> Vec<At<'a>> {
    let (x, cw) = card_span(w);
    let mut spans = placed.iter().map(|p| p.span);
    let mut out = Vec::new();
    let card_at = |c: &'a Card, (x, w): (f32, f32), s: Span, clip: (f32, f32), group: Option<&'a str>, dragged: bool| {
        let open = !dragged && s.h > board::CARD_FOLDED_H + board::OPEN_SLACK;
        let head_y = sticky_head(s, clip, view_top, open);
        let rows_clip = (clip.0.max(head_y + HEAD_H), clip.1);
        CardAt { c, x, y: s.y, w, h: s.h, clip, head_y, rows_clip, group, dragged }
    };
    for b in blocks {
        let Some(s) = spans.next() else { break };
        let is_dragged = dragged == Some(&b.key());
        match b {
            Block::Card(c) => out.push(At::Card(card_at(c, (x, cw), s, (s.y, s.bottom()), None, is_dragged))),
            Block::Group(g) => {
                let span = member_span(x, cw);
                // 托盘：分组头之下到分组的下边框之上
                let tray = (s.y + board::GROUP_FOLDED_H, s.bottom() - HAIRLINE);
                let mut cards = Vec::new();
                for c in &g.cards {
                    let Some(m) = spans.next() else { break };
                    let clip = (m.y.max(tray.0), m.bottom().min(tray.1));
                    let me = dragged == Some(&Key::Project(c.id.clone()));
                    cards.push(card_at(c, span, m, clip, Some(&g.id), me));
                }
                out.push(At::Group(GroupAt { g, x, y: s.y, w: cw, h: s.h, dragged: is_dragged, cards }));
            }
        }
    }
    out
}

/// 头栏右端的一个标签：项目头上是状态标签（状态词和个数），折叠分组头上是透出的项目标签（项目名和个数）或「+N」
struct Tag {
    /// 状态；「+N」为空
    state: Option<RowState>,
    /// 状态词、项目名或「+N」
    label: String,
    /// 个数；「+N」为空串
    count: String,
    rc: D2D_RECT_F,
    /// 单击它：分组头上的项目标签定位到那个项目，「+N」展开分组；项目头上的状态标签为空
    hit: Option<Hit>,
}

/// 头栏（项目头、分组头）里各个元素的位置
struct Head {
    /// 头栏的底色区（含下边线）
    band: D2D_RECT_F,
    /// 头栏文字的上沿、下沿（下边线之上）、垂直中线
    top: f32,
    bottom: f32,
    mid: f32,
    /// 拖动手柄的左缘（项目头的只在悬停时浮现）
    grip: f32,
    chev: D2D_RECT_F,
    /// 项目名左边的身份色标；分组头没有
    swatch: Option<D2D_RECT_F>,
    /// 名字占的矩形（分组名是双击改名的区域）
    name: D2D_RECT_F,
    /// 名字后面的数（「4 树」「2 项目」）：文字、左缘、宽
    meta: (String, f32, f32),
    /// 再后面开着的编辑器窗口数（灰白圆点加数）：数、圆点的左缘；没开着的为空
    ide: Option<(String, f32)>,
    /// 右端的标签（见 `Tag`）
    tags: Vec<Tag>,
    /// 项目头上收起的通用对话栏的「+ 快聊」
    chat: Option<D2D_RECT_F>,
    /// 最右的按钮（组内项目的「移出组」、分组的「拆分分组」）
    tool: Option<D2D_RECT_F>,
    /// 「+ 快聊」和最右的按钮只在悬停时浮现、不占位（窄的项目头）
    float: bool,
}

/// 头栏里名字后面的数（`meta`，「4 树」「2 项目」）和开着的编辑器窗口数 `n`（为 0 不显示）占的宽：(数的字和宽, 编辑器窗口数的字和占的宽)
fn head_counts(p: &P, meta: String, n: usize) -> ((String, f32), Option<(String, f32)>) {
    let meta_w = p.fonts.width(&meta, &p.fonts.meta);
    let ide = (n > 0).then(|| {
        let s = n.to_string();
        let w = HEAD_GAP + MARK_DOT + MARK_GAP + p.fonts.width(&s, &p.fonts.meta);
        (s, w)
    });
    ((meta, meta_w), ide)
}

/// 头栏右端的小按钮，从右缘 `edge` 往左排，以 `mid` 为垂直中线；排完 `edge` 挪到它左边再隔一个间距
fn head_button(p: &P, word: &str, edge: &mut f32, mid: f32) -> D2D_RECT_F {
    let w = p.fonts.width(word, &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    let rc = rect(*edge - w, mid - ROW_BTN_H / 2.0, *edge, mid + ROW_BTN_H / 2.0);
    *edge = rc.left - HEAD_GAP;
    rc
}

/// 项目头的排法：左起是折叠箭头（拖动手柄悬停时才浮现在它左边，不占位）、身份色标、项目名、工作树数；右起是「移出组」（组内的项目）、
/// 「+ 快聊」（通用对话栏收起时）、状态标签（从左到右待确认、完成、运行，各带图形和个数，为 0 的不显示）；名字太长时截断。
/// 窄到放不下时项目名至少留 `HEAD_NAME_MIN`，状态标签从最不急的丢起；窄的项目头（见 `narrow`）里「移出组」「+ 快聊」不占位。
/// `(x, y)` 是项目头的左上角（项目块的内缘），`w` 是它的宽
fn project_head(p: &P, c: &Card, (x, y, w): (f32, f32, f32), grouped: bool) -> Head {
    let band = rect(x, y, x + w, y + HEAD_H);
    let (top, bottom) = (y, y + HEAD_H - HAIRLINE);
    let mid = (top + bottom) / 2.0;
    let chev_center = x + HEAD_PAD_X + CHEV_BOX / 2.0;
    let swatch_left = x + HEAD_PAD_X + CHEV_BOX + HEAD_GAP;
    let swatch = rect(swatch_left, mid - SWATCH_H / 2.0, swatch_left + SWATCH_W, mid + SWATCH_H / 2.0);
    let name_left = swatch.right + HEAD_GAP;
    let right = x + w - ROW_PAD_R;
    let mut buttons_left = right;
    let tool = grouped.then(|| head_button(p, ungroup_word(), &mut buttons_left, mid));
    let chat = c.head_chat().then(|| head_button(p, head_chat_word(), &mut buttons_left, mid));
    // 标签和名字排在按钮左边；窄的项目头里按钮浮在上面、不占位，从右内边距排起
    let float = narrow(w);
    let mut edge = if float { right } else { buttons_left };
    let ((meta, meta_w), ide) = head_counts(p, trees_word(c), c.editors);
    let counts_w = meta_w + ide.as_ref().map_or(0.0, |(_, w)| *w);
    let name_full = p.fonts.width(&c.name, &p.fonts.proj_name);
    // 按紧急度量好各标签（先只放宽度），放不下时从最不急的丢起，再从右往左摆
    let mut tags: Vec<Tag> = [(RowState::Confirm, c.confirm), (RowState::Unseen, c.unseen), (RowState::Running, c.running)]
        .into_iter()
        .filter(|&(_, n)| n > 0)
        .map(|(state, n)| {
            let (label, count) = (badge_word(state).to_string(), n.to_string());
            let tw = 2.0 * HEAD_BADGE_PAD_X + glyph_w(state) + 2.0 * HEAD_BADGE_INNER + p.fonts.width(&label, &p.fonts.tool_bold) + p.fonts.width(&count, &p.fonts.badge);
            Tag { state: Some(state), label, count, rc: rect(0.0, 0.0, tw, 0.0), hit: None }
        })
        .collect();
    let need = name_left + name_full.min(HEAD_NAME_MIN) + HEAD_GAP + counts_w;
    while edge - tags.iter().map(|t| t.rc.right + HEAD_GAP).sum::<f32>() < need && tags.pop().is_some() {}
    for t in tags.iter_mut().rev() {
        t.rc = rect(edge - t.rc.right, mid - HEAD_BADGE_H / 2.0, edge, mid + HEAD_BADGE_H / 2.0);
        edge = t.rc.left - HEAD_GAP;
    }
    let name_w = name_full.min(edge - HEAD_GAP - counts_w - name_left).max(0.0);
    let name = rect(name_left, top, name_left + name_w, bottom);
    let meta = (meta, name.right + HEAD_GAP, meta_w);
    let ide = ide.map(|(n, _)| (n, meta.1 + meta_w + HEAD_GAP));
    Head { band, top, bottom, mid, grip: x + GRIP_X, chev: square((chev_center, mid), CHEV_BTN), swatch: Some(swatch), name, meta, ide, tags, chat, tool, float }
}

/// 「移出组」按钮上的字
fn ungroup_word() -> &'static str {
    tr("移出组", "Ungroup")
}

/// 「拆分分组」按钮上的字
fn split_word() -> &'static str {
    tr("拆分分组", "Split")
}

/// 头栏的样子：鼠标在不在这个头栏上（在时头栏里的按钮完全显出来），和这一帧的悬停区域（悬停的按钮抬亮）
#[derive(Clone, Copy)]
struct HeadLook<'a> {
    hot: bool,
    hover: Option<&'a Hit>,
}

/// 拖动手柄：左缘 `left` 起、以 `mid` 为垂直中线的两列三行小点
fn drag_dots(p: &P, left: f32, mid: f32) {
    let y = mid - DOTS_H / 2.0;
    for (dx, dy) in DOTS_AT {
        p.fill_circle((left + dx, y + dy), DOTS_R, p.theme.faint);
    }
}

/// 折叠箭头：实心小三角，展开时朝下，折叠时朝右；悬停时抬亮
fn chevron(p: &P, rc: &D2D_RECT_F, folded: bool, hovered: bool) {
    if hovered {
        p.fill_round(rc, R_CTRL, p.theme.raised);
    }
    let (cx, cy) = center_of(rc);
    let k = CHEV_GLYPH / CHEV_GRID;
    // 方格的中心是 (6, 6)；折叠时整体逆时针转 90 度
    let at = |(gx, gy): (f32, f32)| {
        let (dx, dy) = ((gx - CHEV_GRID / 2.0) * k, (gy - CHEV_GRID / 2.0) * k);
        if folded { (cx + dy, cy - dx) } else { (cx + dx, cy + dy) }
    };
    p.fill_poly(&CHEV_POINTS.map(at), if hovered { p.theme.text } else { p.theme.muted });
}

/// 头栏右端的一个标签（见 `Tag`）。项目头上的状态标签：状态色的淡底、边框和字（图形、短词、等宽的个数）；运行中的边框淡些、底用强调色浅底。
/// 分组头上的项目标签：待确认、完成未看的淡底和边框，主色的项目名和个数；「+N」：细边框、次要色的字。`hovered` 时抬亮
fn tag(p: &P, t: &Tag, mid: f32, hovered: bool) {
    let th = p.theme;
    let named = t.hit.is_some();
    let Some(state) = t.state else {
        p.fill_round(&t.rc, R_CTRL, if hovered { th.hover_ctrl } else { th.surface });
        p.stroke_round(&t.rc, R_CTRL, th.border_strong);
        p.put(&t.label, &p.fonts.tool_bold, &rect(t.rc.left + BLEED_PAD_X, t.rc.top, t.rc.right - BLEED_PAD_X + TEXT_SLACK, t.rc.bottom), th.muted);
        return;
    };
    let color = state_color(th, state);
    let (bg, line) = match state {
        RowState::Confirm => (th.confirm_bg, th.confirm),
        RowState::Unseen => (th.done_bg, th.done),
        _ => (th.accent_soft, faded(th.running, RUNNING_BADGE_BORDER_ALPHA)),
    };
    if hovered {
        p.fill_round(&t.rc, R_CTRL, th.hover_ctrl);
    }
    p.fill_round(&t.rc, R_CTRL, bg);
    p.stroke_round(&t.rc, R_CTRL, line);
    let (pad, inner, fg) = if named { (BLEED_PAD_X, BLEED_GAP, th.text_hi) } else { (HEAD_BADGE_PAD_X, HEAD_BADGE_INNER, color) };
    let gw = glyph_w(state);
    glyph(p, state, (t.rc.left + pad + gw / 2.0, mid), bg, 1.0);
    let label_left = t.rc.left + pad + gw + inner;
    let label_w = p.fonts.width(&t.label, &p.fonts.tool_bold);
    let count_w = p.fonts.width(&t.count, &p.fonts.badge);
    let label_right = (label_left + label_w).min(t.rc.right - pad - inner - count_w);
    p.put(&t.label, &p.fonts.tool_bold, &rect(label_left, t.rc.top, label_right, t.rc.bottom), fg);
    let count_left = label_right + inner;
    p.put(&t.count, &p.fonts.badge, &rect(count_left, t.rc.top, count_left + count_w + TEXT_SLACK, t.rc.bottom), fg);
}

/// 画头栏里共有的部分：折叠箭头（`fold` 是折没折、点它的可点区域）、名字（文字、字体和颜色）、名字后面的数、右端的标签，
/// 最右的按钮 `tool`（字和可点区域，悬停时抬亮，鼠标不在头栏上时按 `tools_alpha` 变淡）
fn draw_head(p: &P, h: &Head, (name, name_font, name_color): (&str, &IDWriteTextFormat, D2D1_COLOR_F), (folded, fold_hit): (bool, Hit), tool: Option<(&str, Hit)>, look: HeadLook, tools_alpha: f32) {
    chevron(p, &h.chev, folded, look.hover == Some(&fold_hit));
    p.put(name, name_font, &h.name, name_color);
    let (text, left, w) = &h.meta;
    p.put(text, &p.fonts.meta, &rect(*left, h.top, left + w + TEXT_SLACK, h.bottom), p.theme.muted);
    if let Some((n, left)) = &h.ide {
        p.fill_circle((left + MARK_DOT / 2.0, h.mid), MARK_DOT / 2.0, p.theme.text_2);
        let x = left + MARK_DOT + MARK_GAP;
        p.put(n, &p.fonts.meta, &rect(x, h.top, x + p.fonts.width(n, &p.fonts.meta) + TEXT_SLACK, h.bottom), p.theme.text_2);
    }
    for t in &h.tags {
        tag(p, t, h.mid, t.hit.is_some() && look.hover == t.hit.as_ref());
    }
    if let (Some(rc), Some((word, hit))) = (&h.tool, tool) {
        let hovered = look.hover == Some(&hit);
        mini_button(p, rc, word, false, hovered, if look.hot || hovered { 1.0 } else { tools_alpha });
    }
}

/// 画项目头：比子行抬亮一档的底色（悬停时再亮一档），项目有待确认、完成未看或运行中时左端叠一层极淡的状态洗底；下边线
/// （折叠时是项目块的边框色）；拖动手柄只在悬停时浮现；身份色标、高对比主色的项目名，再是头栏里共有的部分（见 `draw_head`），
/// 「+ 快聊」不悬停时淡些；窄的项目头里「+ 快聊」「移出组」只在悬停时浮现
fn draw_project_head(p: &P, c: &Card, h: &Head, open: bool, look: HeadLook) {
    let th = p.theme;
    p.fill(&h.band, if look.hot { th.proj_head_hover } else { th.proj_head });
    let wash = match c.top_state() {
        Some(RowState::Confirm) => Some((th.confirm_wash, WASH_END)),
        Some(RowState::Unseen) => Some((th.done_wash, WASH_END)),
        Some(RowState::Running) => Some((th.running_wash, WASH_END_RUNNING)),
        _ => None,
    };
    if let Some((color, end)) = wash {
        let right = h.band.left + (h.band.right - h.band.left) * end;
        gradient(p, &rect(h.band.left, h.band.top, right, h.bottom), (h.band.left, h.top), (right, h.top), &[(0.0, color), (1.0, faded(color, 0.0))]);
    }
    p.fill(&rect(h.band.left, h.bottom, h.band.right, h.band.bottom), if open { th.proj_rule } else { th.border });
    if look.hot {
        drag_dots(p, h.grip, h.mid);
    }
    if let Some(rc) = &h.swatch {
        p.fill_round(rc, R_MARK, th.project_color(c.hue));
    }
    let ungroup = Hit::Ungroup(c.id.clone());
    let tool = h.tool.filter(|_| !h.float).map(|_| (ungroup_word(), ungroup.clone()));
    draw_head(p, h, (&c.name, &p.fonts.proj_name, th.text_hi), (c.folded, Hit::Fold(Key::Project(c.id.clone()))), tool, look, TOOLS_ALPHA);
    // 窄的项目头里按钮只在悬停时浮现：先铺上头栏的底色盖住底下的名字、数和标签，再画按钮
    let floating = h.float && look.hot;
    if floating {
        let left = h.chat.iter().chain(&h.tool).map(|rc| rc.left).fold(h.band.right, f32::min) - HEAD_GAP;
        p.fill(&rect(left, h.band.top, h.band.right, h.bottom), th.proj_head_hover);
        if let Some(rc) = &h.tool {
            mini_button(p, rc, ungroup_word(), false, look.hover == Some(&ungroup), 1.0);
        }
    }
    if let Some(rc) = h.chat.as_ref().filter(|_| !h.float || floating) {
        let hovered = look.hover == Some(&Hit::HeadChat(c.id.clone()));
        mini_button(p, rc, head_chat_word(), false, hovered, if look.hot || hovered { 1.0 } else { HEAD_CHAT_ALPHA });
    }
}

/// 分组显示的名字：没有名字时是「未命名分组」
fn group_name(g: &GroupView) -> &str {
    if g.name.is_empty() { tr("未命名分组", "Untitled group") } else { &g.name }
}

/// 折叠分组头上透出的项目标签：组内有待确认或完成未看的项目，各一个（待确认的在前，同级照组内先后），标项目名和待确认（没有时完成未看）的个数；
/// 从左往右排在 `left` 到 `right` 之间并靠右，放不下的合成最后一个「+N」（单击展开分组）。`mid` 是头栏的垂直中线
fn bleed_tags(p: &P, g: &GroupView, (left, right): (f32, f32), mid: f32) -> Vec<Tag> {
    let mut alerts: Vec<&Card> = g.cards.iter().filter(|c| c.confirm > 0 || c.unseen > 0).collect();
    alerts.sort_by_key(|c| RowState::rank(c.top_state().filter(|s| *s != RowState::Running)));
    let width = |label: &str, count: &str, glyph: f32| 2.0 * BLEED_PAD_X + glyph + 2.0 * BLEED_GAP + p.fonts.width(label, &p.fonts.tool_bold) + p.fonts.width(count, &p.fonts.badge);
    let plus = |n: usize| format!("+{n}");
    // 先只量出宽度（放在 `rc.right`），排完再从右往左摆到位
    let sized = |state, label, count, w, hit| Tag { state, label, count, rc: rect(0.0, 0.0, w, 0.0), hit };
    let mut parts: Vec<Tag> = Vec::new();
    let mut used = 0.0;
    for (i, c) in alerts.iter().enumerate() {
        let (state, n) = if c.confirm > 0 { (RowState::Confirm, c.confirm) } else { (RowState::Unseen, c.unseen) };
        let count = n.to_string();
        let w = width(&c.name, &count, glyph_w(state));
        let rest = alerts.len() - i - 1;
        // 后面还有放不下的时，要给「+N」留位置
        let reserve = if rest > 0 { BLEED_GAP + 2.0 * BLEED_PAD_X + p.fonts.width(&plus(rest), &p.fonts.tool_bold) } else { 0.0 };
        let gap = if parts.is_empty() { 0.0 } else { BLEED_GAP };
        if used + gap + w + reserve > right - left {
            let more = alerts.len() - i;
            let w = 2.0 * BLEED_PAD_X + p.fonts.width(&plus(more), &p.fonts.tool_bold);
            if used + gap + w <= right - left {
                parts.push(sized(None, plus(more), String::new(), w, Some(Hit::Fold(Key::Group(g.id.clone())))));
                used += gap + w;
            }
            break;
        }
        parts.push(sized(Some(state), c.name.clone(), count, w, Some(Hit::Bleed(c.id.clone()))));
        used += gap + w;
    }
    let mut x = right - used;
    for t in &mut parts {
        t.rc = rect(x, mid - BLEED_H / 2.0, x + t.rc.right, mid + BLEED_H / 2.0);
        x = t.rc.right + BLEED_GAP;
    }
    parts
}

/// 分组头的排法：左起拖动手柄、折叠箭头、分组名、项目数（拖动手柄比项目头的多缩一点，让出分组的色条）；最右是「拆分分组」，
/// 折叠时它左边靠右排着透出的项目标签（见 `bleed_tags`，分组名至少留 `HEAD_NAME_MIN`）。`(x, y)` 是分组块的左上角，`w` 是分组块宽
fn group_head(p: &P, g: &GroupView, x: f32, y: f32, w: f32) -> Head {
    let band = rect(x + HAIRLINE, y + HAIRLINE, x + w - HAIRLINE, y + HAIRLINE + GROUP_HEAD_H);
    let (top, bottom) = (band.top, band.bottom - HAIRLINE);
    let mid = (top + bottom) / 2.0;
    let grip = band.left + DOTS_X + GROUP_HEAD_PAD;
    let chev_center = grip + DOTS_W + HEAD_GAP + CHEV_W / 2.0;
    let name_left = chev_center + CHEV_W / 2.0 + HEAD_GAP;
    let mut edge = band.right - ROW_PAD_R;
    let tool = Some(head_button(p, split_word(), &mut edge, mid));
    let n = g.cards.len();
    let meta = format!("{n} {}", tr("项目", if n == 1 { "project" } else { "projects" }));
    let ((meta, meta_w), ide) = head_counts(p, meta, g.cards.iter().map(|c| c.editors).sum());
    let counts_w = meta_w + ide.as_ref().map_or(0.0, |(_, w)| *w);
    let name_full = p.fonts.width(group_name(g), &p.fonts.group);
    let tags = if g.folded { bleed_tags(p, g, (name_left + name_full.min(HEAD_NAME_MIN) + HEAD_GAP + counts_w + HEAD_GAP, edge), mid) } else { Vec::new() };
    let end = tags.first().map_or(edge, |t| t.rc.left - HEAD_GAP);
    let name_w = name_full.min(end - HEAD_GAP - counts_w - name_left).max(0.0);
    let name = rect(name_left, top, name_left + name_w, bottom);
    let meta = (meta, name.right + HEAD_GAP, meta_w);
    let ide = ide.map(|(n, _)| (n, meta.1 + meta_w + HEAD_GAP));
    Head { band, top, bottom, mid, grip, chev: square((chev_center, mid), CHEV_BTN), swatch: None, name, meta, ide, tags, chat: None, tool, float: false }
}

/// 画分组头：底色，左边的分组色条，下边线（展开时是分组头的细线，折叠时是分组块的边框色），拖动手柄，再是头栏里共有的部分
/// （折叠时右端透出项目标签），「拆分分组」按 `tools_alpha` 的不透明度画
fn draw_group_head(p: &P, g: &GroupView, h: &Head, open: bool, look: HeadLook, tools_alpha: f32) {
    p.fill(&h.band, p.theme.group_head);
    p.fill(&rect(h.band.left, h.band.top, h.band.left + GROUP_BAR_W, h.band.bottom), p.theme.group_color(g.color));
    p.fill(&rect(h.band.left, h.bottom, h.band.right, h.band.bottom), if open { p.theme.group_rule } else { p.theme.border });
    drag_dots(p, h.grip, h.mid);
    draw_head(p, h, (group_name(g), &p.fonts.group, p.theme.text), (g.folded, Hit::Fold(Key::Group(g.id.clone()))), Some((split_word(), Hit::Split(g.id.clone()))), look, tools_alpha);
}

/// 列表的样子：这一帧的悬停（Orca 断开时、拖动时列表里没有悬停）、会动的部分是否留给动效图层画、选没选静默省电、
/// 拖动的落点、鼠标在列表里的位置（内容坐标，鼠标不在列表区里时为空）、列表区露出的内容范围（上、下，内容坐标），和正在播的一闪而过的效果
#[derive(Clone, Copy)]
struct Look<'a> {
    hover: Option<&'a Hit>,
    animated: bool,
    calm: bool,
    target: Option<&'a Target>,
    cursor: Option<(f32, f32)>,
    area: (f32, f32),
    flashes: &'a [Flash],
    /// 刚由芯片定位到的项目：项目编号和定位以来的秒数
    locate: Option<(&'a str, f32)>,
    /// 默认打开编辑器（没开编辑器的行里弱图标画它）
    editor: Editor,
}

impl Look<'_> {
    /// 鼠标在不在 `key` 那一块的头栏上
    fn hot(&self, key: &Key) -> bool {
        self.hover.and_then(Hit::head).as_ref() == Some(key)
    }

    /// 编号 `id` 的行（`bar` 为真时是这个项目的通用对话栏）正在播的效果：种类和开始以来的秒数
    fn flash(&self, id: &str, bar: bool) -> Option<(FlashKind, f32)> {
        self.flashes.iter().find(|f| f.bar == bar && f.id == id).map(|f| (f.kind, f.secs))
    }

    /// 一行该怎么画：鼠标在不在它上面（行本身或行里的按钮）
    fn row(&self, r: &Row) -> RowLook<'_> {
        RowLook {
            hot: self.hover.and_then(Hit::row_id) == Some(r.id.as_str()),
            hover: self.hover,
            animated: self.animated,
            calm: self.calm,
            flash: self.flash(&r.id, false),
            editor: self.editor,
        }
    }
}

/// 聚合落点：卡片 `outer` 上罩一层浅强调色、一圈虚线；提示条另由 `merge_pill` 画在影子之上
fn merge_veil(p: &P, outer: &D2D_RECT_F) {
    p.fill(outer, p.theme.accent_soft);
    p.stroke_dashed_round(&inset(outer, VEIL_STROKE / 2.0), 0.0, p.theme.accent, VEIL_STROKE, VEIL_DASH);
}

/// 聚合提示条在哪：卡片 `outer` 露出部分 `shown` 的正中
fn merge_pill_rect(p: &P, outer: &D2D_RECT_F, shown: &D2D_RECT_F) -> D2D_RECT_F {
    let w = 2.0 * MERGE_PAD_X + MERGE_ICON + MERGE_GAP + p.fonts.width(merge_word(), &p.fonts.merge);
    let (cx, cy) = ((outer.left + outer.right) / 2.0, (shown.top + shown.bottom) / 2.0);
    rect(cx - w / 2.0, cy - MERGE_H / 2.0, cx + w / 2.0, cy + MERGE_H / 2.0)
}

/// 提示条上的字
fn merge_word() -> &'static str {
    tr("松开以聚合为新分组", "Release to group them")
}

/// 「松开以聚合为新分组」的提示条。画在影子之上：影子跟着鼠标，聚合时鼠标多半正停在目标卡片中间
fn merge_pill(p: &P, outer: &D2D_RECT_F, shown: &D2D_RECT_F) {
    let pill = merge_pill_rect(p, outer, shown);
    let cy = (pill.top + pill.bottom) / 2.0;
    shadow(p, &pill);
    p.fill_round(&pill, R_POP, p.theme.popover);
    p.stroke_round(&pill, R_POP, p.theme.accent);
    let (ix, iy) = (pill.left + MERGE_PAD_X, cy - MERGE_ICON / 2.0);
    let k = MERGE_ICON / ICON_GRID;
    for (l, t, r, b) in MERGE_ICON_RECTS {
        let corners = [(l, t), (r, t), (r, b), (l, b)].map(|(gx, gy)| (ix + gx * k, iy + gy * k));
        p.stroke_poly(&corners, true, p.theme.accent, ICON_STROKE);
    }
    let text_left = ix + MERGE_ICON + MERGE_GAP;
    p.put(merge_word(), &p.fonts.merge, &rect(text_left, pill.top, pill.right - MERGE_PAD_X + TEXT_SLACK, pill.bottom), p.theme.accent);
}

/// 项目块的边框色：项目有待确认、完成未看时取淡些的状态色，其余是普通边框色
fn card_border(theme: &Theme, c: &Card) -> D2D1_COLOR_F {
    match c.top_state() {
        Some(RowState::Confirm) => faded(theme.confirm, CONFIRM_BORDER_ALPHA),
        Some(RowState::Unseen) => faded(theme.done, DONE_BORDER_ALPHA),
        _ => theme.border,
    }
}

/// 项目级状态主轨的颜色：取项目里最需要处理的状态（待确认琥珀橙、完成未看翡翠绿、运行中湖青），全空闲没有主轨
fn card_rail(theme: &Theme, c: &Card) -> Option<D2D1_COLOR_F> {
    c.top_state().map(|s| state_color(theme, s))
}

/// 单击芯片定位后描在项目块外的强调色细框：亮 `LOCATE_SECS` 秒，最后 `LOCATE_FADE` 秒淡出；`secs` 是定位以来的秒数，`outer` 是项目块
fn locate_ring(p: &P, outer: &D2D_RECT_F, secs: f32) {
    let left = LOCATE_SECS - secs;
    if left <= 0.0 {
        return;
    }
    let alpha = (left / LOCATE_FADE).min(1.0);
    let half = LOCATE_RING / 2.0;
    let ring = rect(outer.left - half, outer.top - half, outer.right + half, outer.bottom + half);
    p.stroke_round_w(&ring, 0.0, faded(p.theme.accent, alpha), LOCATE_RING);
}

/// 一个项目块：子行底色，项目头下面露出来的通用对话栏和各行（缩进在子行区里，缩进槽里一道贯穿的归属线），项目头（吸顶时画在列表顶，盖住滚到它下面的子行），
/// 左侧贯通的 `RAIL_W` 宽项目级状态主轨，四周一圈边框（待确认、完成未看时取状态色）；按项目块此刻的高和托盘裁剪。
/// 被拖着的整块变淡，是聚合落点时罩上聚合提示，刚由芯片定位到时外面描一圈强调色
fn draw_card(p: &P, at: &CardAt, look: &Look) {
    let (top, bottom) = at.clip;
    if bottom <= top {
        return;
    }
    let outer = rect(at.x, at.y, at.x + at.w, at.y + at.h);
    let shown = rect(at.x, top, at.x + at.w, bottom);
    if at.dragged {
        p.push_layer(&shown, None, DRAGGED_ALPHA);
    }
    unsafe {
        p.dc.PushAxisAlignedClip(&shown, D2D1_ANTIALIAS_MODE_ALIASED);
    }
    p.fill(&outer, p.theme.row);
    let open = (at.c.shown_bar().is_some() || !at.c.rows.is_empty()) && at.h > board::CARD_FOLDED_H + board::OPEN_SLACK;
    let end = (at.y + at.h).min(bottom);
    if let Some(b) = at.c.shown_bar() {
        let rc = bar_rect(at.x, at.y, at.w);
        if rc.top < end && rc.bottom > top {
            let hot = look.hover.and_then(Hit::bar_id) == Some(at.c.id.as_str());
            let animated = look.animated && layered(at, &rc, false);
            let bar_look = RowLook { hot, hover: look.hover, animated, calm: look.calm, flash: look.flash(&at.c.id, true), editor: look.editor };
            bar(p, b, at.c.folder, &at.c.id, &rc, bar_look);
        }
    }
    for (r, area) in row_rects(at.c, at.x, at.y, at.w) {
        if area.top >= end {
            break;
        }
        if area.bottom > top {
            let rl = look.row(r);
            let rl = RowLook { animated: rl.animated && layered(at, &area, r.hidden), ..rl };
            row(p, r, area.left, area.top, area.right - area.left, rl);
        }
    }
    if open {
        let x = at.x + HAIRLINE + TREE_X;
        p.fill(&rect(x, body_top(at.y), x + HAIRLINE, at.y + at.h - TREE_END), p.theme.tree_line);
    }
    let head = at.head(p);
    draw_project_head(p, at.c, &head, open, HeadLook { hot: look.hot(&Key::Project(at.c.id.clone())), hover: look.hover });
    if let Some(color) = card_rail(p.theme, at.c) {
        p.fill(&rect(at.x + HAIRLINE, at.y + HAIRLINE, at.x + HAIRLINE + RAIL_W, at.y + at.h - HAIRLINE), color);
    }
    p.stroke_round(&inset(&outer, HAIRLINE / 2.0), 0.0, card_border(p.theme, at.c));
    if look.target == Some(&Target::Merge(at.c.id.clone())) {
        merge_veil(p, &outer);
    }
    unsafe {
        p.dc.PopAxisAlignedClip();
    }
    if at.dragged {
        unsafe {
            p.dc.PopLayer();
        }
    }
    if let Some((_, secs)) = look.locate.filter(|(id, _)| *id == at.c.id) {
        locate_ring(p, &outer, secs);
    }
}

/// 一个分组块：分组块底色、分组头（左边是分组的色条，折叠时右端透出有待处理的项目），展开时托盘（露出槽底）里是组内的项目块；四周一圈边框。
/// 是放进分组的落点时罩上浅强调色、四周描强调色；鼠标在分组上时「拆分分组」完全显出来；被拖着的整个变淡。
/// 组内的项目块只画露在列表区里的
fn draw_group(p: &P, at: &GroupAt, look: &Look) {
    let outer = rect(at.x, at.y, at.x + at.w, at.y + at.h);
    if at.dragged {
        p.push_layer(&outer, None, DRAGGED_ALPHA);
    }
    unsafe {
        p.dc.PushAxisAlignedClip(&outer, D2D1_ANTIALIAS_MODE_ALIASED);
    }
    let into = matches!(look.target, Some(Target::Into { group, .. }) if *group == at.g.id);
    let over = look.cursor.is_some_and(|(x, y)| inside(&outer, x, y));
    p.fill(&outer, p.theme.group_bg);
    let head = group_head(p, at.g, at.x, at.y, at.w);
    let open = at.h > board::GROUP_FOLDED_H + board::OPEN_SLACK;
    let tools_alpha = if over { 1.0 } else { TOOLS_ALPHA };
    draw_group_head(p, at.g, &head, open, HeadLook { hot: look.hot(&Key::Group(at.g.id.clone())), hover: look.hover }, tools_alpha);
    if open {
        p.fill(&rect(at.x + HAIRLINE, head.band.bottom, outer.right - HAIRLINE, outer.bottom - HAIRLINE), p.theme.trough);
        // 被拖着的分组没有动效图层（见 `spots`），组内的项目块静止地画
        let look = Look { animated: look.animated && !at.dragged, ..*look };
        for c in at.cards.iter().filter(|c| shows(c.clip.0, c.clip.1, look.area)) {
            draw_card(p, c, &look);
        }
    }
    p.stroke_round(&inset(&outer, HAIRLINE / 2.0), 0.0, p.theme.border);
    if into {
        p.fill(&outer, p.theme.accent_soft);
        p.stroke_round_w(&inset(&outer, VEIL_STROKE / 2.0), 0.0, p.theme.accent, VEIL_STROKE);
    }
    unsafe {
        p.dc.PopAxisAlignedClip();
    }
    if at.dragged {
        unsafe {
            p.dc.PopLayer();
        }
    }
}

/// 一个项目块的可点区域（内容坐标，裁在露出的部分里；子行只算露在列表区 `area` 里、没被吸顶的项目头盖住的），按先后：
/// 折叠按钮、「移出组」「+ 快聊」、项目头、通用对话栏的按钮和它本身、各行（行里的「确认」「详情」、编辑器控件在行之前）。
/// `ed` 是默认编辑器（没开编辑器的行里弱图标的宽随它）
fn card_hits(p: &P, at: &CardAt, area: (f32, f32), ed: Editor, out: &mut Vec<(D2D_RECT_F, Hit)>) {
    let head = at.head(p);
    let key = Key::Project(at.c.id.clone());
    let add = |out: &mut Vec<(D2D_RECT_F, Hit)>, clip: (f32, f32), rc: D2D_RECT_F, hit: Hit| out.extend(clip_to(rc, clip).map(|rc| (rc, hit)));
    add(out, at.clip, head.chev, Hit::Fold(key.clone()));
    if let Some(tool) = head.tool {
        add(out, at.clip, tool, Hit::Ungroup(at.c.id.clone()));
    }
    if let Some(chat) = head.chat {
        add(out, at.clip, chat, Hit::HeadChat(at.c.id.clone()));
    }
    add(out, at.clip, head.band, Hit::Head(key));
    let clip = at.rows_clip;
    if at.c.shown_bar().is_some() {
        let rc = bar_rect(at.x, at.y, at.w);
        add(out, clip, compose_rect(p, at.c.folder, &rc), Hit::Compose(at.c.id.clone()));
        add(out, clip, rc, Hit::Bar(at.c.id.clone()));
    }
    for (r, row) in row_rects(at.c, at.x, at.y, at.w) {
        // 滚出列表区、被裁掉的行不排按钮、不造可点区域
        if !shows(row.top, row.bottom, clip) || !shows(row.top, row.bottom, area) {
            continue;
        }
        if r.compact() {
            let (ctl, detail, _) = compact_right(p, r, ed, &row, narrow(row.right - row.left));
            ed_add(&r.id, &r.editors, &ctl, clip, out);
            add(out, clip, detail, Hit::Detail(r.id.clone()));
        } else {
            let geom = row_geom(row.left, row.top, row.right - row.left);
            let (confirm, detail, ctl) = row_buttons(p, r, ed, &geom, row.top);
            if let Some(rc) = confirm {
                add(out, clip, rc, Hit::Confirm(r.jump.clone()));
            }
            add(out, clip, detail, Hit::Detail(r.id.clone()));
            ed_add(&r.id, &r.editors, &ctl, clip, out);
        }
        add(out, clip, row, Hit::Row(r.jump.clone()));
    }
}

/// 一个分组的可点区域（内容坐标），按先后：折叠按钮、「拆分分组」、透出的项目标签、分组名、分组头，然后是露在列表区 `area` 里的组内项目块的
/// （后画的在前，见 `draw`），最后是整个分组（托盘）
fn group_hits(p: &P, at: &GroupAt, area: (f32, f32), ed: Editor, out: &mut Vec<(D2D_RECT_F, Hit)>) {
    let head = group_head(p, at.g, at.x, at.y, at.w);
    let key = Key::Group(at.g.id.clone());
    let clip = (at.y, at.y + at.h);
    let add = |out: &mut Vec<(D2D_RECT_F, Hit)>, rc: D2D_RECT_F, hit: Hit| out.extend(clip_to(rc, clip).map(|rc| (rc, hit)));
    add(out, head.chev, Hit::Fold(key.clone()));
    if let Some(split) = head.tool {
        add(out, split, Hit::Split(at.g.id.clone()));
    }
    for t in head.tags {
        if let Some(hit) = t.hit {
            add(out, t.rc, hit);
        }
    }
    add(out, head.name, Hit::Name(at.g.id.clone()));
    add(out, head.band, Hit::Head(key));
    for c in at.cards.iter().rev().filter(|c| shows(c.clip.0, c.clip.1, area)) {
        card_hits(p, c, area, ed, out);
    }
    add(out, rect(at.x, at.y, at.x + at.w, at.y + at.h), Hit::Tray(at.g.id.clone()));
}

/// 项目块 `at` 里占 `area` 的一行（或通用对话栏）放不放动效图层：项目块没被拖着、这一行整个露在项目块（和托盘）里、没被吸顶的项目头盖住、
/// 不是隐藏的行（`hidden`）。放图层的行，会动的部分主画面不画（见 `state_marks`），`spots` 和画行时都按这里判断
fn layered(at: &CardAt, area: &D2D_RECT_F, hidden: bool) -> bool {
    !at.dragged && !hidden && area.top >= at.rows_clip.0 && area.bottom <= at.rows_clip.1
}

/// 一行（或通用对话栏，`bar` 为真）上要放动效图层的位置（窗口坐标）：`full` 是它下边线之上的那块，`glyph` 是状态图形的中心（没有图形时为空），
/// `popping` 是状态图形正在轻弹（这时菱形还由主画面画）。待确认：竖轨和菱形呼吸、外框流光、内缘微光呼吸；
/// 完成未看：圆点外扩散微环、外框流光、内缘微光呼吸；运行中：竖轨上的光段流动、圆环旋转
fn state_spots(state: RowState, full: &D2D_RECT_F, glyph: Option<(f32, f32)>, popping: bool, bar: bool, out: &mut Vec<Spot>) {
    let (w, h) = (full.right - full.left, full.bottom - full.top);
    let at = |kind: SpotKind, x: f32, y: f32, w: f32, h: f32| Spot { kind, x, y, w, h };
    let around = |kind: SpotKind, size: f32| glyph.map(|(cx, cy)| at(kind, cx - size / 2.0, cy - size / 2.0, size, size));
    match state {
        RowState::Confirm => {
            out.push(at(SpotKind::Glow(Tone::Confirm), full.left, full.top, w, h));
            out.push(at(SpotKind::Rail, full.left, full.top, RAIL_W, h));
            out.extend(around(SpotKind::Diamond, RING_ART).filter(|_| !popping));
            out.push(at(SpotKind::Frame(Tone::Confirm), full.left, full.top, w, h));
        }
        RowState::Unseen => {
            out.push(at(SpotKind::Glow(Tone::Done), full.left, full.top, w, h));
            out.extend(around(SpotKind::Halo, HALO_ART));
            out.push(at(SpotKind::Frame(Tone::Done), full.left, full.top, w, h));
        }
        RowState::Running => {
            out.push(at(SpotKind::Flow(bar), full.left, full.top, RAIL_W, h));
            out.extend(around(SpotKind::Ring, RING_ART));
        }
        RowState::Idle | RowState::Asleep => {}
    }
}

/// 这一帧里要放动效图层的位置（窗口坐标）：露在列表区里、放图层的通用对话栏和行（见 `layered`、`state_spots`）；
/// 被影子 `ghost`（窗口坐标）挡住的那几块不放（图层叠在整个画面之上，会盖到影子上）。`scroll` 是滚动量，`size` 是窗口的宽和高，
/// `flashes` 是正在播的一闪而过的效果
fn spots(views: &[At], scroll: f32, list: (f32, f32), ghost: Option<&D2D_RECT_F>, flashes: &[Flash]) -> Vec<Spot> {
    let (top, bottom) = list;
    let shift = top - scroll;
    let popping = |id: &str, bar: bool| flashes.iter().any(|f| f.bar == bar && f.id == id && f.kind == FlashKind::Confirm && f.secs < POP_SECS);
    let mut out = Vec::new();
    let covered = |s: &Spot| ghost.is_some_and(|g| s.x < g.right && s.x + s.w > g.left && s.y < g.bottom && s.y + s.h > g.top);
    let card_spots = |at: &CardAt, out: &mut Vec<Spot>| {
        let mut put = |state: RowState, area: D2D_RECT_F, glyph: Option<(f32, f32)>, popping: bool, bar: bool| {
            let full = rect(area.left, area.top + shift, area.right, area.bottom - HAIRLINE + shift);
            if shows(full.top, full.bottom, (top, bottom)) {
                let mut row = Vec::new();
                state_spots(state, &full, glyph.map(|(x, y)| (x, y + shift)), popping, bar, &mut row);
                out.extend(row.into_iter().filter(|s| !covered(s)));
            }
        };
        if let Some(b) = at.c.shown_bar() {
            let area = bar_rect(at.x, at.y, at.w);
            if layered(at, &area, false) {
                put(b.state, area, bar_glyph(b.state).then(|| bar_glyph_at(&area)), popping(&at.c.id, true), true);
            }
        }
        for (r, area) in row_rects(at.c, at.x, at.y, at.w) {
            if layered(at, &area, r.hidden) {
                put(r.state, area, Some(row_geom(area.left, area.top, area.right - area.left).glyph), popping(&r.id, false), false);
            }
        }
    };
    for at in views {
        match at {
            At::Card(c) => card_spots(c, &mut out),
            At::Group(g) if !g.dragged => g.cards.iter().for_each(|c| card_spots(c, &mut out)),
            At::Group(_) => {}
        }
    }
    out
}

/// 跟着鼠标的影子在哪（窗口坐标）：被拖那一块的头栏（项目是折起来的项目块，分组是折起来的分组块），横向不动，上沿在 `top`
fn ghost_rect(views: &[At], top: f32) -> Option<D2D_RECT_F> {
    let card = |c: &CardAt| c.dragged.then_some((c.x, c.w, HEAD_H));
    let found = views.iter().find_map(|at| match at {
        At::Card(c) => card(c),
        At::Group(g) if g.dragged => Some((g.x, g.w, GROUP_HEAD_H)),
        At::Group(g) => g.cards.iter().find_map(card),
    });
    found.map(|(x, w, h)| rect(x, top, x + w, top + h))
}

/// 画影子：被拖那一块的头栏，带投影、强调色的细边框，整体略透明；`rc` 是影子的位置（和列表同一坐标）
fn draw_ghost(p: &P, views: &[At], rc: &D2D_RECT_F) {
    let w = rc.right - rc.left;
    shadow(p, rc);
    p.push_layer(rc, None, GHOST_ALPHA);
    let look = HeadLook { hot: true, hover: None };
    let card_head = |c: &CardAt| draw_project_head(p, c.c, &project_head(p, c.c, (rc.left, rc.top, w), c.group.is_some()), false, look);
    for at in views {
        match at {
            At::Card(c) if c.dragged => card_head(c),
            At::Card(_) => {}
            At::Group(g) if g.dragged => {
                let head = group_head(p, g.g, rc.left - HAIRLINE, rc.top - HAIRLINE, w + 2.0 * HAIRLINE);
                draw_group_head(p, g.g, &head, false, look, 1.0);
            }
            At::Group(g) => g.cards.iter().filter(|c| c.dragged).for_each(card_head),
        }
    }
    p.stroke_round(&inset(rc, HAIRLINE / 2.0), 0.0, p.theme.accent);
    unsafe {
        p.dc.PopLayer();
    }
}

/// 详情抽屉的宽：最宽 `DRAWER_W`，最多占窗口宽的 `DRAWER_MAX`
fn drawer_w(w: f32) -> f32 {
    DRAWER_W.min(w * DRAWER_MAX)
}

/// 详情抽屉里的一个键值行：键、值、值用不用等宽字、值弱不弱化、值占的矩形
struct Kv {
    key: &'static str,
    value: String,
    mono: bool,
    weak: bool,
    /// 值后面的次要色小字（自动取的简短名标「自动」）
    tag: Option<&'static str>,
    rc: D2D_RECT_F,
}

/// 详情抽屉里的一个按钮：点了是什么、字、是不是主按钮（强调色）、位置
struct SheetButton {
    hit: Hit,
    word: &'static str,
    primary: bool,
    rc: D2D_RECT_F,
}

/// 详情抽屉里各个元素的位置（窗口坐标）
struct Sheet {
    panel: D2D_RECT_F,
    title: String,
    close: D2D_RECT_F,
    /// 上面那一段：标题行、键值行（第一行是简短名）、按钮
    info: D2D_RECT_F,
    heading: D2D_RECT_F,
    kvs: Vec<Kv>,
    buttons: Vec<SheetButton>,
    /// 中间那一段：标题行，开着这个工作树的每个编辑器窗口一行、没开着的编辑器各一行（编辑器、窗口、位置），各行右端的小按钮（点了是什么、字、位置）
    eds: D2D_RECT_F,
    eds_heading: D2D_RECT_F,
    ed_lines: Vec<(Editor, Option<Win>, D2D_RECT_F)>,
    ed_buttons: Vec<(Hit, &'static str, D2D_RECT_F)>,
    /// 下面那一段：标题行、放得下的各个代理会话（没有会话时为空，那一格写「没有代理会话」）
    terms_heading: D2D_RECT_F,
    terms: Vec<D2D_RECT_F>,
}

/// 详情抽屉头栏「关闭」上的字
fn close_word() -> &'static str {
    tr("关闭", "Close")
}

/// 详情抽屉里按钮上的字、键值行的键
fn sheet_words() -> [&'static str; 6] {
    [tr("跳转到 Orca", "Open in Orca"), tr("修改简短名", "Rename"), tr("清除简短名", "Clear name"), tr("简短名", "Name"), tr("工作树名", "Worktree"), tr("Git 分支", "Branch")]
}

/// 排出详情抽屉：从窗口右缘滑出（`d.slide` 是进度），撑满窗口高；头栏是标题和「关闭」，下面三段：
/// 工作树的简短名、工作树名、分支和几个按钮（一行放不下就折行）；编辑器（开着的每个窗口一行带「切到」「关闭」，没开的编辑器一行带「打开」）；
/// 以及它的各个代理会话（只排放得下的）。`size` 是窗口的宽和高
fn sheet(p: &P, d: &Drawer, size: (f32, f32)) -> Sheet {
    let h = size.1;
    let panel = drawer_panel(d.slide, size);
    let r = d.row;
    let close = drawer_close(p, &panel);
    let (cl, cr) = (panel.left + DRAWER_PAD, panel.right - DRAWER_PAD);
    let (il, ir) = (cl + INFO_PAD, cr - INFO_PAD);
    let [jump, rename, clear, name_key, dir_key, branch_key] = sheet_words();

    let info_top = DRAWER_HEAD_H + DRAWER_PAD;
    let heading = rect(il, info_top + INFO_PAD, ir, info_top + INFO_PAD + INFO_TITLE_H);
    let mut y = heading.bottom + SHEET_BTN_GAP;
    let mut kvs = Vec::new();
    let mut kv = |key: &'static str, value: String, mono: bool, weak: bool, tag: Option<&'static str>| {
        kvs.push(Kv { key, value, mono, weak, tag, rc: rect(il + KV_KEY_W, y, ir, y + KV_H) });
        y += KV_H;
    };
    let name = if r.named { r.title.clone() } else { tr("未取名 · 单击修改", "Not named · click to rename").to_string() };
    kv(name_key, name, false, !r.named, r.auto.then(|| tr("自动", "Auto")));
    kv(dir_key, r.dir.clone(), true, false, None);
    if let Some(branch) = &r.branch {
        kv(branch_key, branch.clone(), true, false, None);
    }
    let mut specs = vec![(Hit::Term(r.jump.clone()), jump, true), (Hit::NameField(r.id.clone()), rename, false)];
    // 只有手动取的能清掉（清掉后自动取名可以再给它取）；自动取的要换就改名
    if r.named && !r.auto {
        specs.push((Hit::ClearName(r.id.clone()), clear, false));
    }
    // 主工作区不能隐藏
    if r.hidden {
        specs.push((Hit::Unhide(r.id.clone()), tr("取消隐藏", "Unhide"), false));
    } else if !r.main {
        specs.push((Hit::Hide(r.id.clone()), tr("隐藏", "Hide"), false));
    }
    // 一个接一个往右排，一行放不下就折到下一行
    let widths = specs.iter().map(|&(_, word, primary)| p.fonts.width(word, sheet_font(p, primary)) + 2.0 * SHEET_BTN_PAD_X);
    let rects = flow(widths, (il, ir), y + SHEET_BTN_GAP, SHEET_BTN_H, SHEET_BTN_GAP);
    let btn_bottom = rects.last().map_or(y + SHEET_BTN_GAP + SHEET_BTN_H, |rc| rc.bottom);
    let buttons: Vec<SheetButton> = specs.into_iter().zip(rects).map(|((hit, word, primary), rc)| SheetButton { hit, word, primary, rc }).collect();
    let info = rect(cl, info_top, cr, btn_bottom + INFO_PAD);

    // 编辑器一段：开着的窗口照 z 序（切到、关闭），没开着的编辑器各一行（打开）
    let eds_top = info.bottom + INFO_GAP;
    let eds_heading = rect(il, eds_top + INFO_PAD, ir, eds_top + INFO_PAD + INFO_TITLE_H);
    let mut y = eds_heading.bottom;
    let (mut ed_lines, mut ed_buttons) = (Vec::new(), Vec::new());
    let open = r.editors.iter().map(|w| (w.editor, Some(w.clone())));
    let closed = Editor::ALL.into_iter().filter(|e| !r.editors.iter().any(|w| w.editor == *e)).map(|e| (e, None));
    for (ed, win) in open.chain(closed) {
        let mid = y + ED_LINE_H / 2.0;
        let mut right = ir;
        let mut button = |hit: Hit, word: &'static str| {
            let bw = p.fonts.width(word, &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
            ed_buttons.push((hit, word, rect(right - bw, mid - ROW_BTN_H / 2.0, right, mid + ROW_BTN_H / 2.0)));
            right -= bw + ROW_BTN_GAP;
        };
        match &win {
            Some(w) => {
                button(Hit::EdClose(r.id.clone(), w.hwnd), tr("关闭", "Close"));
                button(Hit::EdFocus(r.id.clone(), w.hwnd), tr("切到", "Switch"));
            }
            None => button(Hit::EdOpen(r.id.clone(), Some(ed)), tr("打开", "Open")),
        }
        ed_lines.push((ed, win, rect(il, y, right, y + ED_LINE_H)));
        y += ED_LINE_H;
    }
    let eds = rect(cl, eds_top, cr, y + INFO_PAD);

    let terms_top = eds.bottom + INFO_GAP;
    let terms_heading = rect(il, terms_top + INFO_PAD, ir, terms_top + INFO_PAD + INFO_TITLE_H);
    let first = terms_heading.bottom + LINE_GAP;
    // 放得下几个：卡片底边不超出窗口底边留出的内边距
    let room = ((h - DRAWER_PAD - INFO_PAD - first) / TERM_H).floor().max(0.0) as usize;
    let terms: Vec<D2D_RECT_F> = (0..r.terminals.len().min(room)).map(|i| rect(cl + HAIRLINE, first + i as f32 * TERM_H, cr - HAIRLINE, first + (i + 1) as f32 * TERM_H)).collect();
    let title = format!("{} · {}", d.project, tr("工作树详情", "Worktree details"));
    Sheet { panel, title, close, info, heading, kvs, buttons, eds, eds_heading, ed_lines, ed_buttons, terms_heading, terms }
}

/// 详情抽屉编辑器一段里的一行（位置不含右端的按钮）：编辑器图形、全名，后面是开着没有；开着的再标最前面的那个窗口，
/// 和窗口开的文件夹（开的是工作树里的子目录时才和工作树名不同）
fn ed_line(p: &P, ed: Editor, win: Option<&Win>, dir: &str, rc: &D2D_RECT_F) {
    let mid = (rc.top + rc.bottom) / 2.0;
    editor_glyph(p, ed, (rc.left + ED_GLYPH / 2.0, mid), if win.is_some() { p.theme.text } else { p.theme.muted });
    let left = rc.left + ED_GLYPH + ITEM_GAP;
    let label_w = p.fonts.width(ed.label(), &p.fonts.info).min((rc.right - left).max(0.0));
    p.put(ed.label(), &p.fonts.info, &rect(left, rc.top, left + label_w, rc.bottom), if win.is_some() { p.theme.text } else { p.theme.text_2 });
    let state = match win {
        None => tr("未打开", "Not open").to_string(),
        Some(w) => {
            let mut s = tr("已打开", "Open").to_string();
            if w.active {
                s += &format!(" {DOT} {}", tr("最前", "Front"));
            }
            if w.name != dir {
                s += &format!(" {DOT} {}", w.name);
            }
            s
        }
    };
    let from = left + label_w + ITEM_GAP;
    p.put(&state, &p.fonts.info, &rect(from, rc.top, rc.right.max(from), rc.bottom), p.theme.muted);
}

/// 详情抽屉里的一个代理会话：代理标、状态标签（空闲不显示）、聊天会话标「聊天」、相对时间，下一行是提问首句；悬停时抬亮
fn term_item(p: &P, t: &Term, rc: &D2D_RECT_F, hovered: bool, last: bool) {
    if hovered {
        p.fill(rc, p.theme.raised);
    }
    if !last {
        p.fill(&rect(rc.left + INFO_PAD, rc.bottom - HAIRLINE, rc.right - INFO_PAD, rc.bottom), p.theme.border_soft);
    }
    let (l, r) = (rc.left + INFO_PAD, rc.right - INFO_PAD);
    let line1 = (rc.top + ROW_PAD_T - 2.0, rc.top + ROW_PAD_T - 2.0 + TITLE_H);
    let mid = (line1.0 + line1.1) / 2.0;
    p.put(&t.ago, &p.fonts.age, &rect(r - AGE_W, line1.0, r, line1.1), p.theme.muted);
    let (label, color) = agent_label(p.theme, t.kind, false);
    let label_w = p.fonts.width(label, &p.fonts.agent);
    p.fill_circle((l + MARK_DOT / 2.0, mid), MARK_DOT / 2.0, color);
    let mut x = l + MARK_DOT + MARK_GAP;
    p.put(label, &p.fonts.agent, &rect(x, line1.0, x + label_w, line1.1), color);
    x += label_w + ITEM_GAP;
    if let Some(w) = state_w(p, t.state) {
        state_text(p, t.state, x, line1.0, line1.1);
        x += w + ITEM_GAP;
    }
    if t.chat {
        p.put(tr("聊天", "Chat"), &p.fonts.tag, &rect(x, line1.0, r - AGE_W, line1.1), p.theme.muted);
    }
    let line2 = line1.1 + LINE_GAP;
    p.put(&t.text, &p.fonts.summary, &rect(l, line2, r, line2 + SUMMARY_H), if t.text_weak { p.theme.muted } else { p.theme.text_2 });
}

/// 抽屉面板的位置：从窗口右缘滑出（`slide` 是进度），撑满窗口高
fn drawer_panel(slide: f32, size: (f32, f32)) -> D2D_RECT_F {
    let dw = drawer_w(size.0);
    let left = size.0 - dw * slide;
    rect(left, 0.0, left + dw, size.1)
}

/// 抽屉头栏「关闭」的位置
fn drawer_close(p: &P, panel: &D2D_RECT_F) -> D2D_RECT_F {
    let close_w = p.fonts.width(close_word(), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    let mid = DRAWER_HEAD_H / 2.0;
    rect(panel.right - DRAWER_PAD - close_w, mid - ROW_BTN_H / 2.0, panel.right - DRAWER_PAD, mid + ROW_BTN_H / 2.0)
}

/// 两种抽屉共用的框：其余部分盖一层暗罩（随滑出 `slide` 变深），面板底色和左边线，头栏的标题和「关闭」
fn drawer_frame(p: &P, panel: &D2D_RECT_F, title: &str, close: &D2D_RECT_F, slide: f32, size: (f32, f32), hover: Option<&Hit>) {
    p.fill(&rect(0.0, 0.0, size.0, size.1), faded(p.theme.mask, p.theme.mask.a * slide));
    p.fill(panel, p.theme.bg);
    p.fill(&rect(panel.left, 0.0, panel.left + HAIRLINE, size.1), p.theme.border_strong);
    let head = rect(panel.left + HAIRLINE, 0.0, panel.right, DRAWER_HEAD_H);
    p.fill(&head, p.theme.chrome);
    p.fill(&rect(head.left, head.bottom - HAIRLINE, head.right, head.bottom), p.theme.border);
    p.put(title, &p.fonts.drawer_title, &rect(head.left + DRAWER_PAD - HAIRLINE, 0.0, close.left - ITEM_GAP, DRAWER_HEAD_H), p.theme.text);
    mini_button(p, close, close_word(), false, hover == Some(&Hit::DrawerClose), 1.0);
}

/// 抽屉里按钮上的字用的字体：主按钮加粗
fn sheet_font<'f>(p: &'f P, primary: bool) -> &'f IDWriteTextFormat {
    if primary { &p.fonts.info_bold } else { &p.fonts.soft }
}

/// 抽屉里的按钮：主按钮铺满强调色、字反白加粗，其余透明底描边；悬停时铺控件悬停色
fn sheet_button(p: &P, rc: &D2D_RECT_F, word: &str, primary: bool, hovered: bool) {
    let t = p.theme;
    let (fill, line, fg) = if primary {
        (Some(t.accent), t.accent, t.on_accent)
    } else {
        (hovered.then_some(t.hover_ctrl), t.border_strong, if hovered { t.hover_ctrl_text } else { t.text })
    };
    if let Some(fill) = fill {
        p.fill_round(rc, R_CTRL, fill);
    }
    p.stroke_round(rc, R_CTRL, line);
    p.put(word, sheet_font(p, primary), &rect(rc.left + SHEET_BTN_PAD_X, rc.top, rc.right - SHEET_BTN_PAD_X + TEXT_SLACK, rc.bottom), fg);
}

/// 画详情抽屉：抽屉的框（见 `drawer_frame`），再照排好的 `s`（见 `sheet`）画三张卡片。`hover` 是这一帧的悬停区域
fn drawer(p: &P, d: &Drawer, s: &Sheet, size: (f32, f32), hover: Option<&Hit>) {
    let r = d.row;
    drawer_frame(p, &s.panel, &s.title, &s.close, d.slide, size, hover);

    // 工作树一段：标题和状态文字、键值行、按钮；段和段之间一道细线
    p.fill(&rect(s.info.left, s.info.bottom - HAIRLINE, s.info.right, s.info.bottom), p.theme.border_soft);
    let mut title_right = s.heading.right;
    if let Some(w) = state_w(p, r.state) {
        title_right -= w;
        state_text(p, r.state, title_right, s.heading.top, s.heading.bottom);
        title_right -= ITEM_GAP;
    }
    p.put(&r.title, &p.fonts.info_bold, &rect(s.heading.left, s.heading.top, title_right, s.heading.bottom), if r.named { p.theme.text } else { p.theme.text_2 });
    for (i, kv) in s.kvs.iter().enumerate() {
        let key_rc = rect(s.heading.left, kv.rc.top, kv.rc.left - ITEM_GAP, kv.rc.bottom);
        p.put(kv.key, &p.fonts.info, &key_rc, p.theme.muted);
        // 第一行是简短名：悬停时抬亮，提示可以点
        if i == 0 && hover == Some(&Hit::NameField(r.id.clone())) {
            p.fill_round(&rect(kv.rc.left - ROW_BTN_PAD_X, kv.rc.top + 1.0, kv.rc.right, kv.rc.bottom - 1.0), R_CTRL, p.theme.raised);
        }
        let font = if kv.mono { &p.fonts.line2 } else { &p.fonts.info };
        let mut value_rc = kv.rc;
        if let Some(tag) = kv.tag {
            // 小字紧跟在值后面；值太长时先给小字留出位置，值截短
            let tag_w = p.fonts.width(tag, &p.fonts.tag);
            value_rc.right -= tag_w + ITEM_GAP;
            let x = value_rc.left + p.fonts.width(&kv.value, font).min(value_rc.right - value_rc.left) + ITEM_GAP;
            p.put(tag, &p.fonts.tag, &rect(x, kv.rc.top, x + tag_w + TEXT_SLACK, kv.rc.bottom), p.theme.muted);
        }
        p.put(&kv.value, font, &value_rc, if kv.weak { p.theme.muted } else { p.theme.text });
    }
    for b in &s.buttons {
        sheet_button(p, &b.rc, b.word, b.primary, hover == Some(&b.hit));
    }

    // 编辑器一段
    p.fill(&rect(s.eds.left, s.eds.bottom - HAIRLINE, s.eds.right, s.eds.bottom), p.theme.border_soft);
    let count = r.editors.len().to_string();
    let count_w = p.fonts.width(&count, &p.fonts.count);
    p.put(tr("编辑器", "Editors"), &p.fonts.info_bold, &rect(s.eds_heading.left, s.eds_heading.top, s.eds_heading.right - count_w - ITEM_GAP, s.eds_heading.bottom), p.theme.muted);
    p.put(&count, &p.fonts.count, &rect(s.eds_heading.right - count_w, s.eds_heading.top, s.eds_heading.right + TEXT_SLACK, s.eds_heading.bottom), p.theme.muted);
    for (ed, win, rc) in &s.ed_lines {
        ed_line(p, *ed, win.as_ref(), &r.dir, rc);
    }
    for (hit, word, rc) in &s.ed_buttons {
        mini_button(p, rc, word, false, hover == Some(hit), 1.0);
    }

    // 代理会话一段
    let n = r.terminals.len();
    let count = n.to_string();
    let count_w = p.fonts.width(&count, &p.fonts.count);
    p.put(tr("代理会话", "Agent sessions"), &p.fonts.info_bold, &rect(s.terms_heading.left, s.terms_heading.top, s.terms_heading.right - count_w - ITEM_GAP, s.terms_heading.bottom), p.theme.muted);
    p.put(&count, &p.fonts.count, &rect(s.terms_heading.right - count_w, s.terms_heading.top, s.terms_heading.right + TEXT_SLACK, s.terms_heading.bottom), p.theme.muted);
    if s.terms.is_empty() {
        let top = s.terms_heading.bottom + LINE_GAP;
        p.put(tr("没有代理会话", "No agent sessions"), &p.fonts.info, &rect(s.terms_heading.left, top, s.terms_heading.right, top + KV_H), p.theme.muted);
    }
    for (i, (t, rc)) in r.terminals.iter().zip(&s.terms).enumerate() {
        term_item(p, t, rc, hover == Some(&Hit::Term(t.jump.clone())), i + 1 == s.terms.len());
    }
}

/// 详情抽屉开着时的可点区域（位置来自排好的 `s`），按先后：「关闭」、简短名那一格、按钮、编辑器的按钮、各个代理会话，最后是抽屉左边的暗罩
fn drawer_hits(d: &Drawer, s: &Sheet, size: (f32, f32)) -> Vec<(D2D_RECT_F, Hit)> {
    let mut out = vec![(s.close, Hit::DrawerClose)];
    if let Some(kv) = s.kvs.first() {
        out.push((rect(kv.rc.left - ROW_BTN_PAD_X, kv.rc.top, kv.rc.right, kv.rc.bottom), Hit::NameField(d.row.id.clone())));
    }
    out.extend(s.buttons.iter().map(|b| (b.rc, b.hit.clone())));
    out.extend(s.ed_buttons.iter().map(|(hit, _, rc)| (*rc, hit.clone())));
    out.extend(d.row.terminals.iter().zip(&s.terms).map(|(t, rc)| (*rc, Hit::Term(t.jump.clone()))));
    out.push((rect(0.0, 0.0, s.panel.left, size.1), Hit::Mask));
    out
}

/// 托管抽屉里一行开关：点了是什么、名字、现在的值、位置
struct Toggle {
    hit: Hit,
    name: &'static str,
    value: &'static str,
    rc: D2D_RECT_F,
}

/// 托管抽屉里的一个小按钮（休眠的一档、「撤销」）：点了是什么、字、选中没有、位置
struct Chip {
    hit: Hit,
    word: String,
    on: bool,
    rc: D2D_RECT_F,
}

/// 托管抽屉里各个元素的位置（窗口坐标）
struct ManageSheet {
    panel: D2D_RECT_F,
    close: D2D_RECT_F,
    /// 策略卡片：标题行、「闲置自动休眠」那一行字和它的五档、两行开关、最后两行说明
    policy: D2D_RECT_F,
    policy_heading: D2D_RECT_F,
    sleep_label: D2D_RECT_F,
    chips: Vec<Chip>,
    toggles: Vec<Toggle>,
    notes: [D2D_RECT_F; 2],
    /// 回收站卡片（回收站空着时没有）：标题行，各行和它的「撤销」（正在删的没有）
    bin: Option<(D2D_RECT_F, D2D_RECT_F)>,
    bin_rows: Vec<(D2D_RECT_F, Option<Chip>)>,
    /// 最近操作卡片：标题行，放得下的各条和它的「撤销」（撤销不了的没有）
    log: D2D_RECT_F,
    log_heading: D2D_RECT_F,
    log_rows: Vec<(D2D_RECT_F, Option<Chip>)>,
}

/// 「撤销」上的字
fn undo_word() -> &'static str {
    tr("撤销", "Undo")
}

/// 一行右端的「撤销」：右缘对齐 `right`，竖直居中在 `line` 里
fn undo_chip(p: &P, hit: Hit, line: &D2D_RECT_F, right: f32) -> Chip {
    let w = p.fonts.width(undo_word(), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    let mid = (line.top + line.bottom) / 2.0;
    Chip { hit, word: undo_word().to_string(), on: false, rc: rect(right - w, mid - ROW_BTN_H / 2.0, right, mid + ROW_BTN_H / 2.0) }
}

/// 一档闲置自动休眠的字
fn sleep_word(hours: Option<u32>) -> String {
    match hours {
        None => tr("关", "Off").to_string(),
        Some(h) => format!("{h} {}", tr("小时", "h")),
    }
}

/// 开关的值
fn on_off(on: bool) -> &'static str {
    if on { tr("开", "On") } else { tr("关", "Off") }
}

/// 排出托管抽屉：从窗口右缘滑出，撑满窗口高；头栏是标题和「关闭」，下面依次是策略、回收站（有的话）、最近操作（只排放得下的）三张卡片
fn manage_sheet(p: &P, m: &Manage, size: (f32, f32)) -> ManageSheet {
    let h = size.1;
    let panel = drawer_panel(m.slide, size);
    let close = drawer_close(p, &panel);
    let (cl, cr) = (panel.left + DRAWER_PAD, panel.right - DRAWER_PAD);
    let (il, ir) = (cl + INFO_PAD, cr - INFO_PAD);
    let chip_w = |word: &str| p.fonts.width(word, &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;

    // 策略卡片
    let top = DRAWER_HEAD_H + DRAWER_PAD;
    let policy_heading = rect(il, top + INFO_PAD, ir, top + INFO_PAD + INFO_TITLE_H);
    let sleep_label = rect(il, policy_heading.bottom + LINE_GAP, ir, policy_heading.bottom + LINE_GAP + KV_H);
    // 五档一个接一个往右排，一行放不下就折到下一行
    let choices: Vec<(Option<u32>, String)> = std::iter::once(None).chain(SLEEP_CHOICES.into_iter().map(Some)).map(|hours| (hours, sleep_word(hours))).collect();
    let rects = flow(choices.iter().map(|(_, word)| chip_w(word)), (il, ir), sleep_label.bottom + LINE_GAP, ROW_BTN_H, SHEET_BTN_GAP);
    let mut y = rects.last().map_or(sleep_label.bottom + LINE_GAP + ROW_BTN_H, |rc| rc.bottom) + LINE_GAP;
    let chips: Vec<Chip> = choices.into_iter().zip(rects).map(|((hours, word), rc)| Chip { hit: Hit::SleepAfter(hours), word, on: m.policy.sleep_hours == hours, rc }).collect();
    let mut toggles = Vec::new();
    for (hit, name, on) in [
        (Hit::HideMerged, tr("已合并分支自动隐藏", "Hide merged branches"), m.policy.hide_merged),
        (Hit::SafeDelete, tr("删除先进回收站 24 小时", "Keep deleted ones 24 h in the bin"), m.policy.safe_delete),
    ] {
        toggles.push(Toggle { hit, name, value: on_off(on), rc: rect(il - POP_ITEM_PAD_X, y, ir + POP_ITEM_PAD_X, y + POP_ITEM_H) });
        y += POP_ITEM_H;
    }
    let notes = [rect(il, y, ir, y + KV_H), rect(il, y + KV_H, ir, y + 2.0 * KV_H)];
    let policy = rect(cl, top, cr, notes[1].bottom + INFO_PAD);

    // 回收站卡片
    let mut y = policy.bottom + INFO_GAP;
    let (bin, bin_rows) = if m.bin.is_empty() {
        (None, Vec::new())
    } else {
        let heading = rect(il, y + INFO_PAD, ir, y + INFO_PAD + INFO_TITLE_H);
        let mut row_top = heading.bottom + LINE_GAP;
        let mut rows = Vec::new();
        for b in &m.bin {
            let line = rect(il, row_top, ir, row_top + KV_H + LINE_GAP);
            rows.push((line, b.undo.then(|| undo_chip(p, Hit::Restore(b.id.clone()), &line, ir))));
            row_top = line.bottom;
        }
        let card = rect(cl, y, cr, row_top + INFO_PAD);
        y = card.bottom + INFO_GAP;
        (Some((card, heading)), rows)
    };

    // 最近操作卡片：放得下几条就排几条
    let log_heading = rect(il, y + INFO_PAD, ir, y + INFO_PAD + INFO_TITLE_H);
    let first = log_heading.bottom + LINE_GAP;
    let room = ((h - DRAWER_PAD - INFO_PAD - first) / TERM_H).floor().max(0.0) as usize;
    let log_rows: Vec<(D2D_RECT_F, Option<Chip>)> = m
        .log
        .iter()
        .take(room)
        .enumerate()
        .map(|(i, l)| {
            let rc = rect(cl + HAIRLINE, first + i as f32 * TERM_H, cr - HAIRLINE, first + (i + 1) as f32 * TERM_H);
            (rc, l.undo.then(|| undo_chip(p, Hit::Undo(l.seq), &rc, ir)))
        })
        .collect();
    let body_bottom = log_rows.last().map_or(first + KV_H, |(rc, _)| rc.bottom);
    let log = rect(cl, y, cr, body_bottom + INFO_PAD);
    ManageSheet { panel, close, policy, policy_heading, sleep_label, chips, toggles, notes, bin, bin_rows, log, log_heading, log_rows }
}

/// 抽屉里的一段：段的下边线，标题行写 `title`（次要色、加粗），右端写 `count`（为空不写）
fn info_card(p: &P, card: &D2D_RECT_F, heading: &D2D_RECT_F, title: &str, count: Option<usize>) {
    p.fill(&rect(card.left, card.bottom - HAIRLINE, card.right, card.bottom), p.theme.border_soft);
    let mut right = heading.right;
    if let Some(n) = count {
        let text = n.to_string();
        let w = p.fonts.width(&text, &p.fonts.count);
        p.put(&text, &p.fonts.count, &rect(heading.right - w, heading.top, heading.right + TEXT_SLACK, heading.bottom), p.theme.muted);
        right -= w + ITEM_GAP;
    }
    p.put(title, &p.fonts.info_bold, &rect(heading.left, heading.top, right, heading.bottom), p.theme.muted);
}

/// 小按钮：选中的铺满强调色、字反白加粗，其余透明底描边；悬停时铺控件悬停色
fn chip(p: &P, c: &Chip, hovered: bool) {
    let t = p.theme;
    if c.on || hovered {
        p.fill_round(&c.rc, R_CTRL, if c.on { t.accent } else { t.hover_ctrl });
    }
    p.stroke_round(&c.rc, R_CTRL, if c.on { t.accent } else if hovered { t.border_strong } else { t.border });
    let (fg, font) = if c.on { (t.on_accent, &p.fonts.tool_bold) } else if hovered { (t.hover_ctrl_text, &p.fonts.tool) } else { (t.text_2, &p.fonts.tool) };
    p.put(&c.word, font, &rect(c.rc.left + ROW_BTN_PAD_X, c.rc.top, c.rc.right - ROW_BTN_PAD_X + TEXT_SLACK, c.rc.bottom), fg);
}

/// 画托管抽屉：抽屉的框，再照排好的 `s`（见 `manage_sheet`）画三张卡片。`hover` 是这一帧的悬停区域
fn manage_drawer(p: &P, m: &Manage, s: &ManageSheet, size: (f32, f32), hover: Option<&Hit>) {
    drawer_frame(p, &s.panel, tr("Claude 托管", "Claude automation"), &s.close, m.slide, size, hover);
    info_card(p, &s.policy, &s.policy_heading, tr("自动策略", "Policies"), None);
    p.put(tr("闲置自动休眠", "Sleep when idle for"), &p.fonts.info, &s.sleep_label, p.theme.text);
    for c in &s.chips {
        chip(p, c, hover == Some(&c.hit));
    }
    for t in &s.toggles {
        if hover == Some(&t.hit) {
            p.fill_round(&t.rc, R_CTRL, p.theme.raised);
        }
        let value_w = p.fonts.width(t.value, &p.fonts.soft);
        let value_left = t.rc.right - POP_ITEM_PAD_X - value_w;
        p.put(t.name, &p.fonts.info, &rect(t.rc.left + POP_ITEM_PAD_X, t.rc.top, value_left - ITEM_GAP, t.rc.bottom), p.theme.text);
        p.put(t.value, &p.fonts.soft, &rect(value_left, t.rc.top, t.rc.right - POP_ITEM_PAD_X + TEXT_SLACK, t.rc.bottom), p.theme.accent);
    }
    // 说明分两行：文字格式都不换行，一行在窄窗口里会被截断
    let notes = [tr("主工作区不会被自动处理，", "Main worktrees are never touched,"), tr("待确认、运行中、完成未看的也不会", "nor Confirm, Running or Unread ones")];
    for (note, rc) in notes.iter().zip(&s.notes) {
        p.put(note, &p.fonts.summary, rc, p.theme.muted);
    }

    if let Some((card, heading)) = &s.bin {
        info_card(p, card, heading, tr("回收站", "Bin"), Some(m.bin.len()));
        for (b, (line, undo)) in m.bin.iter().zip(&s.bin_rows) {
            let right = undo.as_ref().map_or(line.right, |u| u.rc.left - ITEM_GAP);
            let left_x = right - p.fonts.width(&b.left, &p.fonts.age);
            p.put(&b.label, &p.fonts.info, &rect(line.left, line.top, left_x - ITEM_GAP, line.bottom), p.theme.text);
            p.put(&b.left, &p.fonts.age, &rect(left_x, line.top, right, line.bottom), p.theme.muted);
            if let Some(u) = undo {
                chip(p, u, hover == Some(&u.hit));
            }
        }
    }

    info_card(p, &s.log, &s.log_heading, tr("最近操作", "Recent actions"), None);
    if s.log_rows.is_empty() {
        let top = s.log_heading.bottom + LINE_GAP;
        p.put(tr("还没有托管操作", "No actions yet"), &p.fonts.info, &rect(s.log_heading.left, top, s.log_heading.right, top + KV_H), p.theme.muted);
    }
    let n = s.log_rows.len();
    for (i, (l, (rc, undo))) in m.log.iter().zip(&s.log_rows).enumerate() {
        if i + 1 < n {
            p.fill(&rect(rc.left + INFO_PAD, rc.bottom - HAIRLINE, rc.right - INFO_PAD, rc.bottom), p.theme.border_soft);
        }
        let (left, right) = (rc.left + INFO_PAD, undo.as_ref().map_or(rc.right - INFO_PAD, |u| u.rc.left - ITEM_GAP));
        let line1 = (rc.top + ROW_PAD_T - 2.0, rc.top + ROW_PAD_T - 2.0 + TITLE_H);
        let head = format!("{} · {}", l.by, l.label);
        let ago_w = AGE_W.min(right - left);
        p.put(&l.ago, &p.fonts.age, &rect(right - ago_w, line1.0, right, line1.1), p.theme.muted);
        p.put(&head, &p.fonts.info, &rect(left, line1.0, right - ago_w - ITEM_GAP, line1.1), p.theme.text_2);
        let line2 = line1.1 + LINE_GAP;
        let summary = if l.undone { format!("{}{}", l.summary, paren(tr("已撤销", "undone"))) } else { l.summary.clone() };
        p.put(&summary, &p.fonts.summary, &rect(left, line2, right, line2 + SUMMARY_H), if l.undone { p.theme.faint } else { p.theme.text_2 });
        if let Some(u) = undo {
            chip(p, u, hover == Some(&u.hit));
        }
    }
}

/// 托管抽屉开着时的可点区域：「关闭」、休眠的五档、两行开关、回收站和最近操作的「撤销」，最后是抽屉左边的暗罩
fn manage_hits(s: &ManageSheet, size: (f32, f32)) -> Vec<(D2D_RECT_F, Hit)> {
    let mut out = vec![(s.close, Hit::DrawerClose)];
    out.extend(s.chips.iter().map(|c| (c.rc, c.hit.clone())));
    out.extend(s.toggles.iter().map(|t| (t.rc, t.hit.clone())));
    out.extend(s.bin_rows.iter().filter_map(|(_, c)| c.as_ref().map(|c| (c.rc, c.hit.clone()))));
    out.extend(s.log_rows.iter().filter_map(|(_, c)| c.as_ref().map(|c| (c.rc, c.hit.clone()))));
    out.push((rect(0.0, 0.0, s.panel.left, size.1), Hit::Mask));
    out
}

/// 底栏「显示隐藏」上的字
fn show_hidden_word(show: bool, n: usize) -> String {
    // 英文的数字在中间，不能拼在 `tr` 的词后面
    if is_en() {
        if show { format!("Hide {n} again") } else { format!("Show {n} hidden") }
    } else if show {
        format!("收起隐藏的 {n}")
    } else {
        format!("显示隐藏的 {n}")
    }
}

/// 底栏最右的字：开着编辑器窗口、`editors` 时先是总窗数，再是占用（都可能没有）
fn usage_text(scene: &Scene, editors: bool) -> String {
    let n = scene.editors_open;
    let eds = (editors && n > 0).then(|| if is_en() { format!("{n} editor window{}", if n == 1 { "" } else { "s" }) } else { format!("已开编辑器 {n} 窗") });
    eds.into_iter().chain((!scene.usage.is_empty()).then(|| scene.usage.to_string())).collect::<Vec<_>>().join(&format!(" {DOT} "))
}

/// 底栏右端：最右那段字（见 `usage_text`）和它的位置，「显示隐藏」按钮（隐藏了工作树才有）的位置、上面的字。
/// 会压到左端连接状态的字时，最右那段去掉编辑器总窗数。`y` 是底栏的上沿，`w` 是窗口宽
fn status_right(p: &P, scene: &Scene, online: bool, y: f32, w: f32) -> (String, D2D_RECT_F, Option<(D2D_RECT_F, String)>) {
    let lay = |editors: bool| {
        let text = usage_text(scene, editors);
        let usage_w = if text.is_empty() { 0.0 } else { p.fonts.width(&text, &p.fonts.count) };
        let usage = rect(w - STATUS_PAD_X - usage_w, y, w - STATUS_PAD_X, y + STATUS_H);
        let toggle = (scene.hidden > 0).then(|| {
            let word = show_hidden_word(scene.show_hidden, scene.hidden);
            let bw = p.fonts.width(&word, &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
            let right = if usage_w > 0.0 { usage.left - ITEM_GAP } else { w - STATUS_PAD_X };
            let mid = y + STATUS_H / 2.0;
            (rect(right - bw, mid - ROW_BTN_H / 2.0, right, mid + ROW_BTN_H / 2.0), word)
        });
        (text, usage, toggle)
    };
    let word_right = STATUS_PAD_X + STATUS_DOT + STATUS_DOT_GAP + p.fonts.width(status_word(online), &p.fonts.status);
    let full = lay(true);
    let left = full.2.as_ref().map_or(full.1.left, |(rc, _)| rc.left);
    if left >= word_right + ITEM_GAP { full } else { lay(false) }
}

/// 底栏左端连接状态的字
fn status_word(online: bool) -> &'static str {
    if online { tr("Orca 已连接", "Orca connected") } else { tr("Orca 未运行", "Orca is not running") }
}

/// 底栏中间放提示或报告路径的地方：连接状态的字之后，到「显示隐藏」（或占用）之前。`y` 是底栏的上沿，`w` 是窗口宽
fn status_middle(p: &P, scene: &Scene, online: bool, y: f32, w: f32) -> D2D_RECT_F {
    let text_left = STATUS_PAD_X + STATUS_DOT + STATUS_DOT_GAP;
    let left = text_left + p.fonts.width(status_word(online), &p.fonts.status) + 2.0 * STATUS_PAD_X;
    let (_, usage, toggle) = status_right(p, scene, online, y, w);
    let right = toggle.as_ref().map_or(usage.left, |(rc, _)| rc.left) - ITEM_GAP;
    rect(left, y, right.max(left), y + STATUS_H)
}

/// 底栏里清理报告的链接（有报告、没有提示时才有）：「清理报告：」加路径，路径整段放不下时从左边去掉几段目录（留住文件名）。
/// 返回可点的位置（只在字上）和要显示的字
fn report_link(p: &P, scene: &Scene, online: bool, notice: Option<&str>, y: f32, w: f32) -> Option<(D2D_RECT_F, String)> {
    let path = scene.report.filter(|_| notice.is_none())?;
    let slot = status_middle(p, scene, online, y, w);
    let label = tr("清理报告：", "Cleanup report: ");
    let room = slot.right - slot.left;
    let parts: Vec<&str> = path.split('\\').collect();
    let text = std::iter::once(format!("{label}{path}"))
        .chain((1..parts.len()).map(|k| format!("{label}…\\{}", parts[k..].join("\\"))))
        .find(|s| p.fonts.width(s, &p.fonts.status) <= room)
        .unwrap_or_else(|| format!("{label}{}", parts.last().copied().unwrap_or(path)));
    let text_w = p.fonts.width(&text, &p.fonts.status).min(room);
    let pad = (STATUS_H - ROW_BTN_H) / 2.0;
    Some((rect(slot.left, y + pad, slot.left + text_w, y + STATUS_H - pad), text))
}

/// 底栏的可点区域：「显示隐藏」和清理报告的路径（有的话）；`y` 是底栏上沿
fn status_hits(p: &P, scene: &Scene, online: bool, notice: Option<&str>, y: f32, w: f32, out: &mut Vec<(D2D_RECT_F, Hit)>) {
    if let (.., Some((rc, _))) = status_right(p, scene, online, y, w) {
        out.push((rc, Hit::ShowHidden));
    }
    if let Some((rc, _)) = report_link(p, scene, online, notice, y, w) {
        out.push((rc, Hit::Report));
    }
}

/// 底栏：Orca 的连接状态（状态点加文字）；右端是编辑器总窗数、占用和「显示隐藏」（见 `status_right`），有提示时显示在中间，
/// 没有提示而有清理报告时中间是报告的路径（强调色，悬停时加下划线，见 `report_link`）。
/// `y` 是底栏的上沿，`w` 是窗口宽，`hover` 是这一帧的悬停区域
fn statusbar(p: &P, scene: &Scene, online: bool, notice: Option<&str>, y: f32, w: f32, hover: Option<&Hit>) {
    p.fill(&rect(0.0, y, w, y + STATUS_H), p.theme.chrome);
    p.fill(&rect(0.0, y, w, y + HAIRLINE), p.theme.border);
    p.fill_circle((STATUS_PAD_X + STATUS_DOT / 2.0, y + STATUS_H / 2.0), STATUS_DOT / 2.0, if online { p.theme.done } else { p.theme.faint });
    let text = status_word(online);
    let text_left = STATUS_PAD_X + STATUS_DOT + STATUS_DOT_GAP;
    let text_w = p.fonts.width(text, &p.fonts.status);
    p.put(text, &p.fonts.status, &rect(text_left, y, text_left + text_w, y + STATUS_H), p.theme.muted);
    let (text, usage, toggle) = status_right(p, scene, online, y, w);
    if !text.is_empty() {
        p.put(&text, &p.fonts.count, &usage, p.theme.muted);
    }
    if let Some((rc, word)) = &toggle {
        mini_button(p, rc, word, false, hover == Some(&Hit::ShowHidden), 1.0);
    }
    if let Some(hint) = notice {
        p.put(hint, &p.fonts.status, &status_middle(p, scene, online, y, w), p.theme.text_2);
    } else if let Some((rc, text)) = report_link(p, scene, online, notice, y, w) {
        p.put(&text, &p.fonts.status, &rect(rc.left, y, rc.right + TEXT_SLACK, y + STATUS_H), p.theme.accent);
        if hover == Some(&Hit::Report) {
            let under = y + STATUS_H / 2.0 + LINK_UNDER;
            p.fill(&rect(rc.left, under, rc.right, under + HAIRLINE), p.theme.accent);
        }
    }
}

/// 态势条最左的「项目态势」
fn radar_word() -> &'static str {
    tr("项目态势", "Projects")
}

/// 排好的项目态势条：上沿和高（含下边线），「项目态势」的位置，各芯片（第几个、位置）
struct Radar {
    top: f32,
    h: f32,
    label: D2D_RECT_F,
    chips: Vec<(usize, D2D_RECT_F)>,
}

/// 芯片上名字的字体：待确认、完成未看的加粗
fn radar_chip_font<'f>(p: &'f P, c: &RadarChip) -> &'f IDWriteTextFormat {
    if matches!(c.state, Some(RowState::Confirm | RowState::Unseen)) { &p.fonts.tab_on } else { &p.fonts.tab }
}

/// 一个芯片的宽：左右内边距、状态图形（全空闲没有）、名字、个数（全空闲没有）
fn radar_chip_w(p: &P, c: &RadarChip) -> f32 {
    let name = p.fonts.width(&c.name, radar_chip_font(p, c));
    let state = c.state.map_or(0.0, |s| glyph_w(s) + 2.0 * CHIP_INNER + p.fonts.width(&c.count.to_string(), &p.fonts.badge));
    2.0 * CHIP_PAD_X + name + state
}

/// 项目态势条的排法：筛选栏正下方（`top` 是筛选栏的下沿），左边是「项目态势」，右边的芯片一个接一个，一行放不下就折到下一行（太长的芯片截到一行宽）；
/// 没有芯片时没有态势条，为空。`w` 是窗口宽
fn radar_layout(p: &P, chips: &[RadarChip], top: f32, w: f32) -> Option<Radar> {
    if chips.is_empty() {
        return None;
    }
    let label_w = p.fonts.width(radar_word(), &p.fonts.tool_bold);
    let label = rect(RADAR_PAD_X, top + RADAR_PAD_Y, RADAR_PAD_X + label_w, top + RADAR_PAD_Y + CHIP_H);
    let (left, right) = (label.right + RADAR_LABEL_GAP, w - RADAR_PAD_X);
    let widths = chips.iter().map(|c| radar_chip_w(p, c).min((right - left).max(0.0)));
    let placed: Vec<(usize, D2D_RECT_F)> = flow(widths, (left, right), label.top, CHIP_H, CHIP_GAP).into_iter().enumerate().collect();
    let bottom = placed.last().map_or(label.bottom, |(_, rc)| rc.bottom);
    Some(Radar { top, h: bottom + RADAR_PAD_Y + HAIRLINE - top, label, chips: placed })
}

/// 一个芯片：待确认琥珀橙、完成未看翡翠绿的淡底和边框、加粗的主色名字；运行中湖青淡底、深一档的边框；全空闲低对比的中性灰。
/// 有状态时名字前面是状态图形（静止的）、后面是状态色的个数；来自分组的边框是虚线。`hovered` 时抬亮
fn radar_chip(p: &P, c: &RadarChip, rc: &D2D_RECT_F, hovered: bool) {
    let th = p.theme;
    let (wash, line, fg) = match c.state {
        Some(RowState::Confirm) => (Some(th.confirm_bg), th.confirm, th.text_hi),
        Some(RowState::Unseen) => (Some(th.done_bg), th.done, th.text_hi),
        Some(RowState::Running) => (Some(th.running_wash), th.border_strong, th.text),
        _ => (None, th.border, th.muted),
    };
    let ground = if hovered { th.raised } else { th.bg };
    p.fill_round(rc, R_CTRL, ground);
    if let Some(wash) = wash {
        p.fill_round(rc, R_CTRL, wash);
    }
    let edge = inset(rc, HAIRLINE / 2.0);
    if c.grouped {
        p.stroke_dashed_round(&edge, R_CTRL, line, HAIRLINE, CHIP_DASH);
    } else {
        p.stroke_round(&edge, R_CTRL, line);
    }
    let fg = if hovered { th.text_hi } else { fg };
    let mid = (rc.top + rc.bottom) / 2.0;
    let mut left = rc.left + CHIP_PAD_X;
    let mut right = rc.right - CHIP_PAD_X;
    if let Some(state) = c.state {
        let gw = glyph_w(state);
        glyph(p, state, (left + gw / 2.0, mid), ground, 1.0);
        left += gw + CHIP_INNER;
        let count = c.count.to_string();
        let count_w = p.fonts.width(&count, &p.fonts.badge);
        p.put(&count, &p.fonts.badge, &rect(right - count_w, rc.top, right + TEXT_SLACK, rc.bottom), state_color(th, state));
        right -= count_w + CHIP_INNER;
    }
    p.put(&c.name, radar_chip_font(p, c), &rect(left, rc.top, right.max(left), rc.bottom), fg);
}

/// 画项目态势条：顶栏底色，下边一道深一些的细线，「项目态势」和各芯片（见 `radar_chip`）
fn radar(p: &P, r: &Radar, chips: &[RadarChip], w: f32, hover: Option<&Hit>) {
    let band = rect(0.0, r.top, w, r.top + r.h);
    p.fill(&band, p.theme.chrome);
    p.fill(&rect(0.0, band.bottom - HAIRLINE, w, band.bottom), p.theme.border_strong);
    p.put(radar_word(), &p.fonts.tool_bold, &r.label, p.theme.muted);
    for (i, rc) in &r.chips {
        let c = &chips[*i];
        radar_chip(p, c, rc, hover == Some(&Hit::Radar(c.id.clone())));
    }
}

/// 「IDE」页签下那一行右端「关掉空闲窗」上的字
fn close_idle_word() -> &'static str {
    tr("关掉空闲窗", "Close idle")
}

/// 「关掉空闲窗」的位置（有能关的才有）：那一行的右端，垂直居中；`top` 是那一行的上沿
fn close_idle_rect(p: &P, top: f32, w: f32, idle: usize) -> Option<D2D_RECT_F> {
    (idle > 0).then(|| {
        let bw = p.fonts.width(close_idle_word(), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
        let mid = top + IDE_STRIP_H / 2.0;
        rect(w - RADAR_PAD_X - bw, mid - ROW_BTN_H / 2.0, w - RADAR_PAD_X, mid + ROW_BTN_H / 2.0)
    })
}

/// 「IDE」页签下压在列表上面的一行：左边是开着几个编辑器窗口、点 × 是安全关闭，右边是「关掉空闲窗」（见 `close_idle_rect`）。`top` 是它的上沿
fn ide_strip(p: &P, scene: &Scene, top: f32, w: f32, hover: Option<&Hit>) {
    let band = rect(0.0, top, w, top + IDE_STRIP_H);
    p.fill(&band, p.theme.toolbar);
    p.fill(&rect(0.0, band.bottom - HAIRLINE, w, band.bottom), p.theme.border);
    let button = close_idle_rect(p, top, w, scene.idle);
    let n = scene.editors_open;
    let text = if is_en() { format!("{n} editor windows open · × closes one safely") } else { format!("已开 {n} 个编辑器窗口 · 点 × 安全关闭") };
    p.put(&text, &p.fonts.status, &rect(RADAR_PAD_X, top, button.map_or(w - RADAR_PAD_X, |b| b.left - ITEM_GAP), band.bottom - HAIRLINE), p.theme.muted);
    if let Some(rc) = button {
        mini_button(p, &rc, close_idle_word(), false, hover == Some(&Hit::CloseIdle), 1.0);
    }
}

/// 列表内容的总高：排好的各块 `placed`，有 `others` 个窗口的编辑器窗口块时接到这一块的下沿，再加下边距
pub fn content_height(placed: &[Placed], others: usize) -> f32 {
    let blocks_h = board::content_height(placed);
    if others == 0 { blocks_h } else { others_span(blocks_h, others).bottom() + LIST_PAD_BOTTOM }
}

/// 列表底部编辑器窗口块的上沿和高：在各块之后隔一道槽沟（没有块时在列表顶的内边距下），头栏加每个窗口一行；`blocks_h` 是各块排完的内容高（没有块时是 0），`n` 是窗口数
fn others_span(blocks_h: f32, n: usize) -> Span {
    let y = if blocks_h > 0.0 { blocks_h - LIST_PAD_BOTTOM + BLOCK_GAP } else { LIST_PAD };
    Span { y, h: HAIRLINE + OTHERS_HEAD_H + n as f32 * COMPACT_H }
}

/// 编辑器窗口块里第 `i` 个窗口那一行（含下边线，最后一行的就是块的下边框）；`span` 是整块
fn others_row(span: Span, i: usize, w: f32) -> D2D_RECT_F {
    let (x, bw) = card_span(w);
    let top = span.y + HAIRLINE + OTHERS_HEAD_H + i as f32 * COMPACT_H;
    rect(x + HAIRLINE, top, x + bw - HAIRLINE, top + COMPACT_H)
}

/// 编辑器窗口块里一行右端的编辑器控件（切到、关闭）
fn others_ctl(p: &P, win: &Win, rc: &D2D_RECT_F) -> EdCtl {
    ed_ctl(p, std::slice::from_ref(win), win.editor, rc.right - ROW_PAD_R, (rc.top + rc.bottom - HAIRLINE) / 2.0)
}

/// 列表底部的编辑器窗口块（内容坐标）：虚线边框；头栏是「其他编辑器窗口（未加入 Orca）」，Orca 断开时是「Orca 未运行 · 编辑器窗口」，右端是窗口数；
/// 每个窗口一行，文件夹名、「· 分支」，右端是编辑器控件，单击整行切到那个窗口；鼠标下的那一行抬亮
fn draw_others(p: &P, wins: &[Win], online: bool, span: Span, w: f32, hover: Option<&Hit>) {
    let (x, bw) = card_span(w);
    let outer = rect(x, span.y, x + bw, span.bottom());
    p.fill(&outer, p.theme.row);
    let head = rect(x + HAIRLINE, span.y + HAIRLINE, x + bw - HAIRLINE, span.y + HAIRLINE + OTHERS_HEAD_H);
    p.fill(&head, p.theme.proj_head);
    p.fill(&rect(head.left, head.bottom - HAIRLINE, head.right, head.bottom), p.theme.border);
    let title = if online { tr("其他编辑器窗口（未加入 Orca）", "Other editor windows (not in Orca)") } else { tr("Orca 未运行 · 编辑器窗口", "Orca is not running · Editor windows") };
    let count = if is_en() { wins.len().to_string() } else { format!("{} 窗", wins.len()) };
    let count_w = p.fonts.width(&count, &p.fonts.meta);
    let (l, r) = (head.left + HEAD_PAD_X, head.right - ROW_PAD_R);
    p.put(title, &p.fonts.info_bold, &rect(l, head.top, r - count_w - ITEM_GAP, head.bottom - HAIRLINE), p.theme.text_2);
    p.put(&count, &p.fonts.meta, &rect(r - count_w, head.top, r + TEXT_SLACK, head.bottom - HAIRLINE), p.theme.muted);
    for (i, win) in wins.iter().enumerate() {
        let rc = others_row(span, i, w);
        let hot = matches!(hover, Some(Hit::EdFocus(id, h) | Hit::EdClose(id, h)) if id.is_empty() && *h == win.hwnd);
        let full = rect(rc.left, rc.top, rc.right, rc.bottom - HAIRLINE);
        ground(p, RowState::Idle, hot, &full);
        p.fill(&rect(rc.left, full.bottom, rc.right, rc.bottom), p.theme.border_soft);
        let ctl = others_ctl(p, win, &rc);
        ed_draw(p, std::slice::from_ref(win), win.editor, &ctl, ("", hot, hover));
        let end = ctl.main.left - ITEM_GAP;
        let name_w = p.fonts.width(&win.name, &p.fonts.compact_title).min((end - l).max(0.0));
        p.put(&win.name, &p.fonts.compact_title, &rect(l, full.top, l + name_w, full.bottom), p.theme.text_2);
        if !win.branch.is_empty() {
            let from = l + name_w + ITEM_GAP;
            p.put(&format!("{DOT} {}", win.branch), &p.fonts.line2, &rect(from, full.top, end.max(from), full.bottom), p.theme.faint);
        }
    }
    p.stroke_dashed_round(&inset(&outer, HAIRLINE / 2.0), 0.0, p.theme.border_strong, HAIRLINE, CHIP_DASH);
}

/// 编辑器窗口块的可点区域（内容坐标）：每行的编辑器控件（「×」在前），再是整行（切到那个窗口）
fn others_hits(p: &P, wins: &[Win], span: Span, w: f32, out: &mut Vec<(D2D_RECT_F, Hit)>) {
    for (i, win) in wins.iter().enumerate() {
        let rc = others_row(span, i, w);
        ed_add("", std::slice::from_ref(win), &others_ctl(p, win, &rc), (rc.top, rc.bottom), out);
        out.push((rc, Hit::EdFocus(String::new(), win.hwnd)));
    }
}

/// 画整个窗口：四周的细边线、顶栏、筛选栏、项目态势条、可滚动的列表（槽底上顶层的项目块和分组）、底栏。先排出这一帧的可点区域，鼠标下的那一个就是这一帧的悬停，再照它画；
/// 返回可点区域、内容总高、这个悬停区域，以及要呼吸、旋转的位置。`scene` 是要画的块，连同过渡动画和拖动；
/// `scroll` 是滚动量（DIP，滚动动画中带小数），先收回到内容之内再取整到整个设备像素，画面、可点区域和要呼吸旋转的位置都按取整后的位置；
/// 列表里只画露在列表区里的块和组内项目块。`cursor` 是此刻鼠标在窗口里的位置（DIP，鼠标不在窗口里时为空），`size` 是窗口客户区的宽和高。
/// Orca 在线时，那些位置上的竖轨和圆环留给动效图层画；不在线时列表里没有悬停，竖轨和圆环静止地画出来，没有要呼吸、旋转的位置。
/// 拖动时没有悬停：插入处让出空隙并画插入线，聚合、放进分组的落点有提示，被拖的那一块变淡，影子跟着鼠标。画完丢掉这一帧没用到的排好的文字
pub fn draw(p: &P, scene: &Scene, online: bool, notice: Option<&str>, scroll: f32, cursor: Option<(f32, f32)>, size: (f32, f32)) -> Frame {
    if scene.page == Page::Usage {
        return gauge::page(p, scene, online, notice, scroll, cursor, size);
    }
    let (w, h) = size;
    let face = face(&scene.gauge);
    let slots = gauge::slots(p, &face, w);
    let drag = scene.drag;
    // 拖动时插入处让出空隙；过渡动画中每块在动画走到的位置
    let (gap, placed) = board::layout(scene.blocks, drag.and_then(|d| d.target.as_ref()), scene.tween);
    // 编辑器窗口块接在各块之后
    let others = (!scene.others.is_empty()).then(|| others_span(board::content_height(&placed), scene.others.len()));
    let content_h = content_height(&placed, scene.others.len());
    // 筛选栏排一次，画和可点区域共用。折到第二行的搜索框、项目态势条（和「IDE」页签下的那一行）压在列表区上面：它们多高，列表区就往下让多少
    let bar = toolbar_lay(p, scene.counts, scene.filter, w);
    let ide = scene.filter.scope == Scope::Ide;
    let radar_at = radar_layout(p, scene.radar, bar.bottom, w);
    let radar_h = radar_at.as_ref().map_or(0.0, |r| r.h);
    let strip_top = bar.bottom + radar_h;
    let list = list_area(h, strip_top + if ide { IDE_STRIP_H } else { 0.0 });
    // 画面停在整个设备像素上：滚动动画给出的小数位置会让文字每帧落在不同的亚像素上
    let scroll = shown_scroll(scroll, content_h, list, p.scale());
    let (top, bottom) = list;
    let views = lay_out(scene.blocks, &placed, w, drag.map(|d| &d.key), scroll);
    // 列表区露出的内容范围：只画、只算露在这里面的
    let area = (scroll, scroll + bottom - top);
    let shown = |at: &&At| {
        let (t, b) = at.extent();
        shows(t, b, area)
    };

    // 可点区域：顶栏的按钮、额度微条、底栏、筛选栏、滚动条的滑块，和露在筛选栏与底栏之间的头栏按钮、头栏、对话栏、各行（各带着它那一行的跳转目标）。按先后找，头栏上的按钮在头栏之前。
    // 后画的块盖在先画的上面（过渡动画中两块会叠在一起），列表的可点区域按画的反序排：点到的总是看得见的那一块。
    // 抽屉（详情、托管）开着时只有抽屉和它左边的暗罩；弹层（设置、「⋯」）开着时只有弹层、打开它的按钮和弹层以外（点了只关弹层）
    // 抽屉也各排一次，画和可点区域共用。窗口变宽、「⋯」收回成文字按钮时它的菜单不再画（main 随之当它关了）
    let more = (scene.pop == Some(Pop::More)).then(|| more_button(p, scene, w)).flatten();
    let sheet = scene.drawer.as_ref().map(|d| sheet(p, d, size));
    let manage = scene.manage.as_ref().map(|m| manage_sheet(p, m, size));
    let hits = if let (Some(d), Some(s)) = (&scene.drawer, &sheet) {
        drawer_hits(d, s, size)
    } else if let Some(s) = &manage {
        manage_hits(s, size)
    } else if scene.pop == Some(Pop::Settings) {
        popover_hits(w, h)
    } else if let Some(more) = &more {
        more_hits(more, w, h)
    } else {
        let mut local = Vec::new();
        for at in views.iter().rev().filter(shown) {
            match at {
                At::Card(c) => card_hits(p, c, area, scene.editor, &mut local),
                At::Group(g) => group_hits(p, g, area, scene.editor, &mut local),
            }
        }
        if let Some(span) = others.filter(|s| shows(s.y, s.bottom(), area)) {
            others_hits(p, scene.others, span, w, &mut local);
        }
        let mut hits = topbar_hits(p, scene, w);
        gauge::meter_hits(&slots, w, &mut hits);
        status_hits(p, scene, online, notice, bottom, w, &mut hits);
        toolbar_hits(&bar, scene.filter, &mut hits);
        if let Some(r) = &radar_at {
            hits.extend(r.chips.iter().map(|(i, rc)| (*rc, Hit::Radar(scene.radar[*i].id.clone()))));
        }
        if let Some(rc) = close_idle_rect(p, strip_top, w, scene.idle).filter(|_| ide) {
            hits.push((rc, Hit::CloseIdle));
        }
        if online && scene.blocks.is_empty() && scene.others.is_empty() && scene.filter.active() {
            hits.push((clear_filter_rect(p, w, top, bottom), Hit::ClearFilter));
        }
        // 滚动条的滑块排在列表之前：盖在行的右端上，按到的是滑块
        if let Some((thumb_top, len)) = thumb_span(content_h, scroll, list) {
            hits.push((rect(w - SCROLLBAR_GRAB, thumb_top, w, thumb_top + len), Hit::Scrollbar));
        }
        hits.extend(to_window(local, scroll, list));
        hits
    };
    let hover = if drag.is_some() {
        None
    } else if scene.thumb_held {
        Some(Hit::Scrollbar)
    } else {
        cursor.and_then(|(x, y)| hit_at(&hits, x, y)).cloned()
    };
    // 抽屉开着时它的按钮（如编辑器的「切到」）和列表里的同名，不能让列表里的跟着亮
    let list_hover = hover.as_ref().filter(|hit| (online || hit.works_offline()) && !hit.outside_list() && scene.drawer.is_none());
    // 动效图层叠在整个画面之上：弹层、抽屉开着时会盖住它们，这时也静止地画
    let animated = online && !scene.calm && scene.pop.is_none() && scene.drawer.is_none() && scene.manage.is_none();
    let look = Look {
        hover: list_hover,
        animated,
        calm: scene.calm,
        target: drag.and_then(|d| d.target.as_ref()),
        cursor: cursor.filter(|&(_, y)| online && drag.is_none() && y >= top && y < bottom).map(|(x, y)| (x, y - top + scroll)),
        area,
        flashes: scene.flashes,
        locate: scene.locate,
        editor: scene.editor,
    };
    let ghost = drag.and_then(|d| ghost_rect(&views, d.ghost_top));
    let spots = if animated { spots(&views, scroll, list, ghost.as_ref(), scene.flashes) } else { Vec::new() };

    // 铺上底色和列表区的槽底；列表裁在态势条和底栏之间，按滚动量整体上移
    unsafe {
        p.dc.Clear(Some(&p.theme.bg));
        p.fill(&rect(0.0, top, w, bottom), p.theme.trough);
        p.dc.PushAxisAlignedClip(&rect(0.0, top, w, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
        p.dc.SetTransform(&Matrix3x2::translation(0.0, top - scroll));
    }
    for at in views.iter().filter(shown) {
        match at {
            At::Card(c) => draw_card(p, c, &look),
            At::Group(g) => draw_group(p, g, &look),
        }
    }
    if let Some((y, in_group)) = gap.as_ref().and_then(|g| board::line_at(&placed, g)) {
        let (x, lw) = card_span(w);
        let (x, lw) = if in_group { member_span(x, lw) } else { (x, lw) };
        p.fill(&rect(x, y - INSERT_LINE / 2.0, x + lw, y + INSERT_LINE / 2.0), p.theme.accent);
    }
    if let Some(rc) = &ghost {
        let shift = scroll - top;
        draw_ghost(p, &views, &rect(rc.left, rc.top + shift, rc.right, rc.bottom + shift));
    }
    if let Some(Target::Merge(id)) = look.target
        && let Some(c) = views.iter().find_map(|at| match at {
            At::Card(c) if c.c.id == *id => Some(c),
            _ => None,
        })
    {
        merge_pill(p, &rect(c.x, c.y, c.x + c.w, c.y + c.h), &rect(c.x, c.clip.0, c.x + c.w, c.clip.1));
    }
    if let Some(span) = others.filter(|s| shows(s.y, s.bottom(), area)) {
        draw_others(p, scene.others, online, span, w, list_hover);
    }
    unsafe {
        p.dc.SetTransform(&Matrix3x2::identity());
    }
    // 列表里什么都没有：Orca 断开（又没有编辑器窗口）时一句「Orca 未运行」；筛选后什么都没有时一句说明，下面是「清除筛选」
    if scene.blocks.is_empty() && scene.others.is_empty() {
        if !online {
            p.put(tr("Orca 未运行", "Orca is not running"), &p.fonts.center, &rect(0.0, top, w, bottom), p.theme.muted);
        } else if scene.filter.active() {
            let mid = (top + bottom) / 2.0;
            p.put(tr("没有匹配的工作树", "No matching worktrees"), &p.fonts.center, &rect(0.0, mid - TITLE_H - LINE_GAP, w, mid - LINE_GAP), p.theme.muted);
            let rc = clear_filter_rect(p, w, top, bottom);
            mini_button(p, &rc, clear_filter_word(), false, hover.as_ref() == Some(&Hit::ClearFilter), 1.0);
        }
    }
    // 滚动条的滑块：鼠标移上去、按住拖时变宽变深
    if let Some((thumb_top, len)) = thumb_span(content_h, scroll, list) {
        let (bw, color) = if hover == Some(Hit::Scrollbar) { (SCROLLBAR_HOT_W, p.theme.muted) } else { (SCROLLBAR_W, p.theme.faint) };
        let left = w - SCROLLBAR_MARGIN - bw;
        p.fill_round(&rect(left, thumb_top, left + bw, thumb_top + len), bw / 2.0, color);
    }
    unsafe {
        p.dc.PopAxisAlignedClip();
    }

    // Orca 断开时「新建分组」点了没用，悬停也不亮
    let lit = hover.as_ref().filter(|hit| online || hit.works_offline());
    topbar(p, scene, w, lit);
    gauge::meter_bar(p, &face, &slots, scene.gauge.alert, w, lit);
    toolbar(p, &bar, w, scene.filter, lit);
    if let Some(r) = &radar_at {
        radar(p, r, scene.radar, w, lit);
    }
    if ide {
        ide_strip(p, scene, strip_top, w, lit);
    }
    statusbar(p, scene, online, notice, bottom, w, lit);
    if scene.pop == Some(Pop::Settings) {
        popover(p, scene, w, lit);
    }
    if let Some(more) = &more {
        more_menu(p, scene, more, lit);
    }
    if let (Some(d), Some(s)) = (&scene.drawer, &sheet) {
        drawer(p, d, s, size, lit);
    }
    if let (Some(m), Some(s)) = (&scene.manage, &manage) {
        manage_drawer(p, m, s, size, lit);
    }
    p.stroke_round(&rect(0.0, 0.0, w, h), 0.0, p.theme.win_border);
    gauge::ratio_strip(p, face.ratio, w);
    p.fonts.forget_unused();
    Frame { hits, content_h, hover, spots, list }
}

/// 画吸顶收起后的触发条：顶栏底色铺满，下沿一道深一些的细线，左端一小段强调色（认得出是 Deckline）；
/// 有待确认、运行中的工作树时，正中各一小段琥珀、湖青（静止的，不放动效）。`size` 是触发条的宽和高（DIP）
pub fn strip(p: &P, size: (f32, f32), confirm: bool, running: bool) {
    let (w, h) = size;
    unsafe {
        p.dc.Clear(Some(&p.theme.chrome));
    }
    let body = h - HAIRLINE;
    p.fill(&rect(0.0, body, w, h), p.theme.border_strong);
    p.fill(&rect(0.0, 0.0, STRIP_MARK, body), p.theme.accent);
    let tones: Vec<D2D1_COLOR_F> = [(confirm, p.theme.confirm), (running, p.theme.running)].into_iter().filter(|(on, _)| *on).map(|(_, c)| c).collect();
    let total = tones.len() as f32 * (STRIP_SEG + STRIP_SEG_GAP) - STRIP_SEG_GAP;
    let mut x = (w - total) / 2.0;
    for color in tones {
        p.fill(&rect(x, 0.0, x + STRIP_SEG, body), color);
        x += STRIP_SEG + STRIP_SEG_GAP;
    }
}

/// 「清除筛选」按钮上的字
fn clear_filter_word() -> &'static str {
    tr("清除筛选", "Clear filter")
}

/// 筛选后什么都没有时「清除筛选」的位置：列表区（上沿 `top`、下沿 `bottom`）正中那句说明的下面
fn clear_filter_rect(p: &P, w: f32, top: f32, bottom: f32) -> D2D_RECT_F {
    let mid = (top + bottom) / 2.0;
    let bw = p.fonts.width(clear_filter_word(), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    rect((w - bw) / 2.0, mid + LINE_GAP, (w + bw) / 2.0, mid + LINE_GAP + ROW_BTN_H)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Gfx;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    #[test]
    fn topbar_buttons_are_lock_settings_then_close_at_right_end() {
        let (settings, close) = button_rects(580.0);
        let lock = icon_left_of(&settings);
        assert_eq!(close.right, 580.0 - TOPBAR_PAD);
        assert_eq!(close.right - close.left, BTN_W);
        assert_eq!(settings.right, close.left - BTN_GAP);
        assert_eq!(settings.right - settings.left, BTN_W);
        assert_eq!((lock.right, lock.right - lock.left), (settings.left - BTN_GAP, BTN_W));
        assert_eq!((lock.top, lock.bottom), (settings.top, settings.bottom));
        // 垂直居中，高度等于按钮高
        assert_eq!(close.top, (TOPBAR_H - BTN_H) / 2.0);
        assert_eq!(close.bottom - close.top, BTN_H);
        assert_eq!((settings.top, settings.bottom), (close.top, close.bottom));
        // 命中测试：按钮内部算，右下边界不算
        assert!(inside(&close, close.left + 1.0, close.top + 1.0));
        assert!(!inside(&close, close.right, close.top + 1.0));
        assert!(!inside(&settings, close.left, close.top + 1.0));
    }

    /// 单击时只打开工作树 `worktree` 的那一行的去处
    fn open(worktree: &str) -> Jump {
        Jump::Open { worktree: worktree.into(), pane: None }
    }

    /// 一个空闲行，单击时打开工作树 `worktree`；其余字段无关
    fn row_of(worktree: &str) -> Row {
        Row::sample(worktree)
    }

    /// 第 `index` 张卡片，有 `rows` 行；第 i 行单击时打开工作树 `wt-<index>-<i>`
    fn card_of(index: usize, rows: usize) -> Card {
        Card::sample(&format!("p-{index}"), "demo-app", (0..rows).map(|i| row_of(&format!("wt-{index}-{i}"))).collect())
    }

    /// 一张卡片，各行依次是这些状态
    fn card_with(states: &[RowState]) -> Card {
        let mut c = card_of(0, states.len());
        for (r, &state) in c.rows.iter_mut().zip(states) {
            r.state = state;
        }
        c
    }

    /// 卡片各成一块，平铺
    fn blocks(cards: &[Card]) -> Vec<Block> {
        cards.iter().cloned().map(Block::Card).collect()
    }

    /// 画平铺的卡片：没有动画、没在拖动
    fn draw_cards(p: &P, cards: &[Card], online: bool, notice: Option<&str>, scroll: f32, cursor: Option<(f32, f32)>, size: (f32, f32)) -> Frame {
        draw(p, &Scene::still(&blocks(cards)), online, notice, scroll, cursor, size)
    }

    /// 平铺的卡片各自的上沿（内容坐标）
    fn card_tops(cards: &[Card]) -> Vec<f32> {
        board::place(&blocks(cards), None).iter().map(|p| p.span.y).collect()
    }

    /// 平铺的卡片的内容总高
    fn content_height(cards: &[Card]) -> f32 {
        board::content_height(&board::place(&blocks(cards), None))
    }

    /// 有 `rows` 个空闲行（压成一行）、展开着的项目块的高
    fn card_h(rows: usize) -> f32 {
        board::CARD_FOLDED_H + rows as f32 * COMPACT_H
    }

    /// 没有图形状态的通用对话栏，状态是 `state`；其余字段无关
    fn bar_in(state: RowState) -> Bar {
        Bar { state, agent: None, summary: String::new(), summary_weak: true, ago: String::new(), jump: None, busy: vec![] }
    }

    /// 没有态势条时的列表区
    fn list_of(win_h: f32) -> (f32, f32) {
        list_area(win_h, BAND_TOP + TOOLBAR_H)
    }

    /// 窗口宽 `win_w` 时顶层项目块里工作树行的左缘和宽（窗口坐标）：让出列表内边距、边框和缩进槽
    fn row_x(win_w: f32) -> (f32, f32) {
        let (x, w) = card_span(win_w);
        let (left, right) = child_span(x, w);
        (left, right - left)
    }

    /// 窗口高 `win_h`、滚动 0、没有态势条时，第一个项目块（没有展开的对话栏）第 0 行的上沿（窗口坐标）
    fn first_row_y(win_h: f32) -> f32 {
        body_top(list_of(win_h).0 + LIST_PAD)
    }

    /// 平铺的卡片滚到 `scroll` 时要呼吸、旋转的位置
    fn spots_of(cards: &[Card], scroll: f32, size: (f32, f32)) -> Vec<Spot> {
        let b = blocks(cards);
        let placed = board::place(&b, None);
        spots(&lay_out(&b, &placed, size.0, None, scroll), scroll, list_of(size.1), None, &[])
    }

    #[test]
    fn row_geom_shares_edges_between_head_and_rows() {
        // 较窄 420、默认 580，项目块两边让出列表的内边距
        for window in [420.0, 580.0] {
            let (x, w) = card_span(window);
            assert_eq!((x, w), (LIST_PAD, window - 2.0 * LIST_PAD));
            let head = row_geom(x, 100.0, w);
            let row = row_geom(x, 300.0, w);
            // 各行文字同一条左缘，代理标与时间同一条右缘，与纵坐标无关
            assert_eq!(head.left, row.left);
            assert_eq!(head.right, row.right);
            // 竖轨贴着行的左缘，图标位紧随其后，文字再空出图标位右边的空隙
            assert_eq!(row.rail.left, x);
            assert_eq!(row.rail.right - row.rail.left, RAIL_W);
            assert_eq!(row.left, row.rail.right + SLOT_W);
            // 右缘在行的右内边距之内；文字区够宽
            assert_eq!(row.right, x + w - ROW_PAD_R);
            assert!(row.right - row.left > 300.0, "文字区宽 {}", row.right - row.left);
            // 竖轨从行的上沿到下边线之上
            assert_eq!((row.rail.top, row.rail.bottom), (300.0, 300.0 + ROW_H - HAIRLINE));
            // 状态图形在图标位的正中，和主标题那一行垂直居中
            assert_eq!(row.glyph, (row.rail.right + SLOT_W / 2.0, 300.0 + ROW_PAD_T + TITLE_H / 2.0));
        }
    }

    #[test]
    fn card_and_content_heights_add_up() {
        assert_eq!(card_h(0), HAIRLINE + HEAD_H);
        assert_eq!(card_h(3), HAIRLINE + HEAD_H + 3.0 * COMPACT_H);
        // 子行缩进在边框和缩进槽之内；第 0 行紧接项目头，空闲、休眠的一行高，活跃的三行高
        let (x, y, w) = (8.0, 100.0, 538.0);
        let c = card_with(&[RowState::Idle, RowState::Running, RowState::Asleep]);
        let rects: Vec<D2D_RECT_F> = row_rects(&c, x, y, w).into_iter().map(|(_, rc)| rc).collect();
        let top = y + HAIRLINE + HEAD_H;
        assert_eq!((rects[0].left, rects[0].top, rects[0].right, rects[0].bottom), (x + HAIRLINE + CHILD_INDENT, top, x + w - HAIRLINE, top + COMPACT_H));
        assert_eq!((rects[1].top, rects[1].bottom), (rects[0].bottom, rects[0].bottom + ROW_H));
        assert_eq!((rects[2].top, rects[2].bottom), (rects[1].bottom, rects[1].bottom + COMPACT_H));
        assert_eq!(board::card_h(&c), HAIRLINE + HEAD_H + 2.0 * COMPACT_H + ROW_H);
        // 通用对话栏展开着（运行中）时第 0 行接在它下面；空闲时收进项目头，不占高
        let mut with_bar = c.clone();
        with_bar.bar = Some(bar_in(RowState::Running));
        assert_eq!(row_rects(&with_bar, x, y, w)[0].1.top, bar_rect(x, y, w).bottom);
        with_bar.bar = Some(bar_in(RowState::Idle));
        assert_eq!(row_rects(&with_bar, x, y, w)[0].1.top, top);
        // 顶层的块从列表的上内边距排起，块之间隔一道槽沟
        let three = [card_of(0, 1), card_of(1, 0), card_of(2, 2)];
        assert_eq!(card_tops(&three), [LIST_PAD, LIST_PAD + card_h(1) + BLOCK_GAP, LIST_PAD + card_h(1) + card_h(0) + 2.0 * BLOCK_GAP]);
        assert_eq!(content_height(&[]), 0.0);
        assert_eq!(content_height(&[card_of(0, 1)]), LIST_PAD + card_h(1) + LIST_PAD_BOTTOM);
        assert_eq!(content_height(&three), LIST_PAD + card_h(1) + card_h(0) + card_h(2) + 2.0 * BLOCK_GAP + LIST_PAD_BOTTOM);
    }

    #[test]
    fn scroll_is_clamped_inside_content() {
        let win_h = 800.0;
        let list = list_of(win_h);
        let view_h = win_h - BAND_TOP - TOOLBAR_H - STATUS_H;
        // 内容比列表区矮：不能滚
        assert_eq!(max_scroll(view_h - 10.0, list), 0.0);
        assert_eq!(clamp_scroll(50.0, view_h - 10.0, list), 0.0);
        // 内容高出 300：最多滚 300，两端夹住
        assert_eq!(max_scroll(view_h + 300.0, list), 300.0);
        assert_eq!(clamp_scroll(-20.0, view_h + 300.0, list), 0.0);
        assert_eq!(clamp_scroll(120.0, view_h + 300.0, list), 120.0);
        assert_eq!(clamp_scroll(999.0, view_h + 300.0, list), 300.0);
        // 窗口被拉高、内容变少后，之前的滚动量收回到范围内
        assert_eq!(clamp_scroll(300.0, view_h + 100.0, list), 100.0);
        // 窗口矮到放不下顶栏和底栏：不出现负数
        assert_eq!(max_scroll(500.0, list_of(50.0)), 500.0);
        // 项目态势条多高，列表区就矮多少
        assert_eq!(max_scroll(view_h + 300.0, list_area(win_h, BAND_TOP + TOOLBAR_H + 40.0)), 340.0);
    }

    #[test]
    fn locating_a_block_scrolls_only_as_far_as_needed_to_show_it_whole() {
        let list = list_of(800.0);
        let view_h = list.1 - list.0;
        let content = 3000.0;
        // 整块已经露着：不动
        assert_eq!(reveal_scroll(Span { y: 300.0, h: 100.0 }, 200.0, content, list), 200.0);
        // 在上面：上沿停在列表顶下一个内边距处
        assert_eq!(reveal_scroll(Span { y: 100.0, h: 100.0 }, 500.0, content, list), 100.0 - LIST_PAD);
        // 在下面：下沿刚好露出来，再留一个内边距
        assert_eq!(reveal_scroll(Span { y: 1000.0, h: 100.0 }, 0.0, content, list), 1100.0 + LIST_PAD - view_h);
        // 比列表区还高：上沿对齐
        assert_eq!(reveal_scroll(Span { y: 1000.0, h: view_h + 50.0 }, 0.0, content, list), 1000.0 - LIST_PAD);
        // 不超出内容两端
        assert_eq!(reveal_scroll(Span { y: 2960.0, h: 40.0 }, 0.0, content, list), content - view_h);
        assert_eq!(reveal_scroll(Span { y: 4.0, h: 40.0 }, 500.0, content, list), 0.0);
    }

    /// 从 `from` 滚向 `to`，一帧帧依次隔 `frames` 里的毫秒数（用完从头再来），走到 `total` 毫秒为止；返回每一帧之后的时刻和位置
    fn animate(from: f32, to: f32, frames: &[f32], total: f32) -> Vec<(f32, f32)> {
        let (mut t, mut pos, mut out) = (0.0, from, Vec::new());
        for &ms in frames.iter().cycle() {
            if t + ms > total + 1e-3 {
                break;
            }
            t += ms;
            pos = scroll_step(pos, to, ms);
            out.push((t, pos));
        }
        out
    }

    #[test]
    fn a_scroll_step_slows_down_as_it_nears_the_target_and_never_passes_it() {
        // 向下滚一格、向上滚一格，每帧是 60 Hz 显示器的一帧
        for (from, to) in [(0.0, WHEEL_STEP), (WHEEL_STEP, 0.0)] {
            let mut pos = vec![from];
            pos.extend(animate(from, to, &[1000.0 / 60.0], 300.0).iter().map(|&(_, p)| p));
            let landed = pos.iter().position(|&p| p == to).expect("走了 300 毫秒还没到");
            // 每一帧都朝目标走、不越过它；走的距离一帧比一帧短
            let moves: Vec<f32> = pos[..=landed].windows(2).map(|w| (w[1] - w[0]) * (to - from).signum()).collect();
            assert!(moves.iter().all(|&m| m > 0.0), "{from} → {to}：{moves:?}");
            let (last, before) = moves.split_last().unwrap();
            assert!(before.windows(2).all(|w| w[1] < w[0]), "{from} → {to}：{moves:?}");
            // 到位那一帧把不足半个 DIP 的余下一口气补上，跳的也不到 1 DIP
            assert!(*last < 1.0, "{from} → {to}：最后一帧跳了 {last}");
        }
    }

    #[test]
    fn one_wheel_notch_lands_on_the_target_in_about_0_12_seconds_and_stays_there() {
        // 144、99、60 Hz 显示器的一帧，和别的长短
        for ms in [1000.0 / 144.0, 8.0, 1000.0 / 99.0, 16.0, 1000.0 / 60.0, 33.0] {
            let path = animate(0.0, WHEEL_STEP, &[ms], 300.0);
            let landed = path.iter().find(|&&(_, p)| p == WHEEL_STEP).map(|&(t, _)| t);
            assert!(landed.is_some_and(|t| (100.0..=140.0).contains(&t)), "每帧 {ms} 毫秒：{landed:?} 毫秒到位");
            // 到位以后一直停在目标上
            assert!(path.iter().skip_while(|&&(_, p)| p != WHEEL_STEP).all(|&(_, p)| p == WHEEL_STEP));
        }
    }

    #[test]
    fn within_half_a_dip_of_the_target_the_step_is_the_target() {
        assert_eq!(scroll_step(39.7, 40.0, 1.0), 40.0);
        assert_eq!(scroll_step(100.3, 100.0, 1.0), 100.0);
        assert_eq!(scroll_step(40.0, 40.0, 16.0), 40.0);
        // 还差 1 DIP 时，过 1 毫秒只走一点
        let next = scroll_step(39.0, 40.0, 1.0);
        assert!(next > 39.0 && next < 40.0, "{next}");
    }

    #[test]
    fn short_and_long_frames_put_the_list_at_the_same_place_at_the_same_time() {
        // 连滚三格；帧有长有短（各种刷新率的显示器，窗口忙时还会错过一次刷新），同一时刻滚到的位置一样，走够时间后都正好在目标上
        let to = 3.0 * WHEEL_STEP;
        let at = |frames: &[f32], t: f32| animate(0.0, to, frames, t).last().map_or(0.0, |&(_, p)| p);
        let pacings: [&[f32]; 4] = [&[8.0], &[16.0], &[24.0], &[10.0, 22.0, 16.0]];
        for t in [48.0, 96.0, 144.0] {
            let one_frame = at(&[t], t);
            assert!(one_frame > 0.0 && one_frame < to, "{t} 毫秒时滚到 {one_frame}");
            for frames in pacings {
                assert!((at(frames, t) - one_frame).abs() < 1e-3, "帧间隔 {frames:?}，{t} 毫秒时：{} 和 {one_frame}", at(frames, t));
            }
        }
        for frames in pacings {
            assert_eq!(at(frames, 400.0), to, "帧间隔 {frames:?}");
        }
    }

    #[test]
    fn row_hits_stay_between_topbar_and_statusbar() {
        let win_h = 600.0;
        let list = list_of(win_h);
        let (top, bottom) = list;
        let cards = [card_of(0, 4), card_of(1, 4)];
        // 按内容坐标排出每一行的可点区域（和 draw 的排法相同）
        let mut local = Vec::new();
        for (c, y) in cards.iter().zip(card_tops(&cards)) {
            local.extend(row_rects(c, 0.0, y, 400.0).into_iter().map(|(r, rc)| (rc, Hit::Row(r.jump.clone()))));
        }
        let first_top = local[0].0.top;
        let total = local.len();
        let first_row = Hit::Row(open("wt-0-0"));
        for scroll in [0.0, 37.0, 258.0] {
            let hits = to_window(local.clone(), scroll, list);
            assert!(!hits.is_empty() && hits.len() <= total);
            for (rc, hit) in &hits {
                assert!(matches!(hit, Hit::Row(..)));
                assert!(rc.top >= top && rc.bottom <= bottom, "scroll {scroll}: {} {}", rc.top, rc.bottom);
                assert!(rc.bottom > rc.top);
            }
        }
        // 滚动 0：第一行在筛选栏之下、项目头之下，高度没被裁
        let first = &to_window(local.clone(), 0.0, list)[0];
        assert_eq!(first.1, first_row);
        assert_eq!((first.0.top, first.0.bottom), (top + first_top, top + first_top + COMPACT_H));
        // 滚到第一行刚好露出一半：只留下露出的那一半，被裁在列表区上沿
        let half = first_top + COMPACT_H / 2.0;
        let hits = to_window(local.clone(), half, list);
        assert_eq!(hits[0].1, first_row);
        assert_eq!(hits[0].0.top, top);
        assert_eq!(hits[0].0.bottom, top + COMPACT_H / 2.0);
        // 滚得更多：完全滚出去的行不再可点
        let gone = to_window(local, first_top + COMPACT_H, list);
        assert!(gone.iter().all(|(_, hit)| *hit != first_row));
    }

    /// 界面用的字体（测试里量文字宽度用）
    pub(super) fn test_fonts() -> Fonts {
        let dw: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        Fonts::new(&dw)
    }

    /// 在一块 `size` 大、不显示的透明位图上画一次（软件渲染设备，不开窗口，1 DIP 就是 1 像素）；`dark` 选暗色或亮色主题。
    /// 返回 `paint` 的结果和画出来的像素（每个像素 4 字节 BGRA 读成一个数，从上到下一行接一行）
    fn render<T>(size: (f32, f32), dark: bool, paint: impl FnOnce(&P) -> T) -> (T, Vec<u32>) {
        render_with(&test_fonts(), size, dark, 1.0, paint)
    }

    /// 同 `render`，但用给定的字体（连同它留着的排好的文字），按缩放 `scale` 画：`size` 是 DIP，位图是 `size` 乘缩放那么多像素
    pub(super) fn render_with<T>(fonts: &Fonts, size: (f32, f32), dark: bool, scale: f32, paint: impl FnOnce(&P) -> T) -> (T, Vec<u32>) {
        unsafe {
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            let gfx = Gfx::new(&d2d).unwrap();
            let theme = Theme::new(dark);
            let props = |options| D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                bitmapOptions: options,
                ..Default::default()
            };
            let (w, h) = ((size.0 * scale).round() as usize, (size.1 * scale).round() as usize);
            let pixel_size = D2D_SIZE_U { width: w as u32, height: h as u32 };
            let target = gfx.dc.CreateBitmap(pixel_size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET)).unwrap();
            gfx.dc.SetTarget(&target);
            gfx.dc.SetDpi(96.0 * scale, 96.0 * scale);
            gfx.dc.BeginDraw();
            gfx.dc.Clear(None);
            let p = P { dc: &gfx.dc, br: &gfx.brush, theme: &theme, fonts };
            let out = paint(&p);
            gfx.dc.EndDraw(None, None).expect("应能画完");
            // 画好的位图拷到一块能读的位图上，逐行读出像素
            let readable = gfx.dc.CreateBitmap(pixel_size, None, 0, &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)).unwrap();
            readable.CopyFromBitmap(None, &target, None).unwrap();
            let mapped = readable.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let mut pixels = Vec::with_capacity(w * h);
            for y in 0..h {
                let line = std::slice::from_raw_parts(mapped.bits.add(y * mapped.pitch as usize), w * 4);
                pixels.extend(line.as_chunks::<4>().0.iter().map(|&bgra| u32::from_le_bytes(bgra)));
            }
            readable.Unmap().unwrap();
            (out, pixels)
        }
    }

    /// 在暗色主题下画一帧，滚动量为 0，底栏带一条提示；`cursor` 是鼠标在窗口里的位置
    fn draw_offscreen(cards: &[Card], online: bool, cursor: Option<(f32, f32)>, size: (f32, f32)) -> (Frame, Vec<u32>) {
        render(size, true, |p| draw_cards(p, cards, online, Some("请在 Orca 里打开"), 0.0, cursor, size))
    }

    /// 宽 `w` 的像素图里 `(x, y)` 这个点所在像素的红、绿、蓝
    pub(super) fn rgb(pixels: &[u32], w: f32, (x, y): (f32, f32)) -> [i32; 3] {
        let v = pixels[y as usize * w as usize + x as usize];
        [(v >> 16) as i32 & 0xFF, (v >> 8) as i32 & 0xFF, v as i32 & 0xFF]
    }

    /// 颜色 `fg` 以不透明度 `alpha` 盖在不透明的 `bg` 上，得到的红、绿、蓝
    pub(super) fn over(fg: D2D1_COLOR_F, alpha: f32, bg: D2D1_COLOR_F) -> [i32; 3] {
        let a = alpha * fg.a;
        [(fg.r, bg.r), (fg.g, bg.g), (fg.b, bg.b)].map(|(f, b)| ((f * a + b * (1.0 - a)) * 255.0).round() as i32)
    }

    /// 两个颜色每个通道相差都不超过 `tolerance`
    pub(super) fn near(a: [i32; 3], b: [i32; 3], tolerance: i32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
    }

    /// 一帧里各行可点区域的中点（窗口坐标），按画出来的从上到下的次序
    fn row_centers(frame: &Frame) -> Vec<(f32, f32)> {
        drawn_rows(frame).iter().map(|(rc, _)| ((rc.left + rc.right) / 2.0, (rc.top + rc.bottom) / 2.0)).collect()
    }

    /// 一帧里各行的可点区域，按画出来的从上到下的次序（可点区域本身按画的反序排，见 `draw`）
    fn drawn_rows(frame: &Frame) -> Vec<(D2D_RECT_F, Hit)> {
        let mut rows: Vec<(D2D_RECT_F, Hit)> = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).cloned().collect();
        rows.sort_by(|a, b| a.0.top.total_cmp(&b.0.top));
        rows
    }

    #[test]
    fn while_two_blocks_overlap_mid_transition_a_click_goes_to_the_one_drawn_on_top() {
        let size = (580.0, 800.0);
        // 第二块（后画，在上面）正从第一块的位置滑走：动画开始的一刻两块完全重叠
        let b = blocks(&[card_of(1, 1), card_of(0, 1)]);
        let placed = board::place(&b, None);
        let from: HashMap<Key, Span> = [(Key::Project("p-0".into()), placed[0].span)].into();
        let frame = render(size, true, |p| draw(p, &Scene { blocks: &b, tween: Some((&from, 0.0)), drag: None, ..Scene::still(&b) }, true, None, 0.0, None, size)).0;
        let top = list_of(size.1).0;
        let (x, _) = card_span(size.0);
        let head_y = top + placed[0].span.y + HEAD_H / 2.0;
        let row_y = top + placed[0].span.y + HAIRLINE + HEAD_H + COMPACT_H / 2.0;
        assert_eq!(hit_at(&frame.hits, x + 300.0, head_y), Some(&Hit::Head(Key::Project("p-0".into()))));
        assert_eq!(hit_at(&frame.hits, x + 300.0, row_y), Some(&Hit::Row(Jump::Open { worktree: "wt-0-0".into(), pane: None })));
    }

    #[test]
    fn while_two_member_cards_overlap_mid_transition_a_click_goes_to_the_one_drawn_on_top() {
        let size = (580.0, 800.0);
        // 组内第二张（后画）正从第一张的位置滑走：动画开始的一刻两张完全重叠
        let g = GroupView { id: "g1".into(), name: "全部".into(), color: 0, folded: false, cards: vec![card_of(1, 1), card_of(0, 1)] };
        let b = [Block::Group(g)];
        let placed = board::place(&b, None);
        let first = placed[1].span;
        let from: HashMap<Key, Span> = [(Key::Project("p-0".into()), first)].into();
        let frame = render(size, true, |p| draw(p, &Scene { blocks: &b, tween: Some((&from, 0.0)), drag: None, ..Scene::still(&b) }, true, None, 0.0, None, size)).0;
        let top = list_of(size.1).0;
        let (x, _) = card_span(size.0);
        let row_y = top + first.y + HAIRLINE + HEAD_H + COMPACT_H / 2.0;
        assert_eq!(hit_at(&frame.hits, x + 300.0, row_y), Some(&Hit::Row(Jump::Open { worktree: "wt-0-0".into(), pane: None })));
    }

    #[test]
    fn an_open_group_draws_and_hits_only_the_member_cards_that_show_in_the_list() {
        let size = (580.0, 600.0);
        let cards: Vec<Card> = (0..8).map(|i| card_of(i, 2)).collect();
        let g = GroupView { id: "g1".into(), name: "全部".into(), color: 0, folded: false, cards: cards.clone() };
        let b = [Block::Group(g)];
        let frame = render(size, true, |p| draw(p, &Scene::still(&b), true, None, 0.0, None, size)).0;
        // 窗口只放得下前几张：露出来的卡片有项目头的可点区域，滚到下面去的没有
        let heads: Vec<String> = frame.hits.iter().filter_map(|(_, hit)| match hit {
            Hit::Head(Key::Project(id)) => Some(id.clone()),
            _ => None,
        }).collect();
        assert!(!heads.is_empty() && heads.len() < cards.len(), "露出来的项目头 {heads:?}");
        assert!(heads.contains(&"p-0".to_string()) && !heads.contains(&"p-7".to_string()), "露出来的项目头 {heads:?}");
    }

    #[test]
    fn while_dragging_onto_the_middle_of_a_card_the_merge_hint_shows_above_the_ghost() {
        let size = (580.0, 800.0);
        let cards = [card_of(0, 1), card_of(1, 1)];
        let b = blocks(&cards);
        let (x, lw) = card_span(size.0);
        let top = list_of(size.1).0 + card_tops(&cards)[1];
        let outer = rect(x, top, x + lw, top + card_h(1));
        // 拖着第一张，影子正好停在第二张的正中，松手就聚合
        let ghost_h = board::CARD_FOLDED_H;
        let drag = Dragging { key: Key::Project("p-0".into()), ghost_top: top + card_h(1) / 2.0 - ghost_h / 2.0, target: Some(Target::Merge("p-1".into())) };
        let (pill, pixels) = render(size, true, |p| {
            draw(p, &Scene { blocks: &b, tween: None, drag: Some(&drag), ..Scene::still(&b) }, true, None, 0.0, None, size);
            merge_pill_rect(p, &outer, &outer)
        });
        // 提示条的图标和字是强调色：画在影子之上才看得见
        let theme = Theme::new(true);
        let accent = over(theme.accent, 1.0, theme.surface);
        let area = (pill.top as i32..pill.bottom as i32).flat_map(|y| (pill.left as i32..pill.right as i32).map(move |x| (x as f32, y as f32)));
        let lit = area.filter(|&pt| near(rgb(&pixels, size.0, pt), accent, 30)).count();
        assert!(lit >= 20, "提示条上强调色的像素只有 {lit} 个");
    }

    #[test]
    fn the_row_drawn_highlighted_is_the_one_under_the_cursor_after_the_content_changes() {
        let size = (580.0, 800.0);
        // 鼠标停在第二行（wt-0-1）的中间
        let before = [card_of(0, 3)];
        let cursor = row_centers(&draw_offscreen(&before, true, None, size).0)[1];
        // 内容变了：鼠标下那一行的跳转目标变了（休眠行唤醒后改成切到终端），或者同一张卡片里它上方新增了一个工作树
        let woke = Jump::Focus { handle: "term_1".into(), worktree: "wt-0-1".into() };
        let mut retargeted = before.clone();
        retargeted[0].rows[1].jump = woke.clone();
        let mut inserted = before.clone();
        inserted[0].rows.insert(1, row_of("wt-new"));
        let pixel = |pixels: &[u32], (x, y): (f32, f32)| pixels[y as usize * size.0 as usize + x as usize];
        for (after, under) in [(retargeted, woke), (inserted, open("wt-new"))] {
            for online in [true, false] {
                let (frame, hovered) = draw_offscreen(&after, online, Some(cursor), size);
                let (_, plain) = draw_offscreen(&after, online, None, size);
                // 这一帧记下的悬停对象就是此刻鼠标下的那一行：鼠标接着在这一行里移动，不会再为悬停多画一帧
                assert_eq!(frame.hover, Some(Hit::Row(under.clone())), "在线 {online}");
                assert_eq!(hit_at(&frame.hits, cursor.0, cursor.1), frame.hover.as_ref(), "在线 {online}");
                // 画出来和鼠标不在窗口里时不一样的，只有鼠标下的第二行；Orca 不在线时行不高亮
                let lit: Vec<bool> = row_centers(&frame).into_iter().map(|c| pixel(&hovered, c) != pixel(&plain, c)).collect();
                let expected: Vec<bool> = (0..lit.len()).map(|k| online && k == 1).collect();
                assert_eq!(lit, expected, "{under:?}，在线 {online}");
            }
        }
    }

    #[test]
    fn each_drawn_row_is_clickable_with_its_own_target() {
        // 两张卡片：按画出来的从上到下的次序，每一行的可点区域带着它自己那一行的跳转目标
        let cards = [card_of(0, 2), card_of(1, 3)];
        for online in [true, false] {
            let (frame, _) = draw_offscreen(&cards, online, None, (580.0, 1200.0));
            let rows = drawn_rows(&frame);
            let expected: Vec<Hit> = cards.iter().flat_map(|c| &c.rows).map(|r| Hit::Row(r.jump.clone())).collect();
            assert_eq!(rows.iter().map(|(_, hit)| hit.clone()).collect::<Vec<_>>(), expected, "在线 {online}");
            assert!(rows.windows(2).all(|pair| pair[0].0.bottom <= pair[1].0.top), "行从上往下排、互不重叠");
            // 顶栏的三个按钮也在
            for button in [Hit::Lock, Hit::Settings, Hit::Close] {
                assert!(frame.hits.iter().any(|(_, hit)| *hit == button), "{button:?}");
            }
        }
    }

    #[test]
    fn a_row_with_an_editor_has_switch_and_close_ahead_of_the_row_and_one_without_opens_the_default_editor() {
        let w = |hwnd| Win { hwnd, editor: Editor::Cursor, name: "x".into(), path: None, branch: String::new(), active: hwnd == 7 };
        let mut cards = [card_of(0, 2)];
        cards[0].rows[0].editors = vec![w(7), w(8)];
        let others = [Win { name: "notes".into(), branch: "main".into(), ..w(9) }];
        let blocks = blocks(&cards);
        let scene = Scene { others: &others, editors_open: 3, ..Scene::still(&blocks) };
        let size = (580.0, 900.0);
        let (frame, _) = render(size, true, |p| draw(p, &scene, true, None, 0.0, None, size));
        let pos = |want: &Hit| frame.hits.iter().position(|(_, h)| h == want).unwrap_or_else(|| panic!("这一帧里没有 {want:?}"));
        let rc = |want: &Hit| frame.hits[pos(want)].0;
        // 开着编辑器的行：「×」和主体都在行之前，按的是最前面那个窗口
        let (row0, row1) = (Hit::Row(cards[0].rows[0].jump.clone()), Hit::Row(cards[0].rows[1].jump.clone()));
        assert!(pos(&Hit::EdClose("wt-0-0".into(), 7)) < pos(&row0));
        assert!(pos(&Hit::EdFocus("wt-0-0".into(), 7)) < pos(&row0));
        assert!(!frame.hits.iter().any(|(_, h)| *h == Hit::EdFocus("wt-0-0".into(), 8)));
        // 没开的行：弱图标用默认编辑器打开
        assert!(pos(&Hit::EdOpen("wt-0-1".into(), None)) < pos(&row1));
        // 底部块在项目块下面：每行的「×」在前，整行切到那个窗口
        let other = Hit::EdFocus(String::new(), 9);
        assert!(pos(&Hit::EdClose(String::new(), 9)) < pos(&other));
        assert!(rc(&other).top > rc(&row1).bottom);
        // 鼠标停在编辑器控件上，这一行算悬停（抬亮）
        assert_eq!(Hit::EdFocus("wt-0-0".into(), 7).row_id(), Some("wt-0-0"));
        assert_eq!(other.row_id(), None);
    }

    #[test]
    fn the_status_bar_shows_the_editor_window_count_before_the_memory_and_drops_it_at_zero() {
        let blocks: [Block; 0] = [];
        let shown = |editors_open, usage| usage_text(&Scene { editors_open, usage, ..Scene::still(&blocks) }, true);
        let both = shown(3, "10.4 MB");
        assert!(both.contains('3') && both.ends_with("10.4 MB") && both.len() > "10.4 MB".len());
        assert_eq!(shown(0, "10.4 MB"), "10.4 MB");
        assert_eq!(shown(0, ""), "");
    }

    #[test]
    fn on_the_narrowest_window_the_status_bar_drops_the_editor_count_before_it_runs_into_the_connection_word() {
        let fonts = test_fonts();
        let blocks: [Block; 0] = [];
        let scene = Scene { editors_open: 2, usage: "9.5 MB", hidden: 3, ..Scene::still(&blocks) };
        for en in [false, true] {
            crate::config::set_lang(Some(en));
            render_with(&fonts, (580.0, 40.0), true, 1.0, |p| {
                let word_right = STATUS_PAD_X + STATUS_DOT + STATUS_DOT_GAP + p.fonts.width(status_word(true), &p.fonts.status);
                for w in [300.0, 580.0] {
                    let (text, _, toggle) = status_right(p, &scene, true, 0.0, w);
                    let left = toggle.unwrap().0.left;
                    assert!(left >= word_right + ITEM_GAP, "英文 {en}，宽 {w}：「显示隐藏」左缘 {left} 压到了连接状态（右缘 {word_right}）");
                    // 宽的时候总窗数照常在
                    assert_eq!(text.contains('2'), w > 300.0, "英文 {en}，宽 {w}：{text}");
                }
            });
        }
        crate::config::set_lang(Some(false));
    }

    #[test]
    fn settings_button_shows_a_gear_and_while_its_popover_is_open_only_the_options_are_clickable() {
        let size = (580.0, 600.0);
        let (button, _) = button_rects(size.0);
        let (cx, cy) = center_of(&button);
        let k = GEAR_ICON / ICON_GRID;
        // 齿轮小圆圈上的一点，和圆圈中间空着的一点
        let (on_ring, in_gap) = ((cx, cy - GEAR_R * k), (cx - 0.5, cy - 0.5));
        let b = blocks(&[card_of(0, 2)]);
        let row_y = list_of(size.1).0 + HEAD_H + ROW_H / 2.0;
        for dark in [true, false] {
            let theme = Theme::new(dark);
            let surface = over(theme.chrome, 1.0, theme.chrome);
            let (frame, pixels) = render(size, dark, |p| draw(p, &Scene::still(&b), true, None, 0.0, None, size));
            assert!(frame.hits.iter().any(|(rc, hit)| *hit == Hit::Settings && *rc == button), "暗色 {dark}");
            // 齿轮中间空着：比圆圈上的像素更接近按钮底色（圆圈很小，中间的像素沾到一点抗锯齿）
            let distance = |a: [i32; 3], b: [i32; 3]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<i32>();
            let (ring, gap) = (rgb(&pixels, size.0, on_ring), rgb(&pixels, size.0, in_gap));
            assert!(!near(ring, surface, 20), "齿轮的圆圈，暗色 {dark}");
            assert!(distance(gap, surface) * 2 < distance(ring, surface), "齿轮中间是按钮底色，暗色 {dark}：{gap:?} {ring:?}");
            assert!(matches!(hit_at(&frame.hits, 300.0, row_y), Some(Hit::Row(_))));

            // 弹层开着：各项从上到下；设置按钮再点一下收起；别处（列表、筛选栏、关闭）都只是收起弹层
            let open = Scene { pop: Some(Pop::Settings), ..Scene::still(&b) };
            let (frame, pixels) = render(size, dark, |p| draw(p, &open, true, None, 0.0, None, size));
            let pop = popover_rect(size.0);
            for (i, o) in OPTS.into_iter().enumerate() {
                let (x, y) = center_of(&opt_rect(&pop, i));
                assert_eq!(hit_at(&frame.hits, x, y), Some(&Hit::Opt(o)));
            }
            assert_eq!(hit_at(&frame.hits, cx, cy), Some(&Hit::Settings));
            let (_, close) = button_rects(size.0);
            for (x, y) in [(40.0, row_y), (40.0, BAND_TOP + TOOLBAR_H / 2.0), center_of(&close)] {
                assert_eq!(hit_at(&frame.hits, x, y), Some(&Hit::Dismiss), "({x}, {y})");
            }
            // 弹层盖在列表上：它里面是弹层的底色，不是列表的底色
            let inside_pop = (pop.left + POP_PAD / 2.0, (pop.top + pop.bottom) / 2.0);
            assert!(near(rgb(&pixels, size.0, inside_pop), over(theme.popover, 1.0, theme.popover), 3), "暗色 {dark}：{:?}", rgb(&pixels, size.0, inside_pop));
        }
    }

    #[test]
    fn option_values_name_the_current_setting_and_language_stays_findable_in_both_languages() {
        let still = Scene::still(&[]);
        let calm = Scene { calm: true, ..Scene::still(&[]) };
        let set = Scene { auto_name: true, autostart: true, editor: Editor::Cursor, ..Scene::still(&[]) };
        assert_eq!(opt_words(Opt::Theme, &still, true), ("界面主题", "暗色"));
        assert_eq!(opt_words(Opt::Theme, &still, false).1, "亮色");
        assert_eq!(opt_words(Opt::Motion, &still, true), ("高亮模式", "柔和呼吸"));
        assert_eq!(opt_words(Opt::Motion, &calm, true).1, "静默省电");
        assert_eq!(opt_words(Opt::Lang, &still, true), ("语言/Language", "中文/Chinese"));
        assert_eq!(opt_words(Opt::AutoName, &still, true), ("自动取名", "关"));
        assert_eq!(opt_words(Opt::AutoName, &set, true).1, "开");
        assert_eq!(opt_words(Opt::Editor, &still, true), ("默认编辑器", "VS Code"));
        assert_eq!(opt_words(Opt::Editor, &set, true).1, "Cursor");
        assert_eq!(opt_words(Opt::Tz, &still, true), ("时间显示时区", "本机时间"));
        assert_eq!(opt_words(Opt::Alert, &still, true), ("额度提醒阈值", "80%"));
        assert_eq!(opt_words(Opt::Ping, &still, true), ("空闲自动打卡", "关"));
        assert_eq!(opt_words(Opt::AutoStart, &still, true), ("开机自启", "关"));
        crate::config::set_lang(Some(true));
        assert_eq!(opt_words(Opt::Lang, &still, true), ("语言/Language", "English"));
        assert_eq!(opt_words(Opt::Motion, &calm, true), ("Highlight", "Still"));
        assert_eq!(opt_words(Opt::AutoName, &set, true), ("Auto names", "On"));
        assert_eq!(opt_words(Opt::AutoStart, &set, true), ("Start at sign-in", "On"));
        crate::config::set_lang(Some(false));
    }

    #[test]
    fn with_a_paired_vps_the_idle_ping_option_says_the_vps_runs_it() {
        let dir = crate::config::TempDir(crate::config::temp_path());
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join(crate::waker::CONFIG), "{}").unwrap();
        let meter = crate::meter::Meter::off(dir.0.clone(), std::sync::mpsc::channel().0, 0, Default::default(), dir.0.clone());
        let still = Scene::still(&[]);
        let scene = Scene { gauge: Gauge { meter: &meter, ping: true, ..still.gauge }, ..Scene::still(&[]) };
        assert_eq!(opt_words(Opt::Ping, &scene, true).1, "由 VPS 接管");
    }

    #[test]
    fn a_narrow_compact_row_lets_the_title_run_under_the_detail_button_which_covers_it_when_it_shows() {
        // 窄的压成一行：「详情」不留位，长标题伸到编辑器控件左边；悬停时浮出的「详情」盖住底下的字；代理标只写首字母
        let w = 320.0;
        let marks = vec![(AgentKind::Claude, true), (AgentKind::Agy, false)];
        let long = Row { title: "a-very-long-worktree-title-that-runs-on-and-on".into(), branch: Some("feat/x".into()), marks, ago: "3m".into(), ..row_of("wt") };
        let short = Row { title: "a".into(), ..long.clone() };
        let paint = |r: &Row, hot: bool| {
            render((w, board::row_h(r)), true, |p| {
                let rc = rect(0.0, 0.0, w, board::row_h(r));
                compact_row(p, r, &rc, RowLook { hot, hover: None, animated: false, calm: true, flash: None, editor: Editor::Code });
                compact_right(p, r, Editor::Code, &rc, true).1
            })
        };
        let differ = |rc: &D2D_RECT_F, a: &[u32], b: &[u32]| {
            let xs = rc.left as i32..rc.right as i32;
            xs.flat_map(|x| (rc.top as i32..rc.bottom as i32).map(move |y| (x as f32, y as f32))).filter(|&at| !near(rgb(a, w, at), rgb(b, w, at), 2)).count()
        };
        let ((detail, long_cold), (_, short_cold)) = (paint(&long, false), paint(&short, false));
        assert!(differ(&detail, &long_cold, &short_cold) > 0, "不悬停时长标题该伸进「详情」的位置");
        let ((_, long_hot), (_, short_hot)) = (paint(&long, true), paint(&short, true));
        let through = differ(&detail, &long_hot, &short_hot);
        assert_eq!(through, 0, "悬停时「详情」那一块有 {through} 个像素透出了底下的标题");
        assert_eq!([AgentKind::Claude, AgentKind::Agy].map(|k| agent_label(&Theme::new(true), k, true).0), ["C", "A"]);
    }

    #[test]
    fn whether_the_toolbar_wraps_depends_only_on_the_width_and_language_not_on_the_counts_or_the_chosen_tab() {
        let fonts = test_fonts();
        // 计数从一位数变成两位数、选中别的（加粗更宽的）页签，搜索框都不该在两行之间跳
        let one = Counts { all: 9, confirm: 1, unseen: 1, running: 9, ide: 1 };
        let two = Counts { all: 99, confirm: 10, unseen: 10, running: 10, ide: 10 };
        let chosen = [Scope::All, Scope::State(RowState::Confirm), Scope::State(RowState::Running), Scope::Ide];
        for en in [false, true] {
            crate::config::set_lang(Some(en));
            render_with(&fonts, (600.0, 120.0), true, 1.0, |p| {
                for w in (300..=600).map(|w| w as f32) {
                    let lay = |counts, scope| {
                        let bar = toolbar_lay(p, counts, &Filter { scope, ..Filter::default() }, w);
                        (bar.bottom, bar.glyphs)
                    };
                    let first = lay(one, Scope::All);
                    for (counts, scope) in [one, two].into_iter().flat_map(|c| chosen.map(|s| (c, s))) {
                        assert_eq!(lay(counts, scope), first, "英文 {en}，宽 {w}，{counts:?}，选中 {scope:?}");
                    }
                }
            });
        }
        crate::config::set_lang(Some(false));
    }

    #[test]
    fn as_the_window_narrows_the_tabs_squeeze_then_the_search_box_wraps_then_the_state_tabs_keep_only_their_glyphs() {
        let fonts = test_fonts();
        let filter = Filter::default();
        let few = Counts { all: 16, confirm: 0, unseen: 0, running: 3, ide: 1 };
        let many = Counts { all: 124, confirm: 13, unseen: 12, running: 12, ide: 15 };
        for en in [false, true] {
            crate::config::set_lang(Some(en));
            for counts in [few, many] {
                for w in (300..=600).step_by(10).map(|w| w as f32) {
                    let (bar, _) = render_with(&fonts, (w, 120.0), true, 1.0, |p| toolbar_lay(p, counts, &filter, w));
                    let at = format!("英文 {en}，{counts:?}，宽 {w}");
                    let (.., last) = bar.tabs.last().unwrap();
                    let wrapped = bar.bottom > BAND_TOP + TOOLBAR_H;
                    assert!(last.right <= w - TOOLBAR_PAD_X + 1e-3, "{at}：IDE 页签右缘 {} 出了筛选栏", last.right);
                    assert!(bar.tabs.iter().all(|&(.., pad, _)| (TAB_PAD_MIN..=TAB_PAD_X).contains(&pad)), "{at}");
                    if wrapped {
                        assert_eq!((bar.search.left, bar.search.right, bar.search.top), (TOOLBAR_PAD_X, w - TOOLBAR_PAD_X, BAND_TOP + TOOLBAR_H), "{at}：折行的搜索框占满第二行");
                    } else {
                        assert!(!bar.glyphs && last.right + SEARCH_GAP <= bar.search.left + 1e-3 && bar.search.right - bar.search.left >= SEARCH_MIN_W - 1e-3, "{at}：一行时搜索框 {:?}", bar.search);
                    }
                }
                // 最窄 300：搜索框折到第二行，状态页签只留图形和数
                let (bar, _) = render_with(&fonts, (300.0, 120.0), true, 1.0, |p| toolbar_lay(p, counts, &filter, 300.0));
                assert!(bar.glyphs && bar.bottom == BAND_TOP + TOOLBAR_H + TOOLBAR_WRAP_H, "英文 {en}，{counts:?}");
                assert!(bar.tabs.iter().all(|(hit, word, ..)| word.is_empty() == matches!(hit, Hit::Tab(Scope::State(_)))));
            }
            // 默认 580 宽放得下：一行，页签照常的内边距，搜索框照常的宽
            let (bar, _) = render_with(&fonts, (580.0, 120.0), true, 1.0, |p| toolbar_lay(p, many, &filter, 580.0));
            assert!(bar.tabs.iter().all(|&(.., pad, _)| pad == TAB_PAD_X));
            assert_eq!((bar.search.right - bar.search.left, bar.bottom), (SEARCH_W, BAND_TOP + TOOLBAR_H));
        }
        crate::config::set_lang(Some(false));
    }

    #[test]
    fn subtitle_follows_the_app_name_only_when_it_fits_before_the_buttons() {
        let fonts = test_fonts();
        let theme = Theme::new(true);
        let name_end = TOPBAR_PAD + BRAND_MARK + BRAND_GAP + fonts.width(APP_NAME, &fonts.brand);
        // 应用名之后、「托管」按钮之前的一段：放得下时有副标题，放不下时只有顶栏的底色
        let word_w = |word: &str| 2.0 * SOFT_PAD_X + fonts.width(word, &fonts.soft);
        for (w, shown) in [(580.0, true), (260.0, false)] {
            let (_, pixels) = draw_offscreen(&[], true, None, (w, 300.0));
            let (settings, _) = button_rects(w);
            let manage_left = settings.left - BTN_GAP - word_w(new_group_word()) - BTN_GAP - word_w(manage_word());
            let surface = over(theme.chrome, 1.0, theme.chrome);
            let mut gap = (name_end as i32 + 1..manage_left as i32 - 1).flat_map(|x| (4..(TOPBAR_H - HAIRLINE) as i32 - 1).map(move |y| (x as f32, y as f32)));
            assert_eq!(gap.any(|pt| !near(rgb(&pixels, w, pt), surface, 8)), shown, "窗口宽 {w}");
        }
    }

    #[test]
    fn project_head_labels_confirm_done_and_running_only_when_present_and_always_the_worktrees() {
        let shown = |confirm: usize, unseen: usize, running: usize| {
            let c = Card { confirm, unseen, running, ..card_of(0, 1) };
            let (head, _) = render((580.0, 60.0), true, |p| project_head(p, &c, (0.0, 0.0, 560.0), false));
            head.tags.iter().map(|t| (t.state, t.count.clone())).collect::<Vec<_>>()
        };
        let tag = |state: RowState, n: &str| (Some(state), n.to_string());
        assert_eq!(shown(0, 0, 0), []);
        assert_eq!(shown(2, 0, 0), [tag(RowState::Confirm, "2")]);
        assert_eq!(shown(2, 1, 3), [tag(RowState::Confirm, "2"), tag(RowState::Unseen, "1"), tag(RowState::Running, "3")]);
        assert_eq!(shown(0, 1, 0), [tag(RowState::Unseen, "1")]);
        assert_eq!(shown(0, 0, 4), [tag(RowState::Running, "4")]);
        // 名字后面总有工作树数；「树」随界面语言变，只比数字
        let trees = |c: &Card| trees_word(c).split(' ').next().unwrap_or_default().to_string();
        assert_eq!(trees(&card_of(0, 3)), "3");
        assert_eq!(trees(&card_of(0, 0)), "0");
    }

    #[test]
    fn a_narrow_project_head_drops_the_least_urgent_tags_first_and_keeps_room_for_the_name() {
        let c = Card { confirm: 2, unseen: 1, running: 3, main_wt: Some("wt-main".into()), ..card_of(0, 1) };
        // 组内项目，项目头上还有「移出组」和「+ 快聊」；从宽到窄一路排
        let (heads, _) = render((580.0, 60.0), true, |p| {
            let name_full = p.fonts.width(&c.name, &p.fonts.proj_name);
            (120..=560).rev().step_by(4).map(|w| (w, project_head(p, &c, (0.0, 0.0, w as f32), true), name_full)).collect::<Vec<_>>()
        });
        let all = [Some(RowState::Confirm), Some(RowState::Unseen), Some(RowState::Running)];
        // 按钮占位的（宽的）、不占位的（窄的，见 `narrow`）各自从宽到窄一路丢
        let (mut kept, mut floated) = (Vec::new(), Vec::new());
        for (w, head, name_full) in &heads {
            let states: Vec<Option<RowState>> = head.tags.iter().map(|t| t.state).collect();
            // 丢的总是最不急的：留下的是待确认、完成、运行的前几个
            assert!(all.starts_with(&states), "宽 {w}：{states:?}");
            if let Some(first) = head.tags.first() {
                // 有标签时项目名至少留 `HEAD_NAME_MIN`，标签排在工作树数之后，压不到折叠箭头
                assert!(head.name.right - head.name.left >= name_full.min(HEAD_NAME_MIN) - 1e-3, "宽 {w}");
                assert!(first.rc.left >= head.meta.1 + head.meta.2, "宽 {w}");
                assert!(first.rc.left > head.chev.right, "宽 {w}");
            }
            if head.float { &mut floated } else { &mut kept }.push(states.len());
        }
        assert_eq!((kept.first(), floated.last()), (Some(&3), Some(&0)));
        for k in [&kept, &floated] {
            assert!(k.windows(2).all(|k| k[0] >= k[1]) && k.contains(&1) && k.contains(&2), "{k:?}");
        }
    }

    #[test]
    fn on_a_narrow_project_head_quick_chat_and_ungroup_leave_their_room_to_the_name() {
        let c = Card { main_wt: Some("wt-main".into()), name: "AuthenticatorInDiscord".into(), ..card_of(0, 1) };
        let ((narrow, wide, name_full), _) = render((580.0, 60.0), true, |p| {
            (project_head(p, &c, (0.0, 0.0, 270.0), true), project_head(p, &c, (0.0, 0.0, 560.0), true), p.fonts.width(&c.name, &p.fonts.proj_name))
        });
        // 宽的项目头：「+ 快聊」「移出组」占位，名字和数排在它们左边
        let wide_chat = wide.chat.expect("组内项目收起了通用对话栏");
        assert!(!wide.float && wide.meta.1 + wide.meta.2 <= wide_chat.left);
        // 窄的：两个按钮的可点区域照旧在右端，但不占位，名字整个放得下、数排过了「+ 快聊」的左缘
        let chat = narrow.chat.expect("窄的也有「+ 快聊」");
        assert!(narrow.float && narrow.tool.is_some());
        assert!((narrow.name.right - narrow.name.left - name_full).abs() < 1e-3, "名字宽 {}，整个要 {name_full}", narrow.name.right - narrow.name.left);
        assert!(narrow.meta.1 + narrow.meta.2 > chat.left);
    }

    #[test]
    fn on_a_narrow_hovered_project_head_the_floating_buttons_cover_what_lies_under_them() {
        // 同一个项目头，一个名字长到伸进按钮底下（数和标签也在那里），一个名字短：悬停时按钮那一段画出来要一模一样
        let long = Card { main_wt: Some("wt-main".into()), name: "AuthenticatorInDiscordBot".into(), running: 2, ..card_of(0, 1) };
        let short = Card { name: "A".into(), ..long.clone() };
        let size = (270.0, 40.0);
        let paint = |c: &Card| {
            render(size, true, |p| {
                let h = project_head(p, c, (0.0, 0.0, size.0), true);
                draw_project_head(p, c, &h, true, HeadLook { hot: true, hover: None });
                h
            })
        };
        let ((h, under), (_, bare)) = (paint(&long), paint(&short));
        let (chat, tool) = (h.chat.unwrap(), h.tool.unwrap());
        assert!(h.meta.1 > chat.left, "长名字后面的数要排到按钮底下才测得出");
        let strip = (chat.left as i32 - 2)..(tool.right as i32);
        let differ = strip.flat_map(|x| (0..h.bottom as i32).map(move |y| (x as f32, y as f32))).filter(|&at| !near(rgb(&under, size.0, at), rgb(&bare, size.0, at), 2)).count();
        assert_eq!(differ, 0, "按钮那一段有 {differ} 个像素透出了底下的名字、数或标签");
    }

    #[test]
    fn second_line_shows_the_branch_after_the_worktree_and_only_the_worktree_without_a_branch() {
        let fonts = test_fonts();
        let theme = Theme::new(true);
        let size = (580.0, 400.0);
        // 第二行只有活跃（完整三行）的行才有
        let mut c = card_with(&[RowState::Running, RowState::Running]);
        c.rows[0].dir = "demo".into();
        c.rows[0].branch = Some("demo".into());
        c.rows[1].dir = "demo".into();
        c.rows[1].branch = None;
        let (frame, pixels) = draw_offscreen(&[c], true, None, size);
        let tops: Vec<f32> = drawn_rows(&frame).iter().map(|(rc, _)| rc.top).collect();
        let left = row_x(size.0).0 + RAIL_W + SLOT_W;
        let dir_end = left + fonts.width("demo", &fonts.line2);
        // 第二行里一段横向范围中最亮的像素（三个通道相加）
        let brightest = |top: f32, from: f32, to: f32| {
            let line = top + ROW_PAD_T + TITLE_H + LINE_GAP;
            let mut most = 0;
            for x in from as i32..to as i32 {
                for y in line as i32..(line + LINE2_H) as i32 {
                    most = most.max(rgb(&pixels, size.0, (x as f32, y as f32)).iter().sum());
                }
            }
            most
        };
        let ground: i32 = over(theme.row, 1.0, theme.row).iter().sum();
        // 没有分支：工作树名之后什么都不画
        assert!((brightest(tops[1], dir_end + 1.0, 400.0) - ground).abs() <= 3);
        // 有分支：工作树名之后有分隔点、分支图形和分支名，和工作树名一样是次要色
        let (dir, branch) = (brightest(tops[0], left, dir_end), brightest(tops[0], dir_end + 1.0, 400.0));
        assert!(branch > ground + 30, "{branch} {ground}");
        assert!((branch - dir).abs() <= 30, "工作树名 {dir}，分支 {branch}");
    }

    /// 状态为 `state`、左上角在 `(x, y)`（窗口坐标）、宽 `w` 的一行该有的动效位置
    fn row_spots(state: RowState, x: f32, y: f32, w: f32) -> Vec<Spot> {
        let h = ROW_H - HAIRLINE;
        let full = |kind| Spot { kind, x, y, w, h };
        let rail = |kind| Spot { kind, x, y, w: RAIL_W, h };
        let (cx, cy) = row_geom(x, y, w).glyph;
        let glyph = |kind, side: f32| Spot { kind, x: cx - side / 2.0, y: cy - side / 2.0, w: side, h: side };
        match state {
            RowState::Confirm => vec![full(SpotKind::Glow(Tone::Confirm)), rail(SpotKind::Rail), glyph(SpotKind::Diamond, RING_ART), full(SpotKind::Frame(Tone::Confirm))],
            RowState::Unseen => vec![full(SpotKind::Glow(Tone::Done)), glyph(SpotKind::Halo, HALO_ART), full(SpotKind::Frame(Tone::Done))],
            RowState::Running => vec![rail(SpotKind::Flow(false)), glyph(SpotKind::Ring, RING_ART)],
            RowState::Idle | RowState::Asleep => vec![],
        }
    }

    /// 正在播的一个效果：工作树 `id` 的行、种类、开始以来的秒数
    fn flash(id: &str, kind: FlashKind, secs: f32) -> Flash {
        Flash { id: id.into(), bar: false, kind, secs }
    }

    #[test]
    fn while_a_new_confirm_diamond_pops_the_main_picture_draws_it_and_then_hands_it_to_the_motion_layer() {
        let size = (580.0, 400.0);
        let theme = Theme::new(true);
        let cards = [named_card(0, &[RowState::Confirm])];
        let b = blocks(&cards);
        let placed = board::place(&b, None);
        let views = lay_out(&b, &placed, size.0, None, 0.0);
        let diamonds = |secs: f32| spots(&views, 0.0, list_of(size.1), None, &[flash("wt-0-0", FlashKind::Confirm, secs)]).iter().filter(|s| s.kind == SpotKind::Diamond).count();
        // 轻弹期间菱形不放图层，轻弹完了交给图层
        assert_eq!(diamonds(0.1), 0);
        assert_eq!(diamonds(POP_SECS + 0.01), 1);
        // 主画面正好反过来：轻弹期间图形中心是菱形的颜色，之后只剩行的底色
        let (x, w) = row_x(size.0);
        let center = row_geom(x, first_row_y(size.1), w).glyph;
        let at = |secs: f32| {
            let fl = [flash("wt-0-0", FlashKind::Confirm, secs)];
            let scene = Scene { flashes: &fl, ..Scene::still(&b) };
            let (_, pixels) = render(size, true, |p| draw(p, &scene, true, None, 0.0, None, size));
            rgb(&pixels, size.0, center)
        };
        // 待确认的行：中性底上叠一层淡淡的待确认底
        let ground = over(theme.confirm_bg, 1.0, theme.row);
        let after = at(POP_SECS + 0.01);
        assert!(near(after, ground, 3), "{after:?} 应为 {ground:?}");
        assert!(!near(at(0.1), after, 20), "轻弹期间主画面没画菱形");
    }

    #[test]
    fn a_hidden_row_gets_no_motion_layers_and_is_drawn_still_and_faded_with_the_rest_of_the_row() {
        let size = (580.0, 400.0);
        let theme = Theme::new(true);
        let mut cards = [named_card(0, &[RowState::Confirm])];
        assert!(!spots_of(&cards, 0.0, size).is_empty());
        // 「显示隐藏」开着时露出来的隐藏行：没有图层，菱形由主画面画，和整行一起变淡
        cards[0].rows[0].hidden = true;
        assert!(spots_of(&cards, 0.0, size).is_empty());
        let (x, w) = row_x(size.0);
        let center = row_geom(x, first_row_y(size.1), w).glyph;
        let (_, pixels) = draw_offscreen(&cards, true, None, size);
        let (got, want) = (rgb(&pixels, size.0, center), over(theme.confirm, ASLEEP_ALPHA, theme.row));
        assert!(near(got, want, 6), "{got:?} 应为 {want:?}");
    }

    #[test]
    fn after_an_unseen_row_is_read_its_rail_and_frame_fade_out() {
        let size = (580.0, 400.0);
        let theme = Theme::new(true);
        // 已经看过了：行是空闲的，点过之后的淡出在播
        let cards = [named_card(0, &[RowState::Idle])];
        let b = blocks(&cards);
        // 空闲的行压成一行
        let rail = (row_x(size.0).0 + 1.0, first_row_y(size.1) + COMPACT_H / 2.0);
        let at = |fl: &[Flash]| {
            let scene = Scene { flashes: fl, ..Scene::still(&b) };
            let (_, pixels) = render(size, true, |p| draw(p, &scene, true, None, 0.0, None, size));
            rgb(&pixels, size.0, rail)
        };
        let distance = |a: [i32; 3], b: [i32; 3]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<i32>();
        let done = over(theme.done, 1.0, theme.done);
        let steps: Vec<i32> = [0.02, FADE_SECS * 0.5, FADE_SECS * 0.9].iter().map(|&secs| distance(at(&[flash("wt-0-0", FlashKind::Read, secs)]), done)).collect();
        // 竖轨上越来越不像完成未看的绿，淡完了和没有效果时一样
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
        let gone = at(&[]);
        assert!(distance(at(&[flash("wt-0-0", FlashKind::Read, FADE_SECS * 0.99)]), gone) < 12);
    }

    #[test]
    fn spots_mark_the_moving_parts_of_confirm_unseen_and_running_rows_that_show_in_the_list() {
        let size = (580.0, 600.0);
        let states = [RowState::Confirm, RowState::Running, RowState::Unseen, RowState::Idle, RowState::Asleep, RowState::Confirm];
        let cards = [card_with(&states)];
        // 第 i 行的上沿（窗口坐标，滚动 0）：项目头之下一行接一行，活跃的三行高，空闲、休眠的一行高
        let (x, w) = row_x(size.0);
        let row_top = |i: usize| first_row_y(size.1) + cards[0].rows[..i].iter().map(board::row_h).sum::<f32>();
        let all = |shift: f32, from: usize| states.iter().enumerate().skip(from).flat_map(|(i, &s)| row_spots(s, x, row_top(i) - shift, w)).collect::<Vec<_>>();
        // 待确认：内缘微光、竖轨、菱形、外框；运行中：竖轨光段、圆环；完成未看：内缘微光、微环、外框；空闲、休眠没有
        assert_eq!(spots_of(&cards, 0.0, size), all(0.0, 0));
        // 往下滚，项目头吸在列表顶：第一行的上沿正好贴着项目头下沿时都还在，位置跟着上移
        let list_top = list_of(size.1).0;
        let flush = LIST_PAD + HAIRLINE;
        let moved = spots_of(&cards, flush, size);
        assert_eq!(moved, all(flush, 0));
        assert_eq!(moved[0].y, list_top + HEAD_H);
        // 第一行被项目头盖住一截：它的不算了（图层会盖到项目头上），下面整行露着的照样有
        assert_eq!(spots_of(&cards, flush + ROW_H / 2.0, size), all(flush + ROW_H / 2.0, 1));
        // 窗口矮到最后一行落在底栏之下：不算
        let short = (580.0, row_top(5) + STATUS_H);
        assert_eq!(spots_of(&cards, 0.0, short).len(), all(0.0, 0).len() - row_spots(RowState::Confirm, x, 0.0, w).len());
    }

    #[test]
    fn while_orca_is_online_the_moving_parts_of_each_state_are_left_to_the_motion_layers() {
        let size = (580.0, 600.0);
        let cards = [card_with(&[RowState::Confirm, RowState::Running])];
        for online in [true, false] {
            let (frame, pixels) = draw_offscreen(&cards, online, None, size);
            assert_eq!(frame.spots, if online { spots_of(&cards, 0.0, size) } else { Vec::new() }, "在线 {online}");
            let rows: Vec<D2D_RECT_F> = drawn_rows(&frame).into_iter().map(|(rc, _)| rc).collect();
            let at = |pt| rgb(&pixels, size.0, pt);
            // 待确认行：外框和内缘微光左右对称、照样画在主画面上；竖轨上的像素和行右缘对称位置的一样，就是没画竖轨
            let (row, k) = (rows[0], RAIL_W - 1.0);
            let mid = row.top + ROW_H / 2.0;
            let (left, right) = (at((row.left + k, mid)), at((row.right - 1.0 - k, mid)));
            assert_eq!(near(left, right, 2), online, "竖轨，在线 {online}：{left:?} {right:?}");
            // 运行中行：圆环顶上（亮色那段）的像素和图标位里圆环外的一样，就是没画圆环
            let (cx, cy) = (rows[1].left + RAIL_W + SLOT_W / 2.0, rows[1].top + ROW_PAD_T + TITLE_H / 2.0);
            let top = (cx, cy - (GLYPH_RING - GLYPH_RING_STROKE) / 2.0);
            assert_eq!(at(top) == at((cx - SLOT_W / 2.0 + 4.0, cy)), online, "圆环，在线 {online}");
        }
    }

    #[test]
    fn ring_art_is_a_faint_circle_with_a_bright_top_quarter_and_the_rail_art_is_solid_confirm_color() {
        let theme = Theme::new(true);
        let clear = D2D1_COLOR_F::default();
        let (_, ring) = render((RING_ART, RING_ART), true, |p| ring_art(p, 0.0, 0.0));
        let (mid, reach) = (RING_ART / 2.0, (GLYPH_RING - GLYPH_RING_STROKE) / 2.0);
        // 透明底上画的：读出的是预乘过不透明度的颜色。线宽 1.5，取到的像素有一小角落在线外，留出抗锯齿的余量
        let at = |dx: f32, dy: f32| rgb(&ring, RING_ART, (mid + dx, mid + dy));
        assert!(near(at(0.0, -reach), over(theme.running, 1.0, clear), 12), "顶上是亮色");
        for (dx, dy) in [(0.0, reach), (-reach, 0.0), (reach, 0.0)] {
            assert!(near(at(dx, dy), over(theme.running, RING_BASE_ALPHA, clear), 4), "其余是淡色 ({dx}, {dy})");
        }
        let (_, rail) = render((RAIL_W, ROW_H), true, |p| art(p, Art::Rail));
        let confirm = over(theme.confirm, 1.0, theme.confirm);
        assert!((0..ROW_H as i32).all(|y| (0..RAIL_W as i32).all(|x| rgb(&rail, RAIL_W, (x as f32, y as f32)) == confirm)));
    }

    #[test]
    fn the_scrollbar_thumb_and_the_scroll_map_onto_each_other_and_dragging_past_the_ends_stops_there() {
        let win_h = 600.0;
        let (top, bottom) = list_of(win_h);
        let view_h = bottom - top;
        // 内容放得下：没有滚动条，拖也不滚
        assert_eq!(thumb_span(view_h, 0.0, list_of(win_h)), None);
        assert_eq!(thumb_scroll(view_h, top + 50.0, list_of(win_h)), 0.0);
        // 内容是列表区的 4 倍：滑块长四分之一，滚到顶时贴着列表区上沿，滚到底时贴着下沿
        let content = 4.0 * view_h;
        let most = max_scroll(content, list_of(win_h));
        assert_eq!(thumb_span(content, 0.0, list_of(win_h)), Some((top, view_h / 4.0)));
        let (end, len) = thumb_span(content, most, list_of(win_h)).unwrap();
        assert!((end + len - bottom).abs() < 1e-3);
        // 滑块拖到哪，列表就滚到让滑块正好画在那里的位置
        for scroll in [0.0, 37.0, most / 2.0, most] {
            let (at, _) = thumb_span(content, scroll, list_of(win_h)).unwrap();
            assert!((thumb_scroll(content, at, list_of(win_h)) - scroll).abs() < 1e-3, "滚动量 {scroll}");
        }
        // 拖过两头：停在顶、底
        assert_eq!(thumb_scroll(content, top - 200.0, list_of(win_h)), 0.0);
        assert_eq!(thumb_scroll(content, bottom + 200.0, list_of(win_h)), most);
        // 内容很长：滑块不短于最短长度，照样拖得到底
        let long = 100.0 * view_h;
        assert_eq!(thumb_span(long, 0.0, list_of(win_h)).map(|(_, len)| len), Some(SCROLLBAR_MIN));
        assert_eq!(thumb_scroll(long, bottom - SCROLLBAR_MIN, list_of(win_h)), max_scroll(long, list_of(win_h)));
    }

    #[test]
    fn while_the_list_can_scroll_its_thumb_is_grabbed_ahead_of_the_rows_and_widens_under_the_cursor() {
        let size = (580.0, 400.0);
        let theme = Theme::new(true);
        let cards: Vec<Card> = (0..4).map(|i| named_card(i, &[RowState::Idle, RowState::Idle])).collect();
        let (frame, rest) = draw_offscreen(&cards, true, None, size);
        let (thumb_top, len) = thumb_span(content_height(&cards), 0.0, list_of(size.1)).expect("内容比列表区高");
        let grab = rect(size.0 - SCROLLBAR_GRAB, thumb_top, size.0, thumb_top + len);
        assert!(frame.hits.iter().any(|(rc, hit)| *hit == Hit::Scrollbar && *rc == grab));
        // 滑块压在行的右端上：按到的是滑块；滑块下面同一竖线上不是
        let (x, y) = (size.0 - 4.0, thumb_top + len / 2.0);
        assert_eq!(hit_at(&frame.hits, x, y), Some(&Hit::Scrollbar));
        assert_ne!(hit_at(&frame.hits, x, thumb_top + len + 5.0), Some(&Hit::Scrollbar));
        // 平时是窄窄一道淡色；鼠标移上去变宽、变深：宽出来的那一截是次要色
        let widened = (size.0 - SCROLLBAR_MARGIN - SCROLLBAR_HOT_W + 1.0, y);
        let muted = over(theme.muted, 1.0, theme.muted);
        let (_, hot) = draw_offscreen(&cards, true, Some((x, y)), size);
        assert!(near(rgb(&hot, size.0, widened), muted, 3), "{:?}", rgb(&hot, size.0, widened));
        assert!(!near(rgb(&rest, size.0, widened), muted, 20));
        // 内容放得下：没有滑块可按
        let (frame, _) = draw_offscreen(&[card_of(0, 1)], true, None, size);
        assert!(frame.hits.iter().all(|(_, hit)| *hit != Hit::Scrollbar));
    }

    #[test]
    fn asleep_rows_fade_to_64_percent_and_to_94_percent_under_the_cursor() {
        let size = (580.0, 400.0);
        let theme = Theme::new(true);
        let cards = [card_with(&[RowState::Asleep])];
        let (frame, _) = draw_offscreen(&cards, true, None, size);
        let (row, _) = frame.hits.iter().find(|(_, hit)| matches!(hit, Hit::Row(..))).unwrap();
        let (cx, cy) = (row.left + RAIL_W + SLOT_W / 2.0, row.top + ROW_PAD_T + TITLE_H / 2.0);
        // 半月左下方实心的一点（整个像素都在半月里）
        let probe = (cx - 3.0, cy + 1.0);
        for (cursor, alpha) in [(None, ASLEEP_ALPHA), (Some((cx + 200.0, cy)), ASLEEP_HOVER_ALPHA)] {
            let (_, pixels) = draw_offscreen(&cards, true, cursor, size);
            let (got, want) = (rgb(&pixels, size.0, probe), over(theme.sleep, alpha, theme.row));
            assert!(near(got, want, 2), "不透明度 {alpha}：{got:?} 应为 {want:?}");
        }
    }

    /// 第 `index` 张卡片，项目名 `card-<index>`，各行依次是这些状态；第 k 行单击时打开工作树 `wt-<index>-<k>`，主标题是 `title-<index>-<k>`
    fn named_card(index: usize, states: &[RowState]) -> Card {
        let mut c = card_with(states);
        c.id = format!("p-{index}");
        c.name = format!("card-{index}");
        for (k, r) in c.rows.iter_mut().enumerate() {
            r.id = format!("wt-{index}-{k}");
            r.jump = open(&r.id);
            r.title = format!("title-{index}-{k}");
        }
        c
    }

    /// 字体里留着的排好的文字之中，有没有这一段
    fn laid_out(fonts: &Fonts, text: &str) -> bool {
        fonts.laid.borrow().contains_key(text)
    }

    /// 字体里留着的每一段排好的文字（文字、格式、框的宽高）和排好的结果的地址
    fn laid_set(fonts: &Fonts) -> Vec<(String, usize, u32, u32, usize)> {
        let laid = fonts.laid.borrow();
        let mut all: Vec<_> = laid.iter().flat_map(|(text, v)| v.iter().map(move |l| (text.clone(), l.fmt, l.w.to_bits(), l.h.to_bits(), l.layout.as_raw() as usize))).collect();
        all.sort();
        all
    }

    #[test]
    fn a_text_is_laid_out_once_and_later_frames_reuse_it() {
        let fonts = test_fonts();
        let size = (580.0, 600.0);
        let cards = [named_card(0, &[RowState::Confirm, RowState::Asleep]), named_card(1, &[RowState::Running])];
        // 第一帧排好了画到的文字；内容、宽度、主题、缩放都没变的下一帧（悬停换到同样没有确认按钮的另一行也一样）用的是同一批，没有新排的
        let tops = card_tops(&cards);
        let top = body_top(list_of(size.1).0);
        let (asleep, running) = (top + tops[0] + ROW_H + COMPACT_H * 0.5, top + tops[1] + ROW_H * 0.5);
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &cards, true, None, 0.0, Some((300.0, asleep)), size));
        let first = laid_set(&fonts);
        assert!(laid_out(&fonts, "card-0") && laid_out(&fonts, "title-1-0") && laid_out(&fonts, detail_word()), "画到的项目名、主标题和悬停行的详情按钮排好了");
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &cards, true, None, 0.0, Some((300.0, running)), size));
        assert_eq!(laid_set(&fonts), first);
    }

    #[test]
    fn only_the_texts_of_the_last_frame_are_kept() {
        let fonts = test_fonts();
        let size = (580.0, 600.0);
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &[named_card(0, &[RowState::Idle])], true, None, 0.0, None, size));
        assert!(laid_out(&fonts, "card-0"));
        // 内容整份换掉：上一帧才有的文字不再留着，这一帧的都在
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &[named_card(1, &[RowState::Idle])], true, None, 0.0, None, size));
        assert!(!laid_out(&fonts, "card-0") && !laid_out(&fonts, "title-0-0"));
        assert!(laid_out(&fonts, "card-1") && laid_out(&fonts, "title-1-0"));
    }

    #[test]
    fn after_the_content_width_theme_or_scale_changes_a_frame_looks_the_same_as_with_nothing_laid_out_before() {
        let before = [named_card(0, &[RowState::Confirm, RowState::Unseen, RowState::Asleep]), named_card(1, &[RowState::Running, RowState::Idle])];
        // 内容变了：主标题、相对时间、摘要、一行的状态变了，还多了一行
        let mut after = before.clone();
        after[0].rows[0].title = "改过的主标题，比原来长得多，长到在窄窗口里要截断成省略号".into();
        after[0].rows[1].ago = "5m".into();
        after[0].rows[2].state = RowState::Idle;
        after[1].rows[0].summary = "新的对话摘要".into();
        after[1].rows[0].summary_weak = false;
        after[1].rows.push(row_of("wt-new"));
        // 每种变化：变化前的样子（内容、窗口宽高、是否暗色、缩放）和变化后的样子
        type Look<'a> = (&'a [Card], (f32, f32), bool, f32);
        let cases: [(Look, Look); 4] = [
            ((&before, (580.0, 600.0), true, 1.0), (&after, (580.0, 600.0), true, 1.0)),
            ((&after, (580.0, 600.0), true, 1.0), (&after, (420.0, 600.0), true, 1.0)),
            ((&after, (580.0, 600.0), true, 1.0), (&after, (580.0, 600.0), false, 1.0)),
            ((&after, (580.0, 600.0), true, 1.0), (&after, (580.0, 600.0), true, 1.5)),
        ];
        let hint = Some("请在 Orca 里打开");
        for (k, ((cards0, size0, dark0, scale0), (cards1, size1, dark1, scale1))) in cases.into_iter().enumerate() {
            let fonts = test_fonts();
            render_with(&fonts, size0, dark0, scale0, |p| draw_cards(p, cards0, true, hint, 0.0, None, size0));
            let (frame, kept) = render_with(&fonts, size1, dark1, scale1, |p| draw_cards(p, cards1, true, hint, 0.0, None, size1));
            let (fresh_frame, fresh) = render_with(&test_fonts(), size1, dark1, scale1, |p| draw_cards(p, cards1, true, hint, 0.0, None, size1));
            assert_eq!(frame.hits, fresh_frame.hits, "第 {k} 种变化");
            assert!(kept == fresh, "第 {k} 种变化：画出来和没有排过任何文字时不一样");
        }
    }

    #[test]
    fn cards_outside_the_list_area_are_not_drawn() {
        let fonts = test_fonts();
        let size = (580.0, 600.0);
        let cards: Vec<Card> = (0..8).map(|i| named_card(i, &[RowState::Idle, RowState::Idle])).collect();
        let bottom = max_scroll(content_height(&cards), list_of(size.1));
        // 每个项目块高 103（边框 1 + 项目头 38 + 两行空闲 64），块间隔 10，列表区高 474：滚动 0 时露出前五块，滚到底（448）时露出后五块
        assert_eq!((card_h(2), list_h(list_of(size.1)), bottom), (103.0, 474.0, 448.0));
        let shown = |fonts: &Fonts| (0..8).filter(|i| laid_out(fonts, &format!("card-{i}"))).collect::<Vec<_>>();
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &cards, true, None, 0.0, None, size));
        assert_eq!(shown(&fonts), [0, 1, 2, 3, 4]);
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &cards, true, None, bottom, None, size));
        assert_eq!(shown(&fonts), [3, 4, 5, 6, 7]);
    }

    /// 在暗色主题下、Orca 在线、鼠标不在窗口里时，按滚动量 `scroll` 画一帧
    fn draw_at(cards: &[Card], scroll: f32, size: (f32, f32)) -> (Frame, Vec<u32>) {
        render(size, true, |p| draw_cards(p, cards, true, None, scroll, None, size))
    }

    #[test]
    fn cards_cut_by_the_list_edges_are_drawn_and_their_visible_rows_stay_clickable_and_animated() {
        let size = (580.0, 600.0);
        let theme = Theme::new(true);
        let cards: Vec<Card> = (0..8).map(|i| named_card(i, &[RowState::Confirm, RowState::Running])).collect();
        let tops = card_tops(&cards);
        let (top, bottom) = list_of(size.1);
        let (card_x, card_w) = card_span(size.0);
        // 第 2 个项目块的上沿滚出列表顶：项目头吸在列表顶，第一行被它盖住一半；下面有一行被底栏切开
        let scroll = tops[1] + HAIRLINE + ROW_H / 2.0;
        let (frame, pixels) = draw_at(&cards, scroll, size);
        // 可点区域：每一行按滚动量上移，裁在列表区里（吸顶的项目头盖住的那截也裁掉），完全看不到的不算；各带自己那一行的跳转目标
        let mut expected = Vec::new();
        for (k, (c, &y)) in cards.iter().zip(&tops).enumerate() {
            let shown_top = if k == 1 { top + HEAD_H } else { top };
            for (r, rc) in row_rects(c, card_x, y + top - scroll, card_w) {
                if rc.bottom > shown_top && rc.top < bottom {
                    expected.push((rect(rc.left, rc.top.max(shown_top), rc.right, rc.bottom.min(bottom)), Hit::Row(r.jump.clone())));
                }
            }
        }
        let rows = drawn_rows(&frame);
        assert_eq!(rows, expected);
        assert_eq!((rows[0].0.top, rows[0].0.bottom, &rows[0].1), (top + HEAD_H, top + HEAD_H + ROW_H / 2.0, &Hit::Row(open("wt-1-0"))));
        assert_eq!(rows.last().map(|(rc, _)| rc.bottom), Some(bottom));
        // 吸顶的项目头在列表顶，可以按住拖、折叠
        let head = frame.hits.iter().find(|(_, hit)| *hit == Hit::Head(Key::Project("p-1".into()))).map(|(rc, _)| *rc);
        assert_eq!(head.map(|rc| (rc.top, rc.bottom)), Some((top, top + HEAD_H)));
        // 被项目头盖住一截的那一行没有动效（图层会盖到项目头上），由主画面静止地画；它下面整行露着的照样有
        let first_row_y = tops[1] + HAIRLINE + HEAD_H + top - scroll;
        assert!(!frame.spots.iter().any(|s| s.y < first_row_y + ROW_H), "{:?}", frame.spots.first());
        let (_, second) = row_rects(&cards[1], card_x, tops[1] + top - scroll, card_w)[1];
        let want = row_spots(RowState::Running, second.left, second.top, second.right - second.left);
        assert_eq!(frame.spots[..2], want[..]);
        // 吸顶的项目头画在列表顶；底栏上面被切开的项目块也画了（是子行的底色，不是槽底）
        let head_color = over(theme.proj_head, 1.0, theme.proj_head);
        assert!(near(rgb(&pixels, size.0, (400.0, top + 2.0)), head_color, 6), "{:?}", rgb(&pixels, size.0, (400.0, top + 2.0)));
        let below = rows.last().unwrap().0;
        assert!(!near(rgb(&pixels, size.0, (300.0, bottom - 2.0)), over(theme.trough, 1.0, theme.trough), 2));
        assert!(below.bottom == bottom);
    }

    #[test]
    fn the_list_is_drawn_at_whole_device_pixels_and_clicks_and_motion_follow_what_is_drawn() {
        // 取整到整个设备像素：离原值不到半个像素
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for v in [0.0, 0.3, 10.4, 10.6, 37.5, 123.456, 1999.9] {
                let px = snap_to_pixel(v, scale) * scale;
                assert!((px - px.round()).abs() < 1e-3, "缩放 {scale}，{v} 取整成 {px} 像素");
                assert!((snap_to_pixel(v, scale) - v).abs() <= 0.5 / scale + 1e-4, "缩放 {scale}，{v}");
            }
        }
        // 100% 缩放：滚动量带小数时，画面、可点区域、动效位置都和最近的整像素一样
        let size = (580.0, 600.0);
        let cards: Vec<Card> = (0..4).map(|i| named_card(i, &[RowState::Confirm, RowState::Running, RowState::Idle])).collect();
        for (fraction, whole) in [(37.4, 37.0), (37.6, 38.0), (200.5, 201.0)] {
            let (f1, p1) = draw_at(&cards, fraction, size);
            let (f2, p2) = draw_at(&cards, whole, size);
            assert_eq!((f1.hits, f1.spots), (f2.hits, f2.spots), "滚动量 {fraction}");
            assert!(p1 == p2, "滚动量 {fraction} 画得和 {whole} 不一样");
        }
        // 125% 缩放：列表相对滚动 0 移动的距离是整数个像素（还没滚到项目头吸顶，各行的动效都在）
        let fonts = test_fonts();
        let at = |scroll: f32| render_with(&fonts, size, true, 1.25, |p| draw_cards(p, &cards, true, None, scroll, None, size)).0;
        let (still, moved) = (at(0.0), at(8.3));
        assert!(!still.spots.is_empty() && still.spots.len() == moved.spots.len());
        for (a, b) in still.spots.iter().zip(&moved.spots) {
            let shift = (a.y - b.y) * 1.25;
            assert!((shift - shift.round()).abs() < 1e-3 && (a.y - b.y - 8.3).abs() <= 0.4 + 1e-4, "移动了 {shift} 像素");
        }
    }

    #[test]
    fn window_has_a_hairline_border_and_each_project_head_its_band_and_rule() {
        let size = (580.0, 400.0);
        let (w, h) = size;
        let theme = Theme::new(true);
        let (_, pixels) = draw_offscreen(&[card_of(0, 1)], true, None, size);
        let at = |pt| rgb(&pixels, w, pt);
        // 四条边：顶栏、底栏上是盖在边栏色上的窗口边线，左右两边（列表下面空着的地方）是盖在窗口底色上的
        let on_chrome = over(theme.win_border, 1.0, theme.chrome);
        let on_bg = over(theme.win_border, 1.0, theme.bg);
        for (pt, want) in [((300.0, 0.0), on_chrome), ((300.0, h - 1.0), on_chrome), ((0.0, 300.0), on_bg), ((w - 1.0, 300.0), on_bg)] {
            assert!(near(at(pt), want, 2), "{pt:?}");
        }
        // 列表区的底是槽底色，从项目块四周的内边距里露出来
        let list_top = list_of(h).0;
        assert!(near(at((200.0, list_top + 2.0)), over(theme.trough, 1.0, theme.trough), 2));
        assert!(near(at((2.0, list_top + 60.0)), over(theme.trough, 1.0, theme.trough), 2));
        // 项目头在项目块的上边框之下，是自己的底色，展开时最下面一像素是项目头的细线
        let head_top = list_top + LIST_PAD + HAIRLINE;
        assert!(near(at((200.0, head_top + 2.0)), over(theme.proj_head, 1.0, theme.proj_head), 2));
        assert!(near(at((200.0, head_top + HEAD_H - 1.0)), over(theme.proj_rule, 1.0, theme.proj_head), 2));
    }
    #[test]
    fn on_a_narrow_window_the_topbar_folds_cleanup_auto_and_new_group_into_a_more_menu() {
        let fonts = test_fonts();
        let b = blocks(&[card_of(0, 1)]);
        let items = |hits: &[(D2D_RECT_F, Hit)]| hits.iter().filter(|(_, h)| MORE_ITEMS.contains(h)).map(|(rc, _)| *rc).collect::<Vec<_>>();
        for en in [false, true] {
            crate::config::set_lang(Some(en));
            for (w, folded) in [(300.0, true), (580.0, false)] {
                let size = (w, 600.0);
                let ((frame, name_right), _) = render_with(&fonts, size, true, 1.0, |p| (draw(p, &Scene::still(&b), true, None, 0.0, None, size), NAME_LEFT + p.fonts.width(APP_NAME, &p.fonts.brand)));
                let at = format!("英文 {en}，宽 {w}");
                let more = frame.hits.iter().find(|(_, h)| *h == Hit::More).map(|(rc, _)| *rc);
                assert_eq!((more.is_some(), items(&frame.hits).len()), (folded, if folded { 0 } else { 3 }), "{at}");
                // 应用名整个放得下：顶栏右边的按钮都从它右边起，也不出窗口
                let buttons: Vec<D2D_RECT_F> = frame.hits.iter().filter(|(rc, h)| rc.bottom <= TOPBAR_H && *h != Hit::Meter(Section::Top)).map(|(rc, _)| *rc).collect();
                assert!(buttons.iter().all(|rc| rc.left >= name_right + BTN_GAP - 1e-3 && rc.right <= w), "{at}：{buttons:?}");
                let Some(more) = more else { continue };
                // 点开「⋯」：只有菜单的三项、「⋯」和菜单以外，三项都在顶栏下面、窗口里面
                let open = Scene { pop: Some(Pop::More), ..Scene::still(&b) };
                let (frame, _) = render_with(&fonts, size, true, 1.0, |p| draw(p, &open, true, None, 0.0, None, size));
                let menu = items(&frame.hits);
                assert_eq!(menu.len(), 3, "{at}");
                assert!(menu.iter().all(|rc| rc.left >= 0.0 && rc.right <= more.right && rc.top >= TOPBAR_H), "{at}：{menu:?}");
                assert_eq!(frame.hits.iter().map(|(_, h)| h.clone()).skip(3).collect::<Vec<_>>(), [Hit::More, Hit::Dismiss]);
            }
        }
        crate::config::set_lang(Some(false));
    }

    #[test]
    fn on_the_narrowest_window_the_drawer_buttons_and_sleep_choices_wrap_inside_their_cards() {
        let fonts = test_fonts();
        let mut r = row_of("wt");
        (r.named, r.title, r.dir, r.branch) = (true, "login page".into(), "wt".into(), Some("feat/login".into()));
        let policy = Policy::default();
        let size = (300.0, 900.0);
        for en in [false, true] {
            crate::config::set_lang(Some(en));
            let ((buttons, info, chips, card), _) = render_with(&fonts, size, true, 1.0, |p| {
                let s = sheet(p, &Drawer { project: "demo-app", row: &r, slide: 1.0 }, size);
                let m = manage_sheet(p, &Manage { slide: 1.0, policy: &policy, bin: Vec::new(), log: Vec::new() }, size);
                let buttons: Vec<(D2D_RECT_F, f32)> = s.buttons.iter().map(|b| (b.rc, p.fonts.width(b.word, sheet_font(p, b.primary)) + 2.0 * SHEET_BTN_PAD_X)).collect();
                (buttons, s.info, m.chips.iter().map(|c| c.rc).collect::<Vec<_>>(), m.policy)
            });
            // 跳转、改名、清除简短名、隐藏四个，一行放不下折成两行；每个都按它自己的字体量宽，字不截断
            assert_eq!(buttons.len(), 4, "英文 {en}");
            assert!(buttons.iter().any(|(rc, _)| rc.top > buttons[0].0.top), "英文 {en}：按钮没有折行");
            for (rc, want) in &buttons {
                assert!((rc.right - rc.left - want).abs() < 1e-3, "英文 {en}：按钮宽 {} 量出来 {want}", rc.right - rc.left);
                assert!(rc.left >= info.left + INFO_PAD - 1e-3 && rc.right <= info.right - INFO_PAD + 1e-3 && rc.bottom <= info.bottom, "英文 {en}：{rc:?} 出了卡片 {info:?}");
            }
            assert!(chips.iter().all(|rc| rc.right <= card.right - INFO_PAD + 1e-3), "英文 {en}：休眠的五档 {chips:?} 出了卡片 {card:?}");
        }
        crate::config::set_lang(Some(false));
    }

}
