//! 设计令牌：两套调色板（柔和石墨暗色、瓷白亮色）、字体名、尺寸，以及呼吸、旋转、平滑滚动的快慢。绘制代码只引用这里的字段和常量，不写色值和魔数。

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

/// 字体：不随程序带字体文件。界面文字用 Windows 11 自带的 Segoe UI Variable
pub const FONT_UI: &str = "Segoe UI Variable Text";
pub const FONT_DISPLAY: &str = "Segoe UI Variable Display";
/// 等宽文字首选 Cascadia Mono；它不在 Windows 11 的系统组件里，不是每台机器都装着（常随开发工具装上），没有时用系统自带的 Consolas
pub const FONT_MONO: &str = "Cascadia Mono";
pub const FONT_MONO_FALLBACK: &str = "Consolas";
/// 汉字回退字体：Segoe UI 系列不含汉字，统一落到它，避免系统挑出风格不一的字体
pub const FONT_CJK: &str = "Microsoft YaHei UI";

/// 字号（DIP）
pub const SIZE_BRAND: f32 = 14.5;
pub const SIZE_SUB: f32 = 11.5;
pub const SIZE_PROJECT: f32 = 13.5;
pub const SIZE_COUNT: f32 = 11.0;
pub const SIZE_TITLE: f32 = 13.5;
pub const SIZE_LINE2: f32 = 11.5;
pub const SIZE_SUMMARY: f32 = 12.0;
pub const SIZE_PILL: f32 = 11.0;
pub const SIZE_AGENT: f32 = 11.0;
pub const SIZE_AGE: f32 = 11.0;
pub const SIZE_STATUS: f32 = 11.0;

/// 圆角（小）：按钮、状态标签
pub const R_SM: f32 = 5.0;
/// 顶栏：高度、左右内边距；右端按钮的宽、高、间距
pub const TOPBAR_H: f32 = 44.0;
pub const TOPBAR_PAD: f32 = 14.0;
pub const BTN_W: f32 = 28.0;
pub const BTN_H: f32 = 28.0;
pub const BTN_GAP: f32 = 6.0;
/// 按钮里图形的半边长和线宽
pub const BTN_GLYPH: f32 = 5.0;
pub const BTN_GLYPH_STROKE: f32 = 1.2;
/// 应用名与副标题之间那道竖线：两侧的间距、竖线的高
pub const BRAND_GAP: f32 = 9.0;
pub const BRAND_SEP_H: f32 = 16.0;
/// 细边框线宽
pub const HAIRLINE: f32 = 1.0;

