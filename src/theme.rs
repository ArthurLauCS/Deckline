//! 设计令牌：`dense`（数据密集）风格的两套调色板（冷石墨暗色、白底亮色）、字体名、尺寸，以及动效的快慢。
//! 绘制代码只引用这里的字段和常量，不写色值和魔数。色值取自确认过的原型（`dense.css`）。

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

/// 字体：不随程序带字体文件。界面文字和标题都用 Windows 11 自带的 Segoe UI Variable Text
pub const FONT_UI: &str = "Segoe UI Variable Text";
pub const FONT_DISPLAY: &str = "Segoe UI Variable Text";
/// 等宽文字首选 Cascadia Mono；它不在 Windows 11 的系统组件里，不是每台机器都装着（常随开发工具装上），没有时用系统自带的 Consolas
pub const FONT_MONO: &str = "Cascadia Mono";
pub const FONT_MONO_FALLBACK: &str = "Consolas";
/// 汉字回退字体：Segoe UI 系列不含汉字，统一落到它，避免系统挑出风格不一的字体
pub const FONT_CJK: &str = "Microsoft YaHei UI";

/// 字号（DIP）
pub const SIZE_BRAND: f32 = 14.0;
pub const SIZE_SUB: f32 = 12.0;
pub const SIZE_PROJECT: f32 = 13.0;
/// 项目头里的项目名：比行里的字大，扫一眼就分得出各个项目
pub const SIZE_PROJECT_NAME: f32 = 15.0;
/// 项目名左边的身份色标有几种颜色（见 `Theme::project_color`）
pub const PROJECT_HUES: usize = 7;
/// 空闲、休眠时压成一行的工作树行的主标题
pub const SIZE_COMPACT_TITLE: f32 = 12.5;
/// 项目头、分组头里名字后面的「4 树」「2 项目」
pub const SIZE_META: f32 = 11.5;
/// 头栏右端的状态计数、页签里的数
pub const SIZE_COUNT: f32 = 11.0;
pub const SIZE_TITLE: f32 = 13.0;
pub const SIZE_LINE2: f32 = 11.5;
pub const SIZE_SUMMARY: f32 = 12.0;
/// 状态文字（待确认、运行中……），加粗
pub const SIZE_STATE: f32 = 11.5;
/// 「主」「已隐藏」小标记
pub const SIZE_TAG: f32 = 10.5;
pub const SIZE_AGENT: f32 = 11.0;
pub const SIZE_AGE: f32 = 11.0;
pub const SIZE_STATUS: f32 = 11.5;

/// 圆角：控件（按钮、页签、输入框）3，弹层 4，小标记 2，应用名前的小方块 1；行和面板是直角
pub const R_CTRL: f32 = 3.0;
pub const R_POP: f32 = 4.0;
pub const R_TAG: f32 = 2.0;
pub const R_MARK: f32 = 1.0;
/// 顶栏：高度、左右内边距；右端图标按钮的宽、高、间距
pub const TOPBAR_H: f32 = 36.0;
pub const TOPBAR_PAD: f32 = 10.0;
pub const BTN_W: f32 = 24.0;
pub const BTN_H: f32 = 24.0;
pub const BTN_GAP: f32 = 5.0;
/// 按钮里图形的半边长和线宽
pub const BTN_GLYPH: f32 = 4.5;
pub const BTN_GLYPH_STROKE: f32 = 1.2;
/// 窄窗口顶栏「⋯」上三个圆点的半径、圆心间距
pub const MORE_DOT_R: f32 = 1.3;
pub const MORE_DOT_GAP: f32 = 4.5;
/// 应用名前的小方块边长；小方块、应用名、竖线、副标题之间的间距；竖线的高
pub const BRAND_MARK: f32 = 9.0;
pub const BRAND_GAP: f32 = 8.0;
pub const BRAND_SEP_H: f32 = 14.0;
/// 细边框线宽
pub const HAIRLINE: f32 = 1.0;

