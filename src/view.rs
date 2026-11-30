//! 界面的排版和绘制。尺寸都是 DIP，绘制时由渲染目标按窗口 DPI 缩放。
//! 窗口四周一圈细边线，从上到下：顶栏（应用名和副标题，主题、最小化、关闭按钮，空白处是窗口的拖动区）、可滚动的项目卡片列表、
//! 底栏（Orca 的连接状态和提示）。
//! 这里只负责把算好的卡片画出来，算出可点区域、要呼吸旋转的位置和滚动动画每一步的位置，不判定状态，不排序。
//! Orca 在线时，待确认行的竖轨和运行中行的圆环由叠在上面的动效图层显示（见 `gfx`），这里不画它们，只给出位置和那两块图的画法。
//! 排好的文字由 `Fonts` 留到下一帧再用，每画完一帧丢掉这一帧没用到的。
//! 绘制函数都接收同一个绘制上下文 `P`（画布、画刷、主题、字体）；位置按左、上、宽分开传，卡片叫 `c`，行叫 `r`。

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::{Matrix3x2, Vector2};
use windows::core::*;

use crate::config::tr;
use crate::gfx::{Spot, SpotKind};
use crate::model::{AgentKind, Card, Jump, Row, RowState};
use crate::theme::*;

/// 顶栏上的应用名
const APP_NAME: &str = "Deckline";
/// 第二行里工作树名和分支之间的分隔点
const DOT: &str = "·";

/// 可点击的区域
#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    Theme,
    Minimize,
    Close,
    /// 一行，带着画它时的跳转目标：单击跳到按下时画着的那一行，之后到达的新内容不改变它
    Row(Jump),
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
    /// 项目名
    pub project: IDWriteTextFormat,
    /// 项目头右端的计数
    pub count: IDWriteTextFormat,
    /// 行主标题
    pub title: IDWriteTextFormat,
    /// 行第二行：工作树名 · 分支名
    pub line2: IDWriteTextFormat,
    /// 对话摘要
    pub summary: IDWriteTextFormat,
    /// 状态标签文字
    pub pill: IDWriteTextFormat,
    /// 代理标文字
    pub agent: IDWriteTextFormat,
    /// 等宽相对时间，右对齐
    pub age: IDWriteTextFormat,
    /// 底栏文字
    pub status: IDWriteTextFormat,
    /// 居中的提示文字（列表区空白时）
    pub center: IDWriteTextFormat,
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
            project: mk(FONT_DISPLAY, SIZE_PROJECT, b),
            count: mk(mono, SIZE_COUNT, n),
            title: mk(FONT_UI, SIZE_TITLE, n),
            line2: mk(mono, SIZE_LINE2, n),
            summary: mk(FONT_UI, SIZE_SUMMARY, n),
            pill: mk(FONT_UI, SIZE_PILL, b),
            agent: mk(mono, SIZE_AGENT, n),
            age,
            status: mk(FONT_UI, SIZE_STATUS, n),
            center,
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
        let half = HAIRLINE / 2.0;
        let inner = rect(rc.left + half, rc.top + half, rc.right - half, rc.bottom - half);
        unsafe {
            self.br.SetColor(&color);
            self.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: inner, radiusX: radius, radiusY: radius }, self.br, HAIRLINE, None);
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

    /// 把后面的绘制裁成圆角矩形，直到 `PopLayer`；成功返回真
    fn push_round_clip(&self, rc: &D2D_RECT_F, radius: f32) -> bool {
        unsafe {
            let Ok(factory) = self.dc.GetFactory() else { return false };
            let Ok(round) = factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: *rc, radiusX: radius, radiusY: radius }) else { return false };
            let Ok(mask) = round.cast::<ID2D1Geometry>() else { return false };
            self.push_layer(rc, Some(mask), 1.0);
            true
        }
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

/// 点 `(x, y)`（DIP，窗口客户区坐标）落在 `hits` 里的哪个可点区域上；各区域互不重叠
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

/// 主题、最小化、关闭三个按钮的位置：从顶栏右内边距起向左排，垂直居中；`w` 是窗口宽
fn button_rects(w: f32) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
    let top = (TOPBAR_H - BTN_H) / 2.0;
    let left_of = |right: f32| rect(right - BTN_W, top, right, top + BTN_H);
    let close = left_of(w - TOPBAR_PAD);
    let min = left_of(close.left - BTN_GAP);
    let theme = left_of(min.left - BTN_GAP);
    (theme, min, close)
}

/// 矩形的中心
fn center_of(rc: &D2D_RECT_F) -> (f32, f32) {
    ((rc.left + rc.right) / 2.0, (rc.top + rc.bottom) / 2.0)
}

/// 主题按钮上的图形：暗色下是太阳（圆圈加一圈光芒），亮色下是月亮（实心圆用按钮底色 `bg` 挖掉右上的一块）；`center` 是按钮中心
fn theme_glyph(p: &P, center: (f32, f32), bg: D2D1_COLOR_F) {
    let color = p.theme.text_2;
    if p.theme.dark {
        p.stroke_circle(center, SUN_R, color, BTN_GLYPH_STROKE);
        for k in 0..SUN_RAYS {
            let (sin, cos) = (k as f32 * std::f32::consts::TAU / SUN_RAYS as f32).sin_cos();
            let at = |reach: f32| (center.0 + cos * reach, center.1 + sin * reach);
            p.line(at(SUN_RAY_IN), at(SUN_RAY_OUT), color, BTN_GLYPH_STROKE);
        }
    } else {
        let moon = (center.0 + MOON_SHIFT.0, center.1 + MOON_SHIFT.1);
        p.fill_circle(moon, MOON_R, color);
        p.fill_circle((moon.0 + MOON_CUT.0, moon.1 + MOON_CUT.1), MOON_R, bg);
    }
}

