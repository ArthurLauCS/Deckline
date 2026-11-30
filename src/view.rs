//! 界面的排版和绘制。尺寸都是 DIP，绘制时由渲染目标按窗口 DPI 缩放。
//! 窗口从上到下：顶栏（应用名、最小化和关闭按钮，空白处是窗口的拖动区）、可滚动的项目卡片列表、底栏（Orca 的连接状态和提示）。
//! 这里只负责把算好的卡片画出来和算出可点区域，不判定状态，不排序。
//! 绘制函数都接收同一个绘制上下文 `P`（画布、画刷、主题、字体）；位置按左、上、宽分开传，卡片叫 `c`，行叫 `r`。

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::{Matrix3x2, Vector2};
use windows::core::*;

use crate::config::tr;
use crate::model::{AgentKind, Card, Jump, Row, RowState};
use crate::theme::*;

/// 顶栏上的应用名
const APP_NAME: &str = "Deckline";

/// 可点击的区域
#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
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
}

/// 界面用到的文字格式。全部不换行、超宽以省略号截断，垂直居中；汉字回退到微软雅黑 UI
pub struct Fonts {
    /// 量文字宽度用
    dw: IDWriteFactory,
    /// 顶栏应用名
    pub brand: IDWriteTextFormat,
    /// 项目名
    pub project: IDWriteTextFormat,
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

/// 文字转成系统要的以 0 结尾的 UTF-16
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// 系统里有这个字体族就用它，没有就用备选（Win10 没有 Segoe UI Variable，也没有 Cascadia Mono）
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
        let ui = family(dw, FONT_UI, FONT_UI_FALLBACK);
        let display = family(dw, FONT_DISPLAY, FONT_UI_FALLBACK);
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
        let center = mk(ui, SIZE_TITLE, n);
        unsafe {
            let _ = center.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        Fonts {
            dw: dw.clone(),
            brand: mk(display, SIZE_BRAND, b),
            project: mk(display, SIZE_PROJECT, b),
            title: mk(ui, SIZE_TITLE, n),
            line2: mk(mono, SIZE_LINE2, n),
            summary: mk(ui, SIZE_SUMMARY, n),
            pill: mk(ui, SIZE_PILL, b),
            agent: mk(mono, SIZE_AGENT, n),
            age,
            status: mk(ui, SIZE_STATUS, n),
            center,
        }
    }

    /// 一段文字按格式排成一行的宽度（DIP，向上取整再多留 1，免得刚好放下的文字被截成省略号）
    pub fn width(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide, fmt, TEXT_MEASURE_W, TEXT_MEASURE_H) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            m.widthIncludingTrailingWhitespace.ceil() + 1.0
        }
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
            self.dc.DrawLine(Vector2 { X: from.0, Y: from.1 }, Vector2 { X: to.0, Y: to.1 }, self.br, width, None);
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

    /// 在矩形 `rc` 里画一行文字；超宽时按文字格式截断成省略号
    fn put(&self, text: &str, fmt: &IDWriteTextFormat, rc: &D2D_RECT_F, color: D2D1_COLOR_F) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.br.SetColor(&color);
            self.dc.DrawText(&wide, fmt, rc, self.br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// 把后面的绘制裁成圆角矩形，直到 `PopLayer`；成功返回真
    fn push_round_clip(&self, rc: &D2D_RECT_F, radius: f32) -> bool {
        unsafe {
            let Ok(factory) = self.dc.GetFactory() else { return false };
            let Ok(round) = factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: *rc, radiusX: radius, radiusY: radius }) else { return false };
            let Ok(mask) = round.cast::<ID2D1Geometry>() else { return false };
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: *rc,
                geometricMask: std::mem::ManuallyDrop::new(Some(mask)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            self.dc.PushLayer(&params, None::<&ID2D1Layer>);
            // 绘制目标已经自己持有了遮罩，这里的引用用完释放
            drop(std::mem::ManuallyDrop::into_inner(params.geometricMask));
            true
        }
    }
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
    D2D1_ELLIPSE { point: Vector2 { X: center.0, Y: center.1 }, radiusX: radius, radiusY: radius }
}

/// 同一颜色换一个不透明度
fn faded(color: D2D1_COLOR_F, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { a: alpha, ..color }
}