/// 列表区：卡片距左右边的距离、第一张卡片距顶栏、最后一张距底栏、卡片之间的间距
pub const LIST_PAD_X: f32 = 14.0;
pub const LIST_PAD_TOP: f32 = 16.0;
pub const LIST_PAD_BOTTOM: f32 = 32.0;
pub const CARD_GAP: f32 = 18.0;
/// 卡片圆角
pub const R_MD: f32 = 8.0;
/// 项目头高度（含下边线）
pub const HEAD_H: f32 = 38.0;
/// 一行里从左到右：状态竖轨宽、图标位左空、图标位宽、图标位右空（之后是文字左缘）；右内边距
pub const RAIL_W: f32 = 3.0;
pub const SLOT_ML: f32 = 8.0;
pub const SLOT_W: f32 = 26.0;
pub const SLOT_MR: f32 = 4.0;
pub const ROW_PAD_R: f32 = 10.0;
/// 一行里从上到下：上内边距、主标题行高、行间距、第二行行高、摘要行高、下内边距；行高含下边线
pub const ROW_PAD_T: f32 = 9.0;
pub const TITLE_H: f32 = 19.0;
pub const LINE_GAP: f32 = 3.0;
pub const LINE2_H: f32 = 16.0;
pub const SUMMARY_H: f32 = 19.0;
pub const ROW_PAD_B: f32 = 10.0;
pub const ROW_H: f32 = ROW_PAD_T + TITLE_H + LINE_GAP + LINE2_H + LINE_GAP + SUMMARY_H + ROW_PAD_B + HAIRLINE;
/// 状态图形：菱形边长与圆角、实心圆直径、圆环外径与线宽、空心小圆外径与线宽、半月外圆半径与挖去的圆半径及偏移
pub const GLYPH_DIAMOND: f32 = 8.0;
pub const GLYPH_DIAMOND_R: f32 = 1.5;
pub const GLYPH_DOT: f32 = 8.0;
pub const GLYPH_RING: f32 = 11.0;
pub const GLYPH_RING_STROKE: f32 = 1.5;
pub const GLYPH_IDLE: f32 = 7.0;
pub const GLYPH_MOON_R: f32 = 5.5;
pub const GLYPH_MOON_CUT_R: f32 = 4.6;
pub const GLYPH_MOON_CUT_DX: f32 = 2.6;
pub const GLYPH_MOON_CUT_DY: f32 = -2.2;
/// 运行中圆环那块图的边长：圆环外径四周各留 1 DIP，抗锯齿的边不被裁掉。静止和旋转的圆环都画在这样一块里
pub const RING_ART: f32 = GLYPH_RING + 2.0;
/// 卡片最后一行的竖轨左下角的圆角半径：竖轨贴在卡片边框里面，比卡片圆角小一个边框
pub const RAIL_CORNER: f32 = R_MD - HAIRLINE;
/// 项目头右端的计数：状态图形的边长、菱形的圆角，状态图形与数字的间距
pub const COUNT_GLYPH: f32 = 6.0;
pub const COUNT_DIAMOND_R: f32 = 1.0;
pub const COUNT_GAP: f32 = 4.0;
/// 主标题行右侧：各项之间的间距、状态标签的左右内边距、高、圆角
pub const ITEM_GAP: f32 = 8.0;
pub const PILL_PAD_X: f32 = 6.0;
pub const PILL_H: f32 = 18.0;
pub const PILL_R: f32 = 4.0;
/// 代理标的圆点直径、圆点与文字的间距；弱化时圆点的不透明度
pub const MARK_DOT: f32 = 5.0;
pub const MARK_GAP: f32 = 4.0;
pub const MARK_WEAK_ALPHA: f32 = 0.45;
/// 相对时间的固定宽度（右对齐）
pub const AGE_W: f32 = 30.0;
/// 「主」标记的高、左右内边距
pub const MAIN_TAG_H: f32 = 16.0;
pub const MAIN_TAG_PAD_X: f32 = 5.0;
/// 第二行：工作树名最宽多少；工作树名、「·」、分支图形之间的间距；分支图形与分支名的间距
pub const DIR_MAX_W: f32 = 210.0;
pub const LINE2_GAP: f32 = 6.0;
pub const BRANCH_GAP: f32 = 4.0;
/// 分支图形（取自原型的图标，坐标按 16 格的方格计）：边长、线宽；三个小圆的圆心和半径，主干的上下端，
/// 分叉曲线的起点、两个控制点和终点
pub const BRANCH_GLYPH: f32 = 11.0;
pub const BRANCH_STROKE: f32 = 1.0;
pub const BRANCH_GRID: f32 = 16.0;
pub const BRANCH_DOTS: [(f32, f32); 3] = [(4.5, 3.5), (4.5, 12.5), (11.5, 6.5)];
pub const BRANCH_DOT_R: f32 = 1.7;
pub const BRANCH_TRUNK: [(f32, f32); 2] = [(4.5, 5.2), (4.5, 10.8)];
pub const BRANCH_FORK: [(f32, f32); 4] = [(11.5, 8.2), (11.5, 10.3), (9.0, 10.6), (4.5, 10.6)];
/// 休眠的行整体的不透明度；鼠标停在上面时
pub const ASLEEP_ALPHA: f32 = 0.62;
pub const ASLEEP_HOVER_ALPHA: f32 = 0.94;
/// 取名后行上的扫光：光带半宽、最浓处的不透明度（叠三段，见 `view::sweep_band`）、扫一遍多久（秒）
pub const SWEEP_W: f32 = 70.0;
pub const SWEEP_ALPHA: f32 = 0.10;
pub const SWEEP_SECS: f32 = 0.9;
/// 呼吸：一个来回的秒数、最低的不透明度（最高是 1）；旋转：转一圈的秒数
pub const BREATHE_SECS: f32 = 2.6;
pub const BREATHE_MIN: f32 = 0.38;
pub const SPIN_SECS: f32 = 1.15;
/// 底栏：高度、左右内边距、状态点直径、点与文字的间距
pub const STATUS_H: f32 = 28.0;
pub const STATUS_PAD_X: f32 = 14.0;
pub const STATUS_DOT: f32 = 6.0;
pub const STATUS_DOT_GAP: f32 = 6.0;
/// 滚轮每格滚动的距离；平滑滚动时一格滚到位的秒数（越接近越慢），离目标不足多少 DIP 时直接到位
pub const WHEEL_STEP: f32 = 40.0;
pub const SCROLL_SECS: f32 = 0.12;
pub const SCROLL_SNAP: f32 = 0.5;
/// 滚动条的宽、距右边、最短长度
pub const SCROLLBAR_W: f32 = 3.0;
pub const SCROLLBAR_MARGIN: f32 = 3.0;
pub const SCROLLBAR_MIN: f32 = 16.0;
/// 量文字宽度时用的排版框（足够宽、足够高，不触发截断）
pub const TEXT_MEASURE_W: f32 = 4096.0;
pub const TEXT_MEASURE_H: f32 = 64.0;
/// 断线后整个列表变弱：盖在上面的底色罩的不透明度
pub const OFFLINE_VEIL: f32 = 0.55;

