//! 额度、唤醒和 Token 用量的界面（`view` 的一部分，用它的绘制上下文和小工具）：
//! - 窗口最顶上 2 DIP 的配比细条：近 7 天 Claude（左，土陶）和反重力（右，海蓝）的 Token 占比，两页都有。
//! - 工作台顶栏下 28 DIP 的额度·唤醒微条：左边两个代理的 5 小时迷你进度条、百分比和周额度，右边是 VPS 唤醒的下次时刻或告警
//!   （没配对 VPS、开着本机打卡时是本机打卡），最右「用量 ›」，有额度到了提醒线或唤醒失败时前面一个琥珀小菱形。
//!   点左边进「用量」页的账号额度，点唤醒标进后台服务，点别处进页顶。
//! - 「用量」页（顶栏左边换成「‹ 工作台」、右边多「刷新」）从上到下：Token 消耗热力图（双色 / Claude / AGY 视角、日 / 周、含不含缓存读取，
//!   上面一条统计，点一格选中那天或那周）、所选那天（周）的项目消耗、账号与额度（点其他本机账号切换过去）、后台服务（VPS 唤醒或本机打卡，
//!   配置同步占位）。页面整段跟着滚动条和滚轮滚，排法（各段多高）只按窗口宽和数据算，不用量字，切页时直接滚到某一段。

use super::*;
use crate::clock::{self, Tz};
use crate::meter::{Account, Alert, Meter};
use crate::quota::{Fetch, Kind, Window};
use crate::tokens::{self, Mix};
use crate::waker::{self, Identity, Outcome, Status};

/// 主窗口现在是哪一页
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Page {
    /// 工作台：Orca 的项目和工作树列表
    #[default]
    Desk,
    Usage,
}

/// 「用量」页里的一段：页顶（热力图）、账号与额度、后台服务
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    Top,
    Accounts,
    Services,
}

/// 画额度、唤醒和用量要的：状态，设置里的时区、提醒线、缓存读取、按周、本机打卡，热力图的视角和选中的那天（按周时是那周的周一，为空是今天或本周）
pub struct Gauge<'a> {
    pub meter: &'a Meter,
    pub tz: Tz,
    pub alert: Alert,
    pub cache_read: bool,
    pub weekly: bool,
    pub ping: bool,
    pub mix: Mix,
    pub sel: Option<i32>,
}

impl Gauge<'_> {
    /// [from, to] 这几天的 (Claude, 反重力)
    fn split(&self, from: i32, to: i32) -> (u64, u64) {
        tokens::split(&self.meter.days, from, to, self.cache_read)
    }

    /// [from, to] 这几天按视角算的合计
    fn value(&self, from: i32, to: i32) -> u64 {
        let (c, a) = self.split(from, to);
        self.mix.pick(c, a)
    }

    /// 选中的那段：从哪天到哪天（今天之后的不算）；没选时是今天或本周
    fn span(&self) -> (i32, i32) {
        let today = clock::today();
        let start = self.sel.unwrap_or(if self.weekly { monday(today) } else { today });
        (start, if self.weekly { (start + 6).min(today) } else { start })
    }

    /// 选的是今天（本周）
    fn at_today(&self) -> bool {
        let today = clock::today();
        self.sel.is_none_or(|d| d == if self.weekly { monday(today) } else { today })
    }
}

/// 天号 `day` 那周的周一
fn monday(day: i32) -> i32 {
    day - clock::weekday(day) as i32
}

/// 代理的颜色：反重力是海蓝，Claude 是土陶
fn agent(t: &Theme, agy: bool) -> D2D1_COLOR_F {
    if agy { t.agent_agy } else { t.agent_claude }
}

/// 用了 `pct` 的额度条和百分比的颜色：平常是代理色，到了提醒线是琥珀，到了 95% 是红
fn quota_color(t: &Theme, alert: Alert, pct: f64, base: D2D1_COLOR_F) -> D2D1_COLOR_F {
    match alert.level(pct) {
        0 => base,
        1 => t.confirm,
        _ => t.danger,
    }
}

/// 百分比的写法：取整、不带空格
fn pct(v: f64) -> String {
    format!("{:.0}%", v.clamp(0.0, 999.0))
}

/// Claude 占两边合计的百分之几（取整）；反重力占的是 100 减它
fn claude_pct(c: u64, a: u64) -> u32 {
    (c as f64 * 100.0 / (c + a).max(1) as f64).round() as u32
}

/// 两边的占比写成「C 68% / A 32%」（`sep` 是中间的分隔）
fn shares(c: u64, a: u64, sep: &str) -> String {
    let cp = claude_pct(c, a);
    format!("C {cp}%{sep}A {}%", 100 - cp)
}

// ---------- 配比细条 ----------

/// 近 7 天 Claude 占的千分比（算不算缓存读取照设置）；两边都没有用量时为空。细条只有几百 DIP 宽，一份不到 1 DIP，
/// 比这更细的变化画不出来：微条按它比较前后，用量涨一点不重画
fn ratio(g: &Gauge) -> Option<u16> {
    let today = clock::today();
    let (c, a) = g.split(today - 6, today);
    (c + a > 0).then(|| (c as f64 * 1000.0 / (c + a) as f64).round() as u16)
}

/// 窗口最顶上的配比细条：左边 Claude、右边反重力（`ratio` 是 Claude 的千分比），盖住窗口上边线；近 7 天没有用量时不画
pub(super) fn ratio_strip(p: &P, ratio: Option<u16>, w: f32) {
    if let Some(r) = ratio {
        let split = (w * f32::from(r) / 1000.0).round();
        p.fill(&rect(0.0, 0.0, split, RATIO_H), p.theme.agent_claude);
        p.fill(&rect(split, 0.0, w, RATIO_H), p.theme.agent_agy);
    }
}

// ---------- 额度·唤醒微条 ----------

/// 一个代理在微条上的样子：5 小时额度的百分比和提醒级别、周额度的百分比；没查到时为空
#[derive(Clone, Debug, PartialEq)]
pub struct Mini {
    five: Option<(u32, u8)>,
    week: Option<u32>,
}

/// 微条右边的唤醒标
#[derive(Clone, Debug, PartialEq)]
pub enum Chip {
    /// 没配对 VPS、也没开本机打卡：没有这个标
    None,
    /// VPS 唤醒开着：下次执行的时刻
    Next(String),
    Paused,
    /// 有一项最后一次失败了
    Failing,
    /// VPS 连不上
    Unreachable,
    /// 本机空闲自动打卡开着
    Ping,
}

/// 工作台上看得见的额度和唤醒：配比细条、两个代理的微条、唤醒标和告警点。界面拿它比较前后，变了才重画
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub ratio: Option<u16>,
    claude: Mini,
    agy: Mini,
    chip: Chip,
    alert: bool,
}

/// 一个账号的额度在微条上的样子
fn mini(q: &Fetch, alert: Alert) -> Mini {
    let five = q.window(&Kind::Session).map(|w| (w.pct.round().clamp(0.0, 999.0) as u32, alert.level(w.pct)));
    Mini { five, week: q.window(&Kind::Week).map(|w| w.pct.round().clamp(0.0, 999.0) as u32) }
}

/// 现在的唤醒标
fn chip(g: &Gauge) -> Chip {
    match &g.meter.waker {
        Some(Ok(s)) if !s.enabled => Chip::Paused,
        Some(Ok(s)) if s.failing() || !s.cron => Chip::Failing,
        Some(Ok(s)) => Chip::Next(clock::moment(s.next, g.tz)),
        Some(Err(_)) => Chip::Unreachable,
        None if g.ping && !g.meter.linked() => Chip::Ping,
        None => Chip::None,
    }
}

/// 工作台上看得见的额度和唤醒（见 `Face`）
pub fn face(g: &Gauge) -> Face {
    let (claude, agy, chip) = (mini(&g.meter.me.quota, g.alert), mini(&g.meter.agy.quota, g.alert), chip(g));
    let high = |m: &Mini| m.five.is_some_and(|(_, level)| level > 0) || m.week.is_some_and(|w| g.alert.level(w as f64) > 0);
    let alert = high(&claude) || high(&agy) || chip == Chip::Failing;
    Face { ratio: ratio(g), claude, agy, chip, alert }
}

/// 唤醒标上的字
fn chip_word(c: &Chip) -> Option<String> {
    Some(match c {
        Chip::None => return None,
        Chip::Next(t) => format!("{} {t}", tr("唤醒", "Wake")),
        Chip::Paused => tr("唤醒暂停", "Wake paused").into(),
        Chip::Failing => tr("唤醒异常", "Wake failing").into(),
        Chip::Unreachable => tr("VPS 不可达", "VPS unreachable").into(),
        Chip::Ping => tr("本机打卡", "Local ping").into(),
    })
}

/// 唤醒标上的字用的字体：失败时加粗
fn chip_font<'f>(p: &'f P, c: &Chip) -> &'f IDWriteTextFormat {
    if *c == Chip::Failing { &p.fonts.tool_bold } else { &p.fonts.tool }
}

/// 微条最右的提示
fn hint_word() -> &'static str {
    tr("用量 ›", "Usage ›")
}