/// 最小化、关闭按钮的位置：从顶栏右内边距起向左排，垂直居中
fn button_rects(w: f32) -> (D2D_RECT_F, D2D_RECT_F) {
    let top = (TOPBAR_H - BTN_H) / 2.0;
    let close = rect(w - TOPBAR_PAD - BTN_W, top, w - TOPBAR_PAD, top + BTN_H);
    let min = rect(close.left - BTN_GAP - BTN_W, top, close.left - BTN_GAP, top + BTN_H);
    (min, close)
}

/// 顶栏：应用名，右端是最小化和关闭按钮（位置来自 `button_rects`）；悬停的按钮抬亮。`w` 是窗口宽，`hover` 是这一帧的悬停区域
fn topbar(p: &P, w: f32, hover: Option<&Hit>) {
    p.fill(&rect(0.0, 0.0, w, TOPBAR_H), p.theme.surface);
    p.fill(&rect(0.0, TOPBAR_H - HAIRLINE, w, TOPBAR_H), p.theme.border);
    let (min, close) = button_rects(w);
    p.put(APP_NAME, &p.fonts.brand, &rect(TOPBAR_PAD, 0.0, min.left - BTN_GAP, TOPBAR_H), p.theme.text);
    for (button, hit) in [(min, Hit::Minimize), (close, Hit::Close)] {
        if hover == Some(&hit) {
            p.fill_round(&button, R_SM, p.theme.raised);
        }
        p.stroke_round(&button, R_SM, p.theme.border);
    }
    let (cx, cy) = ((min.left + min.right) / 2.0, (min.top + min.bottom) / 2.0);
    p.line((cx - BTN_GLYPH, cy), (cx + BTN_GLYPH, cy), p.theme.text_2, BTN_GLYPH_STROKE);
    let (cx, cy) = ((close.left + close.right) / 2.0, (close.top + close.bottom) / 2.0);
    p.line((cx - BTN_GLYPH, cy - BTN_GLYPH), (cx + BTN_GLYPH, cy + BTN_GLYPH), p.theme.text_2, BTN_GLYPH_STROKE);
    p.line((cx - BTN_GLYPH, cy + BTN_GLYPH), (cx + BTN_GLYPH, cy - BTN_GLYPH), p.theme.text_2, BTN_GLYPH_STROKE);
}

/// 一行里各个元素的位置（DIP）
struct RowGeom {
    /// 左边的状态竖轨
    rail: D2D_RECT_F,
    /// 状态图形所在的位置
    slot: D2D_RECT_F,
    /// 项目名和行里三行文字共用的左缘
    left: f32,
    /// 代理标、相对时间和文字右端共用的右缘
    right: f32,
}