/// 顶栏：应用名和副标题（副标题整段放不下时不显示），右端是主题、最小化、关闭三个按钮（位置来自 `button_rects`），悬停的按钮抬亮；
/// 主题按钮在暗色下画太阳，亮色下画月亮，最小化是一横，关闭是一个叉。`w` 是窗口宽，`hover` 是这一帧的悬停区域
fn topbar(p: &P, w: f32, hover: Option<&Hit>) {
    p.fill(&rect(0.0, 0.0, w, TOPBAR_H), p.theme.surface);
    p.fill(&rect(0.0, TOPBAR_H - HAIRLINE, w, TOPBAR_H), p.theme.border);
    let (theme, min, close) = button_rects(w);
    let name_end = (TOPBAR_PAD + p.fonts.width(APP_NAME, &p.fonts.brand)).min(theme.left - BTN_GAP);
    p.put(APP_NAME, &p.fonts.brand, &rect(TOPBAR_PAD, 0.0, name_end, TOPBAR_H), p.theme.text);
    // 副标题前有一道竖线隔开应用名
    let sub = tr("Claude & AGY 工作树", "Claude & AGY Worktrees");
    let sep = name_end + BRAND_GAP;
    let sub_left = sep + HAIRLINE + BRAND_GAP;
    let sub_right = sub_left + p.fonts.width(sub, &p.fonts.sub);
    if sub_right <= theme.left - BRAND_GAP {
        p.fill(&rect(sep, (TOPBAR_H - BRAND_SEP_H) / 2.0, sep + HAIRLINE, (TOPBAR_H + BRAND_SEP_H) / 2.0), p.theme.border);
        p.put(sub, &p.fonts.sub, &rect(sub_left, 0.0, sub_right, TOPBAR_H), p.theme.muted);
    }
    // 一个按钮：悬停时抬亮，细边框，中心画图形 `mark`；`mark` 拿到按钮此刻的底色（月亮用它挖掉一块）
    let button = |rc: D2D_RECT_F, hit: Hit, mark: &dyn Fn((f32, f32), D2D1_COLOR_F)| {
        let hovered = hover == Some(&hit);
        let bg = if hovered { p.theme.raised } else { p.theme.surface };
        if hovered {
            p.fill_round(&rc, R_SM, bg);
        }
        p.stroke_round(&rc, R_SM, p.theme.border);
        mark(center_of(&rc), bg);
    };
    button(theme, Hit::Theme, &|center, bg| theme_glyph(p, center, bg));
    button(min, Hit::Minimize, &|(cx, cy), _| p.line((cx - BTN_GLYPH, cy), (cx + BTN_GLYPH, cy), p.theme.text_2, BTN_GLYPH_STROKE));
    button(close, Hit::Close, &|(cx, cy), _| {
        p.line((cx - BTN_GLYPH, cy - BTN_GLYPH), (cx + BTN_GLYPH, cy + BTN_GLYPH), p.theme.text_2, BTN_GLYPH_STROKE);
        p.line((cx - BTN_GLYPH, cy + BTN_GLYPH), (cx + BTN_GLYPH, cy - BTN_GLYPH), p.theme.text_2, BTN_GLYPH_STROKE);
    });
}

/// 一行里各个元素的位置（DIP）
struct RowGeom {
    /// 左边的状态竖轨
    rail: D2D_RECT_F,
    /// 状态图形的中心：竖轨右边那个图标位的正中，和主标题那一行垂直居中
    glyph: (f32, f32),
    /// 项目名和行里三行文字共用的左缘
    left: f32,
    /// 代理标、相对时间和文字右端共用的右缘
    right: f32,
}

/// 一行里各个元素的位置；`(x, y)` 是行的左上角，`w` 是行宽。项目头和行共用同一条文字左缘
fn row_geom(x: f32, y: f32, w: f32) -> RowGeom {
    let rail = rect(x, y, x + RAIL_W, y + ROW_H);
    let slot_left = rail.right + SLOT_ML;
    let glyph = (slot_left + SLOT_W / 2.0, y + ROW_PAD_T + TITLE_H / 2.0);
    RowGeom { rail, glyph, left: slot_left + SLOT_W + SLOT_MR, right: x + w - ROW_PAD_R }
}

/// 卡片的左缘和宽度：窗口宽 `w` 两边各留出列表的左右边距
fn card_span(w: f32) -> (f32, f32) {
    (LIST_PAD_X, w - 2.0 * LIST_PAD_X)
}

/// 一张有 `rows` 行的卡片的高度：上下边框、项目头和各行
fn card_h(rows: usize) -> f32 {
    2.0 * HAIRLINE + HEAD_H + rows as f32 * ROW_H
}

/// 卡片里第 `i` 行占的矩形：卡片边框之内，项目头之下一行接一行；`(x, y)` 是卡片的左上角，`w` 是卡片宽
fn row_rect(x: f32, y: f32, w: f32, i: usize) -> D2D_RECT_F {
    let top = y + HAIRLINE + HEAD_H + i as f32 * ROW_H;
    rect(x + HAIRLINE, top, x + w - HAIRLINE, top + ROW_H)
}

/// 各张卡片的上沿（内容坐标）：从列表上边距起一张接一张，中间隔一个卡片间距
fn card_tops(cards: &[Card]) -> Vec<f32> {
    let mut y = LIST_PAD_TOP;
    let mut tops = Vec::new();
    for c in cards {
        tops.push(y);
        y += card_h(c.rows.len()) + CARD_GAP;
    }
    tops
}

/// 列表内容的总高：最后一张卡片的下沿再加下边距；没有卡片时为 0
fn content_height(cards: &[Card]) -> f32 {
    match (card_tops(cards).last(), cards.last()) {
        (Some(top), Some(c)) => top + card_h(c.rows.len()) + LIST_PAD_BOTTOM,
        _ => 0.0,
    }
}

/// 列表区的上沿和下沿（窗口坐标）：顶栏之下、底栏之上；`win_h` 是窗口高
pub fn list_area(win_h: f32) -> (f32, f32) {
    (TOPBAR_H, win_h - STATUS_H)
}

/// 列表区的高：窗口高减去顶栏和底栏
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

/// 待确认竖轨的样子：宽 `RAIL_W`、高一行的实心条；`(x, y)` 是左上角
pub fn rail_art(p: &P, x: f32, y: f32) {
    p.fill(&rect(x, y, x + RAIL_W, y + ROW_H), p.theme.confirm);
}