/// 微条的排法（见 `slots`）
pub(super) struct Slots {
    /// 左边两个代理（每个是标签、迷你条、百分比、周额度）的右缘
    left_end: f32,
    /// 带周额度
    weeks: bool,
    /// 唤醒标的位置；没有唤醒标时为空
    chip: Option<D2D_RECT_F>,
    /// 唤醒标带字；不带时只留状态小点
    worded: bool,
    /// 最右提示的位置和字
    hint: (D2D_RECT_F, &'static str),
}

/// 一个代理那一组的字：百分比和周额度
fn mini_words(m: &Mini) -> (String, Option<String>) {
    let five = m.five.map_or("—".to_string(), |(v, _)| format!("{v}%"));
    let week = m.week.map(|v| if is_en() { format!("wk {v}%") } else { format!("周{v}%") });
    (five, week)
}

/// 一组的宽：标签、迷你条、百分比，`weeks` 时再加周额度
fn mini_w(p: &P, tag: &str, m: &Mini, weeks: bool) -> f32 {
    let (five, week) = mini_words(m);
    let mut w = p.fonts.width(tag, &p.fonts.agent) + METER_INNER + MINI_BAR_W + METER_INNER + p.fonts.width(&five, &p.fonts.badge);
    if let (true, Some(week)) = (weeks, week) {
        w += METER_INNER + p.fonts.width(&week, &p.fonts.count);
    }
    w
}

/// 排微条：右边先放提示和唤醒标，左边放得下就带周额度；放不下时依次让出：提示的字只留「›」，再去掉周额度，最后唤醒标只留状态小点。
/// 每帧排一次，画和可点区域共用
pub(super) fn slots(p: &P, face: &Face, w: f32) -> Slots {
    let (top, bottom) = (TOPBAR_H, TOPBAR_H + METER_H);
    let mid = (top + bottom) / 2.0;
    // 左边的右缘：不带、带周额度
    let lefts = [false, true].map(|weeks| METER_PAD_X + mini_w(p, "C", &face.claude, weeks) + 2.0 * METER_GAP + HAIRLINE + mini_w(p, "A", &face.agy, weeks));
    let word_w = chip_word(&face.chip).map(|word| METER_INNER + p.fonts.width(&word, chip_font(p, &face.chip)));
    let layout = |(hint, weeks, worded): (&'static str, bool, bool)| {
        let hint_w = p.fonts.width(hint, &p.fonts.tool) + if face.alert { GLYPH_DIAMOND + METER_INNER } else { 0.0 };
        let hint_rc = rect(w - METER_PAD_X - hint_w, top, w - METER_PAD_X, bottom);
        let chip = word_w.map(|ww| {
            let cw = 2.0 * WAKE_CHIP_PAD_X + WAKE_DOT + if worded { ww } else { 0.0 };
            rect(hint_rc.left - ITEM_GAP - cw, mid - WAKE_CHIP_H / 2.0, hint_rc.left - ITEM_GAP, mid + WAKE_CHIP_H / 2.0)
        });
        Slots { left_end: lefts[weeks as usize], weeks, chip, worded, hint: (hint_rc, hint) }
    };
    let fits = |b: &Slots| b.left_end <= b.chip.map_or(b.hint.0.left, |c| c.left) - ITEM_GAP;
    // 依次让出（提示的字、是否带周额度、唤醒标带不带字）；都放不下时用让得最多的最后一种
    let [tries @ .., last] = [(hint_word(), true, true), ("›", true, true), ("›", false, true), ("›", false, false)];
    tries.into_iter().map(layout).find(fits).unwrap_or_else(|| layout(last))
}

/// 画一个代理那一组，左缘在 `x`；返回右缘
fn draw_mini(p: &P, tag: &str, m: &Mini, color: D2D1_COLOR_F, alert: Alert, weeks: bool, x: f32) -> f32 {
    let (top, bottom) = (TOPBAR_H, TOPBAR_H + METER_H - HAIRLINE);
    let mid = (top + bottom) / 2.0;
    let tag_w = p.fonts.width(tag, &p.fonts.agent);
    p.put(tag, &p.fonts.agent, &rect(x, top, x + tag_w, bottom), color);
    let bar_left = x + tag_w + METER_INNER;
    let track = rect(bar_left, mid - MINI_BAR_H / 2.0, bar_left + MINI_BAR_W, mid + MINI_BAR_H / 2.0);
    p.fill(&track, p.theme.bar_track);
    let (five, week) = mini_words(m);
    let mut fg = p.theme.faint;
    if let Some((v, _)) = m.five {
        let fill = quota_color(p.theme, alert, v as f64, color);
        p.fill(&rect(track.left, track.top, track.left + MINI_BAR_W * (v.min(100) as f32 / 100.0), track.bottom), fill);
        fg = if alert.level(v as f64) > 0 { fill } else { p.theme.text_hi };
    }
    let five_left = track.right + METER_INNER;
    let five_w = p.fonts.width(&five, &p.fonts.badge);
    p.put(&five, &p.fonts.badge, &rect(five_left, top, five_left + five_w, bottom), fg);
    let mut end = five_left + five_w;
    if let (true, Some(week)) = (weeks, week) {
        let ww = p.fonts.width(&week, &p.fonts.count);
        p.put(&week, &p.fonts.count, &rect(end + METER_INNER, top, end + METER_INNER + ww, bottom), p.theme.muted);
        end += METER_INNER + ww;
    }
    end
}

/// 状态小点：实心（颜色 `color`）、空心圆圈或琥珀小菱形
fn status_mark(p: &P, center: (f32, f32), kind: Outcome, color: D2D1_COLOR_F) {
    match kind {
        Outcome::Good => p.fill_circle(center, WAKE_DOT / 2.0, color),
        Outcome::None => p.stroke_circle(center, WAKE_DOT / 2.0 - HAIRLINE / 2.0, p.theme.muted, HAIRLINE),
        Outcome::Bad => diamond(p, center, WAKE_DOT - 1.0, R_MARK, p.theme.confirm),
    }
}

/// 额度·唤醒微条（见模块说明），照 `lay` 的排法画：`hover` 是这一帧的悬停区域
pub(super) fn meter_bar(p: &P, face: &Face, lay: &Slots, alert: Alert, w: f32, hover: Option<&Hit>) {
    let band = rect(0.0, TOPBAR_H, w, TOPBAR_H + METER_H);
    p.fill(&band, p.theme.surface);
    p.fill(&rect(0.0, band.bottom - HAIRLINE, w, band.bottom), p.theme.border);
    if hover == Some(&Hit::Meter(Section::Accounts)) {
        p.fill(&rect(0.0, band.top, lay.left_end + METER_GAP / 2.0, band.bottom - HAIRLINE), p.theme.hover_ctrl);
    }
    let end = draw_mini(p, "C", &face.claude, p.theme.agent_claude, alert, lay.weeks, METER_PAD_X);
    let sep = end + METER_GAP;
    let mid = (band.top + band.bottom - HAIRLINE) / 2.0;
    p.fill(&rect(sep, mid - METER_SEP_H / 2.0, sep + HAIRLINE, mid + METER_SEP_H / 2.0), p.theme.border);
    draw_mini(p, "A", &face.agy, p.theme.agent_agy, alert, lay.weeks, sep + HAIRLINE + METER_GAP);
    if let (Some(rc), Some(word)) = (&lay.chip, chip_word(&face.chip)) {
        let failing = face.chip == Chip::Failing;
        let hot = hover == Some(&Hit::Meter(Section::Services));
        if failing {
            p.fill_round(rc, R_CTRL, p.theme.confirm_bg);
        } else if hot {
            p.fill_round(rc, R_CTRL, p.theme.hover_ctrl);
        }
        p.stroke_round(rc, R_CTRL, if failing { p.theme.confirm } else if hot { p.theme.border_strong } else { p.theme.border });
        let dot = (rc.left + WAKE_CHIP_PAD_X + WAKE_DOT / 2.0, (rc.top + rc.bottom) / 2.0);
        // 只留小点时「VPS 不可达」也画成异常的小菱形：空心圈和「唤醒暂停」分不出来
        let kind = match face.chip {
            Chip::Next(_) | Chip::Ping => Outcome::Good,
            Chip::Failing => Outcome::Bad,
            Chip::Unreachable if !lay.worded => Outcome::Bad,
            _ => Outcome::None,
        };
        status_mark(p, dot, kind, p.theme.done);
        if lay.worded {
            let color = if failing { p.theme.confirm } else { p.theme.text_2 };
            let left = dot.0 + WAKE_DOT / 2.0 + METER_INNER;
            p.put(&word, chip_font(p, &face.chip), &rect(left, rc.top, rc.right - WAKE_CHIP_PAD_X + TEXT_SLACK, rc.bottom), color);
        }
    }
    let (rc, word) = &lay.hint;
    let mut left = rc.left;
    if face.alert {
        diamond(p, (left + GLYPH_DIAMOND / 2.0, mid), GLYPH_DIAMOND - 2.0, GLYPH_DIAMOND_R, p.theme.confirm);
        left += GLYPH_DIAMOND + METER_INNER;
    }
    let lit = hover == Some(&Hit::Meter(Section::Top));
    p.put(word, &p.fonts.tool, &rect(left, rc.top, rc.right + TEXT_SLACK, rc.bottom - HAIRLINE), if lit { p.theme.text_hi } else { p.theme.faint });
}

/// 微条的可点区域（照 `lay` 的排法）：左边两个代理（进账号额度）、唤醒标（进后台服务），再是整条（进页顶）
pub(super) fn meter_hits(lay: &Slots, w: f32, out: &mut Vec<(D2D_RECT_F, Hit)>) {
    let (top, bottom) = (TOPBAR_H, TOPBAR_H + METER_H);
    out.push((rect(0.0, top, lay.left_end + METER_GAP / 2.0, bottom), Hit::Meter(Section::Accounts)));
    if let Some(rc) = lay.chip {
        out.push((rc, Hit::Meter(Section::Services)));
    }
    out.push((rect(0.0, top, w, bottom), Hit::Meter(Section::Top)));
}

// ---------- 「用量」页的排法 ----------

/// 热力图的格子：显示几周、格距、格子边长，第一列的周一
struct Grid {
    weeks: usize,
    pitch: f32,
    cell: f32,
    first: i32,
}

/// 按窗口宽 `w` 排热力图：格子在最大、最小边长之间，放得下 26 周就 26 周，放不下就少几周（格子不挤扁）
fn grid(w: f32) -> Grid {
    let avail = w - 2.0 * (SEC_PAD_X + HEAT_PAD) - HEAT_DAY_W;
    let pitch = (avail / HEAT_WEEKS as f32).clamp(HEAT_CELL_MIN + HEAT_GAP, HEAT_CELL_MAX + HEAT_GAP);
    let weeks = (((avail + HEAT_GAP) / pitch) as usize).clamp(1, HEAT_WEEKS);
    let today = clock::today();
    Grid { weeks, pitch, cell: pitch - HEAT_GAP, first: monday(today) - 7 * (weeks as i32 - 1) }
}

/// 热力图框的高：按天是月份行加七行格子，按周是柱区
fn heat_frame_h(weekly: bool, g: &Grid) -> f32 {
    2.0 * HEAT_PAD + if weekly { HEAT_BARS_H } else { HEAT_MONTH_H + 7.0 * g.pitch - HEAT_GAP }
}

/// 所选那段的项目消耗（见 `tokens::projects`）
fn project_rows(g: &Gauge) -> Vec<(String, u64, u64)> {
    let (from, to) = g.span();
    tokens::projects(&g.meter.days, from, to, g.cache_read, g.mix)
}

/// VPS 上查到有效额度、邮箱又和本机账号都不同的 Token 账号：各单独一张卡
fn vps_cards<'a>(g: &Gauge<'a>) -> Vec<&'a Identity> {
    let m = g.meter;
    let Some(Ok(ids)) = &m.identity else { return Vec::new() };
    ids.iter().filter(|i| i.has_usage() && !std::iter::once(&m.me).chain(&m.others).any(|a| !i.email.is_empty() && a.email.eq_ignore_ascii_case(&i.email))).collect()
}

/// 一个账号额度里要画成一行行的：5 小时和周额度
fn quota_rows(q: &Fetch) -> Vec<&Window> {
    [Kind::Session, Kind::Week].iter().filter_map(|k| q.window(k)).collect()
}

/// 大卡片（当前 Claude 账号、反重力）的高：头一行，再是额度行（查到了）或一行说明；当前 Claude 账号查到额度时多一行注脚
fn big_card_h(q: &Fetch, note: bool) -> f32 {
    let rows = quota_rows(q).len().max(1) as f32;
    2.0 * CARD_PAD + CARD_HEAD_H + rows * QUOTA_ROW_H + if note && !quota_rows(q).is_empty() { NOTE_H } else { 0.0 }
}

/// 小卡片（其他本机账号、VPS 账号）的高：头一行和一行额度
const SMALL_CARD_H: f32 = 2.0 * CARD_PAD + CARD_HEAD_H + QUOTA_ROW_H;

/// 账号与额度一段里各张卡片的高，从上到下
fn card_heights(g: &Gauge) -> Vec<f32> {
    let m = g.meter;
    let mut v = vec![big_card_h(&m.me.quota, true), big_card_h(&m.agy.quota, false)];
    v.extend(std::iter::repeat_n(SMALL_CARD_H, m.others.len() + vps_cards(g).len()));
    v
}