/// 一行里各个元素的位置；`(x, y)` 是行的左上角，`w` 是行宽。项目头和行共用同一条文字左缘
fn row_geom(x: f32, y: f32, w: f32) -> RowGeom {
    let rail = rect(x, y, x + RAIL_W, y + ROW_H);
    let slot = rect(rail.right + SLOT_ML, y, rail.right + SLOT_ML + SLOT_W, y + ROW_H);
    RowGeom { rail, slot, left: slot.right + SLOT_MR, right: x + w - ROW_PAD_R }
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

/// 列表区的高：窗口高减去顶栏和底栏
fn list_h(win_h: f32) -> f32 {
    (win_h - TOPBAR_H - STATUS_H).max(0.0)
}

/// 最大滚动量：内容比列表区高出的部分；`win_h` 是窗口高
fn max_scroll(content_h: f32, win_h: f32) -> f32 {
    (content_h - list_h(win_h)).max(0.0)
}

/// 把滚动量夹在内容两端之内
pub fn clamp_scroll(scroll: f32, content_h: f32, win_h: f32) -> f32 {
    scroll.clamp(0.0, max_scroll(content_h, win_h))
}

/// 把内容坐标里的可点区域换到窗口坐标，并裁在顶栏和底栏之间；完全滚出去的丢掉
fn to_window(local: Vec<(D2D_RECT_F, Hit)>, scroll: f32, win_h: f32) -> Vec<(D2D_RECT_F, Hit)> {
    let (top, bottom) = (TOPBAR_H, win_h - STATUS_H);
    let shift = TOPBAR_H - scroll;
    let mut out = Vec::new();
    for (rc, hit) in local {
        let (t, b) = ((rc.top + shift).max(top), (rc.bottom + shift).min(bottom));
        if b > t {
            out.push((rect(rc.left, t, rc.right, b), hit));
        }
    }
    out
}

/// 状态图形：待确认是菱形，完成未看是实心圆，运行中是圆环，休眠是半月，空闲是空心小圆；`center` 是图形中心，`bg` 是图形后面的底色
fn glyph(p: &P, state: RowState, center: (f32, f32), bg: D2D1_COLOR_F) {
    match state {
        // 正方形绕自己的中心转 45 度，画完还原变换
        RowState::Confirm => unsafe {
            let mut old = Matrix3x2::identity();
            p.dc.GetTransform(&mut old);
            p.dc.SetTransform(&(Matrix3x2::rotation_around(45.0, Vector2 { X: center.0, Y: center.1 }) * old));
            let half = GLYPH_DIAMOND / 2.0;
            p.fill_round(&rect(center.0 - half, center.1 - half, center.0 + half, center.1 + half), 1.5, p.theme.confirm);
            p.dc.SetTransform(&old);
        },
        RowState::Unseen => p.fill_circle(center, GLYPH_DOT / 2.0, p.theme.done),
        RowState::Running => p.stroke_circle(center, (GLYPH_RING - GLYPH_RING_STROKE) / 2.0, p.theme.running, GLYPH_RING_STROKE),
        RowState::Idle => p.stroke_circle(center, (GLYPH_IDLE - GLYPH_RING_STROKE) / 2.0, p.theme.faint, GLYPH_RING_STROKE),
        // 半月：实心圆上用底色挖掉偏向右上的一块
        RowState::Asleep => {
            p.fill_circle(center, GLYPH_MOON_R, p.theme.sleep);
            p.fill_circle((center.0 + GLYPH_MOON_CUT_DX, center.1 + GLYPH_MOON_CUT_DY), GLYPH_MOON_CUT_R, bg);
        }
    }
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

/// 一个工作树行：状态竖轨、状态图形和文字、主标题、工作树名与分支、对话摘要、代理标、相对时间。
/// `(x, y)` 是行的左上角，`w` 是行宽；`hovered` 是鼠标停在这一行上，`last` 是卡片里的最后一行（不画下边线）
fn row(p: &P, r: &Row, x: f32, y: f32, w: f32, hovered: bool, last: bool) {
    let geom = row_geom(x, y, w);
    let full = rect(x, y, x + w, y + ROW_H);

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
    let rail = match r.state {
        RowState::Confirm => Some(p.theme.confirm),
        RowState::Unseen => Some(p.theme.done),
        RowState::Running => Some(p.theme.running),
        RowState::Idle | RowState::Asleep => None,
    };
    if let Some(color) = rail {
        p.fill(&geom.rail, color);
    }
    if !last {
        p.fill(&rect(x, y + ROW_H - HAIRLINE, x + w, y + ROW_H), p.theme.border_soft);
    }

    let title_top = y + ROW_PAD_T;
    let title_mid = title_top + TITLE_H / 2.0;
    glyph(p, r.state, ((geom.slot.left + geom.slot.right) / 2.0, title_mid), ground);

    // 第一行右侧，从右缘向左排：相对时间、代理标、状态文字；主标题用掉剩下的宽度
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

    // 第二行：工作树名 · 分支名；主工作区在右缘标「主」
    let line2_top = title_top + TITLE_H + LINE_GAP;
    let mut line2_right = geom.right;
    if r.main {
        let word = tr("主", "Main");
        let tag_w = p.fonts.width(word, &p.fonts.pill) + 2.0 * MAIN_TAG_PAD_X;
        let tag = rect(geom.right - tag_w, line2_top + (LINE2_H - MAIN_TAG_H) / 2.0, geom.right, line2_top + (LINE2_H + MAIN_TAG_H) / 2.0);
        p.stroke_round(&tag, PILL_R, p.theme.border_strong);
        p.put(word, &p.fonts.pill, &rect(tag.left + MAIN_TAG_PAD_X, tag.top, tag.right - MAIN_TAG_PAD_X, tag.bottom), p.theme.muted);
        line2_right = tag.left - ITEM_GAP;
    }
    p.put(&r.line2, &p.fonts.line2, &rect(geom.left, line2_top, line2_right.max(geom.left), line2_top + LINE2_H), p.theme.muted);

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
}

/// 一个项目：项目头和它下面的各行（行的位置来自 `row_rect`）；`(x, y)` 是卡片的左上角，`w` 是卡片宽，
/// `hovered` 是要画成悬停的那一行的跳转目标，没有要画成悬停的行时为空
fn card(p: &P, c: &Card, x: f32, y: f32, w: f32, hovered: Option<&Jump>) {
    let outer = rect(x, y, x + w, y + card_h(c.rows.len()));
    // 行的底色和竖轨是方角的，裁成卡片的圆角
    let clipped = p.push_round_clip(&outer, R_MD);
    p.fill(&outer, p.theme.surface);

    // 项目头：项目名和各行文字共用左缘；下面有行时才画下边线
    let inner_x = x + HAIRLINE;
    let inner_w = w - 2.0 * HAIRLINE;
    let head_top = y + HAIRLINE;
    p.fill(&rect(inner_x, head_top, inner_x + inner_w, head_top + HEAD_H), p.theme.proj_head);
    if !c.rows.is_empty() {
        p.fill(&rect(inner_x, head_top + HEAD_H - HAIRLINE, inner_x + inner_w, head_top + HEAD_H), p.theme.border);
    }
    let geom = row_geom(inner_x, head_top, inner_w);
    p.put(&c.name, &p.fonts.project, &rect(geom.left, head_top, geom.right, head_top + HEAD_H - HAIRLINE), p.theme.text);

    for (i, r) in c.rows.iter().enumerate() {
        let area = row_rect(x, y, w, i);
        row(p, r, area.left, area.top, area.right - area.left, hovered == Some(&r.jump), i + 1 == c.rows.len());
    }
    if clipped {
        unsafe {
            p.dc.PopLayer();
        }
    }
    p.stroke_round(&outer, R_MD, p.theme.border_strong);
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

/// 画整个窗口：顶栏、可滚动的项目卡片列表、底栏。先排出这一帧的可点区域，鼠标下的那一个就是这一帧的悬停，再照它画；
/// 返回可点区域、内容总高和这个悬停区域。`cursor` 是此刻鼠标在窗口里的位置（DIP，鼠标不在窗口里时为空），
/// `size` 是窗口客户区的宽和高。Orca 不在线时行不可点，不画行的悬停
pub fn draw(p: &P, cards: &[Card], online: bool, notice: Option<&str>, scroll: f32, cursor: Option<(f32, f32)>, size: (f32, f32)) -> Frame {
    let (w, h) = size;
    let content_h = content_height(cards);
    let scroll = clamp_scroll(scroll, content_h, h);
    let (top, bottom) = (TOPBAR_H, h - STATUS_H);
    let (card_x, card_w) = (LIST_PAD_X, w - 2.0 * LIST_PAD_X);
    let tops = card_tops(cards);

    // 可点区域：顶栏的两个按钮，和露在顶栏与底栏之间的各行（各带着它那一行的跳转目标）
    let (min, close) = button_rects(w);
    let mut rows = Vec::new();
    for (c, &y) in cards.iter().zip(&tops) {
        rows.extend(c.rows.iter().enumerate().map(|(i, r)| (row_rect(card_x, y, card_w, i), Hit::Row(r.jump.clone()))));
    }
    let mut hits = vec![(min, Hit::Minimize), (close, Hit::Close)];
    hits.extend(to_window(rows, scroll, h));
    let hover = cursor.and_then(|(x, y)| hit_at(&hits, x, y)).cloned();
    let hover_row = match &hover {
        Some(Hit::Row(to)) if online => Some(to),
        _ => None,
    };

    // 铺上底色；列表裁在顶栏和底栏之间，按滚动量整体上移
    unsafe {
        p.dc.Clear(Some(&p.theme.bg));
        p.dc.PushAxisAlignedClip(&rect(0.0, top, w, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
        p.dc.SetTransform(&Matrix3x2::translation(0.0, top - scroll));
    }
    for (c, &y) in cards.iter().zip(&tops) {
        card(p, c, card_x, y, card_w, hover_row);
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
    Frame { hits, content_h, hover }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Gfx;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    #[test]
    fn topbar_buttons_sit_at_right_end() {
        let (min, close) = button_rects(580.0);
        assert_eq!(close.right, 580.0 - TOPBAR_PAD);
        assert_eq!(close.right - close.left, BTN_W);
        assert_eq!(min.right, close.left - BTN_GAP);
        // 垂直居中，高度等于按钮高
        assert_eq!(close.top, (TOPBAR_H - BTN_H) / 2.0);
        assert_eq!(close.bottom - close.top, BTN_H);
        assert_eq!((min.top, min.bottom), (close.top, close.bottom));
        // 命中测试：按钮内部算，右下边界不算
        assert!(inside(&close, close.left + 1.0, close.top + 1.0));
        assert!(!inside(&close, close.right, close.top + 1.0));
        assert!(!inside(&min, 10.0, 10.0));
    }

    /// 单击时只打开工作树 `worktree` 的那一行的去处
    fn open(worktree: &str) -> Jump {
        Jump::Open { worktree: worktree.into(), pane: None }
    }

    /// 一个空闲行，单击时打开工作树 `worktree`；其余字段无关
    fn row_of(worktree: &str) -> Row {
        Row { state: RowState::Idle, main: false, title: String::new(), line2: String::new(), summary: String::new(), summary_weak: true, marks: vec![], ago: String::new(), jump: open(worktree) }
    }

    /// 第 `index` 张卡片，有 `rows` 行；第 i 行单击时打开工作树 `wt-<index>-<i>`
    fn card_of(index: usize, rows: usize) -> Card {
        Card { name: "demo-app".into(), rows: (0..rows).map(|i| row_of(&format!("wt-{index}-{i}"))).collect() }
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
            assert_eq!(row.slot.left, row.rail.right + SLOT_ML);
            assert_eq!(row.slot.right - row.slot.left, SLOT_W);
            assert_eq!(row.left, row.slot.right + SLOT_MR);
            // 右缘在行的右内边距之内；文字区够宽
            assert_eq!(row.right, LIST_PAD_X + HAIRLINE + w - 2.0 * HAIRLINE - ROW_PAD_R);
            assert!(row.right - row.left > 300.0, "文字区宽 {}", row.right - row.left);
            // 竖轨和图标位的高度等于行高，纵向对齐行的上沿
            assert_eq!((row.rail.top, row.rail.bottom), (300.0, 300.0 + ROW_H));
            assert_eq!((row.slot.top, row.slot.bottom), (300.0, 300.0 + ROW_H));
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

    /// 在一块不显示的位图上画一帧（软件渲染设备，不开窗口，1 DIP 就是 1 像素）；`cursor` 是鼠标在窗口里的位置。
    /// 返回这一帧留下的信息和画出来的像素（每个像素 4 字节 BGRA 读成一个数，从上到下一行接一行）
    fn draw_offscreen(cards: &[Card], online: bool, cursor: Option<(f32, f32)>, size: (f32, f32)) -> (Frame, Vec<u32>) {
        unsafe {
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            let gfx = Gfx::new(&d2d).unwrap();
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let (theme, fonts) = (Theme::new(true), Fonts::new(&dw));
            let props = |options| D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: options,
                ..Default::default()
            };
            let pixel_size = D2D_SIZE_U { width: size.0 as u32, height: size.1 as u32 };
            let target = gfx.dc.CreateBitmap(pixel_size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET)).unwrap();
            gfx.dc.SetTarget(&target);
            gfx.dc.BeginDraw();
            let p = P { dc: &gfx.dc, br: &gfx.brush, theme: &theme, fonts: &fonts };
            let frame = draw(&p, cards, online, Some("请在 Orca 里打开"), 0.0, cursor, size);
            gfx.dc.EndDraw(None, None).expect("这一帧应能画完");
            // 画好的位图拷到一块能读的位图上，逐行读出像素
            let readable = gfx.dc.CreateBitmap(pixel_size, None, 0, &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)).unwrap();
            readable.CopyFromBitmap(None, &target, None).unwrap();
            let mapped = readable.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let (w, h) = (size.0 as usize, size.1 as usize);
            let mut pixels = Vec::with_capacity(w * h);
            for y in 0..h {
                let line = std::slice::from_raw_parts(mapped.bits.add(y * mapped.pitch as usize), w * 4);
                pixels.extend(line.as_chunks::<4>().0.iter().map(|&bgra| u32::from_le_bytes(bgra)));
            }
            readable.Unmap().unwrap();
            (frame, pixels)
        }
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
            // 顶栏的两个按钮也在
            assert!(frame.hits.iter().any(|(_, hit)| *hit == Hit::Minimize) && frame.hits.iter().any(|(_, hit)| *hit == Hit::Close));
        }
    }
}