/// 分组外框：边线宽、圆角、左侧色条宽；分组头高（含下边线）；托盘的上、右、下、左内边距；组内项目卡片之间的间距
pub const GROUP_BORDER: f32 = 1.5;
pub const R_LG: f32 = 10.0;
/// 分组色条有几种颜色（见 `Theme::group_color`）
pub const GROUP_COLORS: u8 = 4;
pub const GROUP_BAR_W: f32 = 3.5;
pub const GROUP_HEAD_H: f32 = 38.0;
pub const GROUP_PAD_T: f32 = 12.0;
pub const GROUP_PAD_R: f32 = 10.0;
pub const GROUP_PAD_B: f32 = 12.0;
pub const GROUP_PAD_L: f32 = 13.0;
pub const GROUP_GAP: f32 = 13.0;
/// 分组名、分组名后的项目数的字号；项目数与分组名的间距
pub const SIZE_GROUP: f32 = 13.0;
pub const GROUP_COUNT_GAP: f32 = 8.0;
/// 折叠按钮：边长；里面的箭头（取自原型，坐标按 12 格的方格计）：边长、线宽、三个点
pub const CHEV_BTN: f32 = 22.0;
pub const CHEV_GLYPH: f32 = 11.0;
pub const CHEV_STROKE: f32 = 1.7;
pub const CHEV_GRID: f32 = 12.0;
pub const CHEV_POINTS: [(f32, f32); 3] = [(2.6, 4.4), (6.0, 7.8), (9.4, 4.4)];
/// 拖动手柄的六个小点：点的半径，点阵（取自原型，6×12）的左缘距头栏左缘、点阵的高，三行两列的圆心
pub const DOTS_R: f32 = 1.0;
pub const DOTS_X: f32 = 3.0;
pub const DOTS_H: f32 = 12.0;
pub const DOTS_AT: [(f32, f32); 6] = [(1.5, 2.0), (4.5, 2.0), (1.5, 6.0), (4.5, 6.0), (1.5, 10.0), (4.5, 10.0)];
pub const DOTS_ALPHA: f32 = 0.9;
/// 头栏里的文字按钮（拆分分组、移出组）：高、左右内边距、字号；分组头不悬停时它的不透明度
pub const TOOL_H: f32 = 22.0;
pub const TOOL_PAD_X: f32 = 7.0;
pub const SIZE_TOOL: f32 = 11.5;
pub const GROUP_TOOLS_ALPHA: f32 = 0.72;
/// 顶栏的「新建分组」：左右内边距、图标边长、图标与文字的间距、字号；图标的线宽、文件夹的轮廓和中间的加号（一竖一横的两端），
/// 按 `ICON_GRID` 的格子（取自原型）
pub const SOFT_PAD_X: f32 = 10.0;
pub const SOFT_ICON: f32 = 13.0;
pub const SOFT_GAP: f32 = 6.0;
pub const SIZE_SOFT: f32 = 12.0;
pub const SOFT_ICON_STROKE: f32 = 1.5;
pub const SOFT_FOLDER: [(f32, f32); 6] = [(2.0, 4.5), (6.5, 4.5), (8.0, 6.0), (14.0, 6.0), (14.0, 12.5), (2.0, 12.5)];
pub const SOFT_PLUS: [[(f32, f32); 2]; 2] = [[(8.0, 8.3), (8.0, 11.1)], [(6.6, 9.7), (9.4, 9.7)]];
/// 小图标（新建分组、聚合提示条）画在多少格见方的格子上
pub const ICON_GRID: f32 = 16.0;
/// 放文字的区域比量出来的字宽多留多少：免得浮点误差让最后一个字被裁掉
pub const TEXT_SLACK: f32 = 1.0;
/// 拖动：鼠标按下后移动多少 DIP 才算开始拖；插入处让出的空隙、插入线的粗细；被拖的那一块的不透明度；
/// 跟着鼠标的影子的不透明度；离列表区上下边多近时自动滚、最快每秒滚多少
pub const DRAG_START: f32 = 4.0;
pub const INSERT_GAP: f32 = 12.0;
pub const INSERT_LINE: f32 = 2.0;
pub const DRAGGED_ALPHA: f32 = 0.4;
pub const GHOST_ALPHA: f32 = 0.94;
pub const EDGE_ZONE: f32 = 40.0;
pub const EDGE_SPEED: f32 = 900.0;
/// 落点在顶层项目卡片的上、下多大比例里算放在它前、后，中间算聚合
pub const MERGE_EDGE: f32 = 0.26;
/// 聚合提示：虚线框线宽、虚线的线段与间隔；中间提示条的左右内边距、高、字号、图标边长、图标与文字的间距；
/// 图标的两个小方块（`ICON_GRID` 的格子）
pub const VEIL_STROKE: f32 = 1.5;
pub const VEIL_DASH: [f32; 2] = [4.0, 3.0];
pub const MERGE_PAD_X: f32 = 12.0;
pub const MERGE_H: f32 = 26.0;
pub const SIZE_MERGE: f32 = 12.0;
pub const MERGE_ICON: f32 = 13.0;
pub const MERGE_GAP: f32 = 6.0;
pub const MERGE_ICON_RECTS: [(f32, f32, f32, f32); 2] = [(3.0, 4.0, 7.0, 12.0), (9.0, 4.0, 13.0, 12.0)];
/// 改名的输入框：比分组名左缘往左、比「拆分分组」左缘往左各多少（和输入框里文字的左空差不多，字就落在原来的位置），和它的高
pub const RENAME_PAD: f32 = SIZE_GROUP / 2.0;
pub const RENAME_H: f32 = 26.0;
/// 过渡动画：重排、拆分、聚合、折叠展开走多久，拖动时让位走多久
pub const MOVE_SECS: f32 = 0.24;
pub const MAKE_WAY_SECS: f32 = 0.13;