/// 列表区的上、左、右内边距（露出槽底）
pub const LIST_PAD: f32 = 8.0;
/// 列表区里最后一块和底栏之间留的空
pub const LIST_PAD_BOTTOM: f32 = 20.0;
/// 顶层的块（项目块、分组块）之间的槽沟；分组托盘里项目块之间的间距，托盘的上、下、左右内边距
pub const BLOCK_GAP: f32 = 10.0;
pub const MEMBER_GAP: f32 = 6.0;
pub const TRAY_PAD_T: f32 = 6.0;
pub const TRAY_PAD_B: f32 = 2.0;
pub const TRAY_PAD_X: f32 = 6.0;
/// 项目头的高度（含下边线，不含项目块的上边框）、分组头的高度（含下边线）
pub const HEAD_H: f32 = 38.0;
pub const GROUP_HEAD_H: f32 = 32.0;
/// 项目头：文字离项目块内缘的左内边距、悬停时浮现的拖动手柄离内缘多远；折叠箭头占的宽；身份色标的宽、高
pub const HEAD_PAD_X: f32 = 10.0;
pub const GRIP_X: f32 = 4.0;
pub const CHEV_BOX: f32 = 16.0;
pub const SWATCH_W: f32 = 3.0;
pub const SWATCH_H: f32 = 13.0;
/// 项目头右端的状态标签：高、左右内边距、图形与字与数之间的间距；项目头里「快聊」按钮不悬停时的不透明度
pub const HEAD_BADGE_H: f32 = 20.0;
pub const HEAD_BADGE_PAD_X: f32 = 6.0;
pub const HEAD_BADGE_INNER: f32 = 4.0;
pub const HEAD_CHAT_ALPHA: f32 = 0.78;
/// 项目头的状态洗底从左缘淡到哪（项目头宽的比例）：待确认、完成未看，运行中
pub const WASH_END: f32 = 0.68;
pub const WASH_END_RUNNING: f32 = 0.55;
/// 项目块的边框在待确认、完成未看时取状态色的不透明度；项目头里运行中标签的边框
pub const CONFIRM_BORDER_ALPHA: f32 = 0.45;
pub const DONE_BORDER_ALPHA: f32 = 0.40;
pub const RUNNING_BADGE_BORDER_ALPHA: f32 = 0.45;
/// 项目下的子行（通用对话栏、工作树行）往右缩进多少；缩进槽里归属线离项目块内缘多远、它的下端离项目块下沿多远
pub const CHILD_INDENT: f32 = 14.0;
pub const TREE_X: f32 = 8.0;
pub const TREE_END: f32 = 6.0;
/// 空闲、休眠的工作树行压成一行后的高（含下边线）；放不下时主标题至少占剩下宽度的多少（其余给分支名）
pub const COMPACT_H: f32 = 32.0;
pub const COMPACT_TITLE_SHARE: f32 = 0.55;
/// 项目态势条：上下、左右内边距，芯片的高、左右内边距、芯片之间（含折行后的行距）的间距、芯片里图形与字与数之间的间距，
/// 「项目态势」与芯片的间距（「项目态势」用小按钮的加粗字，芯片用页签的字）
pub const RADAR_PAD_Y: f32 = 6.0;
pub const RADAR_PAD_X: f32 = 10.0;
pub const CHIP_H: f32 = 22.0;
pub const CHIP_PAD_X: f32 = 7.0;
pub const CHIP_GAP: f32 = 5.0;
pub const CHIP_INNER: f32 = 5.0;
pub const RADAR_LABEL_GAP: f32 = 8.0;
/// 来自折叠分组的芯片的虚线边框：线段与间隔
pub const CHIP_DASH: [f32; 2] = [3.0, 2.0];
/// 折叠分组头右端透出的项目标签：高、左右内边距、标签之间和图形与字之间的间距
pub const BLEED_H: f32 = 20.0;
pub const BLEED_PAD_X: f32 = 6.0;
pub const BLEED_GAP: f32 = 4.0;
/// 头栏右端排标签时，分组名、项目名至少留多宽（名字本身更短时按名字的宽）
pub const HEAD_NAME_MIN: f32 = 64.0;
/// 单击芯片定位后项目块外的强调色描边：一共亮多久、最后淡出用掉多久（秒），线宽
pub const LOCATE_SECS: f32 = 0.9;
pub const LOCATE_FADE: f32 = 0.2;
pub const LOCATE_RING: f32 = 2.0;
/// 一行里从左到右：状态竖轨宽、紧挨着的图标位宽（之后是文字左缘）；右内边距
pub const RAIL_W: f32 = 3.0;
pub const SLOT_W: f32 = 31.0;
pub const ROW_PAD_R: f32 = 10.0;
/// 一行里从上到下：上内边距、主标题行高、行间距、第二行行高、摘要行高、下内边距；行高含下边线
pub const ROW_PAD_T: f32 = 6.0;
pub const TITLE_H: f32 = 19.0;
pub const LINE_GAP: f32 = 2.0;
pub const LINE2_H: f32 = 16.0;
pub const SUMMARY_H: f32 = 20.0;
pub const ROW_PAD_B: f32 = 6.0;
pub const ROW_H: f32 = ROW_PAD_T + TITLE_H + LINE_GAP + LINE2_H + LINE_GAP + SUMMARY_H + ROW_PAD_B + HAIRLINE;
/// 状态图形：菱形边长与圆角、实心圆直径、圆环外径与线宽、空心小圆外径与线宽、半月外圆半径与挖去的圆半径及偏移
pub const GLYPH_DIAMOND: f32 = 8.0;
pub const GLYPH_DIAMOND_R: f32 = 1.0;
pub const GLYPH_DOT: f32 = 8.0;
pub const GLYPH_RING: f32 = 11.0;
pub const GLYPH_RING_STROKE: f32 = 1.5;
pub const GLYPH_IDLE: f32 = 7.0;
pub const GLYPH_MOON_R: f32 = 5.0;
pub const GLYPH_MOON_CUT_R: f32 = 4.2;
pub const GLYPH_MOON_CUT_DX: f32 = 2.4;
pub const GLYPH_MOON_CUT_DY: f32 = -2.0;
/// 运行中圆环、待确认菱形那块图的边长：图形外径四周各留 1 DIP，抗锯齿的边不被裁掉。静止和会动的图形都画在这样一块里
pub const RING_ART: f32 = GLYPH_RING + 2.0;
/// 运行中圆环底下那一整圈的不透明度（亮的四分之一弧之外）
pub const RING_BASE_ALPHA: f32 = 0.22;
/// 标签页上数字的不透明度（比标签名淡一点）
pub const TAB_NUM_ALPHA: f32 = 0.82;
/// 完成未看圆点外扩散的微环：起始外径、线宽，那块图的边长（放大到最大时也不被裁）
pub const HALO_D: f32 = 10.0;
pub const HALO_STROKE: f32 = 1.5;
pub const HALO_ART: f32 = 24.0;
/// 第一行里各项之间的间距（主标题、状态文字、代理标、相对时间）
pub const ITEM_GAP: f32 = 6.0;
/// 「主」「已隐藏」小标记的高、左右内边距
pub const TAG_H: f32 = 16.0;
pub const TAG_PAD_X: f32 = 4.0;
/// 代理标的圆点直径、圆点与文字的间距；弱化时的不透明度
pub const MARK_DOT: f32 = 5.0;
pub const MARK_GAP: f32 = 4.0;
pub const MARK_WEAK_ALPHA: f32 = 0.45;
/// 相对时间的最小宽度（右对齐）
pub const AGE_W: f32 = 28.0;
/// 比这还窄的行、对话栏或项目头算窄：代理标只写首字母，压成一行的「详情」不再占位、分支名整个放得下才显示，项目头的「+ 快聊」「移出组」悬停时才浮现
pub const ROW_NARROW_W: f32 = 360.0;
/// 第二行：工作树名最宽多少；工作树名、「·」、分支图形之间的间距；分支图形与分支名的间距
pub const DIR_MAX_W: f32 = 210.0;
pub const LINE2_GAP: f32 = 5.0;
pub const BRANCH_GAP: f32 = 3.0;
/// 分支图形（取自原型的图标，坐标按 16 格的方格计）：边长、线宽；三个小圆的圆心和半径，主干的上下端，
/// 分叉曲线的起点、两个控制点和终点
pub const BRANCH_GLYPH: f32 = 11.0;
pub const BRANCH_STROKE: f32 = 1.0;
pub const BRANCH_GRID: f32 = 16.0;
pub const BRANCH_DOTS: [(f32, f32); 3] = [(4.5, 3.5), (4.5, 12.5), (11.5, 6.5)];
pub const BRANCH_DOT_R: f32 = 1.7;
pub const BRANCH_TRUNK: [(f32, f32); 2] = [(4.5, 5.2), (4.5, 10.8)];
pub const BRANCH_FORK: [(f32, f32); 4] = [(11.5, 8.2), (11.5, 10.3), (9.0, 10.6), (4.5, 10.6)];
/// 分支图形的不透明度
pub const BRANCH_ALPHA: f32 = 0.82;
/// 休眠的行整体的不透明度；鼠标停在上面时
pub const ASLEEP_ALPHA: f32 = 0.64;
pub const ASLEEP_HOVER_ALPHA: f32 = 0.94;
/// 休眠的竖轨的不透明度
pub const ASLEEP_RAIL_ALPHA: f32 = 0.55;
/// 扫光：光带半宽、扫一遍多久（秒）。取名后用强调色，变成待确认、完成未看时用各自的颜色（浓淡见主题的 `*_sweep`）
pub const SWEEP_W: f32 = 70.0;
pub const SWEEP_SECS: f32 = 0.9;
pub const CONFIRM_SWEEP_SECS: f32 = 0.72;
pub const DONE_SWEEP_SECS: f32 = 0.85;
/// 状态图形到达时轻弹一下：多久（秒），最小、最大的缩放
pub const POP_SECS: f32 = 0.42;
pub const POP_FROM: f32 = 0.55;
pub const POP_PEAK: f32 = 1.22;
/// 轻弹走到全程的这个比例时最大，之后回落到原大
pub const POP_PEAK_AT: f32 = 0.65;
/// 完成未看到达时竖轨自上而下灌满、点过之后竖轨和边框淡出：多久（秒）
pub const FILL_SECS: f32 = 0.34;
pub const FADE_SECS: f32 = 0.32;
/// 待确认、完成未看的状态外框：静止的细框线宽和不透明度（柔和呼吸、静默省电各一套）；内缘微光：几道、每道多宽，最浓处的倍数
pub const FRAME_W: f32 = 1.0;
pub const FRAME_ALPHA: f32 = 0.34;
pub const FRAME_CALM_W: f32 = 1.5;
pub const FRAME_CALM_ALPHA: f32 = 0.72;
pub const GLOW_STEPS: usize = 7;
pub const GLOW_STEP_W: f32 = 2.0;
/// 静止内缘微光每道细框的浓淡，相对主题微光色自带不透明度的比例（叠起来接近原型的内阴影）
pub const GLOW_STEP_ALPHA: f32 = 0.5;
/// 画沿边那块图时沿边画多长：比图长（图沿边只有一两个像素），多出去的被画布裁掉，保证整块画满
pub const STRIP_OVERDRAW: f32 = 8.0;
/// 内缘微光呼吸到最浓时往里晕开多深
pub const GLOW_HI_DEPTH: f32 = 18.0;
/// 流动边框：外框里的那段光（光晕宽、亮芯宽，光晕和亮芯的不透明度），那块图的厚度；
/// 待确认两段对称、每段占周长的比例、转一圈的秒数；完成未看一段
pub const BEAM_GLOW_W: f32 = 4.5;
pub const BEAM_CORE_W: f32 = 1.6;
pub const BEAM_GLOW_ALPHA: f32 = 0.24;
pub const BEAM_CORE_ALPHA: f32 = 0.96;
pub const BEAM_ART: f32 = 4.0;
pub const CONFIRM_BEAMS: usize = 2;
pub const CONFIRM_BEAM_LEN: f32 = 0.20;
pub const CONFIRM_BEAM_SECS: f32 = 3.2;
pub const DONE_BEAMS: usize = 1;
pub const DONE_BEAM_LEN: f32 = 0.28;
pub const DONE_BEAM_SECS: f32 = 4.2;
/// 内缘微光呼吸：一个来回的秒数（待确认、完成未看）
pub const CONFIRM_GLOW_SECS: f32 = 2.6;
pub const DONE_GLOW_SECS: f32 = 3.6;
/// 呼吸：一个来回的秒数、竖轨和菱形各自最低的不透明度（最高是 1）；旋转：转一圈的秒数
pub const BREATHE_SECS: f32 = 2.2;
pub const BREATHE_MIN: f32 = 0.34;
pub const GLYPH_BREATHE_MIN: f32 = 0.45;
pub const SPIN_SECS: f32 = 1.15;
/// 运行中的竖轨上流动的光段：占竖轨高的比例、流一遍的秒数
pub const FLOW_LEN: f32 = 0.46;
pub const FLOW_SECS: f32 = 1.75;
/// 光段流到竖轨下方多远才从头再来（竖轨高的比例）
pub const FLOW_PAST: f32 = 0.08;
/// 完成未看的微环：扩散一次的周期（秒）、其中扩散用掉的比例、起始和最大的缩放、起始不透明度
pub const HALO_SECS: f32 = 3.4;
pub const HALO_SPREAD: f32 = 0.38;
pub const HALO_FROM: f32 = 0.75;
pub const HALO_TO: f32 = 1.95;
pub const HALO_ALPHA: f32 = 0.65;
/// 底栏：高度、左右内边距、状态点直径、点与文字的间距
pub const STATUS_H: f32 = 28.0;
pub const STATUS_PAD_X: f32 = 10.0;
pub const STATUS_DOT: f32 = 6.0;
pub const STATUS_DOT_GAP: f32 = 7.0;
/// 滚轮每格滚动的距离；平滑滚动时一格滚到位的秒数（越接近越慢），离目标不足多少 DIP 时直接到位
pub const WHEEL_STEP: f32 = 40.0;
pub const SCROLL_SECS: f32 = 0.12;
pub const SCROLL_SNAP: f32 = 0.5;
/// 滚动条的滑块：平时的宽、鼠标移上去或按住拖时的宽，距窗口右边多远，最短长度；
/// 能按住它拖的那一条从窗口右边往左多宽（和行的右内边距一样，不压到行里的按钮）
pub const SCROLLBAR_W: f32 = 3.0;
pub const SCROLLBAR_HOT_W: f32 = 6.0;
pub const SCROLLBAR_MARGIN: f32 = 2.0;
pub const SCROLLBAR_MIN: f32 = 16.0;
pub const SCROLLBAR_GRAB: f32 = ROW_PAD_R;
/// 量文字宽度时用的排版框（足够宽、足够高，不触发截断）
pub const TEXT_MEASURE_W: f32 = 4096.0;
pub const TEXT_MEASURE_H: f32 = 64.0;