/// 唤醒的诊断块的高（反重力的模型下线了才有）
fn diag_h(s: Option<&Status>) -> f32 {
    let bad = s.and_then(|s| s.agy.as_ref()).is_some_and(|a| a.retired());
    if bad { 3.0 * DIAG_LINE_H + SEC_GAP } else { 0.0 }
}

/// 唤醒框（或本机打卡框）里有几行
fn wake_rows(g: &Gauge) -> usize {
    match &g.meter.waker {
        Some(Ok(s)) => (s.tokens.len() + usize::from(s.agy.is_some())).max(1),
        _ => 1,
    }
}

/// 唤醒框的高：头栏、各行，和诊断块
fn wake_box_h(g: &Gauge) -> f32 {
    let status = match &g.meter.waker {
        Some(Ok(s)) => Some(s),
        _ => None,
    };
    WAKE_HEAD_H + wake_rows(g) as f32 * WAKE_ROW_H + SEC_GAP + diag_h(status)
}

/// 「用量」页各段的上沿和页尾（内容坐标）：热力图、项目消耗、账号与额度、后台服务
struct Layout {
    heat: f32,
    projects: f32,
    accounts: f32,
    services: f32,
    end: f32,
}

/// 热力图的控件折到标题下面一行：窗口宽 `w` 比 `HEAT_ONE_ROW_W` 窄时
fn heat_wrapped(w: f32) -> bool {
    w < HEAT_ONE_ROW_W
}

/// 热力图标题行控件那一行的上沿：`head` 是段标题行的上沿；折到下面一行时隔半道间距（见 `heat_wrapped`）
fn heat_ctrl_top(head: f32, w: f32) -> f32 {
    if heat_wrapped(w) { head + SEC_HEAD_H + SEC_GAP / 2.0 } else { head }
}

/// 统计条的上沿：控件那一行下面隔一道间距；`head` 是段标题行的上沿
fn stats_top(head: f32, w: f32) -> f32 {
    heat_ctrl_top(head, w) + SEC_HEAD_H + SEC_GAP
}

/// 按窗口宽 `w` 和数据排「用量」页（不量字）
fn layout(g: &Gauge, w: f32) -> Layout {
    let head = SEC_PAD_Y + SEC_HEAD_H + SEC_GAP;
    let heat_h = stats_top(SEC_PAD_Y, w) + STAT_H + SEC_GAP + heat_frame_h(g.weekly, &grid(w)) + FOCUS_H + KEY_H + SEC_PAD_Y + HAIRLINE;
    let n = project_rows(g).len();
    let rows_h = if n == 0 { EMPTY_H } else { n as f32 * (PROJ_ROW_H + PROJ_ROW_GAP) - PROJ_ROW_GAP };
    let proj_h = head + rows_h + SEC_PAD_Y + HAIRLINE;
    let cards = card_heights(g);
    let acct_h = head + cards.iter().sum::<f32>() + CARD_GAP * (cards.len() as f32 - 1.0) + SEC_PAD_Y + HAIRLINE;
    let svc_h = head + wake_box_h(g) + SEC_GAP + SYNC_H + SEC_PAD_Y;
    let projects = heat_h;
    let accounts = projects + proj_h;
    let services = accounts + acct_h;
    Layout { heat: 0.0, projects, accounts, services, end: services + svc_h }
}

/// 切进「用量」页时要滚到的地方：那一段的上沿（内容坐标）
pub fn section_top(g: &Gauge, w: f32, s: Section) -> f32 {
    let lay = layout(g, w);
    match s {
        Section::Top => lay.heat,
        Section::Accounts => lay.accounts,
        Section::Services => lay.services,
    }
}

// ---------- 「用量」页的小部件 ----------

/// 段标题行：粗体标题、等宽的补充（放不下时不显示），`right` 是右边控件让出后的右缘
fn sec_head(p: &P, title: &str, meta: &str, top: f32, right: f32) {
    let (l, b) = (SEC_PAD_X, top + SEC_HEAD_H);
    let tw = p.fonts.width(title, &p.fonts.title_bold).min((right - l).max(0.0));
    p.put(title, &p.fonts.title_bold, &rect(l, top, l + tw, b), p.theme.text_hi);
    let mw = p.fonts.width(meta, &p.fonts.meta);
    if l + tw + ITEM_GAP + mw <= right {
        p.put(meta, &p.fonts.meta, &rect(l + tw + ITEM_GAP, top, l + tw + ITEM_GAP + mw, b), p.theme.muted);
    }
}

/// 一段的底色和下边线：`alt` 的（项目消耗、后台服务）铺次一级的面
fn sec_ground(p: &P, top: f32, bottom: f32, w: f32, alt: bool) {
    p.fill(&rect(0.0, top, w, bottom), if alt { p.theme.surface } else { p.theme.bg });
    p.fill(&rect(0.0, bottom - HAIRLINE, w, bottom), p.theme.border);
}

/// 一个小切换按钮：`on` 时铺上色调 `tint`（为空用选中页签的配色）
fn seg(p: &P, rc: &D2D_RECT_F, word: &str, on: bool, tint: Option<D2D1_COLOR_F>, hovered: bool) {
    let t = p.theme;
    let (fill, line, fg) = match (on, tint) {
        (true, Some(c)) => (Some(faded(c, 0.14)), c, c),
        (true, None) => (Some(t.tab_on_bg), t.tab_on_border, t.tab_on_text),
        (false, _) if hovered => (Some(t.hover_ctrl), t.border_strong, t.hover_ctrl_text),
        _ => (None, t.border, t.text_2),
    };
    if let Some(f) = fill {
        p.fill_round(rc, R_CTRL, f);
    }
    p.stroke_round(rc, R_CTRL, line);
    p.put(word, if on { &p.fonts.tool_bold } else { &p.fonts.tool }, &rect(rc.left + SEG_PAD_X, rc.top, rc.right - SEG_PAD_X + TEXT_SLACK, rc.bottom), fg);
}

/// 热力图标题行右边（窄窗口里在标题下面一行，见 `heat_ctrl_top`）的控件：视角三个、日周两个、缓存一个，从右往左排；
/// `top` 是它们那一行的上沿。返回各自的位置、字和点了是什么
fn heat_controls(p: &P, top: f32, w: f32) -> Vec<(D2D_RECT_F, String, Hit)> {
    let mid = top + SEC_HEAD_H / 2.0;
    let mut right = w - SEC_PAD_X;
    let mut out = Vec::new();
    let mut put = |word: String, hit: Hit, gap: f32, extra: f32| {
        let bw = p.fonts.width(&word, &p.fonts.tool_bold) + 2.0 * SEG_PAD_X + extra;
        out.push((rect(right - bw, mid - SEG_H / 2.0, right, mid + SEG_H / 2.0), word, hit));
        right -= bw + gap;
    };
    put(tr("缓存", "Cache").into(), Hit::CacheRead, SEG_GROUP_GAP, LEGEND_CELL + METER_INNER);
    put(tr("周", "Wk").into(), Hit::Weekly(true), 0.0, 0.0);
    put(tr("日", "Day").into(), Hit::Weekly(false), SEG_GROUP_GAP, 0.0);
    put("AGY".into(), Hit::Mix(Mix::Agy), 0.0, 0.0);
    put("Claude".into(), Hit::Mix(Mix::Claude), 0.0, 0.0);
    put(tr("双色", "Both").into(), Hit::Mix(Mix::Both), 0.0, 0.0);
    out
}

/// 画热力图标题行的控件
fn draw_heat_controls(p: &P, g: &Gauge, ctrls: &[(D2D_RECT_F, String, Hit)], hover: Option<&Hit>) {
    for (rc, word, hit) in ctrls {
        let hot = hover == Some(hit);
        match hit {
            Hit::Mix(m) => {
                let tint = match m {
                    Mix::Both => None,
                    Mix::Claude => Some(p.theme.agent_claude),
                    Mix::Agy => Some(p.theme.agent_agy),
                };
                seg(p, rc, word, g.mix == *m, tint, hot);
            }
            Hit::Weekly(weekly) => seg(p, rc, word, g.weekly == *weekly, None, hot),
            _ => {
                // 缓存：小方框（开着时打勾）加字
                if hot {
                    p.fill_round(rc, R_CTRL, p.theme.hover_ctrl);
                }
                p.stroke_round(rc, R_CTRL, if hot { p.theme.border_strong } else { p.theme.border });
                let mid = (rc.top + rc.bottom) / 2.0;
                let bx = rect(rc.left + SEG_PAD_X, mid - LEGEND_CELL / 2.0, rc.left + SEG_PAD_X + LEGEND_CELL, mid + LEGEND_CELL / 2.0);
                p.stroke_round(&bx, R_TAG, if g.cache_read { p.theme.accent } else { p.theme.border_strong });
                if g.cache_read {
                    p.stroke_poly(&CHECK_TICK.map(|(x, y)| (bx.left + x, bx.top + y)), false, p.theme.accent, ICON_STROKE);
                }
                let left = bx.right + METER_INNER;
                p.put(word, &p.fonts.tool, &rect(left, rc.top, rc.right - SEG_PAD_X + TEXT_SLACK, rc.bottom), p.theme.text_2);
            }
        }
    }
}