/// 顶栏的设置按钮上的图形（取自原型，`ICON_GRID` 的格子）：图形的边长（DIP），圆的半径、线宽，八道短线各自的内外两端到中心的距离
pub const GEAR_ICON: f32 = 13.0;
pub const GEAR_R: f32 = 2.3;
pub const GEAR_STROKE: f32 = 1.2;
pub const GEAR_RAY: (f32, f32) = (4.4, 6.0);
/// 设置弹层：宽、每项的高、上下内边距、离设置按钮多远、项的左右内边距
pub const POP_W: f32 = 232.0;
pub const POP_ITEM_H: f32 = 32.0;
pub const POP_PAD: f32 = 5.0;
pub const POP_GAP: f32 = 6.0;
pub const POP_ITEM_PAD_X: f32 = 10.0;

/// 筛选栏：高、左右内边距；状态页签的高、左右内边距、页签之间、文字与数字之间的间距、字号
pub const TOOLBAR_H: f32 = 42.0;
pub const TOOLBAR_PAD_X: f32 = 14.0;
pub const TAB_H: f32 = 26.0;
pub const TAB_PAD_X: f32 = 8.0;
pub const TAB_GAP: f32 = 3.0;
pub const TAB_NUM_GAP: f32 = 5.0;
pub const SIZE_TAB: f32 = 12.0;
/// 搜索框：高、最窄、最宽、与页签的最小间距、左右内边距、放大镜图标边长、图标与文字的间距；
/// 放大镜（`ICON_GRID` 的格子）的圆心、半径和柄的两端，清除按钮（×）的边长
pub const SEARCH_H: f32 = 28.0;
pub const SEARCH_MIN_W: f32 = 96.0;
pub const SEARCH_MAX_W: f32 = 210.0;
pub const SEARCH_GAP: f32 = 10.0;
pub const SEARCH_PAD_X: f32 = 9.0;
pub const SEARCH_ICON: f32 = 13.0;
pub const SEARCH_ICON_GAP: f32 = 6.0;
pub const SEARCH_LENS: ((f32, f32), f32) = ((7.0, 7.0), 4.4);
pub const SEARCH_HANDLE: [(f32, f32); 2] = [(10.5, 10.5), (13.8, 13.8)];
pub const SEARCH_CLEAR: f32 = 16.0;
pub const SEARCH_CLEAR_GLYPH: f32 = 3.5;

