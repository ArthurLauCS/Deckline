//! 界面的排版和绘制。尺寸都是 DIP，绘制时由渲染目标按窗口 DPI 缩放。
//! 窗口四周一圈细边线，从上到下：顶栏（应用名和副标题，托管、新建分组、设置、最小化、关闭按钮，空白处是窗口的拖动区）、
//! 筛选栏（状态页签和搜索框）、可滚动的列表（顶层的项目卡片和分组，分组的托盘里是组内的项目卡片；卡片里项目头之下是通用对话栏，
//! 再是各个工作树行）、底栏（Orca 的连接状态和提示，右端是「显示隐藏」和占用）。设置弹层、详情抽屉、托管抽屉开着时浮在最上面，
//! 这时只有它们可点。隐藏的行在「显示隐藏」打开时整行变淡、标「已隐藏」；刚取过名的行播一次扫光。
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

use crate::board::{self, Block, GroupView, Placed, Span};
use crate::config::{Policy, SLEEP_CHOICES, is_en, paren, tr};
use crate::deck::{Key, Target};
use crate::gfx::{Art, Side, Spot, SpotKind, Tone};
use crate::model::{AgentKind, Bar, Card, Counts, Filter, Jump, Row, RowState, Term};
use crate::theme::*;

/// 顶栏上的应用名
const APP_NAME: &str = "Deckline";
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
}

/// 可点击的区域
#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    /// 顶栏的设置按钮：开、关设置弹层
    Settings,
    /// 设置弹层里的一项：点一下换成另一个值
    Opt(Opt),
    /// 设置弹层开着时弹层以外的地方：点一下只关掉弹层
    Dismiss,
    Minimize,
    Close,
    /// 顶栏的「新建分组」
    NewGroup,
    /// 筛选栏的状态页签：只看这种状态（为空是全部）
    Tab(Option<RowState>),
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
}

impl Hit {
    /// 不在列表里的：顶栏的按钮、设置弹层、筛选栏、详情抽屉和暗罩、滚动条（它们的悬停不受 Orca 断开影响，也不让列表里的东西亮）
    pub fn outside_list(&self) -> bool {
        matches!(
            self,
            Hit::NewGroup
                | Hit::Settings
                | Hit::Opt(_)
                | Hit::Dismiss
                | Hit::Minimize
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
        )
    }

    /// Orca 断开时还能点、悬停还会亮的：设置、最小化、关闭、筛选和搜索、抽屉的关闭和简短名、托管里只改本地设置的那些、滚动条、清理报告的路径
    /// （列表、「新建分组」「清理」和跳转要等 Orca 连上）
    pub fn works_offline(&self) -> bool {
        matches!(
            self,
            Hit::Settings
                | Hit::Opt(_)
                | Hit::Dismiss
                | Hit::Minimize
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
        )
    }

    /// 这个区域在哪一块的头栏上；顶栏的按钮、行、对话栏等不在头栏上，为空
    pub fn head(&self) -> Option<Key> {
        match self {
            Hit::Fold(k) | Hit::Head(k) => Some(k.clone()),
            Hit::Split(g) | Hit::Name(g) => Some(Key::Group(g.clone())),
            Hit::Ungroup(p) => Some(Key::Project(p.clone())),
            Hit::Settings
            | Hit::Opt(_)
            | Hit::Dismiss
            | Hit::Minimize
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
            | Hit::Report => None,
        }
    }