/// 统计条四格：今日消耗、本周累计、连续活跃、单日峰值（各是名字、数和一行小字）
fn stats(g: &Gauge, grid: &Grid) -> [(&'static str, String, String); 4] {
    let today = clock::today();
    let (c, a) = g.split(today, today);
    let mix_note = match g.mix {
        Mix::Both if c + a == 0 => "—".into(),
        Mix::Both => shares(c, a, " / "),
        Mix::Claude => tr("仅 Claude", "Claude only").into(),
        Mix::Agy => tr("仅反重力", "AGY only").into(),
    };
    let week = g.value(monday(today), today);
    let days: Vec<i32> = (grid.first..=today).collect();
    let active = days.iter().filter(|&&d| g.value(d, d) > 0).count();
    let today_on = g.value(today, today) > 0;
    let streak = (0..).map(|k| today - k - i32::from(!today_on)).take_while(|&d| d >= grid.first && g.value(d, d) > 0).count();
    let peak = days.iter().map(|&d| (g.value(d, d), d)).max_by_key(|&(v, d)| (v, std::cmp::Reverse(d)));
    let (peak_v, peak_note) = match peak {
        Some((v, d)) if v > 0 => (tokens::fmt(v), clock::date(d)),
        _ => ("0".into(), "—".into()),
    };
    let days_word = |n: usize| if is_en() { format!("{n} d") } else { format!("{n} 天") };
    [
        (tr("今日消耗", "Today"), tokens::fmt(g.mix.pick(c, a)), mix_note),
        (tr("本周累计", "This week"), tokens::fmt(week), if g.cache_read { tr("含缓存读取", "with cache reads") } else { tr("不含缓存读", "no cache reads") }.into()),
        (tr("连续活跃", "Streak"), days_word(streak), if is_en() { format!("{active} d in {} wk", grid.weeks) } else { format!("{} 周共 {active} 天", grid.weeks) }),
        (tr("单日峰值", "Peak day"), peak_v, peak_note),
    ]
}

/// 画统计条：四格等宽、细边框和分隔线
fn draw_stats(p: &P, g: &Gauge, grid: &Grid, top: f32, w: f32) {
    let frame = rect(SEC_PAD_X, top, w - SEC_PAD_X, top + STAT_H);
    p.fill(&frame, p.theme.surface);
    p.stroke_round(&frame, 0.0, p.theme.border);
    let cw = (frame.right - frame.left) / 4.0;
    for (i, (name, value, note)) in stats(g, grid).iter().enumerate() {
        let l = frame.left + i as f32 * cw;
        if i > 0 {
            p.fill(&rect(l, frame.top, l + HAIRLINE, frame.bottom), p.theme.border);
        }
        let (x, r) = (l + STAT_PAD_X, l + cw - STAT_PAD_X + TEXT_SLACK);
        let [n, v, o] = STAT_LINES;
        p.put(name, &p.fonts.tool, &rect(x, top + n.0, r, top + n.1), p.theme.muted);
        p.put(value, &p.fonts.proj_name, &rect(x, top + v.0, r, top + v.1), p.theme.text_hi);
        p.put(note, &p.fonts.tag, &rect(x, top + o.0, r, top + o.1), p.theme.faint);
    }
}

/// 一格（或一根柱子）里 Claude 和反重力各画多少：按视角，双色时左右（柱子是上下）按占比分开
fn mix_parts(mix: Mix, c: u64, a: u64) -> (f32, f32) {
    let total = (c + a).max(1) as f32;
    match mix {
        Mix::Both => (c as f32 / total, a as f32 / total),
        Mix::Claude => (1.0, 0.0),
        Mix::Agy => (0.0, 1.0),
    }
}

/// 热力图的格子（内容坐标）：每个已过去的日子一格，位置和天号；框的左上角在 (`x`, `y`)
fn cells(grid: &Grid, x: f32, y: f32) -> Vec<(D2D_RECT_F, i32)> {
    let today = clock::today();
    let left = x + HEAT_PAD + HEAT_DAY_W;
    let top = y + HEAT_PAD + HEAT_MONTH_H;
    let mut v = Vec::with_capacity(grid.weeks * 7);
    for c in 0..grid.weeks {
        for r in 0..7 {
            let d = grid.first + (c * 7 + r) as i32;
            if d <= today {
                let (cx, cy) = (left + c as f32 * grid.pitch, top + r as f32 * grid.pitch);
                v.push((rect(cx, cy, cx + grid.cell, cy + grid.cell), d));
            }
        }
    }
    v
}

/// 按周时的柱子（内容坐标）：每周一根，位置（整根柱区的高）和那周的周一
fn columns(grid: &Grid, x: f32, y: f32, w: f32) -> Vec<(D2D_RECT_F, i32)> {
    let left = x + HEAT_PAD + HEAT_AXIS_W;
    let pitch = (w - SEC_PAD_X - HEAT_PAD - left) / grid.weeks as f32;
    let top = y + HEAT_PAD;
    (0..grid.weeks).map(|c| (rect(left + c as f32 * pitch, top, left + (c + 1) as f32 * pitch - HEAT_GAP, top + HEAT_BARS_H), grid.first + 7 * c as i32)).collect()
}

/// 画热力图框：按天是月份行、星期列和格子，按周是刻度和柱子；悬停的描细框，选中的描粗框
fn draw_heat(p: &P, g: &Gauge, grid: &Grid, top: f32, w: f32, hover: Option<&Hit>) {
    let frame = rect(SEC_PAD_X, top, w - SEC_PAD_X, top + heat_frame_h(g.weekly, grid));
    p.fill(&frame, p.theme.trough);
    p.stroke_round(&frame, 0.0, p.theme.border);
    let (sel_from, _) = g.span();
    let outline = |rc: &D2D_RECT_F, d: i32| {
        if d == sel_from {
            p.stroke_round(&inset(rc, -1.5), 0.0, p.theme.text_hi);
            p.stroke_round(&inset(rc, -1.0), 0.0, p.theme.text_hi);
        } else if hover == Some(&Hit::Day(d)) {
            p.stroke_round(&inset(rc, -1.0), 0.0, p.theme.text_hi);
        }
    };
    if g.weekly {
        let cols = columns(grid, frame.left, top, w);
        let vals: Vec<(u64, u64)> = cols.iter().map(|(_, d)| g.split(*d, (*d + 6).min(clock::today()))).collect();
        let max = vals.iter().map(|&(c, a)| g.mix.pick(c, a)).max().unwrap_or(0);
        let axis = rect(frame.left + HEAT_PAD, top + HEAT_PAD, frame.left + HEAT_PAD + HEAT_AXIS_W - ITEM_GAP, top + HEAT_PAD + HEAT_BARS_H);
        p.put(&tokens::fmt(max), &p.fonts.tag, &rect(axis.left, axis.top, axis.right, axis.top + HEAT_AXIS_H), p.theme.faint);
        p.put("0", &p.fonts.tag, &rect(axis.left, axis.bottom - HEAT_AXIS_H, axis.right, axis.bottom), p.theme.faint);
        for ((rc, d), &(c, a)) in cols.iter().zip(&vals) {
            let v = g.mix.pick(c, a);
            let share = if max == 0 { BAR_MIN[0] } else { (v as f32 / max as f32).max(BAR_MIN[usize::from(v > 0)]) };
            let h = (rc.bottom - rc.top) * share;
            let alpha = if *d == sel_from { 1.0 } else { BAR_ALPHA };
            let (cp, _) = mix_parts(g.mix, c, a);
            let body = rect(rc.left, rc.bottom - h, rc.right, rc.bottom);
            if v == 0 {
                p.fill(&body, p.theme.cell_empty);
            } else {
                let mid = body.bottom - h * cp;
                p.fill(&rect(body.left, mid, body.right, body.bottom), faded(p.theme.agent_claude, alpha));
                p.fill(&rect(body.left, body.top, body.right, mid), faded(p.theme.agent_agy, alpha));
            }
            outline(&body, *d);
        }
        return;
    }
    // 月份：换月且离上一个标签至少三列才标
    let left = frame.left + HEAT_PAD + HEAT_DAY_W;
    let mut last = (clock::civil(grid.first).1, -3i32);
    for c in 1..grid.weeks {
        let m = clock::civil(grid.first + 7 * c as i32).1;
        if m != last.0 && c as i32 - last.1 >= 3 {
            let x = left + c as f32 * grid.pitch;
            p.put(&clock::month_word(m), &p.fonts.tag, &rect(x, top + HEAT_PAD, x + 4.0 * grid.pitch, top + HEAT_PAD + HEAT_MONTH_H), p.theme.muted);
            last = (m, c as i32);
        } else if m != last.0 {
            last.0 = m;
        }
    }
    let rows_top = top + HEAT_PAD + HEAT_MONTH_H;
    for (r, word) in [(0, tr("一", "M")), (2, tr("三", "W")), (4, tr("五", "F"))] {
        let y = rows_top + r as f32 * grid.pitch;
        p.put(word, &p.fonts.tag, &rect(frame.left + HEAT_PAD, y, left - HEAT_DAY_GAP, y + grid.cell), p.theme.muted);
    }
    let shown = cells(grid, frame.left, top);
    let q = tokens::quartiles(shown.iter().map(|(_, d)| g.value(*d, *d)));
    for (rc, d) in &shown {
        let (c, a) = g.split(*d, *d);
        p.fill(rc, p.theme.cell_empty);
        let level = tokens::level(g.mix.pick(c, a), &q);
        if level > 0 {
            let alpha = HEAT_ALPHA[level];
            let (cp, _) = mix_parts(g.mix, c, a);
            let split = rc.left + (rc.right - rc.left) * cp;
            p.fill(&rect(rc.left, rc.top, split, rc.bottom), faded(p.theme.agent_claude, alpha));
            p.fill(&rect(split, rc.top, rc.right, rc.bottom), faded(p.theme.agent_agy, alpha));
        }
        outline(rc, *d);
    }
}

/// 所选那段的写法：「12月1日 周二（今日）」或「11月24日 – 11月30日」
fn span_word(g: &Gauge) -> String {
    let (from, to) = g.span();
    if g.weekly {
        format!("{} – {}", clock::date(from), clock::date(to))
    } else if from == clock::today() {
        format!("{} {}{}", clock::date(from), clock::weekday_word(from), paren(tr("今日", "today")))
    } else {
        format!("{} {}", clock::date(from), clock::weekday_word(from))
    }
}

/// 热力图下面一行：所选那段、合计和占比，右边「少 □□□□□ 多」；再一行代理色标和提示
fn draw_focus(p: &P, g: &Gauge, top: f32, w: f32) {
    let (from, to) = g.span();
    let (c, a) = g.split(from, to);
    let (l, r) = (SEC_PAD_X, w - SEC_PAD_X);
    let b = top + FOCUS_H;
    // 图例
    let (few, many) = (tr("少", "Less"), tr("多", "More"));
    let many_w = p.fonts.width(many, &p.fonts.tag);
    let cells_w = HEAT_ALPHA.len() as f32 * (LEGEND_CELL + LEGEND_GAP) - LEGEND_GAP;
    let few_w = p.fonts.width(few, &p.fonts.tag);
    let legend_left = r - many_w - METER_INNER - cells_w - METER_INNER - few_w;
    p.put(few, &p.fonts.tag, &rect(legend_left, top, legend_left + few_w, b), p.theme.muted);
    let mid = top + FOCUS_H / 2.0;
    let (cp, _) = mix_parts(g.mix, 55, 45);
    for (i, &alpha) in HEAT_ALPHA.iter().enumerate() {
        let x = legend_left + few_w + METER_INNER + i as f32 * (LEGEND_CELL + LEGEND_GAP);
        let rc = rect(x, mid - LEGEND_CELL / 2.0, x + LEGEND_CELL, mid + LEGEND_CELL / 2.0);
        p.fill(&rc, p.theme.cell_empty);
        if i > 0 {
            let split = rc.left + LEGEND_CELL * cp;
            p.fill(&rect(rc.left, rc.top, split, rc.bottom), faded(p.theme.agent_claude, alpha));
            p.fill(&rect(split, rc.top, rc.right, rc.bottom), faded(p.theme.agent_agy, alpha));
        }
    }
    p.put(many, &p.fonts.tag, &rect(r - many_w, top, r + TEXT_SLACK, b), p.theme.muted);
    // 所选那段
    let label = span_word(g);
    let room = legend_left - ITEM_GAP;
    let lw = p.fonts.width(&label, &p.fonts.info_bold).min((room - l).max(0.0));
    p.put(&label, &p.fonts.info_bold, &rect(l, top, l + lw, b), p.theme.text_hi);
    let total = tokens::fmt(g.mix.pick(c, a));
    let tw = p.fonts.width(&total, &p.fonts.meta);
    let mut x = l + lw + ITEM_GAP;
    if x + tw <= room {
        p.put(&total, &p.fonts.meta, &rect(x, top, x + tw, b), p.theme.text);
        x += tw + ITEM_GAP;
        let share = shares(c, a, " · ");
        let sw = p.fonts.width(&share, &p.fonts.count);
        if g.mix == Mix::Both && c + a > 0 && x + sw <= room {
            p.put(&share, &p.fonts.count, &rect(x, top, x + sw, b), p.theme.muted);
        }
    }
    // 代理色标和提示
    let (kt, kb) = (b, b + KEY_H);
    let kmid = (kt + kb) / 2.0;
    let mut x = l;
    for (color, word) in [(p.theme.agent_claude, tr("Claude（土陶）", "Claude (terracotta)")), (p.theme.agent_agy, tr("反重力 AGY（海蓝）", "Antigravity (sea blue)"))] {
        p.fill(&rect(x, kmid - KEY_SWATCH / 2.0, x + KEY_SWATCH, kmid + KEY_SWATCH / 2.0), color);
        let ww = p.fonts.width(word, &p.fonts.tag);
        p.put(word, &p.fonts.tag, &rect(x + KEY_SWATCH + METER_INNER, kt, x + KEY_SWATCH + METER_INNER + ww, kb), p.theme.muted);
        x += KEY_SWATCH + METER_INNER + ww + 2.0 * ITEM_GAP;
    }
    let hint = tr("点格子看下面的项目明细", "Click a cell for its projects");
    let hw = p.fonts.width(hint, &p.fonts.tag);
    if x + hw <= r {
        p.put(hint, &p.fonts.tag, &rect(r - hw, kt, r + TEXT_SLACK, kb), p.theme.faint);
    }
}

/// 「回到今日」按钮的位置（选的不是今天、本周时才有），在项目消耗标题行右端
fn today_rect(p: &P, g: &Gauge, top: f32, w: f32) -> Option<D2D_RECT_F> {
    (!g.at_today()).then(|| {
        let bw = p.fonts.width(today_word(), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
        let mid = top + SEC_HEAD_H / 2.0;
        rect(w - SEC_PAD_X - bw, mid - ROW_BTN_H / 2.0, w - SEC_PAD_X, mid + ROW_BTN_H / 2.0)
    })
}

/// 「回到今日」上的字
fn today_word() -> &'static str {
    tr("回到今日", "Back to today")
}

/// 项目名对应的色标：按名字定在身份色里的一种，同一个项目总是同一种
fn hue_of(name: &str) -> usize {
    name.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))
}