/// 通用对话栏：高；「通用对话」的字号；聊天图标（`ICON_GRID` 的格子）的轮廓
pub const BAR_H: f32 = 36.0;
pub const SIZE_BAR_TITLE: f32 = 12.5;
pub const BAR_ICON: f32 = 13.0;
pub const BAR_BUBBLE: [(f32, f32); 7] = [(2.5, 3.5), (13.5, 3.5), (13.5, 10.7), (7.0, 10.7), (4.2, 13.0), (4.2, 10.7), (2.5, 10.7)];

/// 行里的小文字按钮（确认、详情）：高、左右内边距、和摘要之间的间距
pub const ROW_BTN_H: f32 = 20.0;
pub const ROW_BTN_PAD_X: f32 = 7.0;
pub const ROW_BTN_GAP: f32 = 6.0;

/// 详情抽屉：宽、最多占窗口宽的比例、头栏高、四周内边距、卡片之间的间距、卡片内边距、卡片标题行高、
/// 键值行的高和键那一列的宽、按钮高和左右内边距、按钮之间的间距、终端项的高；滑出用多久
pub const DRAWER_W: f32 = 410.0;
pub const DRAWER_MAX: f32 = 0.92;
pub const DRAWER_HEAD_H: f32 = 44.0;
pub const DRAWER_PAD: f32 = 14.0;
pub const INFO_GAP: f32 = 12.0;
pub const INFO_PAD: f32 = 12.0;
pub const INFO_TITLE_H: f32 = 22.0;
pub const KV_H: f32 = 22.0;
pub const KV_KEY_W: f32 = 72.0;
pub const SHEET_BTN_H: f32 = 28.0;
pub const SHEET_BTN_PAD_X: f32 = 11.0;
pub const SHEET_BTN_GAP: f32 = 6.0;
pub const TERM_H: f32 = 48.0;
pub const SIZE_INFO: f32 = 12.0;
pub const DRAWER_SECS: f32 = 0.2;
/// 输入框（改简短名）比键值行的值那一格高多少
pub const NAME_BOX_H: f32 = 26.0;

/// 不透明的色值（原型里的 #RRGGBB 写法）
const fn hex(v: u32) -> D2D1_COLOR_F {
    rgba(v, 1.0)
}

/// 色值加不透明度（原型里的 rgba 写法）
const fn rgba(v: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: ((v >> 16) & 0xFF) as f32 / 255.0, g: ((v >> 8) & 0xFF) as f32 / 255.0, b: (v & 0xFF) as f32 / 255.0, a }
}

/// 一套主题的颜色，绘制代码只引用这里的字段
pub struct Theme {
    /// 这套是不是暗色
    pub dark: bool,
    /// 窗口底色
    pub bg: D2D1_COLOR_F,
    /// 项目卡片、顶栏、底栏
    pub surface: D2D1_COLOR_F,
    /// 项目头
    pub proj_head: D2D1_COLOR_F,
    /// 项目头顶部的高光线
    pub sheen: D2D1_COLOR_F,
    /// 悬停、按下
    pub raised: D2D1_COLOR_F,
    pub border: D2D1_COLOR_F,
    pub border_soft: D2D1_COLOR_F,
    pub border_strong: D2D1_COLOR_F,
    pub text: D2D1_COLOR_F,
    pub text_2: D2D1_COLOR_F,
    pub muted: D2D1_COLOR_F,
    pub faint: D2D1_COLOR_F,
    /// 待确认：前景、行底、悬停行底、状态标签底
    pub confirm: D2D1_COLOR_F,
    pub confirm_bg: D2D1_COLOR_F,
    pub confirm_hover: D2D1_COLOR_F,
    pub confirm_pill: D2D1_COLOR_F,
    /// 完成未看
    pub done: D2D1_COLOR_F,
    pub done_bg: D2D1_COLOR_F,
    pub done_hover: D2D1_COLOR_F,
    pub done_pill: D2D1_COLOR_F,
    /// 运行中
    pub running: D2D1_COLOR_F,
    pub running_pill: D2D1_COLOR_F,
    /// 休眠
    pub sleep: D2D1_COLOR_F,
    /// 代理标的颜色
    pub agent_claude: D2D1_COLOR_F,
    pub agent_agy: D2D1_COLOR_F,
    /// 强调色（湖钴青）和它的浅底、半透明线
    pub accent: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub accent_line: D2D1_COLOR_F,
    /// 分组：托盘底色、分组头底色、外框线
    pub group_well: D2D1_COLOR_F,
    pub group_head: D2D1_COLOR_F,
    pub group_border: D2D1_COLOR_F,
    /// 抽屉滑出时盖在其余部分上的暗罩
    pub mask: D2D1_COLOR_F,
}