/// 运行中圆环的样子：一圈淡色，加顶上正中左右各 45 度的四分之一圈亮色；画在边长 `RING_ART` 的方块正中，`(x, y)` 是方块的左上角
pub fn ring_art(p: &P, x: f32, y: f32) {
    let center = (x + RING_ART / 2.0, y + RING_ART / 2.0);
    let radius = (GLYPH_RING - GLYPH_RING_STROKE) / 2.0;
    p.stroke_circle(center, radius, p.theme.border_strong, GLYPH_RING_STROKE);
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

/// 这种状态的行哪一部分会动：待确认的竖轨呼吸，运行中的圆环旋转，其余不动
fn motion_of(state: RowState) -> Option<SpotKind> {
    match state {
        RowState::Confirm => Some(SpotKind::Rail),
        RowState::Running => Some(SpotKind::Ring),
        RowState::Unseen | RowState::Idle | RowState::Asleep => None,
    }
}

/// 状态图形：待确认是菱形，完成未看是实心圆，运行中是带一段亮色的圆环，休眠是半月，空闲是空心小圆；`center` 是图形中心，`bg` 是图形后面的底色
fn glyph(p: &P, state: RowState, center: (f32, f32), bg: D2D1_COLOR_F) {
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

/// 状态的文字和颜色：文字、前景色、标签底色（没有底色的只显示文字）；空闲没有状态文字
fn state_word(theme: &Theme, state: RowState) -> Option<(&'static str, D2D1_COLOR_F, Option<D2D1_COLOR_F>)> {
    match state {
        RowState::Confirm => Some((tr("待确认", "Confirm"), theme.confirm, Some(theme.confirm_pill))),
        RowState::Unseen => Some((tr("完成未看", "Unread"), theme.done, Some(theme.done_pill))),
        RowState::Running => Some((tr("运行中", "Running"), theme.running, Some(theme.running_pill))),
        RowState::Asleep => Some((tr("休眠", "Asleep"), theme.sleep, None)),
        RowState::Idle => None,
    }
}

/// 代理标的文字和颜色：Claude 和 AGY 各有颜色，其他类型用中性色
fn agent_label(theme: &Theme, kind: AgentKind) -> (&'static str, D2D1_COLOR_F) {
    match kind {
        AgentKind::Claude => ("Claude", theme.agent_claude),
        AgentKind::Agy => ("AGY", theme.agent_agy),
        AgentKind::Other => (tr("代理", "Agent"), theme.muted),
    }
}

/// 一个工作树行：状态竖轨、状态图形和文字、主标题、工作树名与分支名（分支名前有分支图形）、对话摘要、代理标、相对时间；休眠的行整体变淡。
/// `(x, y)` 是行的左上角，`w` 是行宽；`hovered` 是鼠标停在这一行上，`last` 是卡片里的最后一行（不画下边线），
/// `animated` 为真时待确认的竖轨和运行中的圆环留给动效图层画
#[allow(clippy::too_many_arguments)]
fn row(p: &P, r: &Row, x: f32, y: f32, w: f32, hovered: bool, last: bool, animated: bool) {
    let geom = row_geom(x, y, w);
    let full = rect(x, y, x + w, y + ROW_H);
    // 休眠的行画在一个降低了不透明度的图层里，整行一起变淡（悬停时淡得少些）
    let asleep = r.state == RowState::Asleep;
    if asleep {
        p.push_layer(&full, None, if hovered { ASLEEP_HOVER_ALPHA } else { ASLEEP_ALPHA });
    }

    // 底色：待确认、完成未看各有常亮的浅底，悬停时加深；其余悬停时抬亮
    let lit = match r.state {
        RowState::Confirm => Some(if hovered { p.theme.confirm_hover } else { p.theme.confirm_bg }),
        RowState::Unseen => Some(if hovered { p.theme.done_hover } else { p.theme.done_bg }),
        _ => None,
    };
    let ground = if hovered && lit.is_none() { p.theme.raised } else { p.theme.surface };
    p.fill(&full, ground);
    if let Some(tint) = lit {
        p.fill(&full, tint);
    }
    // 竖轨：待确认的画法和动效图层共用 `rail_art`，完成未看、运行中是各自颜色的实心条。
    // 会动的那一部分（待确认的竖轨、运行中的圆环）在 `animated` 时留给动效图层
    let moving = if animated { motion_of(r.state) } else { None };
    match r.state {
        RowState::Confirm if moving != Some(SpotKind::Rail) => rail_art(p, geom.rail.left, geom.rail.top),
        RowState::Unseen => p.fill(&geom.rail, p.theme.done),
        RowState::Running => p.fill(&geom.rail, p.theme.running),
        RowState::Confirm | RowState::Idle | RowState::Asleep => {}
    }
    if !last {
        p.fill(&rect(x, y + ROW_H - HAIRLINE, x + w, y + ROW_H), p.theme.border_soft);
    }
    if moving != Some(SpotKind::Ring) {
        glyph(p, r.state, geom.glyph, ground);
    }

    // 第一行右侧，从右缘向左排：相对时间、代理标、状态文字；主标题用掉剩下的宽度
    let title_top = y + ROW_PAD_T;
    let title_mid = geom.glyph.1;
    let line1 = |left: f32, right: f32| rect(left, title_top, right, title_top + TITLE_H);
    p.put(&r.ago, &p.fonts.age, &line1(geom.right - AGE_W, geom.right), p.theme.faint);
    let mut edge = geom.right - AGE_W - ITEM_GAP;
    for (kind, weak) in r.marks.iter().rev() {
        let (label, color) = agent_label(p.theme, *kind);
        let text_w = p.fonts.width(label, &p.fonts.agent);
        edge -= MARK_DOT + MARK_GAP + text_w;
        p.fill_circle((edge + MARK_DOT / 2.0, title_mid), MARK_DOT / 2.0, faded(color, if *weak { MARK_WEAK_ALPHA } else { 1.0 }));
        let text_left = edge + MARK_DOT + MARK_GAP;
        p.put(label, &p.fonts.agent, &line1(text_left, text_left + text_w), if *weak { p.theme.faint } else { p.theme.muted });
        edge -= ITEM_GAP;
    }
    if let Some((word, color, pill)) = state_word(p.theme, r.state) {
        let text_w = p.fonts.width(word, &p.fonts.pill);
        let pad = if pill.is_some() { PILL_PAD_X } else { 0.0 };
        edge -= text_w + 2.0 * pad;
        if let Some(bg) = pill {
            p.fill_round(&rect(edge, title_mid - PILL_H / 2.0, edge + text_w + 2.0 * pad, title_mid + PILL_H / 2.0), PILL_R, bg);
        }
        p.put(word, &p.fonts.pill, &line1(edge + pad, edge + pad + text_w), color);
        edge -= ITEM_GAP;
    }

    // 空闲、休眠的行文字更淡；主标题一律弱化（还没有简短名）
    let calm = matches!(r.state, RowState::Idle | RowState::Asleep);
    let title_color = if calm { p.theme.muted } else { p.theme.text_2 };
    p.put(&r.title, &p.fonts.title, &line1(geom.left, edge.max(geom.left)), title_color);

    // 第二行：工作树名（最宽 DIR_MAX_W）、分隔点、分支图形和分支名，三段各自着色；主工作区在右缘标「主」
    let line2_top = title_top + TITLE_H + LINE_GAP;
    let line2 = |left: f32, right: f32| rect(left, line2_top, right.max(left), line2_top + LINE2_H);
    let mut line2_right = geom.right;
    if r.main {
        let word = tr("主", "Main");
        let tag_w = p.fonts.width(word, &p.fonts.pill) + 2.0 * MAIN_TAG_PAD_X;
        let tag = rect(geom.right - tag_w, line2_top + (LINE2_H - MAIN_TAG_H) / 2.0, geom.right, line2_top + (LINE2_H + MAIN_TAG_H) / 2.0);
        p.stroke_round(&tag, PILL_R, p.theme.border_strong);
        p.put(word, &p.fonts.pill, &rect(tag.left + MAIN_TAG_PAD_X, tag.top, tag.right - MAIN_TAG_PAD_X, tag.bottom), p.theme.muted);
        line2_right = tag.left - ITEM_GAP;
    }
    let dir_end = (geom.left + p.fonts.width(&r.dir, &p.fonts.line2).min(DIR_MAX_W)).min(line2_right);
    p.put(&r.dir, &p.fonts.line2, &line2(geom.left, dir_end), p.theme.muted);
    if let Some(branch) = &r.branch {
        let dot_left = dir_end + LINE2_GAP;
        let dot_end = dot_left + p.fonts.width(DOT, &p.fonts.line2);
        p.put(DOT, &p.fonts.line2, &line2(dot_left, dot_end), p.theme.faint);
        let glyph_left = dot_end + LINE2_GAP;
        branch_glyph(p, glyph_left, line2_top + (LINE2_H - BRANCH_GLYPH) / 2.0, p.theme.text_2);
        p.put(branch, &p.fonts.line2, &line2(glyph_left + BRANCH_GLYPH + BRANCH_GAP, line2_right), p.theme.text_2);
    }

    // 第三行：对话摘要；没有对话时更淡
    let summary_top = line2_top + LINE2_H + LINE_GAP;
    let summary_color = if r.summary_weak {
        p.theme.faint
    } else if matches!(r.state, RowState::Confirm | RowState::Unseen) {
        p.theme.text_2
    } else {
        p.theme.muted
    };
    p.put(&r.summary, &p.fonts.summary, &rect(geom.left, summary_top, geom.right, summary_top + SUMMARY_H), summary_color);
    if asleep {
        unsafe {
            p.dc.PopLayer();
        }
    }
}

/// 项目头右端的计数，从左到右：待确认、完成未看的行数（为 0 的不显示，各带自己的状态），工作树数（总显示，不带状态）
fn head_counts(c: &Card) -> Vec<(Option<RowState>, String)> {
    let mut counts: Vec<(Option<RowState>, String)> = [(RowState::Confirm, c.confirm), (RowState::Unseen, c.unseen)]
        .into_iter()
        .filter(|&(_, n)| n > 0)
        .map(|(state, n)| (Some(state), n.to_string()))
        .collect();
    let trees = c.rows.len();
    counts.push((None, format!("{trees} {}", tr("树", if trees == 1 { "tree" } else { "trees" }))));
    counts
}

/// 一个项目：项目头（顶部一条高光线，项目名，右端是待确认、完成未看的行数和工作树数）和它下面的各行（行的位置来自 `row_rect`）。
/// `(x, y)` 是卡片的左上角，`w` 是卡片宽；`hovered` 是要画成悬停的那一行的跳转目标，没有要画成悬停的行时为空；
/// `animated` 为真时待确认的竖轨和运行中的圆环留给动效图层画
fn card(p: &P, c: &Card, x: f32, y: f32, w: f32, hovered: Option<&Jump>, animated: bool) {
    let outer = rect(x, y, x + w, y + card_h(c.rows.len()));
    // 行的底色和竖轨是方角的，裁成卡片的圆角
    let clipped = p.push_round_clip(&outer, R_MD);
    p.fill(&outer, p.theme.surface);

    // 项目头：项目名和各行文字共用左缘；下面有行时才画下边线
    let inner_x = x + HAIRLINE;
    let inner_w = w - 2.0 * HAIRLINE;
    let head_top = y + HAIRLINE;
    let head_bottom = head_top + HEAD_H - HAIRLINE;
    p.fill(&rect(inner_x, head_top, inner_x + inner_w, head_top + HEAD_H), p.theme.proj_head);
    p.fill(&rect(inner_x, head_top, inner_x + inner_w, head_top + HAIRLINE), p.theme.sheen);
    if !c.rows.is_empty() {
        p.fill(&rect(inner_x, head_bottom, inner_x + inner_w, head_top + HEAD_H), p.theme.border);
    }
    let geom = row_geom(inner_x, head_top, inner_w);
    // 计数从右缘向左排，数字前面是状态图形；项目名用掉剩下的宽度
    let mid = (head_top + head_bottom) / 2.0;
    let mut edge = geom.right;
    for (state, text) in head_counts(c).iter().rev() {
        let text_w = p.fonts.width(text, &p.fonts.count);
        edge -= text_w;
        let color = state.and_then(|s| state_word(p.theme, s)).map_or(p.theme.muted, |(_, color, _)| color);
        p.put(text, &p.fonts.count, &rect(edge, head_top, edge + text_w, head_bottom), color);
        if let Some(state) = state {
            edge -= COUNT_GAP + COUNT_GLYPH;
            let center = (edge + COUNT_GLYPH / 2.0, mid);
            if *state == RowState::Confirm {
                diamond(p, center, COUNT_GLYPH, COUNT_DIAMOND_R, color);
            } else {
                p.fill_circle(center, COUNT_GLYPH / 2.0, color);
            }
        }
        edge -= ITEM_GAP;
    }
    p.put(&c.name, &p.fonts.project, &rect(geom.left, head_top, edge.max(geom.left), head_bottom), p.theme.text);

    for (i, r) in c.rows.iter().enumerate() {
        let area = row_rect(x, y, w, i);
        row(p, r, area.left, area.top, area.right - area.left, hovered == Some(&r.jump), i + 1 == c.rows.len(), animated);
    }
    if clipped {
        unsafe {
            p.dc.PopLayer();
        }
    }
    p.stroke_round(&outer, R_MD, p.theme.border_strong);
}

/// 这一帧里要呼吸、要旋转的位置（窗口坐标）：露在列表区里的待确认行的竖轨和运行中行的圆环，完全滚出列表区的不算；
/// 卡片最后一行的竖轨标上要裁圆角。`tops` 是各卡片的上沿（内容坐标），`scroll` 是滚动量，`size` 是窗口的宽和高
fn spots(cards: &[Card], tops: &[f32], scroll: f32, size: (f32, f32)) -> Vec<Spot> {
    let (top, bottom) = list_area(size.1);
    let (card_x, card_w) = card_span(size.0);
    let mut out = Vec::new();
    for (c, &card_y) in cards.iter().zip(tops) {
        for (i, r) in c.rows.iter().enumerate() {
            let area = row_rect(card_x, card_y + top - scroll, card_w, i);
            let geom = row_geom(area.left, area.top, area.right - area.left);
            let (kind, (x, y), h) = match motion_of(r.state) {
                Some(SpotKind::Rail) => (SpotKind::Rail, (geom.rail.left, geom.rail.top), ROW_H),
                Some(SpotKind::Ring) => (SpotKind::Ring, (geom.glyph.0 - RING_ART / 2.0, geom.glyph.1 - RING_ART / 2.0), RING_ART),
                None => continue,
            };
            if shows(y, y + h, (top, bottom)) {
                out.push(Spot { kind, x, y, round: kind == SpotKind::Rail && i + 1 == c.rows.len() });
            }
        }
    }
    out
}

/// 底栏：Orca 的连接状态（状态点加文字）；有提示时在右边显示提示。`y` 是底栏的上沿，`w` 是窗口宽
fn statusbar(p: &P, online: bool, notice: Option<&str>, y: f32, w: f32) {
    p.fill(&rect(0.0, y, w, y + STATUS_H), p.theme.surface);
    p.fill(&rect(0.0, y, w, y + HAIRLINE), p.theme.border);
    p.fill_circle((STATUS_PAD_X + STATUS_DOT / 2.0, y + STATUS_H / 2.0), STATUS_DOT / 2.0, if online { p.theme.done } else { p.theme.faint });
    let text = if online { tr("Orca 已连接", "Orca connected") } else { tr("Orca 未运行", "Orca is not running") };
    let text_left = STATUS_PAD_X + STATUS_DOT + STATUS_DOT_GAP;
    let text_w = p.fonts.width(text, &p.fonts.status);
    p.put(text, &p.fonts.status, &rect(text_left, y, text_left + text_w, y + STATUS_H), p.theme.muted);
    if let Some(hint) = notice {
        p.put(hint, &p.fonts.status, &rect(text_left + text_w + 2.0 * STATUS_PAD_X, y, w - STATUS_PAD_X, y + STATUS_H), p.theme.text_2);
    }
}

/// 画整个窗口：四周的细边线、顶栏、可滚动的项目卡片列表、底栏。先排出这一帧的可点区域，鼠标下的那一个就是这一帧的悬停，再照它画；
/// 返回可点区域、内容总高、这个悬停区域，以及要呼吸、旋转的位置。`scroll` 是滚动量（DIP，滚动动画中带小数），
/// 先收回到内容之内再取整到整个设备像素，画面、可点区域和要呼吸旋转的位置都按取整后的位置；列表里只画露在列表区里的卡片。
/// `cursor` 是此刻鼠标在窗口里的位置（DIP，鼠标不在窗口里时为空），`size` 是窗口客户区的宽和高。
/// Orca 在线时，那些位置上的竖轨和圆环留给动效图层画；不在线时行不可点、不画行的悬停，竖轨和圆环静止地画出来，没有要呼吸、旋转的位置。
/// 画完丢掉这一帧没用到的排好的文字
pub fn draw(p: &P, cards: &[Card], online: bool, notice: Option<&str>, scroll: f32, cursor: Option<(f32, f32)>, size: (f32, f32)) -> Frame {
    let (w, h) = size;
    let content_h = content_height(cards);
    // 画面停在整个设备像素上：滚动动画给出的小数位置会让文字每帧落在不同的亚像素上
    let scroll = shown_scroll(scroll, content_h, h, p.scale());
    let (top, bottom) = list_area(h);
    let (card_x, card_w) = card_span(w);
    let tops = card_tops(cards);

    // 可点区域：顶栏的三个按钮，和露在顶栏与底栏之间的各行（各带着它那一行的跳转目标）
    let (theme, min, close) = button_rects(w);
    let mut rows = Vec::new();
    for (c, &y) in cards.iter().zip(&tops) {
        rows.extend(c.rows.iter().enumerate().map(|(i, r)| (row_rect(card_x, y, card_w, i), Hit::Row(r.jump.clone()))));
    }
    let mut hits = vec![(theme, Hit::Theme), (min, Hit::Minimize), (close, Hit::Close)];
    hits.extend(to_window(rows, scroll, h));
    let hover = cursor.and_then(|(x, y)| hit_at(&hits, x, y)).cloned();
    let hover_row = match &hover {
        Some(Hit::Row(to)) if online => Some(to),
        _ => None,
    };
    let spots = if online { spots(cards, &tops, scroll, size) } else { Vec::new() };

    // 铺上底色；列表裁在顶栏和底栏之间，按滚动量整体上移
    unsafe {
        p.dc.Clear(Some(&p.theme.bg));
        p.dc.PushAxisAlignedClip(&rect(0.0, top, w, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
        p.dc.SetTransform(&Matrix3x2::translation(0.0, top - scroll));
    }
    // 只画露在列表区里的卡片
    for (c, &y) in cards.iter().zip(&tops) {
        let card_top = y + top - scroll;
        if shows(card_top, card_top + card_h(c.rows.len()), (top, bottom)) {
            card(p, c, card_x, y, card_w, hover_row, online);
        }
    }
    unsafe {
        p.dc.SetTransform(&Matrix3x2::identity());
    }
    if cards.is_empty() && !online {
        p.put(tr("Orca 未运行", "Orca is not running"), &p.fonts.center, &rect(0.0, top, w, bottom), p.theme.muted);
    } else if !online {
        // 断线后保留最后的内容，整体罩上一层底色变弱
        p.fill(&rect(0.0, top, w, bottom), faded(p.theme.bg, OFFLINE_VEIL));
    }
    let view_h = list_h(h);
    if content_h > view_h && view_h > 0.0 {
        let thumb = (view_h * view_h / content_h).max(SCROLLBAR_MIN);
        let thumb_top = top + (view_h - thumb) * scroll / (content_h - view_h);
        let left = w - SCROLLBAR_MARGIN - SCROLLBAR_W;
        p.fill_round(&rect(left, thumb_top, left + SCROLLBAR_W, thumb_top + thumb), SCROLLBAR_W / 2.0, p.theme.faint);
    }
    unsafe {
        p.dc.PopAxisAlignedClip();
    }

    topbar(p, w, hover.as_ref());
    statusbar(p, online, notice, bottom, w);
    p.stroke_round(&rect(0.0, 0.0, w, h), 0.0, p.theme.border);
    p.fonts.forget_unused();
    Frame { hits, content_h, hover, spots }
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
        Row {
            state: RowState::Idle,
            main: false,
            title: String::new(),
            dir: String::new(),
            branch: None,
            summary: String::new(),
            summary_weak: true,
            marks: vec![],
            ago: String::new(),
            jump: open(worktree),
        }
    }

    /// 第 `index` 张卡片，有 `rows` 行；第 i 行单击时打开工作树 `wt-<index>-<i>`
    fn card_of(index: usize, rows: usize) -> Card {
        Card { name: "demo-app".into(), confirm: 0, unseen: 0, rows: (0..rows).map(|i| row_of(&format!("wt-{index}-{i}"))).collect() }
    }

    /// 一张卡片，各行依次是这些状态
    fn card_with(states: &[RowState]) -> Card {
        let mut c = card_of(0, states.len());
        for (r, &state) in c.rows.iter_mut().zip(states) {
            r.state = state;
        }
        c
    }

    #[test]
    fn row_geom_shares_edges_between_head_and_rows() {
        // 最窄 420、默认 580，卡片宽是窗口宽减两边的距离
        for window in [420.0, 580.0] {
            let w = window - 2.0 * LIST_PAD_X;
            let head = row_geom(LIST_PAD_X + HAIRLINE, 100.0, w - 2.0 * HAIRLINE);
            let row = row_geom(LIST_PAD_X + HAIRLINE, 300.0, w - 2.0 * HAIRLINE);
            // 项目名和各行文字同一条左缘，代理标与时间同一条右缘，与纵坐标无关
            assert_eq!(head.left, row.left);
            assert_eq!(head.right, row.right);
            // 竖轨贴着行的左缘，图标位紧随其后，文字再空出图标位右边的空隙
            assert_eq!(row.rail.left, LIST_PAD_X + HAIRLINE);
            assert_eq!(row.rail.right - row.rail.left, RAIL_W);
            assert_eq!(row.left, row.rail.right + SLOT_ML + SLOT_W + SLOT_MR);
            // 右缘在行的右内边距之内；文字区够宽
            assert_eq!(row.right, LIST_PAD_X + HAIRLINE + w - 2.0 * HAIRLINE - ROW_PAD_R);
            assert!(row.right - row.left > 300.0, "文字区宽 {}", row.right - row.left);
            // 竖轨的高度等于行高，纵向对齐行的上沿
            assert_eq!((row.rail.top, row.rail.bottom), (300.0, 300.0 + ROW_H));
            // 状态图形在图标位的正中，和主标题那一行垂直居中
            assert_eq!(row.glyph, (row.rail.right + SLOT_ML + SLOT_W / 2.0, 300.0 + ROW_PAD_T + TITLE_H / 2.0));
        }
    }

    #[test]
    fn card_and_content_heights_add_up() {
        assert_eq!(card_h(0), 2.0 * HAIRLINE + HEAD_H);
        assert_eq!(card_h(3), 2.0 * HAIRLINE + HEAD_H + 3.0 * ROW_H);
        // 第 0 行紧接项目头，之后每行一个行高；左右在卡片边框之内
        let first = row_rect(14.0, 100.0, 552.0, 0);
        assert_eq!((first.left, first.top, first.right, first.bottom), (14.0 + HAIRLINE, 100.0 + HAIRLINE + HEAD_H, 14.0 + 552.0 - HAIRLINE, 100.0 + HAIRLINE + HEAD_H + ROW_H));
        assert_eq!(row_rect(14.0, 100.0, 552.0, 2).top, first.top + 2.0 * ROW_H);
        // 卡片一张接一张，中间隔一个间距
        assert_eq!(card_tops(&[card_of(0, 1), card_of(1, 0), card_of(2, 2)]), [LIST_PAD_TOP, LIST_PAD_TOP + card_h(1) + CARD_GAP, LIST_PAD_TOP + card_h(1) + card_h(0) + 2.0 * CARD_GAP]);
        assert_eq!(content_height(&[]), 0.0);
        assert_eq!(content_height(&[card_of(0, 1)]), LIST_PAD_TOP + card_h(1) + LIST_PAD_BOTTOM);
        assert_eq!(content_height(&[card_of(0, 1), card_of(1, 0), card_of(2, 2)]), LIST_PAD_TOP + card_h(1) + card_h(0) + card_h(2) + 2.0 * CARD_GAP + LIST_PAD_BOTTOM);
    }

    #[test]
    fn scroll_is_clamped_inside_content() {
        let win_h = 800.0;
        let view_h = win_h - TOPBAR_H - STATUS_H;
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
        let (top, bottom) = (TOPBAR_H, win_h - STATUS_H);
        let cards = [card_of(0, 4), card_of(1, 4)];
        // 按内容坐标排出每一行的可点区域（和 draw 的排法相同）
        let mut local = Vec::new();
        for (c, y) in cards.iter().zip(card_tops(&cards)) {
            local.extend(c.rows.iter().enumerate().map(|(i, r)| (row_rect(LIST_PAD_X, y, 400.0, i), Hit::Row(r.jump.clone()))));
        }
        let first_top = row_rect(LIST_PAD_X, LIST_PAD_TOP, 400.0, 0).top;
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
        // 滚动 0：第一行紧接顶栏之下，高度没被裁
        let first = &to_window(local.clone(), 0.0, win_h)[0];
        assert_eq!(first.1, first_row);
        assert_eq!((first.0.top, first.0.bottom), (TOPBAR_H + first_top, TOPBAR_H + first_top + ROW_H));
        // 滚到第一行刚好露出一半：只留下露出的那一半，被裁在顶栏下沿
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
        render(size, true, |p| draw(p, cards, online, Some("请在 Orca 里打开"), 0.0, cursor, size))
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
        let rows = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..)));
        rows.map(|(rc, _)| ((rc.left + rc.right) / 2.0, (rc.top + rc.bottom) / 2.0)).collect()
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
            let rows: Vec<&(D2D_RECT_F, Hit)> = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).collect();
            let expected: Vec<Hit> = cards.iter().flat_map(|c| &c.rows).map(|r| Hit::Row(r.jump.clone())).collect();
            assert_eq!(rows.iter().map(|(_, hit)| hit.clone()).collect::<Vec<_>>(), expected, "在线 {online}");
            assert!(rows.windows(2).all(|pair| pair[0].0.bottom <= pair[1].0.top), "行从上往下排、互不重叠");
            // 顶栏的三个按钮也在
            for button in [Hit::Theme, Hit::Minimize, Hit::Close] {
                assert!(frame.hits.iter().any(|(_, hit)| *hit == button), "{button:?}");
            }
        }
    }

    #[test]
    fn theme_button_is_clickable_and_shows_a_sun_in_dark_and_a_moon_in_light() {
        let size = (580.0, 300.0);
        let (button, ..) = button_rects(size.0);
        let (cx, cy) = ((button.left + button.right) / 2.0, (button.top + button.bottom) / 2.0);
        // 太阳的圆圈上的一点；中心左边 3.5、下边 0.5 的一点，在月亮实心的部分里，又在太阳的圆圈和光芒之间的空隙里
        let (on_sun, in_moon) = ((cx, cy - SUN_R - 0.5), (cx - 4.0, cy));
        for dark in [true, false] {
            let theme = Theme::new(dark);
            let (frame, pixels) = render(size, dark, |p| draw(p, &[], true, None, 0.0, None, size));
            assert!(frame.hits.iter().any(|(rc, hit)| *hit == Hit::Theme && *rc == button), "暗色 {dark}");
            let surface = over(theme.surface, 1.0, theme.surface);
            if dark {
                assert!(!near(rgb(&pixels, size.0, on_sun), surface, 20), "暗色画太阳");
                assert!(near(rgb(&pixels, size.0, in_moon), surface, 6), "太阳的空隙里是按钮底色");
            } else {
                assert!(near(rgb(&pixels, size.0, in_moon), over(theme.text_2, 1.0, theme.surface), 3), "亮色画月亮");
            }
        }
    }

    #[test]
    fn subtitle_follows_the_app_name_only_when_it_fits_before_the_buttons() {
        let fonts = test_fonts();
        let theme = Theme::new(true);
        let name_end = TOPBAR_PAD + fonts.width(APP_NAME, &fonts.brand);
        // 应用名之后、主题按钮之前的一段：放得下时有副标题，放不下时只有顶栏的底色
        for (w, shown) in [(580.0, true), (260.0, false)] {
            let (_, pixels) = draw_offscreen(&[], true, None, (w, 300.0));
            let (button, ..) = button_rects(w);
            let surface = over(theme.surface, 1.0, theme.surface);
            let mut gap = (name_end as i32 + 1..button.left as i32 - 1).flat_map(|x| (8..36).map(move |y| (x as f32, y as f32)));
            assert_eq!(gap.any(|pt| !near(rgb(&pixels, w, pt), surface, 8)), shown, "窗口宽 {w}");
        }
    }

    #[test]
    fn project_head_counts_confirm_and_unread_rows_only_when_present_and_always_the_worktrees() {
        // 只比状态和数字：数字后面的「树」随界面语言变
        let shown = |c: &Card| head_counts(c).into_iter().map(|(state, text)| (state, text.split(' ').next().unwrap_or_default().to_string())).collect::<Vec<_>>();
        let mut c = card_of(0, 3);
        assert_eq!(shown(&c), [(None, "3".to_string())]);
        c.confirm = 2;
        assert_eq!(shown(&c), [(Some(RowState::Confirm), "2".to_string()), (None, "3".to_string())]);
        c.unseen = 1;
        assert_eq!(shown(&c), [(Some(RowState::Confirm), "2".to_string()), (Some(RowState::Unseen), "1".to_string()), (None, "3".to_string())]);
        c.confirm = 0;
        assert_eq!(shown(&c), [(Some(RowState::Unseen), "1".to_string()), (None, "3".to_string())]);
        assert_eq!(shown(&card_of(0, 0)), [(None, "0".to_string())]);
    }

    #[test]
    fn second_line_colors_worktree_and_branch_apart_and_shows_only_the_worktree_without_a_branch() {
        let fonts = test_fonts();
        let theme = Theme::new(true);
        let size = (580.0, 400.0);
        let mut c = card_of(0, 2);
        c.rows[0].dir = "demo".into();
        c.rows[0].branch = Some("demo".into());
        c.rows[1].dir = "demo".into();
        let (frame, pixels) = draw_offscreen(&[c], true, None, size);
        let tops: Vec<f32> = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).map(|(rc, _)| rc.top).collect();
        let left = LIST_PAD_X + HAIRLINE + RAIL_W + SLOT_ML + SLOT_W + SLOT_MR;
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
        let ground: i32 = over(theme.surface, 1.0, theme.surface).iter().sum();
        // 没有分支：工作树名之后什么都不画
        assert!((brightest(tops[1], dir_end + 1.0, 400.0) - ground).abs() <= 3);
        // 有分支：工作树名之后有分支图形和分支名，分支名比工作树名亮
        assert!(brightest(tops[0], dir_end + 1.0, 400.0) > brightest(tops[0], left, dir_end) + 30);
    }

    #[test]
    fn spots_mark_the_confirm_rails_and_running_rings_that_show_in_the_list() {
        let size = (580.0, 600.0);
        let cards = [card_with(&[RowState::Confirm, RowState::Running, RowState::Unseen, RowState::Idle, RowState::Asleep, RowState::Confirm])];
        let tops = card_tops(&cards);
        // 第 i 行的上沿（窗口坐标，滚动 0）：顶栏、列表上边距、卡片上边框、项目头之下一行接一行
        let row_top = |i: usize| TOPBAR_H + LIST_PAD_TOP + HAIRLINE + HEAD_H + i as f32 * ROW_H;
        let rail_x = LIST_PAD_X + HAIRLINE;
        // 圆环那块图以状态图形的中心为中心
        let ring_x = rail_x + RAIL_W + SLOT_ML + SLOT_W / 2.0 - RING_ART / 2.0;
        let ring_dy = ROW_PAD_T + TITLE_H / 2.0 - RING_ART / 2.0;
        let rail = |y: f32, round: bool| Spot { kind: SpotKind::Rail, x: rail_x, y, round };
        let ring = |y: f32| Spot { kind: SpotKind::Ring, x: ring_x, y, round: false };
        // 完成未看、空闲、休眠不呼吸不旋转；卡片最后一行的竖轨要裁圆角
        assert_eq!(spots(&cards, &tops, 0.0, size), [rail(row_top(0), false), ring(row_top(1) + ring_dy), rail(row_top(5), true)]);
        // 第一行滚出去一半：还在，位置跟着上移；整行滚出去就不算了
        let first = row_top(0) - TOPBAR_H;
        let half = spots(&cards, &tops, first + ROW_H / 2.0, size);
        assert_eq!(half[0], rail(TOPBAR_H - ROW_H / 2.0, false));
        assert_eq!(half.len(), 3);
        let gone = spots(&cards, &tops, first + ROW_H, size);
        assert_eq!(gone, [ring(row_top(1) + ring_dy - first - ROW_H), rail(row_top(5) - first - ROW_H, true)]);
        // 窗口矮到最后一行落在底栏之下：不算
        let short = (580.0, row_top(5) + STATUS_H);
        assert_eq!(spots(&cards, &tops, 0.0, short).len(), 2);
    }

    #[test]
    fn while_orca_is_online_the_breathing_rail_and_spinning_ring_are_left_to_the_motion_layers() {
        let size = (580.0, 600.0);
        let cards = [card_with(&[RowState::Confirm, RowState::Running])];
        let tops = card_tops(&cards);
        for online in [true, false] {
            let (frame, pixels) = draw_offscreen(&cards, online, None, size);
            assert_eq!(frame.spots, if online { spots(&cards, &tops, 0.0, size) } else { Vec::new() }, "在线 {online}");
            let rows: Vec<f32> = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).map(|(rc, _)| rc.top).collect();
            let at = |pt| rgb(&pixels, size.0, pt);
            // 待确认行：竖轨上的像素和竖轨右边的一样，就是没画竖轨
            let rail_x = LIST_PAD_X + HAIRLINE;
            let mid = rows[0] + ROW_H / 2.0;
            assert_eq!(at((rail_x, mid)) == at((rail_x + RAIL_W + 2.0, mid)), online, "竖轨，在线 {online}");
            // 运行中行：圆环顶上（亮色那段）的像素和图标位里圆环外的一样，就是没画圆环
            let (cx, cy) = (rail_x + RAIL_W + SLOT_ML + SLOT_W / 2.0, rows[1] + ROW_PAD_T + TITLE_H / 2.0);
            let top = (cx, cy - (GLYPH_RING - GLYPH_RING_STROKE) / 2.0);
            assert_eq!(at(top) == at((cx - SLOT_W / 2.0 + 4.0, cy)), online, "圆环，在线 {online}");
        }
    }

    #[test]
    fn ring_art_is_a_faint_circle_with_a_bright_top_quarter_and_rail_art_fills_the_rail() {
        let theme = Theme::new(true);
        let clear = D2D1_COLOR_F::default();
        let (_, ring) = render((RING_ART, RING_ART), true, |p| ring_art(p, 0.0, 0.0));
        let (mid, reach) = (RING_ART / 2.0, (GLYPH_RING - GLYPH_RING_STROKE) / 2.0);
        // 透明底上画的：读出的是预乘过不透明度的颜色。线宽 1.5，取到的像素有一小角落在线外，留出抗锯齿的余量
        let at = |dx: f32, dy: f32| rgb(&ring, RING_ART, (mid + dx, mid + dy));
        assert!(near(at(0.0, -reach), over(theme.running, 1.0, clear), 12), "顶上是亮色");
        for (dx, dy) in [(0.0, reach), (-reach, 0.0), (reach, 0.0)] {
            assert!(near(at(dx, dy), over(theme.border_strong, 1.0, clear), 4), "其余是淡色 ({dx}, {dy})");
        }
        let (_, rail) = render((RAIL_W, ROW_H), true, |p| rail_art(p, 0.0, 0.0));
        let confirm = over(theme.confirm, 1.0, theme.confirm);
        assert!((0..ROW_H as i32).all(|y| (0..RAIL_W as i32).all(|x| rgb(&rail, RAIL_W, (x as f32, y as f32)) == confirm)));
    }

    #[test]
    fn asleep_rows_fade_to_62_percent_and_to_94_percent_under_the_cursor() {
        let size = (580.0, 400.0);
        let theme = Theme::new(true);
        let cards = [card_with(&[RowState::Asleep])];
        let (frame, _) = draw_offscreen(&cards, true, None, size);
        let (row, _) = frame.hits.iter().find(|(_, hit)| matches!(hit, Hit::Row(..))).unwrap();
        let (cx, cy) = (row.left + RAIL_W + SLOT_ML + SLOT_W / 2.0, row.top + ROW_PAD_T + TITLE_H / 2.0);
        // 半月左下方实心的一点
        let probe = (cx - 4.0, cy + 1.5);
        for (cursor, alpha) in [(None, ASLEEP_ALPHA), (Some((cx + 200.0, cy)), ASLEEP_HOVER_ALPHA)] {
            let (_, pixels) = draw_offscreen(&cards, true, cursor, size);
            assert!(near(rgb(&pixels, size.0, probe), over(theme.sleep, alpha, theme.surface), 2), "不透明度 {alpha}");
        }
    }

    /// 第 `index` 张卡片，项目名 `card-<index>`，各行依次是这些状态；第 k 行单击时打开工作树 `wt-<index>-<k>`，主标题是 `title-<index>-<k>`
    fn named_card(index: usize, states: &[RowState]) -> Card {
        let mut c = card_with(states);
        c.name = format!("card-{index}");
        for (k, r) in c.rows.iter_mut().enumerate() {
            r.jump = open(&format!("wt-{index}-{k}"));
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
        // 第一帧排好了画到的文字；内容、宽度、主题、缩放都没变的下一帧（悬停换了一行也一样）用的是同一批，没有新排的
        render_with(&fonts, size, true, 1.0, |p| draw(p, &cards, true, None, 0.0, None, size));
        let first = laid_set(&fonts);
        assert!(laid_out(&fonts, "card-0") && laid_out(&fonts, "title-1-0"), "画到的项目名和主标题排好了");
        let row = TOPBAR_H + LIST_PAD_TOP + HAIRLINE + HEAD_H + ROW_H * 1.5;
        render_with(&fonts, size, true, 1.0, |p| draw(p, &cards, true, None, 0.0, Some((300.0, row)), size));
        assert_eq!(laid_set(&fonts), first);
    }

    #[test]
    fn only_the_texts_of_the_last_frame_are_kept() {
        let fonts = test_fonts();
        let size = (580.0, 600.0);
        render_with(&fonts, size, true, 1.0, |p| draw(p, &[named_card(0, &[RowState::Idle])], true, None, 0.0, None, size));
        assert!(laid_out(&fonts, "card-0"));
        // 内容整份换掉：上一帧才有的文字不再留着，这一帧的都在
        render_with(&fonts, size, true, 1.0, |p| draw(p, &[named_card(1, &[RowState::Idle])], true, None, 0.0, None, size));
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
            render_with(&fonts, size0, dark0, scale0, |p| draw(p, cards0, true, hint, 0.0, None, size0));
            let (frame, kept) = render_with(&fonts, size1, dark1, scale1, |p| draw(p, cards1, true, hint, 0.0, None, size1));
            let (fresh_frame, fresh) = render_with(&test_fonts(), size1, dark1, scale1, |p| draw(p, cards1, true, hint, 0.0, None, size1));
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
        // 每张卡片高 200、间距 18，列表区高 528：滚动 0 时露出前三张，滚到底时露出后三张
        let shown = |fonts: &Fonts| (0..8).filter(|i| laid_out(fonts, &format!("card-{i}"))).collect::<Vec<_>>();
        render_with(&fonts, size, true, 1.0, |p| draw(p, &cards, true, None, 0.0, None, size));
        assert_eq!(shown(&fonts), [0, 1, 2]);
        render_with(&fonts, size, true, 1.0, |p| draw(p, &cards, true, None, bottom, None, size));
        assert_eq!(shown(&fonts), [5, 6, 7]);
    }

    /// 在暗色主题下、Orca 在线、鼠标不在窗口里时，按滚动量 `scroll` 画一帧
    fn draw_at(cards: &[Card], scroll: f32, size: (f32, f32)) -> (Frame, Vec<u32>) {
        render(size, true, |p| draw(p, cards, true, None, scroll, None, size))
    }

    #[test]
    fn cards_cut_by_the_list_edges_are_drawn_and_their_visible_rows_stay_clickable_and_animated() {
        let size = (580.0, 600.0);
        let theme = Theme::new(true);
        let cards: Vec<Card> = (0..8).map(|i| named_card(i, &[RowState::Confirm, RowState::Running])).collect();
        let tops = card_tops(&cards);
        let (top, bottom) = list_area(size.1);
        let (card_x, card_w) = card_span(size.0);
        // 第 2 张卡片的第一行滚出去一半（被顶栏切开），第 4 张卡片的第二行被底栏切开
        let scroll = tops[1] + HAIRLINE + HEAD_H + ROW_H / 2.0;
        let (frame, pixels) = draw_at(&cards, scroll, size);
        // 可点区域：每一行按滚动量上移，裁在列表区里，完全滚出去的不算；各带自己那一行的跳转目标
        let mut expected = Vec::new();
        for (c, &y) in cards.iter().zip(&tops) {
            for (i, r) in c.rows.iter().enumerate() {
                let rc = row_rect(card_x, y + top - scroll, card_w, i);
                if rc.bottom > top && rc.top < bottom {
                    expected.push((rect(rc.left, rc.top.max(top), rc.right, rc.bottom.min(bottom)), Hit::Row(r.jump.clone())));
                }
            }
        }
        let rows: Vec<(D2D_RECT_F, Hit)> = frame.hits.iter().filter(|(_, hit)| matches!(hit, Hit::Row(..))).cloned().collect();
        assert_eq!(rows, expected);
        assert_eq!((rows[0].0.top, rows[0].0.bottom, &rows[0].1), (top, top + ROW_H / 2.0, &Hit::Row(open("wt-1-0"))));
        assert_eq!(rows.last().map(|(rc, hit)| (rc.bottom, hit.clone())), Some((bottom, Hit::Row(open("wt-3-1")))));
        // 被切开的那一行的竖轨照样呼吸，位置在顶栏下沿之上半行
        let rail = Spot { kind: SpotKind::Rail, x: card_x + HAIRLINE, y: top - ROW_H / 2.0, round: false };
        assert_eq!(frame.spots.first(), Some(&rail));
        // 两头被切开的卡片都画了：顶栏下面是待确认行的底色，底栏上面是运行中行的底色
        assert!(near(rgb(&pixels, size.0, (300.0, top + 2.0)), over(theme.confirm_bg, 1.0, theme.surface), 2));
        assert!(near(rgb(&pixels, size.0, (300.0, bottom - 2.0)), over(theme.surface, 1.0, theme.surface), 2));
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
        let at = |scroll: f32| render_with(&fonts, size, true, 1.25, |p| draw(p, &cards, true, None, scroll, None, size)).0;
        let (still, moved) = (at(0.0), at(10.3));
        assert!(!still.spots.is_empty() && still.spots.len() == moved.spots.len());
        for (a, b) in still.spots.iter().zip(&moved.spots) {
            let shift = (a.y - b.y) * 1.25;
            assert!((shift - shift.round()).abs() < 1e-3 && (a.y - b.y - 10.3).abs() <= 0.4 + 1e-4, "移动了 {shift} 像素");
        }
    }

    #[test]
    fn window_has_a_hairline_border_and_each_project_head_a_sheen_line_on_top() {
        let size = (580.0, 400.0);
        let (w, h) = size;
        let theme = Theme::new(true);
        let (_, pixels) = draw_offscreen(&[card_of(0, 1)], true, None, size);
        let at = |pt| rgb(&pixels, w, pt);
        // 四条边：顶栏、底栏上是盖在面板色上的边线，左右两边是盖在窗口底色上的边线
        let on_surface = over(theme.border, 1.0, theme.surface);
        let on_bg = over(theme.border, 1.0, theme.bg);
        for (pt, want) in [((300.0, 0.0), on_surface), ((300.0, h - 1.0), on_surface), ((0.0, 200.0), on_bg), ((w - 1.0, 200.0), on_bg)] {
            assert!(near(at(pt), want, 2), "{pt:?}");
        }
        // 项目头最上面一像素（卡片上边框之下）是高光线，再往下是项目头的底色
        let head_top = TOPBAR_H + LIST_PAD_TOP + HAIRLINE;
        assert!(near(at((200.0, head_top)), over(theme.sheen, 1.0, theme.proj_head), 2));
        assert!(near(at((200.0, head_top + 3.0)), over(theme.proj_head, 1.0, theme.proj_head), 2));
    }
}