/// 分组：头栏左侧色条宽；分组头的拖动手柄比项目头的往右多缩多少（让出色条）
pub const GROUP_BAR_W: f32 = 3.0;
pub const GROUP_HEAD_PAD: f32 = 4.0;
/// 分组色条有几种颜色（见 `Theme::group_color`）
pub const GROUP_COLORS: u8 = 4;
/// 分组名、分组名后的项目数的字号
pub const SIZE_GROUP: f32 = 12.5;
/// 头栏里名字和后面的数、右端各标签和按钮之间的间距
pub const HEAD_GAP: f32 = 6.0;
/// 折叠箭头（原型里 11px 的「▾」「▸」，坐标按 12 格的方格计）：占的宽、可点的方块边长；实心小三角的边长、三个顶点（展开时朝下）
pub const CHEV_W: f32 = 12.0;
pub const CHEV_BTN: f32 = 18.0;
pub const CHEV_GLYPH: f32 = 12.0;
pub const CHEV_GRID: f32 = 12.0;
pub const CHEV_POINTS: [(f32, f32); 3] = [(2.6, 4.2), (9.4, 4.2), (6.0, 8.2)];
/// 拖动手柄的六个小点：点的半径，点阵（6×12）的左缘距头栏左缘、点阵的高，三行两列的圆心
pub const DOTS_R: f32 = 0.9;
pub const DOTS_X: f32 = 8.0;
pub const DOTS_H: f32 = 10.0;
pub const DOTS_AT: [(f32, f32); 6] = [(1.0, 1.5), (4.0, 1.5), (1.0, 5.0), (4.0, 5.0), (1.0, 8.5), (4.0, 8.5)];
/// 拖动手柄右边到折叠箭头的距离
pub const DOTS_W: f32 = 10.0;
/// 小按钮（行里的确认、详情，头栏里的拆分分组、移出组，对话栏的快聊 / 转树）：高、左右内边距、字号、和左边内容的间距；
/// 头栏里的按钮不悬停时的不透明度
pub const ROW_BTN_H: f32 = 20.0;
pub const ROW_BTN_PAD_X: f32 = 7.0;
pub const SIZE_TOOL: f32 = 11.0;
pub const ROW_BTN_GAP: f32 = 5.0;
pub const TOOLS_ALPHA: f32 = 0.65;
/// 行里的「详情」不悬停时的不透明度（行内操作一直露着，只是淡些）
pub const DETAIL_ALPHA: f32 = 0.72;
/// 编辑器控件（行里、「其他编辑器窗口」块里，高同小按钮）：编辑器图形的边长和线宽、存活小圆点的直径、左右内边距、元素之间的间距、
/// 「×」那一格的宽
pub const ED_GLYPH: f32 = 12.0;
pub const ED_STROKE: f32 = 1.3;
pub const ED_DOT: f32 = 5.0;
pub const ED_PAD_X: f32 = 6.0;
pub const ED_GAP: f32 = 4.0;
pub const ED_CLOSE_W: f32 = 19.0;
/// 预先画好的一张编辑器图形的边长：图形的边长四周再留出线宽
pub const ED_MARK: f32 = ED_GLYPH + 4.0;
/// 编辑器图形的轮廓（`ICON_GRID` 的格子）：VS Code 是旗形加左边的折角，Cursor 是立方体（六边形和从中心出去的三条棱）
pub const ED_CODE_FLAG: [(f32, f32); 5] = [(11.6, 2.2), (14.0, 3.4), (14.0, 12.6), (11.6, 13.8), (5.5, 8.0)];
pub const ED_CODE_HOOK: [(f32, f32); 6] = [(5.5, 8.0), (2.6, 5.3), (1.8, 6.0), (4.1, 8.0), (1.8, 10.0), (2.6, 10.7)];
pub const ED_CURSOR_HEX: [(f32, f32); 6] = [(8.0, 1.6), (13.8, 5.0), (13.8, 11.0), (8.0, 14.4), (2.2, 11.0), (2.2, 5.0)];
pub const ED_CURSOR_EDGES: [(f32, f32); 3] = [(13.8, 5.0), (8.0, 14.4), (2.2, 5.0)];
/// 筛选栏「IDE」页签：和前面状态页签之间的分隔（中间一道竖线）宽，名字前的小圆点直径
pub const IDE_TAB_SEP: f32 = 12.0;
pub const IDE_TAB_DOT: f32 = 5.0;
/// 「IDE」页签下压在列表上面的一行（窗口数和「关掉空闲窗」）的高
pub const IDE_STRIP_H: f32 = 30.0;
/// 列表底部「其他编辑器窗口」块的头栏高（每个窗口一行，高同压成一行的工作树行）
pub const OTHERS_HEAD_H: f32 = 30.0;
/// 详情抽屉「编辑器」一段里每行的高
pub const ED_LINE_H: f32 = 30.0;
/// 顶栏的文字按钮（托管、新建分组）：左右内边距、字号
pub const SOFT_PAD_X: f32 = 9.0;
pub const SIZE_SOFT: f32 = 12.0;
/// 小图标（聚合提示条）画在多少格见方的格子上，线宽
pub const ICON_GRID: f32 = 16.0;
pub const ICON_STROKE: f32 = 1.3;
/// 放文字的区域比量出来的字宽多留多少：免得浮点误差让最后一个字被裁掉
pub const TEXT_SLACK: f32 = 1.0;
/// 底栏链接（清理报告的路径）悬停时的下划线：在这一行中线以下多少（DIP）
pub const LINK_UNDER: f32 = 7.0;
/// 吸顶收起后的触发条：左端认得出是 Deckline 的那一小段强调色多宽；正中提示待确认、运行中的色段各多宽、隔多远（DIP）
pub const STRIP_MARK: f32 = 16.0;
pub const STRIP_SEG: f32 = 32.0;
pub const STRIP_SEG_GAP: f32 = 4.0;
/// 拖动：鼠标按下后移动多少 DIP 才算开始拖；插入处让出的空隙、插入线的粗细；被拖的那一块的不透明度；
/// 跟着鼠标的影子的不透明度；离列表区上下边多近时自动滚、最快每秒滚多少
pub const DRAG_START: f32 = 4.0;
pub const INSERT_GAP: f32 = 12.0;
pub const INSERT_LINE: f32 = 2.0;
pub const DRAGGED_ALPHA: f32 = 0.4;
pub const GHOST_ALPHA: f32 = 0.94;
pub const EDGE_ZONE: f32 = 40.0;
pub const EDGE_SPEED: f32 = 900.0;
/// 落点在顶层项目的上、下多大比例里算放在它前、后，中间算聚合
pub const MERGE_EDGE: f32 = 0.26;
/// 聚合提示：虚线框线宽、虚线的线段与间隔；中间提示条的左右内边距、高、字号、图标边长、图标与文字的间距；
/// 图标的两个小方块（`ICON_GRID` 的格子）
pub const VEIL_STROKE: f32 = 1.5;
pub const VEIL_DASH: [f32; 2] = [4.0, 3.0];
pub const MERGE_PAD_X: f32 = 10.0;
pub const MERGE_H: f32 = 24.0;
pub const SIZE_MERGE: f32 = 12.0;
pub const MERGE_ICON: f32 = 13.0;
pub const MERGE_GAP: f32 = 6.0;
pub const MERGE_ICON_RECTS: [(f32, f32, f32, f32); 2] = [(3.0, 4.0, 7.0, 12.0), (9.0, 4.0, 13.0, 12.0)];
/// 改名的输入框：比分组名左缘往左、比「拆分分组」左缘往左各多少（和输入框里文字的左空差不多，字就落在原来的位置），和它的高
pub const RENAME_PAD: f32 = SIZE_GROUP / 2.0;
pub const RENAME_H: f32 = 24.0;
/// 过渡动画：重排、拆分、聚合、折叠展开走多久，拖动时让位走多久
pub const MOVE_SECS: f32 = 0.24;
pub const MAKE_WAY_SECS: f32 = 0.13;