/// 项目消耗一段：标题（今日 / 那天 / 那周）、合计、「回到今日」；每个项目一行：色标和名字、双色条（相对最多的那个）、合计、占比
fn draw_projects(p: &P, g: &Gauge, top: f32, bottom: f32, w: f32, hover: Option<&Hit>) {
    sec_ground(p, top, bottom, w, true);
    let head = top + SEC_PAD_Y;
    let rows = project_rows(g);
    let (from, to) = g.span();
    let (c, a) = g.split(from, to);
    let title = if g.at_today() && !g.weekly {
        tr("今日项目消耗", "Today's projects").to_string()
    } else if g.weekly {
        format!("{} – {} {}", clock::date(from), clock::date(to), tr("项目消耗", "projects"))
    } else {
        format!("{} {}", clock::date(from), tr("项目消耗", "projects"))
    };
    let back = today_rect(p, g, head, w);
    sec_head(p, &title, &tokens::fmt(g.mix.pick(c, a)), head, back.as_ref().map_or(w - SEC_PAD_X, |rc| rc.left - ITEM_GAP));
    if let Some(rc) = &back {
        mini_button(p, rc, today_word(), false, hover == Some(&Hit::Today), 1.0);
    }
    let mut y = head + SEC_HEAD_H + SEC_GAP;
    if rows.is_empty() {
        p.put(tr("这段时间没有 Token 消耗记录。", "No token usage in this period."), &p.fonts.summary, &rect(SEC_PAD_X, y, w - SEC_PAD_X, y + EMPTY_H), p.theme.muted);
        return;
    }
    let max = rows.iter().map(|(_, c, a)| g.mix.pick(*c, *a)).max().unwrap_or(1).max(1);
    let sum = rows.iter().map(|(_, c, a)| g.mix.pick(*c, *a)).sum::<u64>().max(1);
    let (l, r) = (SEC_PAD_X, w - SEC_PAD_X);
    let share_l = r - PROJ_SHARE_W;
    let total_l = share_l - ITEM_GAP - PROJ_TOTAL_W;
    let name_r = (l + PROJ_NAME_W).min(total_l - 2.0 * ITEM_GAP - PROJ_BAR_MIN);
    let bar = (name_r + ITEM_GAP, total_l - ITEM_GAP);
    for (name, pc, pa) in &rows {
        let b = y + PROJ_ROW_H;
        let mid = (y + b) / 2.0;
        p.fill(&rect(l, mid - PROJ_SWATCH.1 / 2.0, l + PROJ_SWATCH.0, mid + PROJ_SWATCH.1 / 2.0), p.theme.project_color(hue_of(name)));
        p.put(name, &p.fonts.summary, &rect(l + PROJ_SWATCH.0 + ITEM_GAP, y, name_r, b), p.theme.text);
        let track = rect(bar.0, mid - PROJ_BAR_H / 2.0, bar.1.max(bar.0), mid + PROJ_BAR_H / 2.0);
        p.fill(&track, p.theme.bar_track);
        let v = g.mix.pick(*pc, *pa);
        let len = (track.right - track.left) * (v as f32 / max as f32).max(0.03);
        let (cp, _) = mix_parts(g.mix, *pc, *pa);
        let split = track.left + len * cp;
        p.fill(&rect(track.left, track.top, split, track.bottom), faded(p.theme.agent_claude, 0.88));
        p.fill(&rect(split, track.top, track.left + len, track.bottom), faded(p.theme.agent_agy, 0.9));
        let total = tokens::fmt(v);
        p.put(&total, &p.fonts.badge, &rect(total_l + PROJ_TOTAL_W - p.fonts.width(&total, &p.fonts.badge), y, total_l + PROJ_TOTAL_W + TEXT_SLACK, b), p.theme.text_hi);
        let share = if g.mix == Mix::Both {
            let cp = claude_pct(*pc, *pa);
            format!("C{cp}/A{}", 100 - cp)
        } else {
            pct(v as f64 * 100.0 / sum as f64)
        };
        p.put(&share, &p.fonts.count, &rect(r - p.fonts.width(&share, &p.fonts.count), y, r + TEXT_SLACK, b), p.theme.muted);
        y = b + PROJ_ROW_GAP;
    }
}

/// 一行额度：名字、进度条、百分比、重置时刻（右对齐）
fn quota_row(p: &P, g: &Gauge, label: &str, w: &Window, base: D2D1_COLOR_F, (l, r): (f32, f32), top: f32) {
    let b = top + QUOTA_ROW_H;
    let mid = (top + b) / 2.0;
    p.put(label, &p.fonts.tool, &rect(l, top, l + QUOTA_LABEL_W, b), p.theme.text_2);
    let reset = w.resets.map(|t| format!("{} {}", tr("重置", "resets"), clock::moment(t, g.tz))).unwrap_or_default();
    let reset_w = p.fonts.width(&reset, &p.fonts.count).min(QUOTA_RESET_W);
    let pct_r = r - reset_w - ITEM_GAP;
    let pct_l = pct_r - QUOTA_PCT_W;
    let color = quota_color(p.theme, g.alert, w.pct, base);
    let track = rect(l + QUOTA_LABEL_W + ITEM_GAP, mid - QUOTA_BAR_H / 2.0, (pct_l - ITEM_GAP).max(l + QUOTA_LABEL_W + ITEM_GAP), mid + QUOTA_BAR_H / 2.0);
    p.fill(&track, p.theme.bar_track);
    p.fill(&rect(track.left, track.top, track.left + (track.right - track.left) * (w.pct.clamp(0.0, 100.0) / 100.0) as f32, track.bottom), color);
    let text = pct(w.pct);
    let fg = if g.alert.level(w.pct) > 0 { color } else { p.theme.text_hi };
    p.put(&text, &p.fonts.badge, &rect(pct_r - p.fonts.width(&text, &p.fonts.badge), top, pct_r + TEXT_SLACK, b), fg);
    p.put(&reset, &p.fonts.count, &rect(r - reset_w, top, r + TEXT_SLACK, b), p.theme.muted);
}

/// 没查到额度时的那一行说明
fn quota_note(q: &Fetch, agy: bool) -> String {
    match q {
        Fetch::Ok(_) => tr("没有额度数据", "No quota data").into(),
        Fetch::Expired => tr("登录已过期，正在后台刷新", "Login expired; refreshing in the background").into(),
        Fetch::NoLogin if agy => tr("本机没有登录反重力", "Antigravity is not signed in here").into(),
        Fetch::NoLogin => tr("本机没有登录 Claude Code", "Claude Code is not signed in here").into(),
        Fetch::Changed(_) => tr("额度接口已变更，需要更新 Deckline", "The quota API changed; update Deckline").into(),
        Fetch::Err(e) if e.is_empty() => tr("正在读取…", "Loading…").into(),
        Fetch::Err(e) => format!("{}{}", tr("暂时读不到额度", "Quota unavailable for now"), paren(e)),
    }
}

/// 卡片头上的小标签：`solid` 的铺淡底、字用代理色，否则细边框、次要色；右缘在 `right`，返回左缘
fn card_tag(p: &P, word: &str, color: Option<D2D1_COLOR_F>, right: f32, mid: f32) -> f32 {
    let w = p.fonts.width(word, &p.fonts.tool_bold) + 2.0 * CARD_TAG_PAD_X;
    let rc = rect(right - w, mid - CARD_TAG_H / 2.0, right, mid + CARD_TAG_H / 2.0);
    match color {
        Some(c) => {
            p.fill_round(&rc, R_TAG, faded(c, 0.14));
            p.put(word, &p.fonts.tool_bold, &rect(rc.left + CARD_TAG_PAD_X, rc.top, rc.right - CARD_TAG_PAD_X + TEXT_SLACK, rc.bottom), c);
        }
        None => {
            p.stroke_round(&rc, R_TAG, p.theme.border_strong);
            p.put(word, &p.fonts.tool, &rect(rc.left + CARD_TAG_PAD_X, rc.top, rc.right - CARD_TAG_PAD_X + TEXT_SLACK, rc.bottom), p.theme.muted);
        }
    }
    rc.left
}

/// 卡片的框：底色、细边框、左边 3 DIP 的竖轨；`hot` 时抬亮、边框加深
fn card_frame(p: &P, rc: &D2D_RECT_F, rail: D2D1_COLOR_F, hot: bool) {
    p.fill(rc, if hot { p.theme.raised } else { p.theme.surface });
    p.stroke_round(rc, 0.0, if hot { p.theme.border_strong } else { p.theme.border });
    p.fill(&rect(rc.left, rc.top, rc.left + RAIL_W, rc.bottom), rail);
}

/// 卡片头一行：邮箱（`who` 是邮箱和没有邮箱时显示的名字）、套餐、小标签
fn card_head(p: &P, (email, fallback): (&str, &str), plan: &str, tag: (&str, Option<D2D1_COLOR_F>), (l, r): (f32, f32), top: f32, bold: bool) {
    let b = top + CARD_HEAD_H;
    let mid = (top + b) / 2.0;
    let tag_l = card_tag(p, tag.0, tag.1, r, mid);
    let plan_w = p.fonts.width(plan, &p.fonts.count);
    let plan_l = tag_l - ITEM_GAP - plan_w;
    if !plan.is_empty() {
        p.put(plan, &p.fonts.count, &rect(plan_l, top, tag_l - ITEM_GAP + TEXT_SLACK, b), p.theme.muted);
    }
    let (text, color) = if email.is_empty() { (fallback, p.theme.muted) } else { (email, if bold { p.theme.text_hi } else { p.theme.text }) };
    p.put(text, if bold { &p.fonts.info_bold } else { &p.fonts.info }, &rect(l, top, (plan_l - ITEM_GAP).max(l), b), color);
}