    /// 这个区域在哪一行上（行本身和行里的按钮，按工作树编号）；不在行上为空
    pub fn row_id(&self) -> Option<&str> {
        match self {
            Hit::Row(Jump::Focus { worktree, .. } | Jump::Open { worktree, .. }) | Hit::Confirm(Jump::Focus { worktree, .. } | Jump::Open { worktree, .. }) => Some(worktree),
            Hit::Detail(id) => Some(id),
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
    /// 设置弹层开着
    pub popover: bool,
    /// 静默省电：高亮都静止地画，不放动效图层
    pub calm: bool,
    /// 自动取名开着（设置弹层里显示）
    pub auto_name: bool,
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
}

impl<'a> Scene<'a> {
    /// 没有动画、没在拖动、没在筛选、弹层和抽屉都没开的列表
    #[cfg(test)]
    pub fn still(blocks: &'a [Block]) -> Scene<'a> {
        static NO_FILTER: std::sync::LazyLock<Filter> = std::sync::LazyLock::new(Filter::default);
        Scene {
            blocks,
            tween: None,
            drag: None,
            filter: &NO_FILTER,
            counts: Counts::default(),
            popover: false,
            calm: false,
            auto_name: false,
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
    /// 项目头里的项目名（大一号，按项目着色）
    pub proj_name: IDWriteTextFormat,
    /// 头栏里名字后面的「4 树」「2 项目」（等宽）
    pub meta: IDWriteTextFormat,
    /// 等宽的数（页签里的数、抽屉里的计数、底栏的占用）
    pub count: IDWriteTextFormat,
    /// 头栏右端的状态计数（等宽、加粗）
    pub badge: IDWriteTextFormat,
    /// 行主标题：还没取名的、取过名的（加粗）
    pub title: IDWriteTextFormat,
    pub title_bold: IDWriteTextFormat,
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

/// 设置、最小化、关闭三个按钮的位置：从顶栏右内边距起向左排，垂直居中；`w` 是窗口宽
fn button_rects(w: f32) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
    let top = (TOPBAR_H - BTN_H) / 2.0;
    let left_of = |right: f32| rect(right - BTN_W, top, right, top + BTN_H);
    let close = left_of(w - TOPBAR_PAD);
    let min = left_of(close.left - BTN_GAP);
    let settings = left_of(min.left - BTN_GAP);
    (settings, min, close)
}

/// 矩形的中心
fn center_of(rc: &D2D_RECT_F) -> (f32, f32) {
    ((rc.left + rc.right) / 2.0, (rc.top + rc.bottom) / 2.0)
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

/// 顶栏「新建分组」按钮的位置：设置按钮 `settings` 左边隔一个按钮间距，同样高
fn new_group_rect(p: &P, settings: &D2D_RECT_F) -> D2D_RECT_F {
    word_button_rect(p, new_group_word(), settings.left - BTN_GAP, settings.top, settings.bottom)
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

/// 顶栏：强调色小方块、应用名和副标题（副标题整段放不下时不显示），右端是清理、托管、新建分组、设置、最小化、关闭六个按钮
/// （位置来自 `button_rects`、`new_group_rect`、`manage_rect` 和 `cleanup_rect`），悬停的按钮铺上悬停色，设置弹层开着时设置按钮也是，
/// 清理检查正在做时「清理」也是（字换成扫描中）；最小化是一横，关闭是一个叉。「清理」旁边有提示（`hint`）时，它占副标题的位置。
/// `w` 是窗口宽，`hover` 是这一帧的悬停区域
fn topbar(p: &P, w: f32, hover: Option<&Hit>, popover: bool, cleaning: bool, hint: Option<&str>) {
    p.fill(&rect(0.0, 0.0, w, TOPBAR_H), p.theme.chrome);
    p.fill(&rect(0.0, TOPBAR_H - HAIRLINE, w, TOPBAR_H), p.theme.border);
    let (settings, min, close) = button_rects(w);
    let new_group = new_group_rect(p, &settings);
    let manage = manage_rect(p, &new_group);
    let cleanup = cleanup_rect(p, &manage, cleaning);
    let mid = TOPBAR_H / 2.0;
    p.fill_round(&rect(TOPBAR_PAD, mid - BRAND_MARK / 2.0, TOPBAR_PAD + BRAND_MARK, mid + BRAND_MARK / 2.0), R_MARK, p.theme.accent);
    let name_left = TOPBAR_PAD + BRAND_MARK + BRAND_GAP;
    let name_end = (name_left + p.fonts.width(APP_NAME, &p.fonts.brand)).min(cleanup.left - BTN_GAP);
    p.put(APP_NAME, &p.fonts.brand, &rect(name_left, 0.0, name_end, TOPBAR_H), p.theme.text);
    // 副标题前有一道竖线隔开应用名
    let sub = tr("Claude & AGY 工作树", "Claude & AGY Worktrees");
    let sep = name_end + BRAND_GAP;
    let sub_left = sep + HAIRLINE + BRAND_GAP;
    let sub_right = sub_left + p.fonts.width(sub, &p.fonts.sub);
    word_button(p, &new_group, new_group_word(), hover == Some(&Hit::NewGroup));
    word_button(p, &manage, manage_word(), hover == Some(&Hit::Manage));
    word_button(p, &cleanup, cleanup_word(cleaning), cleaning || hover == Some(&Hit::Cleanup));
    if let Some(hint) = hint {
        // 提示放不下时以省略号截断
        p.put(hint, &p.fonts.sub, &rect(sep, 0.0, (cleanup.left - BRAND_GAP).max(sep), TOPBAR_H), p.theme.confirm);
    } else if sub_right <= cleanup.left - BRAND_GAP {
        p.fill(&rect(sep, mid - BRAND_SEP_H / 2.0, sep + HAIRLINE, mid + BRAND_SEP_H / 2.0), p.theme.border_strong);
        p.put(sub, &p.fonts.sub, &rect(sub_left, 0.0, sub_right, TOPBAR_H), p.theme.muted);
    }
    // 一个图标按钮：控件的框，中心画图形 `mark`
    let button = |rc: D2D_RECT_F, hit: Hit, lit: bool, mark: &dyn Fn((f32, f32), D2D1_COLOR_F)| {
        let color = control(p, &rc, lit || hover == Some(&hit));
        mark(center_of(&rc), color);
    };
    button(settings, Hit::Settings, popover, &|center, color| gear_glyph(p, center, color));
    button(min, Hit::Minimize, false, &|(cx, cy), color| p.line((cx - BTN_GLYPH, cy), (cx + BTN_GLYPH, cy), color, BTN_GLYPH_STROKE));
    button(close, Hit::Close, false, &|(cx, cy), color| {
        p.line((cx - BTN_GLYPH, cy - BTN_GLYPH), (cx + BTN_GLYPH, cy + BTN_GLYPH), color, BTN_GLYPH_STROKE);
        p.line((cx - BTN_GLYPH, cy + BTN_GLYPH), (cx + BTN_GLYPH, cy - BTN_GLYPH), color, BTN_GLYPH_STROKE);
    });
}

/// 设置弹层里的四项，从上到下：界面主题、高亮模式、语言、自动取名
const OPTS: [Opt; 4] = [Opt::Theme, Opt::Motion, Opt::Lang, Opt::AutoName];

/// 设置弹层的位置：顶栏下面，右缘和设置按钮对齐；`w` 是窗口宽
fn popover_rect(w: f32) -> D2D_RECT_F {
    let (settings, ..) = button_rects(w);
    let top = TOPBAR_H + POP_GAP;
    rect(settings.right - POP_W, top, settings.right, top + 2.0 * POP_PAD + OPTS.len() as f32 * POP_ITEM_H)
}

/// 弹层里第 `i` 项的位置
fn opt_rect(pop: &D2D_RECT_F, i: usize) -> D2D_RECT_F {
    let top = pop.top + POP_PAD + i as f32 * POP_ITEM_H;
    rect(pop.left + POP_PAD, top, pop.right - POP_PAD, top + POP_ITEM_H)
}

/// 弹层里一项的名字和现在的值。语言一项的名字在两种语言下都是「语言/Language」，值总是本来的写法，换到看不懂的语言也找得回来
fn opt_words(o: Opt, dark: bool, calm: bool, auto_name: bool) -> (&'static str, &'static str) {
    match o {
        Opt::Theme => (tr("界面主题", "Theme"), if dark { tr("暗色", "Dark") } else { tr("亮色", "Light") }),
        Opt::Motion => (tr("高亮模式", "Highlight"), if calm { tr("静默省电", "Still") } else { tr("柔和呼吸", "Breathing") }),
        Opt::Lang => ("语言/Language", if crate::config::is_en() { "English" } else { "中文/Chinese" }),
        Opt::AutoName => (tr("自动取名", "Auto names"), if auto_name { tr("开", "On") } else { tr("关", "Off") }),
    }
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

/// 设置弹层：浮在列表上的小面板，四项各占一行，左边是名字，右边是现在的值（次要色）；悬停的那项抬亮
fn popover(p: &P, w: f32, calm: bool, auto_name: bool, hover: Option<&Hit>) {
    let pop = popover_rect(w);
    shadow(p, &pop);
    p.fill_round(&pop, R_POP, p.theme.popover);
    p.stroke_round(&pop, R_POP, p.theme.border_strong);
    for (i, o) in OPTS.into_iter().enumerate() {
        let rc = opt_rect(&pop, i);
        if hover == Some(&Hit::Opt(o)) {
            p.fill_round(&rc, R_CTRL, p.theme.raised);
        }
        let (name, value) = opt_words(o, p.theme.dark, calm, auto_name);
        let value_w = p.fonts.width(value, &p.fonts.soft);
        let value_left = rc.right - POP_ITEM_PAD_X - value_w;
        p.put(name, &p.fonts.soft, &rect(rc.left + POP_ITEM_PAD_X, rc.top, value_left - ITEM_GAP, rc.bottom), p.theme.text);
        p.put(value, &p.fonts.soft, &rect(value_left, rc.top, rc.right - POP_ITEM_PAD_X + TEXT_SLACK, rc.bottom), p.theme.muted);
    }
}

/// 筛选栏的四个页签：全部、待确认、完成未看、运行中，各自的字和数
fn tabs(counts: Counts) -> [(Option<RowState>, &'static str, usize); 4] {
    [
        (None, tr("全部", "All"), counts.all),
        (Some(RowState::Confirm), tr("待确认", "Confirm"), counts.confirm),
        (Some(RowState::Unseen), tr("完成未看", "Unread"), counts.unseen),
        (Some(RowState::Running), tr("运行中", "Running"), counts.running),
    ]
}

/// 筛选栏里排好的一个页签：筛哪种状态（全部为空）、字、数、位置
type Tab = (Option<RowState>, &'static str, String, D2D_RECT_F);

/// 筛选栏里各页签的位置：从左内边距起一个接一个，宽度按字和数（选中的字加粗）算，在筛选栏里垂直居中
fn tab_rects(p: &P, counts: Counts, chosen: Option<RowState>) -> Vec<Tab> {
    let mid = TOPBAR_H + TOOLBAR_H / 2.0;
    let mut left = TOOLBAR_PAD_X;
    let mut out = Vec::new();
    for (state, word, n) in tabs(counts) {
        let num = n.to_string();
        let font = if state == chosen { &p.fonts.tab_on } else { &p.fonts.tab };
        let w = 2.0 * TAB_PAD_X + p.fonts.width(word, font) + TAB_NUM_GAP + p.fonts.width(&num, &p.fonts.count);
        out.push((state, word, num, rect(left, mid - TAB_H / 2.0, left + w, mid + TAB_H / 2.0)));
        left += w + TAB_GAP;
    }
    out
}

/// 搜索框的位置：筛选栏右端，宽 `SEARCH_W`；页签右边放不下时变窄，最窄 `SEARCH_MIN_W`
fn search_rect(tabs_right: f32, w: f32) -> D2D_RECT_F {
    let mid = TOPBAR_H + TOOLBAR_H / 2.0;
    let right = w - TOOLBAR_PAD_X;
    let width = (right - tabs_right - SEARCH_GAP).clamp(SEARCH_MIN_W, SEARCH_W);
    rect(right - width, mid - SEARCH_H / 2.0, right, mid + SEARCH_H / 2.0)
}

/// 搜索框里清除按钮的位置：右端，垂直居中
fn clear_rect(search: &D2D_RECT_F) -> D2D_RECT_F {
    let (_, cy) = center_of(search);
    square((search.right - SEARCH_PAD_X / 2.0 - SEARCH_CLEAR / 2.0, cy), SEARCH_CLEAR)
}

/// 筛选栏：左边是四个状态页签（位置来自 `tab_rects`；选中的铺强调色浅底、描强调色边、字加粗；悬停的抬亮），
/// 右边是搜索框（关键词或占位提示，有关键词时末尾是清除按钮）。`w` 是窗口宽，`hover` 是这一帧的悬停区域
fn toolbar(p: &P, placed: &[Tab], w: f32, filter: &Filter, hover: Option<&Hit>) {
    let band = rect(0.0, TOPBAR_H, w, TOPBAR_H + TOOLBAR_H);
    p.fill(&band, p.theme.toolbar);
    p.fill(&rect(0.0, band.bottom - HAIRLINE, w, band.bottom), p.theme.border);
    for (state, word, num, rc) in placed {
        let on = *state == filter.state;
        let hot = hover == Some(&Hit::Tab(*state));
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
        let word_w = p.fonts.width(word, font);
        p.put(word, font, &rect(rc.left + TAB_PAD_X, rc.top, rc.left + TAB_PAD_X + word_w, rc.bottom), color);
        let num_left = rc.left + TAB_PAD_X + word_w + TAB_NUM_GAP;
        p.put(num, &p.fonts.count, &rect(num_left, rc.top, rc.right - TAB_PAD_X + TEXT_SLACK, rc.bottom), faded(color, TAB_NUM_ALPHA));
    }
    let search = search_rect(placed.last().map_or(TOOLBAR_PAD_X, |(.., rc)| rc.right), w);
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

/// 筛选栏的可点区域：页签（位置来自 `tab_rects`），有关键词时的清除按钮，搜索框
fn toolbar_hits(placed: &[Tab], w: f32, filter: &Filter, out: &mut Vec<(D2D_RECT_F, Hit)>) {
    let search = search_rect(placed.last().map_or(TOOLBAR_PAD_X, |(.., rc)| rc.right), w);
    out.extend(placed.iter().map(|(state, .., rc)| (*rc, Hit::Tab(*state))));
    if !filter.query.trim().is_empty() {
        out.push((clear_rect(&search), Hit::ClearSearch));
    }
    out.push((search, Hit::Search));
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

/// 顶层块的左缘和宽度：通栏，撑满窗口宽 `w`
fn card_span(w: f32) -> (f32, f32) {
    (0.0, w)
}

/// 卡片里第 `i` 行占的矩形（含它的下边线）：项目头和通用对话栏（高 `bar`，筛掉了是 0）之下一行接一行；
/// `(x, y)` 是卡片的左上角，`w` 是卡片宽
fn row_rect(x: f32, y: f32, w: f32, bar: f32, i: usize) -> D2D_RECT_F {
    let top = y + HEAD_H + bar + i as f32 * ROW_H;
    rect(x, top, x + w, top + ROW_H)
}

/// 卡片里通用对话栏占的矩形（含它的下边线）：项目头之下；`(x, y)` 是卡片的左上角，`w` 是卡片宽
fn bar_rect(x: f32, y: f32, w: f32) -> D2D_RECT_F {
    let top = y + HEAD_H;
    rect(x, top, x + w, top + BAR_H)
}

/// 组内卡片的左缘和宽度：分组的左缘 `x`、宽 `w` 让出左边那道竖线
fn member_span(x: f32, w: f32) -> (f32, f32) {
    (x + GROUP_INDENT, w - GROUP_INDENT)
}

/// 列表区的上沿和下沿（窗口坐标）：顶栏和筛选栏之下、底栏之上；`win_h` 是窗口高
pub fn list_area(win_h: f32) -> (f32, f32) {
    (TOPBAR_H + TOOLBAR_H, win_h - STATUS_H)
}

/// 列表区的高：窗口高减去顶栏、筛选栏和底栏
fn list_h(win_h: f32) -> f32 {
    let (top, bottom) = list_area(win_h);
    (bottom - top).max(0.0)
}

/// 最大滚动量：内容比列表区高出的部分；`win_h` 是窗口高
fn max_scroll(content_h: f32, win_h: f32) -> f32 {
    (content_h - list_h(win_h)).max(0.0)
}

/// 把一个位置（DIP）取整到最近的整个设备像素；`scale` 是一 DIP 合多少个像素
fn snap_to_pixel(v: f32, scale: f32) -> f32 {
    (v * scale).round() / scale
}

/// 把滚动量夹在内容两端之内
pub fn clamp_scroll(scroll: f32, content_h: f32, win_h: f32) -> f32 {
    scroll.clamp(0.0, max_scroll(content_h, win_h))
}

/// 列表画在哪个位置：滚动量先收回到内容之内，再取整到整个设备像素。画面、可点区域、要呼吸旋转的位置都按它，
/// 滚动动画也拿它判断这一步画面动没动。`win_h` 是窗口高，`scale` 是一 DIP 合多少个像素
pub fn shown_scroll(scroll: f32, content_h: f32, win_h: f32, scale: f32) -> f32 {
    snap_to_pixel(clamp_scroll(scroll, content_h, win_h), scale)
}

/// 滚动条的滑块在哪（窗口坐标）：上沿和长度，长度按列表区占内容的比例（不短于 `SCROLLBAR_MIN`），在列表区里走的比例就是滚动量占最大滚动量的比例。
/// 内容放得下时没有滚动条，为空。`scroll` 是画面的滚动量，`win_h` 是窗口高
pub fn thumb_span(content_h: f32, scroll: f32, win_h: f32) -> Option<(f32, f32)> {
    let view_h = list_h(win_h);
    if content_h <= view_h || view_h <= 0.0 {
        return None;
    }
    let len = (view_h * view_h / content_h).max(SCROLLBAR_MIN);
    Some((list_area(win_h).0 + (view_h - len) * scroll / (content_h - view_h), len))
}

/// 滑块的上沿被拖到 `thumb_top`（窗口坐标）时列表滚到哪（`thumb_span` 反过来），不超出内容两端；没有滚动条时是 0
pub fn thumb_scroll(content_h: f32, thumb_top: f32, win_h: f32) -> f32 {
    let Some((_, len)) = thumb_span(content_h, 0.0, win_h) else { return 0.0 };
    let room = list_h(win_h) - len;
    let k = if room > 0.0 { (thumb_top - list_area(win_h).0) / room } else { 0.0 };
    clamp_scroll(k * max_scroll(content_h, win_h), content_h, win_h)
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

/// 把内容坐标里的可点区域换到窗口坐标，并裁在顶栏和底栏之间；完全滚出去的丢掉
fn to_window(local: Vec<(D2D_RECT_F, Hit)>, scroll: f32, win_h: f32) -> Vec<(D2D_RECT_F, Hit)> {
    let (top, bottom) = list_area(win_h);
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

/// 铺一行（或通用对话栏）`rc` 的底色：按跟随的代理铺浅底（Claude 暖陶土、AGY 冷海蓝），没有代理的是中性底；悬停时各自加深一档。
/// 返回铺的颜色
fn ground(p: &P, agent: Option<AgentKind>, hot: bool, rc: &D2D_RECT_F) -> D2D1_COLOR_F {
    let color = match (agent, hot) {
        (Some(AgentKind::Claude), false) => p.theme.claude_row,
        (Some(AgentKind::Claude), true) => p.theme.claude_hover,
        (Some(AgentKind::Agy), false) => p.theme.agy_row,
        (Some(AgentKind::Agy), true) => p.theme.agy_hover,
        (_, false) => p.theme.row,
        (_, true) => p.theme.raised,
    };
    p.fill(rc, color);
    color
}

/// 代理标的文字和颜色：Claude 和 AGY 各有颜色，其他类型用中性色
fn agent_label(theme: &Theme, kind: AgentKind) -> (&'static str, D2D1_COLOR_F) {
    match kind {
        AgentKind::Claude => ("Claude", theme.agent_claude),
        AgentKind::Agy => ("AGY", theme.agent_agy),
        AgentKind::Other => (tr("代理", "Agent"), theme.muted),
    }
}

/// 代理标，从右缘 `right` 往左排，在 `top` 到 `bottom` 这一行里垂直居中：圆点和名字都是代理的颜色，弱化的变淡；
/// 没有代理时是一道淡色的「—」。返回排完后的左缘
fn agent_marks(p: &P, marks: &[(AgentKind, bool)], right: f32, top: f32, bottom: f32) -> f32 {
    let mid = (top + bottom) / 2.0;
    if marks.is_empty() {
        let w = p.fonts.width(NO_AGENT, &p.fonts.agent);
        p.put(NO_AGENT, &p.fonts.agent, &rect(right - w, top, right, bottom), p.theme.faint);
        return right - w;
    }
    let mut edge = right;
    for (i, (kind, weak)) in marks.iter().enumerate().rev() {
        let (label, color) = agent_label(p.theme, *kind);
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

/// 行里摘要那一行右端的小按钮：待确认的行最右是「确认」，再往左（或最右）是「详情」，一直露着。
/// `geom` 是这一行的排法，`y` 是行的上沿；返回（确认，详情）
fn row_buttons(p: &P, r: &Row, geom: &RowGeom, y: f32) -> (Option<D2D_RECT_F>, D2D_RECT_F) {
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
    (confirm, detail)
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

/// 一行的样子：鼠标在不在这一行上、这一帧的悬停区域（行里的按钮悬停时抬亮）、是不是卡片里的最后一行（下边线就是卡片的下边线）、
/// 会动的部分是否留给动效图层画、选没选静默省电，以及正在播的一闪而过的效果（种类和开始以来的秒数）
#[derive(Clone, Copy)]
struct RowLook<'a> {
    hot: bool,
    hover: Option<&'a Hit>,
    last: bool,
    animated: bool,
    calm: bool,
    flash: Option<(FlashKind, f32)>,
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

/// 一个工作树行：代理底色、状态（见 `state_marks`）、第一行的「主」或「已隐藏」、主标题（取过名的加粗）、状态文字、代理标、相对时间，
/// 第二行的工作树名与分支名（分支名前有分支图形），第三行的对话摘要和右端的「详情」「确认」（见 `row_buttons`）；
/// 休眠的、隐藏的行整体变淡。`(x, y)` 是行的左上角，`w` 是行宽
fn row(p: &P, r: &Row, x: f32, y: f32, w: f32, look: RowLook) {
    let geom = row_geom(x, y, w);
    let whole = rect(x, y, x + w, y + ROW_H);
    let full = rect(x, y, x + w, y + ROW_H - HAIRLINE);
    // 休眠的、隐藏的行画在一个降低了不透明度的图层里，整行一起变淡（悬停时淡得少些）
    let dim = r.state == RowState::Asleep || r.hidden;
    if dim {
        p.push_layer(&whole, None, if look.hot { ASLEEP_HOVER_ALPHA } else { ASLEEP_ALPHA });
    }
    let ground = ground(p, r.marks.first().map(|(kind, _)| *kind), look.hot, &whole);
    p.fill(&rect(x, full.bottom, x + w, whole.bottom), if look.last { p.theme.border } else { p.theme.border_soft });
    state_marks(p, r.state, &full, &geom.rail, Some(geom.glyph), ground, &look);

    // 第一行：右端是相对时间和代理标；左起是「主」或「已隐藏」、主标题、状态文字，主标题用掉剩下的宽度
    let (t0, t1) = (y + ROW_PAD_T, y + ROW_PAD_T + TITLE_H);
    let age_w = p.fonts.width(&r.ago, &p.fonts.age).max(AGE_W);
    p.put(&r.ago, &p.fonts.age, &rect(geom.right - age_w, t0, geom.right, t1), p.theme.muted);
    let end = agent_marks(p, &r.marks, geom.right - age_w - ITEM_GAP, t0, t1) - ITEM_GAP;
    let mut left = geom.left;
    let tag = if r.main {
        Some(tr("主", "Main"))
    } else if r.hidden {
        Some(tr("已隐藏", "Hidden"))
    } else {
        None
    };
    if let Some(word) = tag {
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

    // 第三行：对话摘要，右端让出「详情」「确认」；没有对话时更淡
    let top = summary_top(y);
    let (confirm, detail) = row_buttons(p, r, &geom, y);
    let summary_color = if r.summary_weak { p.theme.muted } else { p.theme.text_2 };
    p.put(&r.summary, &p.fonts.summary, &rect(geom.left, top, (detail.left - ITEM_GAP).max(geom.left), top + SUMMARY_H), summary_color);
    mini_button(p, &detail, detail_word(), false, look.hover == Some(&Hit::Detail(r.id.clone())), if look.hot { 1.0 } else { DETAIL_ALPHA });
    if let Some(rc) = confirm {
        mini_button(p, &rc, confirm_word(), true, look.hover == Some(&Hit::Confirm(r.jump.clone())), 1.0);
    }
    if dim {
        unsafe {
            p.dc.PopLayer();
        }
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

/// 通用对话栏：底色和状态跟行一样（底色跟随代理，见 `state_marks`），图标位运行中、待确认、完成未看时是状态图形，其余是聊天气泡；
/// 左起「通用对话」、状态文字（空闲不显示）、摘要，右端从右往左是「快聊 / 转树」、相对时间、代理标。`rc` 是对话栏（含下边线），
/// `folder` 是文件夹项目（按钮只写快聊），`look.hot` 是鼠标在对话栏上
fn bar(p: &P, b: &Bar, folder: bool, pid: &str, rc: &D2D_RECT_F, look: RowLook) {
    let geom = row_geom(rc.left, rc.top, rc.right - rc.left);
    let full = rect(rc.left, rc.top, rc.right, rc.bottom - HAIRLINE);
    let ground = ground(p, b.agent, look.hot, rc);
    p.fill(&rect(rc.left, full.bottom, rc.right, rc.bottom), p.theme.border);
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
        end = agent_marks(p, &[(kind, false)], end, full.top, full.bottom) - ITEM_GAP;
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

/// 头栏右端的状态计数：待确认、完成未看的行数，为 0 的不显示
fn badges(confirm: usize, unseen: usize) -> Vec<(RowState, String)> {
    [(RowState::Confirm, confirm), (RowState::Unseen, unseen)].into_iter().filter(|&(_, n)| n > 0).map(|(state, n)| (state, n.to_string())).collect()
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

/// 一张卡片这一帧画在哪（内容坐标）
struct CardAt<'a> {
    c: &'a Card,
    x: f32,
    y: f32,
    w: f32,
    /// 卡片此刻的高：折叠的只有项目头，折叠、展开的动画中介于两者之间；超出的部分被裁掉
    h: f32,
    /// 纵向露出来的范围（上、下）：卡片自己的高，组内的卡片还要被分组的托盘裁
    clip: (f32, f32),
    /// 所在分组的编号；顶层的卡片为空
    group: Option<&'a str>,
    /// 正被拖着
    dragged: bool,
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

/// 给排好的纵向位置 `placed`（和 `blocks` 对应：每块之后紧跟它的组内卡片）配上横向位置：顶层的块撑满窗口宽 `w`，
/// 组内卡片在托盘里、左边让出一道竖线，纵向露出的部分被托盘裁。`dragged` 是正被拖着的那一块
fn lay_out<'a>(blocks: &'a [Block], placed: &[Placed], w: f32, dragged: Option<&Key>) -> Vec<At<'a>> {
    let (x, cw) = card_span(w);
    let mut spans = placed.iter().map(|p| p.span);
    let mut out = Vec::new();
    for b in blocks {
        let Some(s) = spans.next() else { break };
        let is_dragged = dragged == Some(&b.key());
        match b {
            Block::Card(c) => out.push(At::Card(CardAt { c, x, y: s.y, w: cw, h: s.h, clip: (s.y, s.bottom()), group: None, dragged: is_dragged })),
            Block::Group(g) => {
                let (mx, mw) = member_span(x, cw);
                // 托盘：分组头之下到分组的下边线
                let tray = (s.y + HEAD_H, s.bottom());
                let mut cards = Vec::new();
                for c in &g.cards {
                    let Some(m) = spans.next() else { break };
                    let clip = (m.y.max(tray.0), m.bottom().min(tray.1));
                    let me = dragged == Some(&Key::Project(c.id.clone()));
                    cards.push(CardAt { c, x: mx, y: m.y, w: mw, h: m.h, clip, group: Some(&g.id), dragged: me });
                }
                out.push(At::Group(GroupAt { g, x, y: s.y, w: cw, h: s.h, dragged: is_dragged, cards }));
            }
        }
    }
    out
}

/// 头栏（项目头、分组头）里各个元素的位置
struct Head {
    /// 头栏的底色区（含下边线）
    band: D2D_RECT_F,
    /// 头栏文字的上沿、下沿（下边线之上）、垂直中线
    top: f32,
    bottom: f32,
    mid: f32,
    /// 拖动手柄的左缘
    grip: f32,
    chev: D2D_RECT_F,
    /// 名字占的矩形（分组名是双击改名的区域）
    name: D2D_RECT_F,
    /// 名字后面的数（「4 树」「2 项目」）：文字、左缘、宽
    meta: (String, f32, f32),
    /// 右端的状态计数：状态、文字、文字左缘、文字宽
    badges: Vec<(RowState, String, f32, f32)>,
    /// 最右的按钮（组内项目的「移出组」、分组的「拆分分组」）
    tool: Option<D2D_RECT_F>,
}

/// 头栏的排法：左起拖动手柄、折叠箭头、名字、名字后面的数；右起按钮 `tool`（有的话）、状态计数（数字前面是状态图形）；名字太长时截断。
/// `name` 是名字和它的字体，`meta` 是名字后面的数和右端的状态计数，`(x, y)` 是头栏的左上角，`w` 是宽，`pad` 是拖动手柄离左缘多远
fn head(p: &P, (name, name_font): (&str, &IDWriteTextFormat), (meta, counts): (String, Vec<(RowState, String)>), tool: Option<&str>, (x, y, w): (f32, f32, f32), pad: f32) -> Head {
    let band = rect(x, y, x + w, y + HEAD_H);
    let (top, bottom) = (y, y + HEAD_H - HAIRLINE);
    let mid = (top + bottom) / 2.0;
    let grip = x + pad;
    let chev_center = grip + DOTS_W + HEAD_GAP + CHEV_W / 2.0;
    let name_left = chev_center + CHEV_W / 2.0 + HEAD_GAP;
    let mut edge = x + w - ROW_PAD_R;
    let tool = tool.map(|word| {
        let tw = p.fonts.width(word, &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
        let rc = rect(edge - tw, mid - ROW_BTN_H / 2.0, edge, mid + ROW_BTN_H / 2.0);
        edge = rc.left - BADGE_GAP;
        rc
    });
    let mut placed = Vec::new();
    for (state, text) in counts.into_iter().rev() {
        let text_w = p.fonts.width(&text, &p.fonts.badge);
        edge -= text_w;
        placed.push((state, text, edge, text_w));
        edge -= COUNT_GAP + COUNT_GLYPH + BADGE_GAP;
    }
    placed.reverse();
    let meta_w = p.fonts.width(&meta, &p.fonts.meta);
    let name_w = p.fonts.width(name, name_font).min(edge - HEAD_GAP - meta_w - HEAD_GAP - name_left).max(0.0);
    let name = rect(name_left, top, name_left + name_w, bottom);
    let meta = (meta, name.right + HEAD_GAP, meta_w);
    Head { band, top, bottom, mid, grip, chev: square((chev_center, mid), CHEV_BTN), name, meta, badges: placed, tool }
}

/// 项目头的排法（见 `head`）：组内的项目往右多缩一点，最右有「移出组」。`(x, y)` 是卡片的左上角，`w` 是卡片宽
fn project_head(p: &P, c: &Card, x: f32, y: f32, w: f32, grouped: bool) -> Head {
    let tool = grouped.then(ungroup_word);
    let pad = DOTS_X + if grouped { GROUP_HEAD_PAD } else { 0.0 };
    head(p, (&c.name, &p.fonts.proj_name), (trees_word(c), badges(c.confirm, c.unseen)), tool, (x, y, w), pad)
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

/// 头栏里的一个状态计数：数字（等宽、加粗、状态色）在 `left` 起的 `text_w` 宽里，前面是状态图形（待确认是菱形，完成未看是圆点）
fn badge(p: &P, state: RowState, text: &str, left: f32, text_w: f32, (top, bottom, mid): (f32, f32, f32)) {
    let color = state_word(p.theme, state).map_or(p.theme.muted, |(_, color)| color);
    p.put(text, &p.fonts.badge, &rect(left, top, left + text_w + TEXT_SLACK, bottom), color);
    let center = (left - COUNT_GAP - COUNT_GLYPH / 2.0, mid);
    if state == RowState::Confirm {
        diamond(p, center, COUNT_GLYPH * std::f32::consts::FRAC_1_SQRT_2, COUNT_DIAMOND_R, color);
    } else {
        p.fill_circle(center, COUNT_DOT_R, color);
    }
}

/// 画头栏里共有的部分：拖动手柄、折叠箭头（`fold` 是折没折、点它的可点区域）、名字（文字、字体和颜色）、名字后面的数、状态计数，
/// 最右的按钮 `tool`（字和可点区域，悬停时抬亮，鼠标不在头栏上时按 `tools_alpha` 变淡）
fn draw_head(p: &P, h: &Head, (name, name_font, name_color): (&str, &IDWriteTextFormat, D2D1_COLOR_F), (folded, fold_hit): (bool, Hit), tool: Option<(&str, Hit)>, look: HeadLook, tools_alpha: f32) {
    drag_dots(p, h.grip, h.mid);
    chevron(p, &h.chev, folded, look.hover == Some(&fold_hit));
    p.put(name, name_font, &h.name, name_color);
    let (text, left, w) = &h.meta;
    p.put(text, &p.fonts.meta, &rect(*left, h.top, left + w + TEXT_SLACK, h.bottom), p.theme.muted);
    for (state, text, left, text_w) in &h.badges {
        badge(p, *state, text, *left, *text_w, (h.top, h.bottom, h.mid));
    }
    if let (Some(rc), Some((word, hit))) = (&h.tool, tool) {
        let hovered = look.hover == Some(&hit);
        mini_button(p, rc, word, false, hovered, if look.hot || hovered { 1.0 } else { tools_alpha });
    }
}

/// 画项目头：底色，下边线（展开时是项目头的细线，折叠时就是卡片的下边线），再是头栏里共有的部分（见 `draw_head`）
fn draw_project_head(p: &P, c: &Card, h: &Head, open: bool, look: HeadLook) {
    p.fill(&h.band, p.theme.proj_head);
    p.fill(&rect(h.band.left, h.bottom, h.band.right, h.band.bottom), if open { p.theme.proj_rule } else { p.theme.border });
    let tool = h.tool.map(|_| (ungroup_word(), Hit::Ungroup(c.id.clone())));
    draw_head(p, h, (&c.name, &p.fonts.proj_name, p.theme.project_color(c.hue)), (c.folded, Hit::Fold(Key::Project(c.id.clone()))), tool, look, TOOLS_ALPHA);
}

/// 分组显示的名字：没有名字时是「未命名分组」
fn group_name(g: &GroupView) -> &str {
    if g.name.is_empty() { tr("未命名分组", "Untitled group") } else { &g.name }
}

/// 分组头的排法（见 `head`）：比项目头往右多缩一点（左边让出分组的色条），最右是「拆分分组」。`(x, y)` 是分组的左上角，`w` 是分组宽
fn group_head(p: &P, g: &GroupView, x: f32, y: f32, w: f32) -> Head {
    let n = g.cards.len();
    let meta = format!("{n} {}", tr("项目", if n == 1 { "project" } else { "projects" }));
    head(p, (group_name(g), &p.fonts.group), (meta, badges(g.confirm(), g.unseen())), Some(split_word()), (x, y, w), DOTS_X + GROUP_HEAD_PAD)
}

/// 画分组头：底色，左边的分组色条，下边线（展开时是分组头的细线，折叠时就是分组的下边线），再是头栏里共有的部分，
/// 「拆分分组」按 `tools_alpha` 的不透明度画
fn draw_group_head(p: &P, g: &GroupView, h: &Head, open: bool, look: HeadLook, tools_alpha: f32) {
    p.fill(&h.band, p.theme.group_head);
    p.fill(&rect(h.band.left, h.band.top, h.band.left + GROUP_BAR_W, h.band.bottom), p.theme.group_color(g.color));
    p.fill(&rect(h.band.left, h.bottom, h.band.right, h.band.bottom), if open { p.theme.group_rule } else { p.theme.border_strong });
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

    /// 第 `i` 行（共 `n` 行）该怎么画：鼠标在不在它上面（行本身或行里的按钮）
    fn row(&self, r: &Row, i: usize, n: usize) -> RowLook<'_> {
        RowLook {
            hot: self.hover.and_then(Hit::row_id) == Some(r.id.as_str()),
            hover: self.hover,
            last: i + 1 == n,
            animated: self.animated,
            calm: self.calm,
            flash: self.flash(&r.id, false),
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

/// 一张卡片：项目头和它下面露出来的通用对话栏和行，按卡片此刻的高和托盘裁剪；组内的卡片左边多一道竖线。
/// 被拖着的整张变淡，是聚合落点时罩上聚合提示
fn draw_card(p: &P, at: &CardAt, look: &Look) {
    let (top, bottom) = at.clip;
    if bottom <= top {
        return;
    }
    let outer = rect(at.x, at.y, at.x + at.w, at.y + at.h);
    let grouped = at.group.is_some();
    // 组内卡片左边那道竖线也在裁剪之内
    let shown = rect(at.x - if grouped { GROUP_INDENT } else { 0.0 }, top, at.x + at.w, bottom);
    if at.dragged {
        p.push_layer(&shown, None, DRAGGED_ALPHA);
    }
    unsafe {
        p.dc.PushAxisAlignedClip(&shown, D2D1_ANTIALIAS_MODE_ALIASED);
    }
    p.fill(&outer, p.theme.row);
    if grouped {
        p.fill(&rect(at.x - GROUP_INDENT, at.y, at.x, at.y + at.h), p.theme.border);
    }
    let head = project_head(p, at.c, at.x, at.y, at.w, grouped);
    let open = (at.c.bar.is_some() || !at.c.rows.is_empty()) && at.h > board::CARD_FOLDED_H + board::OPEN_SLACK;
    draw_project_head(p, at.c, &head, open, HeadLook { hot: look.hot(&Key::Project(at.c.id.clone())), hover: look.hover });
    let end = (at.y + at.h).min(bottom);
    if let Some(b) = &at.c.bar {
        let rc = bar_rect(at.x, at.y, at.w);
        if rc.top < end && rc.bottom > top {
            let hot = look.hover.and_then(Hit::bar_id) == Some(at.c.id.as_str());
            let animated = look.animated && layered(at, &rc, false);
            let bar_look = RowLook { hot, hover: look.hover, last: at.c.rows.is_empty(), animated, calm: look.calm, flash: look.flash(&at.c.id, true) };
            bar(p, b, at.c.folder, &at.c.id, &rc, bar_look);
        }
    }
    let bar_h = board::bar_h(at.c);
    let n = at.c.rows.len();
    for (i, r) in at.c.rows.iter().enumerate() {
        let area = row_rect(at.x, at.y, at.w, bar_h, i);
        if area.top >= end {
            break;
        }
        if area.bottom > top {
            let rl = look.row(r, i, n);
            let rl = RowLook { animated: rl.animated && layered(at, &area, r.hidden), ..rl };
            row(p, r, area.left, area.top, area.right - area.left, rl);
        }
    }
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
}

/// 一个分组：托盘底色、分组头（左边是分组的色条），展开时托盘里是组内的卡片，最下面一道比卡片之间粗重的下边线；
/// 是放进分组的落点时托盘罩上浅强调色、四周描强调色；鼠标在分组上时「拆分分组」完全显出来；被拖着的整个变淡。
/// 组内的卡片只画露在列表区里的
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
        // 被拖着的分组没有动效图层（见 `spots`），组内的卡片静止地画
        let look = Look { animated: look.animated && !at.dragged, ..*look };
        for c in at.cards.iter().filter(|c| shows(c.clip.0, c.clip.1, look.area)) {
            draw_card(p, c, &look);
        }
        p.fill(&rect(at.x, outer.bottom - HAIRLINE, outer.right, outer.bottom), p.theme.border_strong);
    }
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

/// 一张卡片的可点区域（内容坐标，裁在露出的部分里；行只算露在列表区 `area` 里的），按先后：折叠按钮、「移出组」、项目头、通用对话栏的按钮和它本身、
/// 各行（行里的「确认」「详情」在行之前）
fn card_hits(p: &P, at: &CardAt, area: (f32, f32), out: &mut Vec<(D2D_RECT_F, Hit)>) {
    let head = project_head(p, at.c, at.x, at.y, at.w, at.group.is_some());
    let key = Key::Project(at.c.id.clone());
    let mut add = |rc: D2D_RECT_F, hit: Hit| out.extend(clip_to(rc, at.clip).map(|rc| (rc, hit)));
    add(head.chev, Hit::Fold(key.clone()));
    if let Some(tool) = head.tool {
        add(tool, Hit::Ungroup(at.c.id.clone()));
    }
    add(head.band, Hit::Head(key));
    if at.c.bar.is_some() {
        let rc = bar_rect(at.x, at.y, at.w);
        add(compose_rect(p, at.c.folder, &rc), Hit::Compose(at.c.id.clone()));
        add(rc, Hit::Bar(at.c.id.clone()));
    }
    let bar_h = board::bar_h(at.c);
    for (i, r) in at.c.rows.iter().enumerate() {
        let row = row_rect(at.x, at.y, at.w, bar_h, i);
        // 滚出列表区、被裁掉的行不排按钮、不造可点区域
        if !shows(row.top, row.bottom, at.clip) || !shows(row.top, row.bottom, area) {
            continue;
        }
        let geom = row_geom(row.left, row.top, row.right - row.left);
        let (confirm, detail) = row_buttons(p, r, &geom, row.top);
        if let Some(rc) = confirm {
            add(rc, Hit::Confirm(r.jump.clone()));
        }
        add(detail, Hit::Detail(r.id.clone()));
        add(row, Hit::Row(r.jump.clone()));
    }
}

/// 一个分组的可点区域（内容坐标），按先后：折叠按钮、「拆分分组」、分组名、分组头，然后是露在列表区 `area` 里的组内卡片的
/// （后画的在前，见 `draw`），最后是整个分组（托盘）
fn group_hits(p: &P, at: &GroupAt, area: (f32, f32), out: &mut Vec<(D2D_RECT_F, Hit)>) {
    let head = group_head(p, at.g, at.x, at.y, at.w);
    let key = Key::Group(at.g.id.clone());
    let clip = (at.y, at.y + at.h);
    let add = |out: &mut Vec<(D2D_RECT_F, Hit)>, rc: D2D_RECT_F, hit: Hit| out.extend(clip_to(rc, clip).map(|rc| (rc, hit)));
    add(out, head.chev, Hit::Fold(key.clone()));
    if let Some(split) = head.tool {
        add(out, split, Hit::Split(at.g.id.clone()));
    }
    add(out, head.name, Hit::Name(at.g.id.clone()));
    add(out, head.band, Hit::Head(key));
    for c in at.cards.iter().rev().filter(|c| shows(c.clip.0, c.clip.1, area)) {
        card_hits(p, c, area, out);
    }
    add(out, rect(at.x, at.y, at.x + at.w, at.y + at.h), Hit::Tray(at.g.id.clone()));
}

/// 卡片 `at` 里占 `area` 的一行（或通用对话栏）放不放动效图层：卡片没被拖着、这一行整个露在卡片（和托盘）里、不是隐藏的行（`hidden`）。
/// 放图层的行，会动的部分主画面不画（见 `state_marks`），`spots` 和画行时都按这里判断
fn layered(at: &CardAt, area: &D2D_RECT_F, hidden: bool) -> bool {
    !at.dragged && !hidden && area.top >= at.clip.0 && area.bottom <= at.clip.1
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
fn spots(views: &[At], scroll: f32, size: (f32, f32), ghost: Option<&D2D_RECT_F>, flashes: &[Flash]) -> Vec<Spot> {
    let (top, bottom) = list_area(size.1);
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
        if let Some(b) = &at.c.bar {
            let area = bar_rect(at.x, at.y, at.w);
            if layered(at, &area, false) {
                put(b.state, area, bar_glyph(b.state).then(|| bar_glyph_at(&area)), popping(&at.c.id, true), true);
            }
        }
        let bar_h = board::bar_h(at.c);
        for (i, r) in at.c.rows.iter().enumerate() {
            let area = row_rect(at.x, at.y, at.w, bar_h, i);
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

/// 跟着鼠标的影子在哪（窗口坐标）：被拖那一块的头栏（项目是折起来的卡片，分组是折起来的分组），横向不动，上沿在 `top`
fn ghost_rect(views: &[At], top: f32) -> Option<D2D_RECT_F> {
    let card = |c: &CardAt| c.dragged.then_some((c.x, c.w, board::CARD_FOLDED_H));
    let found = views.iter().find_map(|at| match at {
        At::Card(c) => card(c),
        At::Group(g) if g.dragged => Some((g.x, g.w, board::GROUP_FOLDED_H)),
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
    for at in views {
        match at {
            At::Card(c) if c.dragged => draw_project_head(p, c.c, &project_head(p, c.c, rc.left, rc.top, w, c.group.is_some()), false, look),
            At::Card(_) => {}
            At::Group(g) if g.dragged => draw_group_head(p, g.g, &group_head(p, g.g, rc.left, rc.top, w), false, look, 1.0),
            At::Group(g) => {
                for c in g.cards.iter().filter(|c| c.dragged) {
                    draw_project_head(p, c.c, &project_head(p, c.c, rc.left, rc.top, w, true), false, look);
                }
            }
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

/// 排出详情抽屉：从窗口右缘滑出（`d.slide` 是进度），撑满窗口高；头栏是标题和「关闭」，下面两段：
/// 工作树的简短名、工作树名、分支和三个按钮，以及它的各个代理会话（只排放得下的）。`size` 是窗口的宽和高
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
    let btn_top = y + SHEET_BTN_GAP;
    let mut x = il;
    let mut buttons = Vec::new();
    let mut button = |hit: Hit, word: &'static str, primary: bool| {
        let bw = p.fonts.width(word, &p.fonts.soft) + 2.0 * SHEET_BTN_PAD_X;
        buttons.push(SheetButton { hit, word, primary, rc: rect(x, btn_top, x + bw, btn_top + SHEET_BTN_H) });
        x += bw + SHEET_BTN_GAP;
    };
    button(Hit::Term(r.jump.clone()), jump, true);
    button(Hit::NameField(r.id.clone()), rename, false);
    // 只有手动取的能清掉（清掉后自动取名可以再给它取）；自动取的要换就改名
    if r.named && !r.auto {
        button(Hit::ClearName(r.id.clone()), clear, false);
    }
    // 主工作区不能隐藏
    if r.hidden {
        button(Hit::Unhide(r.id.clone()), tr("取消隐藏", "Unhide"), false);
    } else if !r.main {
        button(Hit::Hide(r.id.clone()), tr("隐藏", "Hide"), false);
    }
    let info = rect(cl, info_top, cr, btn_top + SHEET_BTN_H + INFO_PAD);

    let terms_top = info.bottom + INFO_GAP;
    let terms_heading = rect(il, terms_top + INFO_PAD, ir, terms_top + INFO_PAD + INFO_TITLE_H);
    let first = terms_heading.bottom + LINE_GAP;
    // 放得下几个：卡片底边不超出窗口底边留出的内边距
    let room = ((h - DRAWER_PAD - INFO_PAD - first) / TERM_H).floor().max(0.0) as usize;
    let terms: Vec<D2D_RECT_F> = (0..r.terminals.len().min(room)).map(|i| rect(cl + HAIRLINE, first + i as f32 * TERM_H, cr - HAIRLINE, first + (i + 1) as f32 * TERM_H)).collect();
    let title = format!("{} · {}", d.project, tr("工作树详情", "Worktree details"));
    Sheet { panel, title, close, info, heading, kvs, buttons, terms_heading, terms }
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
    let (label, color) = agent_label(p.theme, t.kind);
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

/// 抽屉里的按钮：主按钮铺满强调色、字反白加粗，其余透明底描边；悬停时铺控件悬停色
fn sheet_button(p: &P, rc: &D2D_RECT_F, word: &str, primary: bool, hovered: bool) {
    let t = p.theme;
    let (fill, line, fg, font) = if primary {
        (Some(t.accent), t.accent, t.on_accent, &p.fonts.info_bold)
    } else {
        (hovered.then_some(t.hover_ctrl), t.border_strong, if hovered { t.hover_ctrl_text } else { t.text }, &p.fonts.soft)
    };
    if let Some(fill) = fill {
        p.fill_round(rc, R_CTRL, fill);
    }
    p.stroke_round(rc, R_CTRL, line);
    p.put(word, font, &rect(rc.left + SHEET_BTN_PAD_X, rc.top, rc.right - SHEET_BTN_PAD_X + TEXT_SLACK, rc.bottom), fg);
}

/// 画详情抽屉：抽屉的框（见 `drawer_frame`），再照排好的 `s`（见 `sheet`）画两张卡片。`hover` 是这一帧的悬停区域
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

/// 详情抽屉开着时的可点区域（位置来自排好的 `s`），按先后：「关闭」、简短名那一格、按钮、各个代理会话，最后是抽屉左边的暗罩
fn drawer_hits(d: &Drawer, s: &Sheet, size: (f32, f32)) -> Vec<(D2D_RECT_F, Hit)> {
    let mut out = vec![(s.close, Hit::DrawerClose)];
    if let Some(kv) = s.kvs.first() {
        out.push((rect(kv.rc.left - ROW_BTN_PAD_X, kv.rc.top, kv.rc.right, kv.rc.bottom), Hit::NameField(d.row.id.clone())));
    }
    out.extend(s.buttons.iter().map(|b| (b.rc, b.hit.clone())));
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
    let mut x = il;
    let chip_top = sleep_label.bottom + LINE_GAP;
    let mut chips = Vec::new();
    for hours in std::iter::once(None).chain(SLEEP_CHOICES.into_iter().map(Some)) {
        let word = sleep_word(hours);
        let w = chip_w(&word);
        chips.push(Chip { hit: Hit::SleepAfter(hours), word, on: m.policy.sleep_hours == hours, rc: rect(x, chip_top, x + w, chip_top + ROW_BTN_H) });
        x += w + SHEET_BTN_GAP;
    }
    let mut y = chip_top + ROW_BTN_H + LINE_GAP;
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

/// 底栏右端：占用的字的位置，和「显示隐藏」按钮（隐藏了工作树才有）的位置、上面的字。`y` 是底栏的上沿，`w` 是窗口宽
fn status_right(p: &P, scene: &Scene, y: f32, w: f32) -> (D2D_RECT_F, Option<(D2D_RECT_F, String)>) {
    let usage_w = if scene.usage.is_empty() { 0.0 } else { p.fonts.width(scene.usage, &p.fonts.count) };
    let usage = rect(w - STATUS_PAD_X - usage_w, y, w - STATUS_PAD_X, y + STATUS_H);
    let toggle = (scene.hidden > 0).then(|| {
        let word = show_hidden_word(scene.show_hidden, scene.hidden);
        let bw = p.fonts.width(&word, &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
        let right = if usage_w > 0.0 { usage.left - ITEM_GAP } else { w - STATUS_PAD_X };
        let mid = y + STATUS_H / 2.0;
        (rect(right - bw, mid - ROW_BTN_H / 2.0, right, mid + ROW_BTN_H / 2.0), word)
    });
    (usage, toggle)
}

/// 底栏左端连接状态的字
fn status_word(online: bool) -> &'static str {
    if online { tr("Orca 已连接", "Orca connected") } else { tr("Orca 未运行", "Orca is not running") }
}

/// 底栏中间放提示或报告路径的地方：连接状态的字之后，到「显示隐藏」（或占用）之前。`y` 是底栏的上沿，`w` 是窗口宽
fn status_middle(p: &P, scene: &Scene, online: bool, y: f32, w: f32) -> D2D_RECT_F {
    let text_left = STATUS_PAD_X + STATUS_DOT + STATUS_DOT_GAP;
    let left = text_left + p.fonts.width(status_word(online), &p.fonts.status) + 2.0 * STATUS_PAD_X;
    let (usage, toggle) = status_right(p, scene, y, w);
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

/// 底栏：Orca 的连接状态（状态点加文字）；右端是占用和「显示隐藏」（见 `status_right`），有提示时显示在中间，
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
    let (usage, toggle) = status_right(p, scene, y, w);
    if !scene.usage.is_empty() {
        p.put(scene.usage, &p.fonts.count, &usage, p.theme.muted);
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

/// 画整个窗口：四周的细边线、顶栏、可滚动的列表（顶层的项目卡片和分组）、底栏。先排出这一帧的可点区域，鼠标下的那一个就是这一帧的悬停，再照它画；
/// 返回可点区域、内容总高、这个悬停区域，以及要呼吸、旋转的位置。`scene` 是要画的块，连同过渡动画和拖动；
/// `scroll` 是滚动量（DIP，滚动动画中带小数），先收回到内容之内再取整到整个设备像素，画面、可点区域和要呼吸旋转的位置都按取整后的位置；
/// 列表里只画露在列表区里的块和组内卡片。`cursor` 是此刻鼠标在窗口里的位置（DIP，鼠标不在窗口里时为空），`size` 是窗口客户区的宽和高。
/// Orca 在线时，那些位置上的竖轨和圆环留给动效图层画；不在线时列表里没有悬停，竖轨和圆环静止地画出来，没有要呼吸、旋转的位置。
/// 拖动时没有悬停：插入处让出空隙并画插入线，聚合、放进分组的落点有提示，被拖的那一块变淡，影子跟着鼠标。画完丢掉这一帧没用到的排好的文字
pub fn draw(p: &P, scene: &Scene, online: bool, notice: Option<&str>, scroll: f32, cursor: Option<(f32, f32)>, size: (f32, f32)) -> Frame {
    let (w, h) = size;
    let drag = scene.drag;
    // 拖动时插入处让出空隙；过渡动画中每块在动画走到的位置
    let (gap, placed) = board::layout(scene.blocks, drag.and_then(|d| d.target.as_ref()), scene.tween);
    let content_h = board::content_height(&placed);
    // 画面停在整个设备像素上：滚动动画给出的小数位置会让文字每帧落在不同的亚像素上
    let scroll = shown_scroll(scroll, content_h, h, p.scale());
    let (top, bottom) = list_area(h);
    let views = lay_out(scene.blocks, &placed, w, drag.map(|d| &d.key));
    // 列表区露出的内容范围：只画、只算露在这里面的
    let area = (scroll, scroll + bottom - top);
    let shown = |at: &&At| {
        let (t, b) = at.extent();
        shows(t, b, area)
    };

    // 可点区域：顶栏的四个按钮、筛选栏、滚动条的滑块，和露在筛选栏与底栏之间的头栏按钮、头栏、对话栏、各行（各带着它那一行的跳转目标）。按先后找，头栏上的按钮在头栏之前。
    // 后画的块盖在先画的上面（过渡动画中两块会叠在一起），列表的可点区域按画的反序排：点到的总是看得见的那一块。
    // 抽屉（详情、托管）开着时只有抽屉和它左边的暗罩；设置弹层开着时只有弹层、设置按钮和弹层以外（点了只关弹层）
    let (settings, min, close) = button_rects(w);
    // 筛选栏的页签、抽屉各排一次，画和可点区域共用
    let tabs = tab_rects(p, scene.counts, scene.filter.state);
    let sheet = scene.drawer.as_ref().map(|d| sheet(p, d, size));
    let manage = scene.manage.as_ref().map(|m| manage_sheet(p, m, size));
    let hits = if let (Some(d), Some(s)) = (&scene.drawer, &sheet) {
        drawer_hits(d, s, size)
    } else if let Some(s) = &manage {
        manage_hits(s, size)
    } else if scene.popover {
        let pop = popover_rect(w);
        let mut hits: Vec<(D2D_RECT_F, Hit)> = OPTS.iter().enumerate().map(|(i, o)| (opt_rect(&pop, i), Hit::Opt(*o))).collect();
        hits.push((settings, Hit::Settings));
        hits.push((rect(0.0, 0.0, w, h), Hit::Dismiss));
        hits
    } else {
        let mut local = Vec::new();
        for at in views.iter().rev().filter(shown) {
            match at {
                At::Card(c) => card_hits(p, c, area, &mut local),
                At::Group(g) => group_hits(p, g, area, &mut local),
            }
        }
        let new_group = new_group_rect(p, &settings);
        let manage = manage_rect(p, &new_group);
        let mut hits = vec![(cleanup_rect(p, &manage, scene.cleaning), Hit::Cleanup), (manage, Hit::Manage), (new_group, Hit::NewGroup), (settings, Hit::Settings), (min, Hit::Minimize), (close, Hit::Close)];
        if let (_, Some((rc, _))) = status_right(p, scene, bottom, w) {
            hits.push((rc, Hit::ShowHidden));
        }
        if let Some((rc, _)) = report_link(p, scene, online, notice, bottom, w) {
            hits.push((rc, Hit::Report));
        }
        toolbar_hits(&tabs, w, scene.filter, &mut hits);
        if scene.blocks.is_empty() && scene.filter.active() {
            hits.push((clear_filter_rect(p, w, top, bottom), Hit::ClearFilter));
        }
        // 滚动条的滑块排在列表之前：盖在行的右端上，按到的是滑块
        if let Some((thumb_top, len)) = thumb_span(content_h, scroll, h) {
            hits.push((rect(w - SCROLLBAR_GRAB, thumb_top, w, thumb_top + len), Hit::Scrollbar));
        }
        hits.extend(to_window(local, scroll, h));
        hits
    };
    let hover = if drag.is_some() {
        None
    } else if scene.thumb_held {
        Some(Hit::Scrollbar)
    } else {
        cursor.and_then(|(x, y)| hit_at(&hits, x, y)).cloned()
    };
    let list_hover = hover.as_ref().filter(|hit| online && !hit.outside_list());
    // 动效图层叠在整个画面之上：弹层、抽屉开着时会盖住它们，这时也静止地画
    let animated = online && !scene.calm && !scene.popover && scene.drawer.is_none() && scene.manage.is_none();
    let look = Look {
        hover: list_hover,
        animated,
        calm: scene.calm,
        target: drag.and_then(|d| d.target.as_ref()),
        cursor: cursor.filter(|&(_, y)| online && drag.is_none() && y >= top && y < bottom).map(|(x, y)| (x, y - top + scroll)),
        area,
        flashes: scene.flashes,
    };
    let ghost = drag.and_then(|d| ghost_rect(&views, d.ghost_top));
    let spots = if animated { spots(&views, scroll, size, ghost.as_ref(), scene.flashes) } else { Vec::new() };

    // 铺上底色；列表裁在顶栏和底栏之间，按滚动量整体上移
    unsafe {
        p.dc.Clear(Some(&p.theme.bg));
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
    unsafe {
        p.dc.SetTransform(&Matrix3x2::identity());
    }
    if scene.blocks.is_empty() && !online {
        p.put(tr("Orca 未运行", "Orca is not running"), &p.fonts.center, &rect(0.0, top, w, bottom), p.theme.muted);
    } else if scene.blocks.is_empty() && scene.filter.active() {
        // 筛选后什么都没有：一句说明，下面是「清除筛选」
        let mid = (top + bottom) / 2.0;
        p.put(tr("没有匹配的工作树", "No matching worktrees"), &p.fonts.center, &rect(0.0, mid - TITLE_H - LINE_GAP, w, mid - LINE_GAP), p.theme.muted);
        let rc = clear_filter_rect(p, w, top, bottom);
        mini_button(p, &rc, clear_filter_word(), false, hover.as_ref() == Some(&Hit::ClearFilter), 1.0);
        if !online {
            p.fill(&rect(0.0, top, w, bottom), faded(p.theme.bg, OFFLINE_VEIL));
        }
    } else if !online {
        // 断线后保留最后的内容，整体罩上一层底色变弱
        p.fill(&rect(0.0, top, w, bottom), faded(p.theme.bg, OFFLINE_VEIL));
    }
    // 滚动条的滑块：鼠标移上去、按住拖时变宽变深
    if let Some((thumb_top, len)) = thumb_span(content_h, scroll, h) {
        let (bw, color) = if hover == Some(Hit::Scrollbar) { (SCROLLBAR_HOT_W, p.theme.muted) } else { (SCROLLBAR_W, p.theme.faint) };
        let left = w - SCROLLBAR_MARGIN - bw;
        p.fill_round(&rect(left, thumb_top, left + bw, thumb_top + len), bw / 2.0, color);
    }
    unsafe {
        p.dc.PopAxisAlignedClip();
    }

    // Orca 断开时「新建分组」点了没用，悬停也不亮
    let lit = hover.as_ref().filter(|hit| online || hit.works_offline());
    topbar(p, w, lit, scene.popover, scene.cleaning, scene.top_hint);
    toolbar(p, &tabs, w, scene.filter, lit);
    statusbar(p, scene, online, notice, bottom, w, lit);
    if scene.popover {
        popover(p, w, scene.calm, scene.auto_name, lit);
    }
    if let (Some(d), Some(s)) = (&scene.drawer, &sheet) {
        drawer(p, d, s, size, lit);
    }
    if let (Some(m), Some(s)) = (&scene.manage, &manage) {
        manage_drawer(p, m, s, size, lit);
    }
    p.stroke_round(&rect(0.0, 0.0, w, h), 0.0, p.theme.win_border);
    p.fonts.forget_unused();
    Frame { hits, content_h, hover, spots }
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
    fn topbar_buttons_are_theme_minimize_close_from_left_to_right_at_right_end() {
        let (theme, min, close) = button_rects(580.0);
        assert_eq!(close.right, 580.0 - TOPBAR_PAD);
        assert_eq!(close.right - close.left, BTN_W);
        assert_eq!(min.right, close.left - BTN_GAP);
        assert_eq!(theme.right, min.left - BTN_GAP);
        assert_eq!(theme.right - theme.left, BTN_W);
        // 垂直居中，高度等于按钮高
        assert_eq!(close.top, (TOPBAR_H - BTN_H) / 2.0);
        assert_eq!(close.bottom - close.top, BTN_H);
        assert_eq!((min.top, min.bottom), (close.top, close.bottom));
        assert_eq!((theme.top, theme.bottom), (close.top, close.bottom));
        // 命中测试：按钮内部算，右下边界不算
        assert!(inside(&close, close.left + 1.0, close.top + 1.0));
        assert!(!inside(&close, close.right, close.top + 1.0));
        assert!(!inside(&min, 10.0, 10.0));
        assert!(!inside(&theme, min.left, min.top + 1.0));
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

    /// 有 `rows` 行、展开着的卡片的高
    fn card_h(rows: usize) -> f32 {
        HEAD_H + rows as f32 * ROW_H
    }

    /// 平铺的卡片滚到 `scroll` 时要呼吸、旋转的位置
    fn spots_of(cards: &[Card], scroll: f32, size: (f32, f32)) -> Vec<Spot> {
        let b = blocks(cards);
        let placed = board::place(&b, None);
        spots(&lay_out(&b, &placed, size.0, None), scroll, size, None, &[])
    }

    #[test]
    fn row_geom_shares_edges_between_head_and_rows() {
        // 最窄 420、默认 580，卡片通栏，宽就是窗口宽
        for window in [420.0, 580.0] {
            let (x, w) = card_span(window);
            assert_eq!((x, w), (0.0, window));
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
        assert_eq!(card_h(0), HEAD_H);
        assert_eq!(card_h(3), HEAD_H + 3.0 * ROW_H);
        // 第 0 行紧接项目头（有通用对话栏时接在它下面），之后每行一个行高；左右撑满卡片
        let first = row_rect(0.0, 100.0, 552.0, 0.0, 0);
        assert_eq!((first.left, first.top, first.right, first.bottom), (0.0, 100.0 + HEAD_H, 552.0, 100.0 + HEAD_H + ROW_H));
        assert_eq!(row_rect(0.0, 100.0, 552.0, 0.0, 2).top, first.top + 2.0 * ROW_H);
        assert_eq!(row_rect(0.0, 100.0, 552.0, BAR_H, 0).top, bar_rect(0.0, 100.0, 552.0).bottom);
        // 卡片一张紧接一张，从内容顶上排起
        assert_eq!(card_tops(&[card_of(0, 1), card_of(1, 0), card_of(2, 2)]), [0.0, card_h(1), card_h(1) + card_h(0)]);
        assert_eq!(content_height(&[]), 0.0);
        assert_eq!(content_height(&[card_of(0, 1)]), card_h(1) + LIST_PAD_BOTTOM);
        assert_eq!(content_height(&[card_of(0, 1), card_of(1, 0), card_of(2, 2)]), card_h(1) + card_h(0) + card_h(2) + LIST_PAD_BOTTOM);
    }

    #[test]
    fn scroll_is_clamped_inside_content() {
        let win_h = 800.0;
        let view_h = win_h - TOPBAR_H - TOOLBAR_H - STATUS_H;
        // 内容比列表区矮：不能滚
        assert_eq!(max_scroll(view_h - 10.0, win_h), 0.0);
        assert_eq!(clamp_scroll(50.0, view_h - 10.0, win_h), 0.0);
        // 内容高出 300：最多滚 300，两端夹住
        assert_eq!(max_scroll(view_h + 300.0, win_h), 300.0);
        assert_eq!(clamp_scroll(-20.0, view_h + 300.0, win_h), 0.0);
        assert_eq!(clamp_scroll(120.0, view_h + 300.0, win_h), 120.0);
        assert_eq!(clamp_scroll(999.0, view_h + 300.0, win_h), 300.0);
        // 窗口被拉高、内容变少后，之前的滚动量收回到范围内
        assert_eq!(clamp_scroll(300.0, view_h + 100.0, win_h), 100.0);
        // 窗口矮到放不下顶栏和底栏：不出现负数
        assert_eq!(max_scroll(500.0, 50.0), 500.0);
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
        let (top, bottom) = (TOPBAR_H + TOOLBAR_H, win_h - STATUS_H);
        let cards = [card_of(0, 4), card_of(1, 4)];
        // 按内容坐标排出每一行的可点区域（和 draw 的排法相同）
        let mut local = Vec::new();
        for (c, y) in cards.iter().zip(card_tops(&cards)) {
            local.extend(c.rows.iter().enumerate().map(|(i, r)| (row_rect(0.0, y, 400.0, 0.0, i), Hit::Row(r.jump.clone()))));
        }
        let first_top = row_rect(0.0, 0.0, 400.0, 0.0, 0).top;
        let total = local.len();
        let first_row = Hit::Row(open("wt-0-0"));
        for scroll in [0.0, 37.0, 258.0] {
            let hits = to_window(local.clone(), scroll, win_h);
            assert!(!hits.is_empty() && hits.len() <= total);
            for (rc, hit) in &hits {
                assert!(matches!(hit, Hit::Row(..)));
                assert!(rc.top >= top && rc.bottom <= bottom, "scroll {scroll}: {} {}", rc.top, rc.bottom);
                assert!(rc.bottom > rc.top);
            }
        }
        // 滚动 0：第一行紧接筛选栏之下，高度没被裁
        let first = &to_window(local.clone(), 0.0, win_h)[0];
        assert_eq!(first.1, first_row);
        assert_eq!((first.0.top, first.0.bottom), (top + first_top, top + first_top + ROW_H));
        // 滚到第一行刚好露出一半：只留下露出的那一半，被裁在筛选栏下沿
        let half = first_top + ROW_H / 2.0;
        let hits = to_window(local.clone(), half, win_h);
        assert_eq!(hits[0].1, first_row);
        assert_eq!(hits[0].0.top, top);
        assert_eq!(hits[0].0.bottom, top + ROW_H / 2.0);
        // 滚得更多：完全滚出去的行不再可点
        let gone = to_window(local, first_top + ROW_H, win_h);
        assert!(gone.iter().all(|(_, hit)| *hit != first_row));
    }

    /// 界面用的字体（测试里量文字宽度用）
    fn test_fonts() -> Fonts {
        let dw: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        Fonts::new(&dw)
    }

    /// 在一块 `size` 大、不显示的透明位图上画一次（软件渲染设备，不开窗口，1 DIP 就是 1 像素）；`dark` 选暗色或亮色主题。
    /// 返回 `paint` 的结果和画出来的像素（每个像素 4 字节 BGRA 读成一个数，从上到下一行接一行）
    fn render<T>(size: (f32, f32), dark: bool, paint: impl FnOnce(&P) -> T) -> (T, Vec<u32>) {
        render_with(&test_fonts(), size, dark, 1.0, paint)
    }

    /// 同 `render`，但用给定的字体（连同它留着的排好的文字），按缩放 `scale` 画：`size` 是 DIP，位图是 `size` 乘缩放那么多像素
    fn render_with<T>(fonts: &Fonts, size: (f32, f32), dark: bool, scale: f32, paint: impl FnOnce(&P) -> T) -> (T, Vec<u32>) {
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
    fn rgb(pixels: &[u32], w: f32, (x, y): (f32, f32)) -> [i32; 3] {
        let v = pixels[y as usize * w as usize + x as usize];
        [(v >> 16) as i32 & 0xFF, (v >> 8) as i32 & 0xFF, v as i32 & 0xFF]
    }

    /// 颜色 `fg` 以不透明度 `alpha` 盖在不透明的 `bg` 上，得到的红、绿、蓝
    fn over(fg: D2D1_COLOR_F, alpha: f32, bg: D2D1_COLOR_F) -> [i32; 3] {
        let a = alpha * fg.a;
        [(fg.r, bg.r), (fg.g, bg.g), (fg.b, bg.b)].map(|(f, b)| ((f * a + b * (1.0 - a)) * 255.0).round() as i32)
    }

    /// 两个颜色每个通道相差都不超过 `tolerance`
    fn near(a: [i32; 3], b: [i32; 3], tolerance: i32) -> bool {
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
        let top = list_area(size.1).0;
        let (x, _) = card_span(size.0);
        let head_y = top + placed[0].span.y + HEAD_H / 2.0;
        let row_y = top + placed[0].span.y + HAIRLINE + HEAD_H + ROW_H / 2.0;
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
        let top = list_area(size.1).0;
        let (x, _) = card_span(size.0);
        let row_y = top + first.y + HAIRLINE + HEAD_H + ROW_H / 2.0;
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
        let top = list_area(size.1).0 + card_tops(&cards)[1];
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
            for button in [Hit::Settings, Hit::Minimize, Hit::Close] {
                assert!(frame.hits.iter().any(|(_, hit)| *hit == button), "{button:?}");
            }
        }
    }

    #[test]
    fn settings_button_shows_a_gear_and_while_its_popover_is_open_only_the_options_are_clickable() {
        let size = (580.0, 600.0);
        let (button, ..) = button_rects(size.0);
        let (cx, cy) = center_of(&button);
        let k = GEAR_ICON / ICON_GRID;
        // 齿轮小圆圈上的一点，和圆圈中间空着的一点
        let (on_ring, in_gap) = ((cx, cy - GEAR_R * k), (cx - 0.5, cy - 0.5));
        let b = blocks(&[card_of(0, 2)]);
        let row_y = list_area(size.1).0 + HEAD_H + ROW_H / 2.0;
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

            // 弹层开着：四项从上到下；设置按钮再点一下收起；别处（列表、筛选栏、最小化）都只是收起弹层
            let open = Scene { popover: true, ..Scene::still(&b) };
            let (frame, pixels) = render(size, dark, |p| draw(p, &open, true, None, 0.0, None, size));
            let pop = popover_rect(size.0);
            for (i, o) in OPTS.into_iter().enumerate() {
                let (x, y) = center_of(&opt_rect(&pop, i));
                assert_eq!(hit_at(&frame.hits, x, y), Some(&Hit::Opt(o)));
            }
            assert_eq!(hit_at(&frame.hits, cx, cy), Some(&Hit::Settings));
            let (_, min, _) = button_rects(size.0);
            for (x, y) in [(40.0, row_y), (40.0, TOPBAR_H + TOOLBAR_H / 2.0), center_of(&min)] {
                assert_eq!(hit_at(&frame.hits, x, y), Some(&Hit::Dismiss), "({x}, {y})");
            }
            // 弹层盖在列表上：它里面是弹层的底色，不是列表的底色
            let inside_pop = (pop.left + POP_PAD / 2.0, (pop.top + pop.bottom) / 2.0);
            assert!(near(rgb(&pixels, size.0, inside_pop), over(theme.popover, 1.0, theme.popover), 3), "暗色 {dark}：{:?}", rgb(&pixels, size.0, inside_pop));
        }
    }

    #[test]
    fn option_values_name_the_current_setting_and_language_stays_findable_in_both_languages() {
        assert_eq!(opt_words(Opt::Theme, true, false, false), ("界面主题", "暗色"));
        assert_eq!(opt_words(Opt::Theme, false, false, false).1, "亮色");
        assert_eq!(opt_words(Opt::Motion, true, false, false), ("高亮模式", "柔和呼吸"));
        assert_eq!(opt_words(Opt::Motion, true, true, false).1, "静默省电");
        assert_eq!(opt_words(Opt::Lang, true, false, false), ("语言/Language", "中文/Chinese"));
        assert_eq!(opt_words(Opt::AutoName, true, false, false), ("自动取名", "关"));
        assert_eq!(opt_words(Opt::AutoName, true, false, true).1, "开");
        crate::config::set_lang(Some(true));
        assert_eq!(opt_words(Opt::Lang, true, false, false), ("语言/Language", "English"));
        assert_eq!(opt_words(Opt::Motion, true, true, false), ("Highlight", "Still"));
        assert_eq!(opt_words(Opt::AutoName, true, false, true), ("Auto names", "On"));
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
            let (settings, ..) = button_rects(w);
            let manage_left = settings.left - BTN_GAP - word_w(new_group_word()) - BTN_GAP - word_w(manage_word());
            let surface = over(theme.chrome, 1.0, theme.chrome);
            let mut gap = (name_end as i32 + 1..manage_left as i32 - 1).flat_map(|x| (4..(TOPBAR_H - HAIRLINE) as i32 - 1).map(move |y| (x as f32, y as f32)));
            assert_eq!(gap.any(|pt| !near(rgb(&pixels, w, pt), surface, 8)), shown, "窗口宽 {w}");
        }
    }

    #[test]
    fn project_head_counts_confirm_and_unread_rows_only_when_present_and_always_the_worktrees() {
        let shown = badges;
        assert_eq!(shown(0, 0), []);
        assert_eq!(shown(2, 0), [(RowState::Confirm, "2".to_string())]);
        assert_eq!(shown(2, 1), [(RowState::Confirm, "2".to_string()), (RowState::Unseen, "1".to_string())]);
        assert_eq!(shown(0, 1), [(RowState::Unseen, "1".to_string())]);
        // 名字后面总有工作树数；「树」随界面语言变，只比数字
        let trees = |c: &Card| trees_word(c).split(' ').next().unwrap_or_default().to_string();
        assert_eq!(trees(&card_of(0, 3)), "3");
        assert_eq!(trees(&card_of(0, 0)), "0");
    }

    #[test]
    fn second_line_shows_the_branch_after_the_worktree_and_only_the_worktree_without_a_branch() {
        let fonts = test_fonts();
        let theme = Theme::new(true);
        let size = (580.0, 400.0);
        let mut c = card_of(0, 2);
        c.rows[0].dir = "demo".into();
        c.rows[0].branch = Some("demo".into());
        c.rows[1].dir = "demo".into();
        let (frame, pixels) = draw_offscreen(&[c], true, None, size);
        let tops: Vec<f32> = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).map(|(rc, _)| rc.top).collect();
        let left = RAIL_W + SLOT_W;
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

    /// 状态为 `state`、上沿在 `y`（窗口坐标）、宽 `w` 的一行该有的动效位置
    fn row_spots(state: RowState, y: f32, w: f32) -> Vec<Spot> {
        let h = ROW_H - HAIRLINE;
        let full = |kind| Spot { kind, x: 0.0, y, w, h };
        let rail = |kind| Spot { kind, x: 0.0, y, w: RAIL_W, h };
        let (cx, cy) = row_geom(0.0, y, w).glyph;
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
        let views = lay_out(&b, &placed, size.0, None);
        let diamonds = |secs: f32| spots(&views, 0.0, size, None, &[flash("wt-0-0", FlashKind::Confirm, secs)]).iter().filter(|s| s.kind == SpotKind::Diamond).count();
        // 轻弹期间菱形不放图层，轻弹完了交给图层
        assert_eq!(diamonds(0.1), 0);
        assert_eq!(diamonds(POP_SECS + 0.01), 1);
        // 主画面正好反过来：轻弹期间图形中心是菱形的颜色，之后只剩行的底色
        let center = row_geom(0.0, list_area(size.1).0 + HEAD_H, size.0).glyph;
        let at = |secs: f32| {
            let fl = [flash("wt-0-0", FlashKind::Confirm, secs)];
            let scene = Scene { flashes: &fl, ..Scene::still(&b) };
            let (_, pixels) = render(size, true, |p| draw(p, &scene, true, None, 0.0, None, size));
            rgb(&pixels, size.0, center)
        };
        let ground = over(theme.claude_row, 1.0, theme.claude_row);
        let plain = over(theme.row, 1.0, theme.row);
        let after = at(POP_SECS + 0.01);
        assert!(near(after, plain, 3) || near(after, ground, 3), "{after:?}");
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
        let center = row_geom(0.0, list_area(size.1).0 + HEAD_H, size.0).glyph;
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
        let rail = (1.0, list_area(size.1).0 + HEAD_H + ROW_H / 2.0);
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
        // 第 i 行的上沿（窗口坐标，滚动 0）：顶栏、筛选栏、项目头之下一行接一行
        let list_top = TOPBAR_H + TOOLBAR_H;
        let row_top = |i: usize| list_top + HEAD_H + i as f32 * ROW_H;
        let all = |shift: f32, from: usize| states.iter().enumerate().skip(from).flat_map(|(i, &s)| row_spots(s, row_top(i) - shift, size.0)).collect::<Vec<_>>();
        // 待确认：内缘微光、竖轨、菱形、外框；运行中：竖轨光段、圆环；完成未看：内缘微光、微环、外框；空闲、休眠没有
        assert_eq!(spots_of(&cards, 0.0, size), all(0.0, 0));
        // 第一行滚出去一半：还在，位置跟着上移；整行滚出去就不算了
        let first = row_top(0) - list_top;
        let half = spots_of(&cards, first + ROW_H / 2.0, size);
        assert_eq!(half, all(first + ROW_H / 2.0, 0));
        assert_eq!(half[0].y, list_top - ROW_H / 2.0);
        assert_eq!(spots_of(&cards, first + ROW_H, size), all(first + ROW_H, 1));
        // 窗口矮到最后一行落在底栏之下：不算
        let short = (580.0, row_top(5) + STATUS_H);
        assert_eq!(spots_of(&cards, 0.0, short).len(), all(0.0, 0).len() - row_spots(RowState::Confirm, 0.0, size.0).len());
    }

    #[test]
    fn while_orca_is_online_the_moving_parts_of_each_state_are_left_to_the_motion_layers() {
        let size = (580.0, 600.0);
        let cards = [card_with(&[RowState::Confirm, RowState::Running])];
        for online in [true, false] {
            let (frame, pixels) = draw_offscreen(&cards, online, None, size);
            assert_eq!(frame.spots, if online { spots_of(&cards, 0.0, size) } else { Vec::new() }, "在线 {online}");
            let rows: Vec<f32> = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).map(|(rc, _)| rc.top).collect();
            let at = |pt| rgb(&pixels, size.0, pt);
            // 待确认行：外框和内缘微光左右对称、照样画在主画面上；竖轨上的像素和右边缘对称位置的一样，就是没画竖轨
            let rail_x = RAIL_W - 1.0;
            let mid = rows[0] + ROW_H / 2.0;
            let (left, right) = (at((rail_x, mid)), at((size.0 - 1.0 - rail_x, mid)));
            assert_eq!(near(left, right, 2), online, "竖轨，在线 {online}：{left:?} {right:?}");
            // 运行中行：圆环顶上（亮色那段）的像素和图标位里圆环外的一样，就是没画圆环
            let (cx, cy) = (RAIL_W + SLOT_W / 2.0, rows[1] + ROW_PAD_T + TITLE_H / 2.0);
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
        let (top, bottom) = list_area(win_h);
        let view_h = bottom - top;
        // 内容放得下：没有滚动条，拖也不滚
        assert_eq!(thumb_span(view_h, 0.0, win_h), None);
        assert_eq!(thumb_scroll(view_h, top + 50.0, win_h), 0.0);
        // 内容是列表区的 4 倍：滑块长四分之一，滚到顶时贴着列表区上沿，滚到底时贴着下沿
        let content = 4.0 * view_h;
        let most = max_scroll(content, win_h);
        assert_eq!(thumb_span(content, 0.0, win_h), Some((top, view_h / 4.0)));
        let (end, len) = thumb_span(content, most, win_h).unwrap();
        assert!((end + len - bottom).abs() < 1e-3);
        // 滑块拖到哪，列表就滚到让滑块正好画在那里的位置
        for scroll in [0.0, 37.0, most / 2.0, most] {
            let (at, _) = thumb_span(content, scroll, win_h).unwrap();
            assert!((thumb_scroll(content, at, win_h) - scroll).abs() < 1e-3, "滚动量 {scroll}");
        }
        // 拖过两头：停在顶、底
        assert_eq!(thumb_scroll(content, top - 200.0, win_h), 0.0);
        assert_eq!(thumb_scroll(content, bottom + 200.0, win_h), most);
        // 内容很长：滑块不短于最短长度，照样拖得到底
        let long = 100.0 * view_h;
        assert_eq!(thumb_span(long, 0.0, win_h).map(|(_, len)| len), Some(SCROLLBAR_MIN));
        assert_eq!(thumb_scroll(long, bottom - SCROLLBAR_MIN, win_h), max_scroll(long, win_h));
    }

    #[test]
    fn while_the_list_can_scroll_its_thumb_is_grabbed_ahead_of_the_rows_and_widens_under_the_cursor() {
        let size = (580.0, 400.0);
        let theme = Theme::new(true);
        let cards: Vec<Card> = (0..4).map(|i| named_card(i, &[RowState::Idle, RowState::Idle])).collect();
        let (frame, rest) = draw_offscreen(&cards, true, None, size);
        let (thumb_top, len) = thumb_span(content_height(&cards), 0.0, size.1).expect("内容比列表区高");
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
        let top = list_area(size.1).0 + HAIRLINE + HEAD_H;
        let (asleep, running) = (top + tops[0] + ROW_H * 1.5, top + tops[1] + ROW_H * 0.5);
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
        let bottom = max_scroll(content_height(&cards), size.1);
        // 每张卡片高 174（项目头 30 + 两行 144），一张紧挨一张，列表区高 502：滚动 0 时露出前三张，滚到底时露出后三张
        let shown = |fonts: &Fonts| (0..8).filter(|i| laid_out(fonts, &format!("card-{i}"))).collect::<Vec<_>>();
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &cards, true, None, 0.0, None, size));
        assert_eq!(shown(&fonts), [0, 1, 2]);
        render_with(&fonts, size, true, 1.0, |p| draw_cards(p, &cards, true, None, bottom, None, size));
        assert_eq!(shown(&fonts), [5, 6, 7]);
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
        let (top, bottom) = list_area(size.1);
        let (card_x, card_w) = card_span(size.0);
        // 第 2 张卡片的第一行滚出去一半（被顶栏切开），第 5 张卡片的第一行被底栏切开
        let scroll = tops[1] + HEAD_H + ROW_H / 2.0;
        let (frame, pixels) = draw_at(&cards, scroll, size);
        // 可点区域：每一行按滚动量上移，裁在列表区里，完全滚出去的不算；各带自己那一行的跳转目标
        let mut expected = Vec::new();
        for (c, &y) in cards.iter().zip(&tops) {
            for (i, r) in c.rows.iter().enumerate() {
                let rc = row_rect(card_x, y + top - scroll, card_w, 0.0, i);
                if rc.bottom > top && rc.top < bottom {
                    expected.push((rect(rc.left, rc.top.max(top), rc.right, rc.bottom.min(bottom)), Hit::Row(r.jump.clone())));
                }
            }
        }
        let rows = drawn_rows(&frame);
        assert_eq!(rows, expected);
        assert_eq!((rows[0].0.top, rows[0].0.bottom, &rows[0].1), (top, top + ROW_H / 2.0, &Hit::Row(open("wt-1-0"))));
        assert_eq!(rows.last().map(|(rc, hit)| (rc.bottom, hit.clone())), Some((bottom, Hit::Row(open("wt-4-0")))));
        // 被切开的那一行照样有动效，位置在顶栏下沿之上半行
        assert_eq!(frame.spots[..4], row_spots(RowState::Confirm, top - ROW_H / 2.0, card_w)[..]);
        assert_eq!(card_x, 0.0);
        // 两头被切开的卡片都画了：顶栏下面、底栏上面都是行的底色，不是列表的底色
        let row = over(theme.row, 1.0, theme.row);
        assert!(near(rgb(&pixels, size.0, (300.0, top + 2.0)), row, 2));
        assert!(near(rgb(&pixels, size.0, (300.0, bottom - 2.0)), row, 2));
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
        // 125% 缩放：列表相对滚动 0 移动的距离是整数个像素
        let fonts = test_fonts();
        let at = |scroll: f32| render_with(&fonts, size, true, 1.25, |p| draw_cards(p, &cards, true, None, scroll, None, size)).0;
        let (still, moved) = (at(0.0), at(10.3));
        assert!(!still.spots.is_empty() && still.spots.len() == moved.spots.len());
        for (a, b) in still.spots.iter().zip(&moved.spots) {
            let shift = (a.y - b.y) * 1.25;
            assert!((shift - shift.round()).abs() < 1e-3 && (a.y - b.y - 10.3).abs() <= 0.4 + 1e-4, "移动了 {shift} 像素");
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
        // 项目头是自己的底色，展开时最下面一像素是项目头的细线
        let head_top = TOPBAR_H + TOOLBAR_H;
        assert!(near(at((200.0, head_top + 2.0)), over(theme.proj_head, 1.0, theme.proj_head), 2));
        assert!(near(at((200.0, head_top + HEAD_H - 1.0)), over(theme.proj_rule, 1.0, theme.proj_head), 2));
    }
}