/// 顶栏的设置按钮上的图形（原型里 13px 的「⚙」，`ICON_GRID` 的格子）：图形的边长（DIP），圆的半径、线宽，八道短线各自的内外两端到中心的距离
pub const GEAR_ICON: f32 = 14.5;
pub const GEAR_R: f32 = 2.3;
pub const GEAR_STROKE: f32 = 1.2;
pub const GEAR_RAY: (f32, f32) = (4.4, 6.0);
/// 顶栏的锁上的图形（DIP，相对按钮中心）：锁身的半宽、上沿、下沿和圆角，锁梁的半宽（也是顶上半圆的半径），
/// 锁梁两脚在锁身上沿以上多高处转成半圆，开着时锁梁再抬起多少
pub const LOCK_BODY: (f32, f32, f32) = (4.5, -0.5, 5.0);
pub const LOCK_R: f32 = 1.2;
pub const LOCK_SHACKLE: f32 = 2.8;
pub const LOCK_RISE: f32 = 2.5;
pub const LOCK_OPEN: f32 = 2.0;
/// 设置弹层：宽、每项的高、内边距、离顶栏多远、项的左右内边距；投影的偏移和几层
pub const POP_W: f32 = 210.0;
pub const POP_ITEM_H: f32 = 30.0;
pub const POP_PAD: f32 = 4.0;
pub const POP_GAP: f32 = 4.0;
pub const POP_ITEM_PAD_X: f32 = 10.0;
pub const SHADOW_Y: f32 = 4.0;
pub const SHADOW_STEPS: usize = 4;
/// 「⋯」小菜单的宽（放得下最长的「扫描中…」「New group」）
pub const MORE_W: f32 = 140.0;