/// 大卡片（当前 Claude 账号或本机反重力）：头一行，额度行或说明，当前 Claude 账号查到额度时再一行注脚（按模型的周额度、按当前速率多久用完）
fn big_card(p: &P, g: &Gauge, a: &Account, agy: bool, rc: &D2D_RECT_F) {
    let base = agent(p.theme, agy);
    card_frame(p, rc, base, false);
    let (l, r) = (rc.left + CARD_PAD_L, rc.right - CARD_PAD_R);
    let mut y = rc.top + CARD_PAD;
    let tag = if agy { tr("反重力", "Antigravity") } else { tr("Claude 当前", "Claude · current") };
    let plan = if a.stale { format!("{}{}", a.plan, paren(tr("未更新", "stale"))) } else { a.plan.clone() };
    card_head(p, (&a.email, if agy { tr("反重力", "Antigravity") } else { "Claude" }), &plan, (tag, Some(base)), (l, r), y, true);
    y += CARD_HEAD_H;
    let rows = quota_rows(&a.quota);
    if rows.is_empty() {
        p.put(&quota_note(&a.quota, agy), &p.fonts.tool, &rect(l, y, r, y + QUOTA_ROW_H), p.theme.muted);
        return;
    }
    for w in &rows {
        let label = match (&w.kind, agy) {
            (Kind::Session, true) => tr("Gemini 5h", "Gemini 5h"),
            (Kind::Session, false) => tr("5 小时", "5 hours"),
            _ => tr("周额度", "Weekly"),
        };
        quota_row(p, g, label, w, base, (l, r), y);
        y += QUOTA_ROW_H;
    }
    if agy {
        return;
    }
    p.fill(&rect(l, y + 2.0, r, y + 2.0 + HAIRLINE), p.theme.border_soft);
    let models: Vec<String> = match &a.quota {
        Fetch::Ok(ws) => ws.iter().filter_map(|w| if let Kind::WeekModel(m) = &w.kind { Some(format!("{m} {}", pct(w.pct))) } else { None }).collect(),
        _ => Vec::new(),
    };
    let (eta, eta_color) = match g.meter.eta() {
        Some(t) => {
            let word = if is_en() { format!("runs out in ~{}", clock::span(t - clock::now())) } else { format!("约 {} 用完", clock::span(t - clock::now())) };
            let five = a.quota.window(&Kind::Session).map_or(0.0, |w| w.pct);
            (word, if g.alert.level(five) > 0 { p.theme.confirm } else { p.theme.muted })
        }
        None => (tr("速率平稳", "Steady pace").to_string(), p.theme.muted),
    };
    let nb = y + NOTE_H;
    let ew = p.fonts.width(&eta, &p.fonts.count);
    p.put(&eta, &p.fonts.count, &rect(r - ew, y + NOTE_PAD_T, r + TEXT_SLACK, nb), eta_color);
    p.put(&models.join(&format!(" {DOT} ")), &p.fonts.count, &rect(l, y + NOTE_PAD_T, r - ew - ITEM_GAP, nb), p.theme.muted);
}

/// 小卡片里的一行额度：「5h 8%（重置 01:00）」，右边「周 4%」
fn small_line(p: &P, g: &Gauge, q: &Fetch, (l, r): (f32, f32), top: f32) {
    let b = top + QUOTA_ROW_H;
    if quota_rows(q).is_empty() {
        p.put(&quota_note(q, false), &p.fonts.count, &rect(l, top, r, b), p.theme.muted);
        return;
    }
    let five = q.window(&Kind::Session).map(|w| {
        let reset = w.resets.map(|t| paren(&format!("{} {}", tr("重置", "resets"), clock::moment(t, g.tz)))).unwrap_or_default();
        format!("5h {}{reset}", pct(w.pct))
    });
    let week = q.window(&Kind::Week).map(|w| format!("{} {}", tr("周", "wk"), pct(w.pct))).unwrap_or_default();
    let ww = p.fonts.width(&week, &p.fonts.count);
    p.put(&week, &p.fonts.count, &rect(r - ww, top, r + TEXT_SLACK, b), p.theme.muted);
    p.put(&five.unwrap_or_default(), &p.fonts.count, &rect(l, top, r - ww - ITEM_GAP, b), p.theme.muted);
}

/// 账号与额度一段里各张卡片的位置（内容坐标），从上到下：当前 Claude、反重力、其他本机账号、VPS 账号
fn card_rects(g: &Gauge, top: f32, w: f32) -> Vec<D2D_RECT_F> {
    let mut y = top + SEC_PAD_Y + SEC_HEAD_H + SEC_GAP;
    card_heights(g)
        .into_iter()
        .map(|h| {
            let rc = rect(SEC_PAD_X, y, w - SEC_PAD_X, y + h);
            y += h + CARD_GAP;
            rc
        })
        .collect()
}

/// 「+ 添加账号」的位置，在账号与额度标题行右端
fn add_rect(p: &P, top: f32, w: f32) -> D2D_RECT_F {
    let bw = p.fonts.width(add_word(), &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    let mid = top + SEC_PAD_Y + SEC_HEAD_H / 2.0;
    rect(w - SEC_PAD_X - bw, mid - ROW_BTN_H / 2.0, w - SEC_PAD_X, mid + ROW_BTN_H / 2.0)
}

/// 「+ 添加账号」上的字
fn add_word() -> &'static str {
    tr("+ 添加账号", "+ Add account")
}

/// 账号与额度一段（见 `card_rects`）；其他本机账号的卡片可点（悬停抬亮），点了切换过去
fn draw_accounts(p: &P, g: &Gauge, top: f32, bottom: f32, w: f32, hover: Option<&Hit>) {
    sec_ground(p, top, bottom, w, false);
    let add = add_rect(p, top, w);
    sec_head(p, tr("账号与额度", "Accounts & quota"), tr("本机 Claude + 反重力", "local Claude + Antigravity"), top + SEC_PAD_Y, add.left - ITEM_GAP);
    mini_button(p, &add, add_word(), false, hover == Some(&Hit::AddAccount), 1.0);
    let rects = card_rects(g, top, w);
    let m = g.meter;
    big_card(p, g, &m.me, false, &rects[0]);
    big_card(p, g, &m.agy, true, &rects[1]);
    let vps = vps_cards(g);
    for (i, rc) in rects[2..].iter().enumerate() {
        let (l, r) = (rc.left + CARD_PAD_L, rc.right - CARD_PAD_R);
        let y = rc.top + CARD_PAD;
        match m.others.get(i) {
            Some(a) => {
                let hot = a.dir.as_ref().is_some_and(|d| hover == Some(&Hit::Switch(d.clone())));
                card_frame(p, rc, p.theme.border_strong, hot);
                card_head(p, (&a.email, "Claude"), &a.plan, (tr("点击切换", "Switch"), None), (l, r), y, false);
                small_line(p, g, &a.quota, (l, r), y + CARD_HEAD_H);
            }
            None => {
                let id = vps[i - m.others.len()];
                card_frame(p, rc, p.theme.border_strong, false);
                let fallback = format!("Token …{}", id.tail);
                card_head(p, (&id.email, &fallback), &id.plan, ("VPS", None), (l, r), y, false);
                small_line(p, g, &Fetch::Ok(id.quota.clone().unwrap_or_default()), (l, r), y + CARD_HEAD_H);
            }
        }
    }
}

/// 唤醒框（或本机打卡框）的位置（内容坐标）
fn wake_box(g: &Gauge, top: f32, w: f32) -> D2D_RECT_F {
    let y = top + SEC_PAD_Y + SEC_HEAD_H + SEC_GAP;
    rect(SEC_PAD_X, y, w - SEC_PAD_X, y + wake_box_h(g))
}

/// 唤醒框头栏右端的按钮：配对了 VPS 是「SSH 配置」，没配对是本机打卡的「开启」「关闭」
fn wake_button(p: &P, g: &Gauge, bx: &D2D_RECT_F) -> (D2D_RECT_F, &'static str, Hit) {
    let (word, hit) = if g.meter.linked() {
        (tr("SSH 配置", "SSH setup"), Hit::SshConfig)
    } else if g.ping {
        (tr("关闭", "Turn off"), Hit::Ping)
    } else {
        (tr("开启", "Turn on"), Hit::Ping)
    };
    let bw = p.fonts.width(word, &p.fonts.tool) + 2.0 * ROW_BTN_PAD_X;
    let mid = bx.top + WAKE_HEAD_H / 2.0;
    let right = bx.right - CARD_PAD_R;
    (rect(right - bw, mid - ROW_BTN_H / 2.0, right, mid + ROW_BTN_H / 2.0), word, hit)
}

/// 唤醒框里的一行：状态点、名字、右边的结果和时刻
fn wake_row(p: &P, g: &Gauge, label: &str, result: &str, at: Option<i64>, (l, r): (f32, f32), top: f32) {
    let b = top + WAKE_ROW_H;
    let mid = (top + b) / 2.0;
    let kind = waker::outcome(result);
    status_mark(p, (l + WAKE_DOT / 2.0, mid), kind, p.theme.done);
    let mut text = waker::result_label(result).to_string();
    if let (Some(t), false) = (at, result.is_empty()) {
        text += &format!(" {DOT} {}", clock::moment(t, g.tz));
    }
    let (font, color) = match kind {
        Outcome::Good => (&p.fonts.tool, p.theme.done),
        Outcome::Bad => (&p.fonts.tool_bold, p.theme.confirm),
        Outcome::None => (&p.fonts.tool, p.theme.muted),
    };
    let tw = p.fonts.width(&text, font).min((r - l) * 0.6);
    p.put(&text, font, &rect(r - tw, top, r + TEXT_SLACK, b), color);
    p.put(label, &p.fonts.line2, &rect(l + WAKE_MARK_W, top, r - tw - ITEM_GAP, b), p.theme.text_2);
}

/// 唤醒框头栏右端的总状态和颜色
fn wake_summary(p: &P, g: &Gauge) -> (String, D2D1_COLOR_F) {
    let next = |s: &Status| format!("{} {}", tr("下次", "next"), clock::moment(s.next, g.tz));
    match &g.meter.waker {
        None => (tr("正在连接…", "Connecting…").into(), p.theme.muted),
        Some(Err(e)) => (e.clone(), p.theme.confirm),
        Some(Ok(s)) if !s.enabled => (tr("已暂停", "Paused").into(), p.theme.muted),
        Some(Ok(s)) if !s.configured => (tr("等待填写 Token", "Token needed").into(), p.theme.confirm),
        Some(Ok(s)) if !s.cron => (tr("定时任务未安装", "Schedule not installed").into(), p.theme.confirm),
        Some(Ok(s)) if s.failing() => (format!("{} {DOT} {}", tr("部分失败", "Partly failing"), next(s)), p.theme.confirm),
        Some(Ok(s)) => (format!("{} {DOT} {}", tr("已启用", "On"), next(s)), p.theme.done),
    }
}