impl Theme {
    /// 分组色条的颜色：编号依次是强调色、完成未看的绿、待确认的橙、AGY 的蓝（取自原型），越界的按 0
    pub fn group_color(&self, n: u8) -> D2D1_COLOR_F {
        let all: [D2D1_COLOR_F; GROUP_COLORS as usize] = [self.accent, self.done, self.confirm, self.agent_agy];
        all.get(n as usize).copied().unwrap_or(self.accent)
    }
}

/// 柔和石墨暗色
const DARK: Theme = Theme {
    dark: true,
    bg: hex(0x0F1218),
    surface: hex(0x1B202A),
    proj_head: hex(0x212835),
    sheen: rgba(0xFFFFFF, 0.045),
    raised: hex(0x262E3D),
    border: rgba(0xD7E2F2, 0.12),
    border_soft: rgba(0xD7E2F2, 0.065),
    border_strong: rgba(0xD7E2F2, 0.20),
    text: hex(0xE8EDF4),
    text_2: hex(0xAEB9C9),
    muted: hex(0x808C9E),
    faint: hex(0x5B6678),
    confirm: hex(0xF2A354),
    confirm_bg: rgba(0xF2A354, 0.105),
    confirm_hover: rgba(0xF2A354, 0.155),
    confirm_pill: rgba(0xF2A354, 0.17),
    done: hex(0x58CC90),
    done_bg: rgba(0x58CC90, 0.095),
    done_hover: rgba(0x58CC90, 0.145),
    done_pill: rgba(0x58CC90, 0.16),
    running: hex(0x52BEDE),
    running_pill: rgba(0x52BEDE, 0.14),
    sleep: hex(0x727D8F),
    agent_claude: hex(0xDF9476),
    agent_agy: hex(0x84B8F2),
    accent: hex(0x52BEDE),
    accent_soft: rgba(0x52BEDE, 0.13),
    accent_line: rgba(0x52BEDE, 0.45),
    group_well: hex(0x141922),
    group_head: hex(0x19202C),
    group_border: rgba(0x52BEDE, 0.28),
    mask: rgba(0x0A0C10, 0.42),
};

/// 瓷白亮色
const LIGHT: Theme = Theme {
    dark: false,
    bg: hex(0xE9EDF3),
    surface: hex(0xFFFFFF),
    proj_head: hex(0xF3F6FA),
    sheen: rgba(0xFFFFFF, 0.85),
    raised: hex(0xE8EEF6),
    border: rgba(0x18263A, 0.13),
    border_soft: rgba(0x18263A, 0.07),
    border_strong: rgba(0x18263A, 0.22),
    text: hex(0x1C2430),
    text_2: hex(0x4B586B),
    muted: hex(0x68768A),
    faint: hex(0x8E9CAF),
    confirm: hex(0xB85D0E),
    confirm_bg: rgba(0xD97720, 0.085),
    confirm_hover: rgba(0xD97720, 0.135),
    confirm_pill: rgba(0xD97720, 0.14),
    done: hex(0x1C7C4A),
    done_bg: rgba(0x1C7C4A, 0.075),
    done_hover: rgba(0x1C7C4A, 0.12),
    done_pill: rgba(0x1C7C4A, 0.13),
    running: hex(0x147491),
    running_pill: rgba(0x147491, 0.11),
    sleep: hex(0x7C899B),
    agent_claude: hex(0xA95434),
    agent_agy: hex(0x2862B0),
    accent: hex(0x147491),
    accent_soft: rgba(0x147491, 0.09),
    accent_line: rgba(0x147491, 0.38),
    group_well: hex(0xDFE5EE),
    group_head: hex(0xD5DDE9),
    group_border: rgba(0x147491, 0.34),
    mask: rgba(0x18263A, 0.22),
};

impl Theme {
    /// 把调色板换算成绘制用的颜色；颜色取自确认过的原型
    pub fn new(dark: bool) -> Theme {
        if dark { DARK } else { LIGHT }
    }
}