/// 筛选栏：高、左右内边距；状态页签的高、左右内边距（窗口窄时收窄，最窄多少）、页签之间、文字与数字之间的间距、字号
pub const TOOLBAR_H: f32 = 34.0;
pub const TOOLBAR_PAD_X: f32 = 10.0;
pub const TAB_H: f32 = 24.0;
pub const TAB_PAD_X: f32 = 8.0;
pub const TAB_PAD_MIN: f32 = 4.0;
pub const TAB_GAP: f32 = 2.0;
pub const TAB_NUM_GAP: f32 = 4.0;
pub const SIZE_TAB: f32 = 12.0;
/// 搜索框：高、宽（页签右边放不下时变窄）、页签收窄内边距也要给它留出的宽、与页签的最小间距、左右内边距；清除按钮（×）的边长和图形的半边长
pub const SEARCH_H: f32 = 24.0;
pub const SEARCH_W: f32 = 170.0;
pub const SEARCH_MIN_W: f32 = 88.0;
pub const SEARCH_GAP: f32 = 8.0;
pub const SEARCH_PAD_X: f32 = 8.0;
pub const SEARCH_CLEAR: f32 = 16.0;
pub const SEARCH_CLEAR_GLYPH: f32 = 3.0;
/// 搜索框折到筛选栏第二行时多出的高：框高，加它下面留的边距（和页签上下留的一样）
pub const TOOLBAR_WRAP_H: f32 = SEARCH_H + (TOOLBAR_H - SEARCH_H) / 2.0;

/// 通用对话栏：高；「通用对话」的字号；聊天图标（`ICON_GRID` 的格子）的边长和轮廓
pub const BAR_H: f32 = 36.0;
pub const SIZE_BAR_TITLE: f32 = 12.0;
pub const BAR_ICON: f32 = 13.0;
pub const BAR_BUBBLE: [(f32, f32); 7] = [(2.5, 3.5), (13.5, 3.5), (13.5, 10.7), (7.0, 10.7), (4.2, 13.0), (4.2, 10.7), (2.5, 10.7)];

/// 详情抽屉：宽、最多占窗口宽的比例、头栏高、四周内边距、各段之间的间距、段内边距、段标题行高、
/// 键值行的高和键那一列的宽、按钮高和左右内边距、按钮之间的间距、终端项的高；滑出用多久
pub const DRAWER_W: f32 = 390.0;
pub const DRAWER_MAX: f32 = 0.9;
pub const DRAWER_HEAD_H: f32 = 36.0;
pub const DRAWER_PAD: f32 = 14.0;
pub const INFO_GAP: f32 = 12.0;
pub const INFO_PAD: f32 = 10.0;
pub const INFO_TITLE_H: f32 = 22.0;
pub const KV_H: f32 = 22.0;
pub const KV_KEY_W: f32 = 72.0;
pub const SHEET_BTN_H: f32 = 26.0;
pub const SHEET_BTN_PAD_X: f32 = 10.0;
pub const SHEET_BTN_GAP: f32 = 6.0;
pub const TERM_H: f32 = 46.0;
pub const SIZE_INFO: f32 = 12.0;
pub const DRAWER_SECS: f32 = 0.2;
/// 输入框（改简短名）比键值行的值那一格高多少
pub const NAME_BOX_H: f32 = 24.0;

