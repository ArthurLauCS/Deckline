//! 设计令牌：两套调色板（柔和石墨暗色、瓷白亮色）、字体名、尺寸。绘制代码只引用这里的字段和常量，不写色值和魔数。

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

/// 字体：全部用系统自带字体，不随程序带字体文件。缺少首选字体时退到括号里的备选
pub const FONT_UI: &str = "Segoe UI Variable Text";
pub const FONT_UI_FALLBACK: &str = "Segoe UI";
pub const FONT_DISPLAY: &str = "Segoe UI Variable Display";
pub const FONT_MONO: &str = "Cascadia Mono";
pub const FONT_MONO_FALLBACK: &str = "Consolas";
/// 汉字回退字体：Segoe UI 系列不含汉字，统一落到它，避免系统挑出风格不一的字体
pub const FONT_CJK: &str = "Microsoft YaHei UI";

/// 字号（DIP）
pub const SIZE_BRAND: f32 = 14.5;
pub const SIZE_PROJECT: f32 = 13.5;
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
/// 状态图形：菱形边长、实心圆直径、圆环外径与线宽、空心小圆外径与线宽、半月外圆半径与挖去的圆半径及偏移
pub const GLYPH_DIAMOND: f32 = 8.0;
pub const GLYPH_DOT: f32 = 8.0;
pub const GLYPH_RING: f32 = 11.0;
pub const GLYPH_RING_STROKE: f32 = 1.5;
pub const GLYPH_IDLE: f32 = 7.0;
pub const GLYPH_MOON_R: f32 = 5.5;
pub const GLYPH_MOON_CUT_R: f32 = 4.6;
pub const GLYPH_MOON_CUT_DX: f32 = 2.6;
pub const GLYPH_MOON_CUT_DY: f32 = -2.2;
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
/// 底栏：高度、左右内边距、状态点直径、点与文字的间距
pub const STATUS_H: f32 = 28.0;
pub const STATUS_PAD_X: f32 = 14.0;
pub const STATUS_DOT: f32 = 6.0;
pub const STATUS_DOT_GAP: f32 = 6.0;
/// 滚轮每格滚动的距离；滚动条的宽、距右边、最短长度
pub const WHEEL_STEP: f32 = 40.0;
pub const SCROLLBAR_W: f32 = 3.0;
pub const SCROLLBAR_MARGIN: f32 = 3.0;
pub const SCROLLBAR_MIN: f32 = 16.0;
/// 量文字宽度时用的排版框（足够宽、足够高，不触发截断）
pub const TEXT_MEASURE_W: f32 = 4096.0;
pub const TEXT_MEASURE_H: f32 = 64.0;
/// 断线后整个列表变弱：盖在上面的底色罩的不透明度
pub const OFFLINE_VEIL: f32 = 0.55;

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
    /// 窗口底色
    pub bg: D2D1_COLOR_F,
    /// 项目卡片、顶栏、底栏
    pub surface: D2D1_COLOR_F,
    /// 项目头
    pub proj_head: D2D1_COLOR_F,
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
}

/// 柔和石墨暗色
const DARK: Theme = Theme {
    bg: hex(0x0F1218),
    surface: hex(0x1B202A),
    proj_head: hex(0x212835),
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
};

/// 瓷白亮色
const LIGHT: Theme = Theme {
    bg: hex(0xE9EDF3),
    surface: hex(0xFFFFFF),
    proj_head: hex(0xF3F6FA),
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
};

impl Theme {
    /// 把调色板换算成绘制用的颜色；颜色取自确认过的原型
    pub fn new(dark: bool) -> Theme {
        if dark { DARK } else { LIGHT }
    }
}