/// 后台服务一段：VPS 唤醒框（配对了 VPS 时）或本机打卡框，再是配置同步占位
fn draw_services(p: &P, g: &Gauge, top: f32, bottom: f32, w: f32, hover: Option<&Hit>) {
    sec_ground(p, top, bottom, w, true);
    sec_head(p, tr("后台服务", "Background services"), tr("唤醒调度与配置同步", "wake-ups and config sync"), top + SEC_PAD_Y, w - SEC_PAD_X);
    let bx = wake_box(g, top, w);
    p.fill(&bx, p.theme.bg);
    p.stroke_round(&bx, 0.0, p.theme.border);
    let (l, r) = (bx.left + CARD_PAD_R, bx.right - CARD_PAD_R);
    let head_b = bx.top + WAKE_HEAD_H;
    p.fill(&rect(bx.left, head_b - HAIRLINE, bx.right, head_b), p.theme.border_soft);
    let (button, word, hit) = wake_button(p, g, &bx);
    mini_button(p, &button, word, false, hover == Some(&hit), 1.0);
    let linked = g.meter.linked();
    let (title, sub) = if linked {
        (tr("VPS 定时唤醒", "VPS wake-ups"), tr("08:00 / 13:01 / 18:02 / 23:03（北京时间）", "08:00 / 13:01 / 18:02 / 23:03 (Beijing)"))
    } else {
        (tr("本机空闲自动打卡", "Local idle ping"), tr("5 小时窗口空闲时发一条最小消息（haiku）", "A tiny haiku message when a 5-hour window is idle"))
    };
    let (summary, color) = if linked {
        wake_summary(p, g)
    } else if g.ping {
        let last = g.meter.last_ping.map(|t| format!(" {DOT} {} {}", tr("上次", "last"), clock::moment(t, g.tz))).unwrap_or_default();
        (format!("{}{last}", tr("已开启", "On")), p.theme.done)
    } else {
        (tr("未启用", "Off").into(), p.theme.muted)
    };
    // 总状态（含下次时刻）先保住标题的宽，其余都给它；副标题放不下时截断
    let sum_r = button.left - ITEM_GAP;
    let sw = p.fonts.width(&summary, &p.fonts.count).min(sum_r - ITEM_GAP - l - p.fonts.width(title, &p.fonts.info_bold)).max(0.0);
    p.put(&summary, &p.fonts.count, &rect(sum_r - sw, bx.top, sum_r + TEXT_SLACK, head_b), color);
    let text_r = sum_r - sw - ITEM_GAP;
    let [t, s] = WAKE_HEAD_LINES;
    p.put(title, &p.fonts.info_bold, &rect(l, bx.top + t.0, text_r, bx.top + t.1), p.theme.text_hi);
    p.put(sub, &p.fonts.tag, &rect(l, bx.top + s.0, text_r, bx.top + s.1), p.theme.faint);
    let mut y = head_b + SEC_GAP / 2.0;
    match (&g.meter.waker, linked) {
        (_, false) => {
            let note = tr("未配对 VPS（数据目录里没有 waker-ssh.json）", "No VPS paired (no waker-ssh.json in the data folder)");
            p.put(note, &p.fonts.tool, &rect(l + WAKE_MARK_W, y, r, y + WAKE_ROW_H), p.theme.muted);
        }
        (Some(Ok(s)), true) => {
            for t in &s.tokens {
                let label = if t.tail.is_empty() { tr("Token 已保存", "Token saved").to_string() } else { format!("Claude …{}", t.tail) };
                wake_row(p, g, &label, &t.result, t.at, (l, r), y);
                y += WAKE_ROW_H;
            }
            if let Some(a) = &s.agy {
                let label = if a.model.is_empty() { tr("反重力", "Antigravity").to_string() } else { format!("{} {DOT} {}", tr("反重力", "Antigravity"), a.model) };
                wake_row(p, g, &label, a.last(), a.at, (l, r), y);
                y += WAKE_ROW_H;
                if a.retired() {
                    let d = rect(l, y + SEC_GAP / 2.0, r, y + SEC_GAP / 2.0 + 3.0 * DIAG_LINE_H);
                    p.fill(&d, p.theme.confirm_bg);
                    p.fill(&rect(d.left, d.top, d.left + DIAG_RAIL, d.bottom), p.theme.confirm);
                    let tl = d.left + DIAG_RAIL + ITEM_GAP;
                    let heading = format!("{}{}", tr("排查结论：服务端已下线模型 ", "Diagnosis: the server retired model "), a.model);
                    p.put(&heading, &p.fonts.tool_bold, &rect(tl, d.top, d.right, d.top + DIAG_LINE_H), p.theme.confirm);
                    let body = tr("VPS 已尝试按 agy models 换用可用的 gemini-*-low，仍未成功。", "The VPS tried the gemini-*-low models agy lists; still failing.");
                    p.put(body, &p.fonts.tool, &rect(tl, d.top + DIAG_LINE_H, d.right, d.top + 2.0 * DIAG_LINE_H), p.theme.text_2);
                    let next = tr("请在「SSH 配置」里重新登录反重力，或更新 VPS 上的 agy。", "Sign in again under SSH setup, or update agy on the VPS.");
                    p.put(next, &p.fonts.tool, &rect(tl, d.top + 2.0 * DIAG_LINE_H, d.right, d.bottom), p.theme.text_2);
                }
            }
            if s.tokens.is_empty() && s.agy.is_none() {
                wake_row(p, g, tr("未存 Token", "No token saved"), "", None, (l, r), y);
            }
        }
        (Some(Err(e)), true) => {
            p.put(e, &p.fonts.tool, &rect(l + WAKE_MARK_W, y, r, y + WAKE_ROW_H), p.theme.confirm);
        }
        (None, true) => {
            p.put(tr("正在查 VPS 上的唤醒状态…", "Checking the VPS…"), &p.fonts.tool, &rect(l + WAKE_MARK_W, y, r, y + WAKE_ROW_H), p.theme.muted);
        }
    }
    // 配置同步：本轮只占位
    let st = bx.bottom + SEC_GAP;
    let sync = rect(SEC_PAD_X, st, w - SEC_PAD_X, st + SYNC_H);
    p.stroke_round(&sync, 0.0, p.theme.border);
    let mid = (sync.top + sync.bottom) / 2.0;
    status_mark(p, (sync.left + CARD_PAD_R + WAKE_DOT / 2.0, mid), Outcome::None, p.theme.done);
    let label = tr("配置同步", "Config sync");
    let lw = p.fonts.width(label, &p.fonts.tool);
    let ll = sync.left + CARD_PAD_R + WAKE_MARK_W;
    p.put(label, &p.fonts.tool, &rect(ll, sync.top, ll + lw, sync.bottom), p.theme.text_2);
    let off = tr("已关闭 · 等待新同步工具接入", "Off · waiting for the new sync tool");
    let ow = p.fonts.width(off, &p.fonts.tool);
    let or = sync.right - CARD_PAD_R;
    p.put(off, &p.fonts.tool, &rect((or - ow).max(ll + lw + ITEM_GAP), sync.top, or + TEXT_SLACK, sync.bottom), p.theme.faint);
}

/// 「用量」页的可点区域（内容坐标）：热力图标题行的控件、格子或柱子、「回到今日」、「+ 添加账号」、其他本机账号的卡片、唤醒框的按钮
fn page_hits(p: &P, g: &Gauge, lay: &Layout, w: f32) -> Vec<(D2D_RECT_F, Hit)> {
    let head = lay.heat + SEC_PAD_Y;
    let mut out: Vec<(D2D_RECT_F, Hit)> = heat_controls(p, heat_ctrl_top(head, w), w).into_iter().map(|(rc, _, hit)| (rc, hit)).collect();
    let grid = grid(w);
    let frame_top = stats_top(head, w) + STAT_H + SEC_GAP;
    let shapes = if g.weekly { columns(&grid, SEC_PAD_X, frame_top, w) } else { cells(&grid, SEC_PAD_X, frame_top) };
    out.extend(shapes.into_iter().map(|(rc, d)| (rc, Hit::Day(d))));
    if let Some(rc) = today_rect(p, g, lay.projects + SEC_PAD_Y, w) {
        out.push((rc, Hit::Today));
    }
    out.push((add_rect(p, lay.accounts, w), Hit::AddAccount));
    for (a, rc) in g.meter.others.iter().zip(card_rects(g, lay.accounts, w).into_iter().skip(2)) {
        if let Some(d) = &a.dir {
            out.push((rc, Hit::Switch(d.clone())));
        }
    }
    let (rc, _, hit) = wake_button(p, g, &wake_box(g, lay.services, w));
    out.push((rc, hit));
    out
}