/// 窗口最顶上双代理 7 日 Token 配比细条的高
pub const RATIO_H: f32 = 2.0;
/// 工作台顶栏下的额度·唤醒微条：高、左右内边距、两个代理之间的间距（中间一道竖线）和竖线的高、一个代理里各元素的间距、
/// 迷你进度条的宽和高；右端唤醒标的高、左右内边距、小圆点直径
pub const METER_H: f32 = 28.0;
pub const METER_PAD_X: f32 = 10.0;
pub const METER_GAP: f32 = 10.0;
pub const METER_SEP_H: f32 = 12.0;
pub const METER_INNER: f32 = 5.0;
pub const MINI_BAR_W: f32 = 34.0;
pub const MINI_BAR_H: f32 = 5.0;
pub const WAKE_CHIP_H: f32 = 20.0;
pub const WAKE_CHIP_PAD_X: f32 = 6.0;
pub const WAKE_DOT: f32 = 6.0;
/// 筛选栏的上沿：顶栏和额度·唤醒微条之下
pub const BAND_TOP: f32 = TOPBAR_H + METER_H;
/// 「用量」页每一段：上下、左右内边距，段标题行的高，段标题和内容、内容各块之间的间距
pub const SEC_PAD_Y: f32 = 12.0;
pub const SEC_PAD_X: f32 = 14.0;
pub const SEC_HEAD_H: f32 = 22.0;
pub const SEC_GAP: f32 = 8.0;
/// 小切换按钮（双色 / Claude / AGY、日 / 周、缓存）：高、左右内边距、两组之间的间距；「缓存」小方框（边长同图例小格）里勾号的点
pub const SEG_H: f32 = 21.0;
pub const SEG_PAD_X: f32 = 7.0;
pub const SEG_GROUP_GAP: f32 = 6.0;
pub const CHECK_TICK: [(f32, f32); 3] = [(2.5, 5.8), (4.6, 7.9), (8.6, 3.3)];
/// 「用量」页比这窄时热力图标题行的控件折到标题下面一行：中英文的标题和控件在这个宽度都排得下一行
pub const HEAT_ONE_ROW_W: f32 = 400.0;
/// 热力图上面的统计条：高、格里的左右内边距，格里名字、数、小字三行各自的上下沿（离统计条上沿）
pub const STAT_H: f32 = 52.0;
pub const STAT_PAD_X: f32 = 9.0;
pub const STAT_LINES: [(f32, f32); 3] = [(4.0, 18.0), (17.0, 35.0), (34.0, 48.0)];
/// 热力图：框的内边距、月份行的高、星期那一列的宽、星期字和格子的间距、格间距、格子最大和最小的边长、最多几周；
/// 按周时柱区的高、左边刻度那一列的宽、刻度字的行高；各档的不透明度（0 档只有凹槽底色）
pub const HEAT_PAD: f32 = 10.0;
pub const HEAT_MONTH_H: f32 = 14.0;
pub const HEAT_DAY_W: f32 = 20.0;
pub const HEAT_DAY_GAP: f32 = 4.0;
pub const HEAT_GAP: f32 = 3.0;
pub const HEAT_CELL_MAX: f32 = 15.0;
pub const HEAT_CELL_MIN: f32 = 11.0;
pub const HEAT_WEEKS: usize = 26;
pub const HEAT_BARS_H: f32 = 123.0;
pub const HEAT_AXIS_W: f32 = 38.0;
pub const HEAT_AXIS_H: f32 = 12.0;
pub const HEAT_ALPHA: [f32; 5] = [0.0, 0.30, 0.54, 0.78, 1.0];
/// 按周时柱子的不透明度（选中的是 1）、最矮的高占比（没有用量时、有用量时）
pub const BAR_ALPHA: f32 = 0.72;
pub const BAR_MIN: [f32; 2] = [0.02, 0.04];
/// 热力图下面选中那天（周）那一行的高、图例小格的边长和间距、代理色标那一行的高和色标的边长
pub const FOCUS_H: f32 = 26.0;
pub const LEGEND_CELL: f32 = 11.0;
pub const LEGEND_GAP: f32 = 2.0;
pub const KEY_H: f32 = 18.0;
pub const KEY_SWATCH: f32 = 9.0;
/// 项目消耗：每行的高和行距、名字那一列宽、合计和占比两列宽、条的高和最短的长（窄窗口里名字那一列让给它）；名字前色标的宽和高；没有记录时那一行的高
pub const PROJ_ROW_H: f32 = 24.0;
pub const PROJ_ROW_GAP: f32 = 5.0;
pub const PROJ_NAME_W: f32 = 140.0;
pub const PROJ_TOTAL_W: f32 = 66.0;
pub const PROJ_SHARE_W: f32 = 76.0;
pub const PROJ_BAR_H: f32 = 8.0;
pub const PROJ_BAR_MIN: f32 = 40.0;
pub const PROJ_SWATCH: (f32, f32) = (3.0, 11.0);
pub const EMPTY_H: f32 = 22.0;
/// 账号卡：上下内边距、左内边距（让出竖轨）、右内边距，头一行的高、额度行的高、额度行里标签和百分比两列宽、重置那一列的最大宽，
/// 额度条的高、卡片之间的间距、卡片头上小标签的高和左右内边距、注脚那一行的高和字离行顶的距离
pub const CARD_PAD: f32 = 8.0;
pub const CARD_PAD_L: f32 = 12.0;
pub const CARD_PAD_R: f32 = 10.0;
pub const CARD_HEAD_H: f32 = 20.0;
pub const QUOTA_ROW_H: f32 = 21.0;
pub const QUOTA_LABEL_W: f32 = 50.0;
pub const QUOTA_PCT_W: f32 = 38.0;
pub const QUOTA_RESET_W: f32 = 116.0;
pub const QUOTA_BAR_H: f32 = 7.0;
pub const CARD_GAP: f32 = 8.0;
pub const CARD_TAG_H: f32 = 17.0;
pub const CARD_TAG_PAD_X: f32 = 5.0;
pub const NOTE_H: f32 = 22.0;
pub const NOTE_PAD_T: f32 = 4.0;
/// 后台服务：唤醒框头栏的高和头栏里标题、副标题两行的上下沿（离框顶），每行的高、行左边状态点那一格的宽，
/// 诊断块每行的高和左边色条的宽，配置同步那一行的高
pub const WAKE_HEAD_H: f32 = 38.0;
pub const WAKE_HEAD_LINES: [(f32, f32); 2] = [(3.0, 20.0), (19.0, 35.0)];
pub const WAKE_ROW_H: f32 = 22.0;
pub const WAKE_MARK_W: f32 = 14.0;
pub const DIAG_LINE_H: f32 = 17.0;
pub const DIAG_RAIL: f32 = 2.0;
pub const SYNC_H: f32 = 30.0;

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
    /// 抽屉、态势条芯片的底色
    pub bg: D2D1_COLOR_F,
    /// 列表区的槽底：项目块、分组块之间的槽沟和分组托盘露出来的颜色
    pub trough: D2D1_COLOR_F,
    /// 顶栏、底栏
    pub chrome: D2D1_COLOR_F,
    /// 筛选栏
    pub toolbar: D2D1_COLOR_F,
    /// 次一级的面（报告路径框、聚合提示条）
    pub surface: D2D1_COLOR_F,
    /// 项目块里子行的底色
    pub row: D2D1_COLOR_F,
    /// 悬停（没有代理的行、页签、弹层里的项）
    pub raised: D2D1_COLOR_F,
    pub popover: D2D1_COLOR_F,
    pub input: D2D1_COLOR_F,
    /// 窗口四周的边线
    pub win_border: D2D1_COLOR_F,
    pub border: D2D1_COLOR_F,
    pub border_soft: D2D1_COLOR_F,
    pub border_strong: D2D1_COLOR_F,
    /// 分组：分组块底色、分组头底色、分组头的下边线；项目头的底色（比子行抬亮一档）、悬停时的底色和下边线
    pub group_bg: D2D1_COLOR_F,
    pub group_head: D2D1_COLOR_F,
    pub group_rule: D2D1_COLOR_F,
    pub proj_head: D2D1_COLOR_F,
    pub proj_head_hover: D2D1_COLOR_F,
    pub proj_rule: D2D1_COLOR_F,
    /// 项目名左边身份色标的几种颜色：紫、长春花蓝、兰紫、粉、玫红、金、黄绿。避开强调色（湖钴青）、三种状态色和两个代理的颜色，免得色标被看成状态
    pub project_hues: [D2D1_COLOR_F; PROJECT_HUES],
    /// 项目名：比正文更亮（暗色）、更深（亮色）的主色
    pub text_hi: D2D1_COLOR_F,
    pub text: D2D1_COLOR_F,
    pub text_2: D2D1_COLOR_F,
    pub muted: D2D1_COLOR_F,
    pub faint: D2D1_COLOR_F,
    /// 强调色（湖钴青）、上面的字、浅底、取名扫光
    pub accent: D2D1_COLOR_F,
    pub on_accent: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub accent_sweep: D2D1_COLOR_F,
    /// 选中的页签：底色、字、边框
    pub tab_on_bg: D2D1_COLOR_F,
    pub tab_on_text: D2D1_COLOR_F,
    pub tab_on_border: D2D1_COLOR_F,
    /// 控件悬停：底色、字
    pub hover_ctrl: D2D1_COLOR_F,
    pub hover_ctrl_text: D2D1_COLOR_F,
    /// 待确认：前景、到达时的扫光、内缘微光（平常、呼吸到最浓时）、行和标签的淡底、项目头左端的洗底
    pub confirm: D2D1_COLOR_F,
    pub confirm_sweep: D2D1_COLOR_F,
    pub confirm_glow: D2D1_COLOR_F,
    pub confirm_glow_hi: D2D1_COLOR_F,
    pub confirm_bg: D2D1_COLOR_F,
    pub confirm_wash: D2D1_COLOR_F,
    /// 完成未看
    pub done: D2D1_COLOR_F,
    pub done_sweep: D2D1_COLOR_F,
    pub done_glow: D2D1_COLOR_F,
    pub done_glow_hi: D2D1_COLOR_F,
    pub done_bg: D2D1_COLOR_F,
    pub done_wash: D2D1_COLOR_F,
    /// 运行中：前景、流动光段的亮处、竖轨的底、项目头左端的洗底（也是态势条里运行中芯片的底）
    pub running: D2D1_COLOR_F,
    pub running_bright: D2D1_COLOR_F,
    pub running_rail: D2D1_COLOR_F,
    pub running_wash: D2D1_COLOR_F,
    /// 子行缩进槽里的归属线
    pub tree_line: D2D1_COLOR_F,
    /// 休眠
    pub sleep: D2D1_COLOR_F,
    /// 状态色实心底上的字（悬停时的「确认」）
    pub on_status: D2D1_COLOR_F,
    /// 代理标的颜色（行不再按代理铺底，代理只靠右侧的彩色圆点和名字区分）
    pub agent_claude: D2D1_COLOR_F,
    pub agent_agy: D2D1_COLOR_F,
    /// 弹层的投影
    pub shadow: D2D1_COLOR_F,
    /// 抽屉滑出时盖在其余部分上的暗罩
    pub mask: D2D1_COLOR_F,
    /// 额度进度条的槽、热力图里没有用量那一格的凹槽底色
    pub bar_track: D2D1_COLOR_F,
    pub cell_empty: D2D1_COLOR_F,
    /// 额度用到 95% 以上的红
    pub danger: D2D1_COLOR_F,
}

impl Theme {
    /// 编号为 `hue` 的项目名颜色（见 `model::hues`），越界的绕回来
    pub fn project_color(&self, hue: usize) -> D2D1_COLOR_F {
        self.project_hues[hue % PROJECT_HUES]
    }

    /// 分组色条的颜色：编号依次是强调色、完成未看的绿、待确认的橙、AGY 的蓝，越界的按 0
    pub fn group_color(&self, n: u8) -> D2D1_COLOR_F {
        let all: [D2D1_COLOR_F; GROUP_COLORS as usize] = [self.accent, self.done, self.confirm, self.agent_agy];
        all.get(n as usize).copied().unwrap_or(self.accent)
    }
}

/// 冷石墨暗色
const DARK: Theme = Theme {
    dark: true,
    bg: hex(0x111519),
    trough: hex(0x0B0E12),
    chrome: hex(0x161B20),
    toolbar: hex(0x14191E),
    surface: hex(0x161B20),
    row: hex(0x13181E),
    raised: hex(0x1D242B),
    popover: hex(0x181E24),
    input: hex(0x0E1216),
    win_border: hex(0x2E3844),
    border: hex(0x2A323C),
    border_soft: hex(0x1F262E),
    border_strong: hex(0x3D4856),
    group_bg: hex(0x13181D),
    group_head: hex(0x192028),
    group_rule: hex(0x2D3642),
    proj_head: hex(0x1E2630),
    proj_head_hover: hex(0x242E3A),
    proj_rule: hex(0x2B3542),
    project_hues: [hex(0xB49BF2), hex(0x93A6F4), hex(0xD596E6), hex(0xF08BC0), hex(0xF2899B), hex(0xDDC060), hex(0xAFCF63)],
    text_hi: hex(0xEEF3F8),
    text: hex(0xDDE4EB),
    text_2: hex(0xB4C0CD),
    muted: hex(0x8D99A8),
    faint: hex(0x626E7D),
    accent: hex(0x52BEDE),
    on_accent: hex(0x0B1220),
    accent_soft: rgba(0x52BEDE, 0.14),
    accent_sweep: rgba(0x52BEDE, 0.20),
    tab_on_bg: rgba(0x52BEDE, 0.16),
    tab_on_text: hex(0x7BD2EC),
    tab_on_border: hex(0x52BEDE),
    hover_ctrl: hex(0x222B34),
    hover_ctrl_text: hex(0xEEF3F8),
    confirm: hex(0xEE9550),
    confirm_sweep: rgba(0xEE9550, 0.22),
    confirm_glow: rgba(0xEE9550, 0.15),
    confirm_glow_hi: rgba(0xEE9550, 0.28),
    confirm_bg: rgba(0xEE9550, 0.11),
    confirm_wash: rgba(0xEE9550, 0.08),
    done: hex(0x52C07F),
    done_sweep: rgba(0x52C07F, 0.22),
    done_glow: rgba(0x52C07F, 0.14),
    done_glow_hi: rgba(0x52C07F, 0.26),
    done_bg: rgba(0x52C07F, 0.10),
    done_wash: rgba(0x52C07F, 0.07),
    running: hex(0x52BEDE),
    running_bright: hex(0x98E6FB),
    running_rail: rgba(0x52BEDE, 0.22),
    running_wash: rgba(0x52BEDE, 0.05),
    tree_line: hex(0x293340),
    sleep: hex(0x7C8999),
    on_status: hex(0x0B1220),
    agent_claude: hex(0xEB9A79),
    agent_agy: hex(0x7DB8FA),
    shadow: rgba(0x000000, 0.48),
    mask: rgba(0x070A0E, 0.48),
    bar_track: hex(0x1D242C),
    cell_empty: hex(0x1A2028),
    danger: hex(0xF07070),
};