/// 画「用量」页（见模块说明）：和工作台一样的顶栏（换成这一页的按钮）、底栏、设置弹层，中间整段可滚，顶上是配比细条。
/// 参数和返回同 `view::draw`；这一页没有动效图层要摆的位置
pub(super) fn page(p: &P, scene: &Scene, online: bool, notice: Option<&str>, scroll: f32, cursor: Option<(f32, f32)>, size: (f32, f32)) -> Frame {
    let (w, h) = size;
    let g = &scene.gauge;
    let list = (TOPBAR_H, h - STATUS_H);
    let lay = layout(g, w);
    let content_h = lay.end;
    let scroll = shown_scroll(scroll, content_h, list, p.scale());
    let (top, bottom) = list;
    let hits = if scene.pop == Some(Pop::Settings) {
        popover_hits(w, h)
    } else {
        let mut hits = topbar_hits(p, scene, w);
        status_hits(p, scene, online, notice, bottom, w, &mut hits);
        if let Some((thumb_top, len)) = thumb_span(content_h, scroll, list) {
            hits.push((rect(w - SCROLLBAR_GRAB, thumb_top, w, thumb_top + len), Hit::Scrollbar));
        }
        hits.extend(to_window(page_hits(p, g, &lay, w), scroll, list));
        hits
    };
    let hover = if scene.thumb_held { Some(Hit::Scrollbar) } else { cursor.and_then(|(x, y)| hit_at(&hits, x, y)).cloned() };
    let lit = hover.as_ref();
    unsafe {
        p.dc.Clear(Some(&p.theme.bg));
        p.dc.PushAxisAlignedClip(&rect(0.0, top, w, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
        p.dc.SetTransform(&Matrix3x2::translation(0.0, top - scroll));
    }
    let area = (scroll, scroll + bottom - top);
    // 热力图一段
    if shows(lay.heat, lay.projects, area) {
        sec_ground(p, lay.heat, lay.projects, w, false);
        let head = lay.heat + SEC_PAD_Y;
        let ctrls = heat_controls(p, heat_ctrl_top(head, w), w);
        // 控件折到下一行时标题行整行归标题
        let title_right = match ctrls.last() {
            Some((rc, ..)) if !heat_wrapped(w) => rc.left - ITEM_GAP,
            _ => w - SEC_PAD_X,
        };
        let grid = grid(w);
        let meta = format!("{} {} {DOT} {}", grid.weeks, tr("周", "wk"), tokens::fmt(g.value(grid.first, clock::today())));
        sec_head(p, tr("Token 消耗热力图", "Token heatmap"), &meta, head, title_right);
        draw_heat_controls(p, g, &ctrls, lit);
        let stats_top = stats_top(head, w);
        draw_stats(p, g, &grid, stats_top, w);
        let frame_top = stats_top + STAT_H + SEC_GAP;
        draw_heat(p, g, &grid, frame_top, w, lit);
        draw_focus(p, g, frame_top + heat_frame_h(g.weekly, &grid), w);
    }
    if shows(lay.projects, lay.accounts, area) {
        draw_projects(p, g, lay.projects, lay.accounts, w, lit);
    }
    if shows(lay.accounts, lay.services, area) {
        draw_accounts(p, g, lay.accounts, lay.services, w, lit);
    }
    if shows(lay.services, lay.end, area) {
        draw_services(p, g, lay.services, lay.end.max(bottom - top + scroll), w, lit);
    }
    unsafe {
        p.dc.SetTransform(&Matrix3x2::identity());
    }
    if let Some((thumb_top, len)) = thumb_span(content_h, scroll, list) {
        let (bw, color) = if hover == Some(Hit::Scrollbar) { (SCROLLBAR_HOT_W, p.theme.muted) } else { (SCROLLBAR_W, p.theme.faint) };
        let left = w - SCROLLBAR_MARGIN - bw;
        p.fill_round(&rect(left, thumb_top, left + bw, thumb_top + len), bw / 2.0, color);
    }
    unsafe {
        p.dc.PopAxisAlignedClip();
    }
    topbar(p, scene, w, lit);
    statusbar(p, scene, online, notice, bottom, w, lit);
    if scene.pop == Some(Pop::Settings) {
        popover(p, scene, w, lit);
    }
    p.stroke_round(&rect(0.0, 0.0, w, h), 0.0, p.theme.win_border);
    ratio_strip(p, ratio(g), w);
    p.fonts.forget_unused();
    Frame { hits, content_h, hover, spots: Vec::new(), list }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter::Got;
    use crate::tokens::Days;

    fn meter() -> Meter {
        let (tx, _rx) = std::sync::mpsc::channel();
        let dir = crate::config::temp_path();
        Meter::off(dir.clone(), tx, 0, Days::new(), dir)
    }

    fn gauge(m: &Meter) -> Gauge<'_> {
        Gauge { meter: m, tz: Tz::Local, alert: Alert::At80, cache_read: false, weekly: false, ping: false, mix: Mix::Both, sel: None }
    }

    #[test]
    fn the_heatmap_shows_26_weeks_at_554_and_fewer_square_cells_at_the_narrowest_window() {
        let wide = grid(554.0);
        assert_eq!(wide.weeks, 26);
        assert_eq!(wide.cell, HEAT_CELL_MAX);
        let narrow = grid(420.0);
        assert!(narrow.weeks < 26 && narrow.weeks >= 20, "{}", narrow.weeks);
        assert!(narrow.cell >= HEAT_CELL_MIN);
        // 最后一列是本周，今天之后的日子没有格子
        let today = clock::today();
        assert_eq!(narrow.first + 7 * (narrow.weeks as i32 - 1), monday(today));
        let shown = cells(&narrow, 0.0, 0.0);
        assert_eq!(shown.last().map(|(_, d)| *d), Some(today));
        assert_eq!(shown.len(), 7 * (narrow.weeks - 1) + clock::weekday(today) as usize + 1);
    }

    #[test]
    fn a_selected_day_or_week_drives_the_project_list_and_back_to_today_clears_it() {
        let mut m = meter();
        let today = clock::today();
        let usage = |p: &str, model: &str, n: u64| ((p.to_string(), model.to_string()), [n, 0, 0, 0]);
        m.days = Days::from([(today, [usage("a", "claude-x", 30), usage("b", "agy:gemini", 50)].into()), (today - 1, [usage("c", "claude-x", 5)].into())]);
        let mut g = gauge(&m);
        assert!(g.at_today());
        assert_eq!(project_rows(&g).iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        g.sel = Some(today - 1);
        assert!(!g.at_today());
        assert_eq!(project_rows(&g).iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["c"]);
        // 按周：本周的周一起到今天
        let g = Gauge { weekly: true, sel: None, ..gauge(&m) };
        assert_eq!(g.span(), (monday(today), today));
        // 只看 Claude：反重力的项目不列
        let g = Gauge { mix: Mix::Claude, ..gauge(&m) };
        assert_eq!(project_rows(&g).iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(ratio(&gauge(&m)), Some(412));
        // 今日格的小字是两边的占比；今天还没有用量时不写「C 0% / A 100%」
        assert_eq!(stats(&gauge(&m), &grid(554.0))[0].2, "C 38% / A 62%");
        assert_eq!(stats(&gauge(&meter()), &grid(554.0))[0].2, "—");
    }

    #[test]
    fn the_desk_face_turns_on_the_alert_at_the_threshold_and_for_a_failing_wake() {
        let mut m = meter();
        let q = |p: f64| Fetch::Ok(vec![Window { kind: Kind::Session, pct: p, resets: None }, Window { kind: Kind::Week, pct: 10.0, resets: None }]);
        m.got(Got::Claude(None, q(50.0)), false);
        let calm = face(&gauge(&m));
        assert!(!calm.alert);
        assert_eq!(calm.claude, Mini { five: Some((50, 0)), week: Some(10) });
        m.got(Got::Claude(None, q(85.0)), false);
        assert!(face(&gauge(&m)).alert);
        assert!(!face(&Gauge { alert: Alert::At90, ..gauge(&m) }).alert);
        m.got(Got::Claude(None, q(10.0)), false);
        let run = waker::Run { tail: "x".into(), result: "request_failed".into(), at: None };
        m.got(Got::Waker(Ok(Status { configured: true, enabled: true, next: 1, tokens: vec![run], agy: None, cron: true })), false);
        let f = face(&gauge(&m));
        assert_eq!((f.chip.clone(), f.alert), (Chip::Failing, true));
        // 没配对、开着本机打卡：标是本机打卡
        m.waker = None;
        assert_eq!(face(&Gauge { ping: true, ..gauge(&m) }).chip, Chip::Ping);
    }

    #[test]
    fn sections_stack_in_order_and_grow_with_more_accounts_and_projects() {
        let mut m = meter();
        let lay = layout(&gauge(&m), 554.0);
        assert!(lay.heat < lay.projects && lay.projects < lay.accounts && lay.accounts < lay.services && lay.services < lay.end);
        assert_eq!(section_top(&gauge(&m), 554.0, Section::Accounts), lay.accounts);
        // 今天两个项目有用量：没有记录的那一句换成两行
        let today = clock::today();
        let usage = |p: &str| ((p.to_string(), "claude-x".to_string()), [1, 0, 0, 0]);
        m.days = Days::from([(today, [usage("a"), usage("b")].into())]);
        let more = layout(&gauge(&m), 554.0);
        assert_eq!(more.accounts - lay.accounts, 2.0 * PROJ_ROW_H + PROJ_ROW_GAP - EMPTY_H);
        // 多一个本机账号：多一张小卡片
        m.others.push(Account::new(Some("b".into()), "b@x".into()));
        assert_eq!(layout(&gauge(&m), 554.0).services - more.services, SMALL_CARD_H + CARD_GAP);
    }
    #[test]
    fn on_the_narrowest_window_the_micro_bar_gives_way_until_the_wake_chip_keeps_only_its_dot() {
        use super::super::tests::{render_with, test_fonts};
        let fonts = test_fonts();
        let full = Mini { five: Some((100, 2)), week: Some(100) };
        let face = |chip: Chip| Face { ratio: None, claude: full.clone(), agy: full.clone(), chip, alert: true };
        let chips = [Chip::None, Chip::Next("23:59".into()), Chip::Paused, Chip::Failing, Chip::Unreachable, Chip::Ping];
        for en in [false, true] {
            crate::config::set_lang(Some(en));
            for chip in chips.clone() {
                let f = face(chip.clone());
                let (lay, _) = render_with(&fonts, (300.0, 80.0), true, 1.0, |p| slots(p, &f, 300.0));
                let right = lay.chip.map_or(lay.hint.0.left, |rc| rc.left);
                assert!(lay.left_end <= right - ITEM_GAP, "英文 {en}，{chip:?}：左边排到 {}，右边从 {right} 起", lay.left_end);
            }
            // 「VPS 不可达」最长：300 宽时去掉周额度、唤醒标只留小点；默认 580 宽时什么都不让
            let f = face(Chip::Unreachable);
            let (narrow, _) = render_with(&fonts, (300.0, 80.0), true, 1.0, |p| slots(p, &f, 300.0));
            assert!(!narrow.weeks && narrow.chip.is_some() && !narrow.worded && narrow.hint.1 == "›", "英文 {en}");
            let (wide, _) = render_with(&fonts, (580.0, 80.0), true, 1.0, |p| slots(p, &f, 580.0));
            assert!(wide.weeks && wide.chip.is_some() && wide.worded && wide.hint.1 == hint_word(), "英文 {en}");
        }
        crate::config::set_lang(Some(false));
    }

    #[test]
    fn when_the_wake_chip_keeps_only_its_dot_an_unreachable_vps_still_shows_the_warning_mark() {
        use super::super::tests::{near, over, render_with, rgb, test_fonts};
        let fonts = test_fonts();
        let theme = Theme::new(true);
        let full = Mini { five: Some((100, 2)), week: Some(100) };
        let f = Face { ratio: None, claude: full.clone(), agy: full, chip: Chip::Unreachable, alert: true };
        // 300 宽只留小点：不带字时空心圈和「唤醒暂停」一样，要画成琥珀小菱形才看得出是异常；580 宽带着字，照常是空心圈
        for (w, warned) in [(300.0, true), (580.0, false)] {
            let ((worded, rc), pixels) = render_with(&fonts, (w, TOPBAR_H + METER_H), true, 1.0, |p| {
                let lay = slots(p, &f, w);
                meter_bar(p, &f, &lay, Alert::from_pct(90), w, None);
                (lay.worded, lay.chip.unwrap())
            });
            let center = (rc.left + WAKE_CHIP_PAD_X + WAKE_DOT / 2.0, (rc.top + rc.bottom) / 2.0);
            let lit = near(rgb(&pixels, w, center), over(theme.confirm, 1.0, theme.surface), 40);
            assert_eq!((worded, lit), (!warned, warned), "宽 {w}");
        }
    }

    #[test]
    fn on_a_narrow_usage_page_the_heatmap_controls_drop_below_the_title_and_stay_inside_the_page() {
        use super::super::tests::{render_with, test_fonts};
        let fonts = test_fonts();
        for en in [false, true] {
            crate::config::set_lang(Some(en));
            for w in [300.0, HEAT_ONE_ROW_W - 1.0, HEAT_ONE_ROW_W, 580.0] {
                let ((ctrls, title_w), _) = render_with(&fonts, (w, 80.0), true, 1.0, |p| {
                    let ctrls: Vec<D2D_RECT_F> = heat_controls(p, heat_ctrl_top(0.0, w), w).into_iter().map(|(rc, ..)| rc).collect();
                    (ctrls, p.fonts.width(tr("Token 消耗热力图", "Token heatmap"), &p.fonts.title_bold))
                });
                let at = format!("英文 {en}，宽 {w}");
                let left = ctrls.iter().map(|rc| rc.left).fold(f32::MAX, f32::min);
                assert!(left >= SEC_PAD_X && ctrls.iter().all(|rc| rc.right <= w - SEC_PAD_X + 1e-3), "{at}：控件 {ctrls:?}");
                if w < HEAT_ONE_ROW_W {
                    assert!(ctrls.iter().all(|rc| rc.top >= SEC_HEAD_H), "{at}：控件该在标题下面一行");
                } else {
                    assert!(ctrls.iter().all(|rc| rc.bottom <= SEC_HEAD_H) && SEC_PAD_X + title_w + ITEM_GAP <= left, "{at}：标题和控件该排得下一行");
                }
            }
        }
        crate::config::set_lang(Some(false));
    }

}