/// 白底亮色
const LIGHT: Theme = Theme {
    dark: false,
    bg: hex(0xFFFFFF),
    trough: hex(0xE6ECF2),
    chrome: hex(0xF6F8FA),
    toolbar: hex(0xF6F8FA),
    surface: hex(0xF6F8FA),
    row: hex(0xFFFFFF),
    raised: hex(0xEDF1F5),
    popover: hex(0xFFFFFF),
    input: hex(0xFFFFFF),
    win_border: hex(0xC9D3DE),
    border: hex(0xD9E0E7),
    border_soft: hex(0xE6ECF2),
    border_strong: hex(0xB6C3D1),
    group_bg: hex(0xF6F8FA),
    group_head: hex(0xEDF1F5),
    group_rule: hex(0xD0D9E3),
    proj_head: hex(0xEBF0F5),
    proj_head_hover: hex(0xE2E9F0),
    proj_rule: hex(0xCFD8E3),
    project_hues: [hex(0x6A47C8), hex(0x3F55C4), hex(0x9A3DB5), hex(0xB8337C), hex(0xC23350), hex(0x8A6A00), hex(0x5A7A12)],
    text_hi: hex(0x0E1621),
    text: hex(0x17202B),
    text_2: hex(0x3B4A5C),
    muted: hex(0x566476),
    faint: hex(0x7D8B9C),
    accent: hex(0x147491),
    on_accent: hex(0xFFFFFF),
    accent_soft: rgba(0x147491, 0.10),
    accent_sweep: rgba(0x147491, 0.16),
    tab_on_bg: hex(0xE2EFF4),
    tab_on_text: hex(0x0F5F78),
    tab_on_border: hex(0x147491),
    hover_ctrl: hex(0xE6ECF2),
    hover_ctrl_text: hex(0x17202B),
    confirm: hex(0xB9560A),
    confirm_sweep: rgba(0xB9560A, 0.16),
    confirm_glow: rgba(0xB9560A, 0.12),
    confirm_glow_hi: rgba(0xB9560A, 0.22),
    confirm_bg: rgba(0xB9560A, 0.08),
    confirm_wash: rgba(0xB9560A, 0.07),
    done: hex(0x1D7C43),
    done_sweep: rgba(0x1D7C43, 0.17),
    done_glow: rgba(0x1D7C43, 0.11),
    done_glow_hi: rgba(0x1D7C43, 0.21),
    done_bg: rgba(0x1D7C43, 0.07),
    done_wash: rgba(0x1D7C43, 0.06),
    running: hex(0x147491),
    running_bright: hex(0x34A8CC),
    running_rail: rgba(0x147491, 0.24),
    running_wash: rgba(0x147491, 0.05),
    tree_line: hex(0xCFD8E3),
    sleep: hex(0x6A7788),
    on_status: hex(0xFFFFFF),
    agent_claude: hex(0xA84928),
    agent_agy: hex(0x1D5BB8),
    shadow: rgba(0x000000, 0.12),
    mask: rgba(0x111519, 0.24),
    bar_track: hex(0xE6ECF2),
    cell_empty: hex(0xE8EDF2),
    danger: hex(0xC42B2B),
};

impl Theme {
    /// 按是否暗色取一套调色板
    pub fn new(dark: bool) -> Theme {
        if dark { DARK } else { LIGHT }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两种颜色的对比度（WCAG 的算法）
    fn contrast(a: D2D1_COLOR_F, b: D2D1_COLOR_F) -> f32 {
        let lum = |c: D2D1_COLOR_F| {
            let ch = |v: f32| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn project_names_read_at_7_to_1_and_every_identity_swatch_stands_out_at_3_to_1_on_the_project_head_in_both_themes() {
        for dark in [true, false] {
            let t = Theme::new(dark);
            let mode = if dark { "暗色" } else { "亮色" };
            for head in [t.proj_head, t.proj_head_hover] {
                let k = contrast(t.text_hi, head);
                assert!(k >= 7.0, "{mode} 项目名：对比度 {k:.2}");
            }
            for (i, c) in t.project_hues.iter().enumerate() {
                let k = contrast(*c, t.proj_head);
                assert!(k >= 3.0, "{mode} 第 {i} 种色标：对比度 {k:.2}");
            }
        }
    }

    #[test]
    fn muted_text_reads_at_4_5_to_1_on_rows_project_heads_and_the_radar_strip_in_both_themes() {
        for dark in [true, false] {
            let t = Theme::new(dark);
            for (what, ground) in [("子行", t.row), ("项目头", t.proj_head), ("态势条", t.chrome), ("芯片", t.bg)] {
                let k = contrast(t.muted, ground);
                assert!(k >= 4.5, "{} {what}：对比度 {k:.2}", if dark { "暗色" } else { "亮色" });
            }
        }
    }
}
