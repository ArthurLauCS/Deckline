//! 吸顶：按住顶栏把窗口拖到显示器工作区上缘松手，窗口贴到那块显示器的顶边、向上平滑收起，只在顶边留一条细触发条；
//! 鼠标在触发条上停一会儿窗口滑出，离开窗口一会儿收回；向下拖离顶边解除吸顶。吸顶时窗口置顶，状态记进设置，重开照旧吸顶收起。
//! 这里只算：松手时该吸顶、解除还是不变（`on_drop`），吸顶时窗口在哪、多高，滑到哪时内容上移多少，动画走到哪。不碰窗口。
//!
//! 窗口始终在它那块显示器里：收起、滑出时窗口不往屏幕外挪（上方另有显示器时不会露到那块上，也不会被系统当成换了显示器去换缩放比例），
//! 而是保持展开时的高、把整个画面往上移（交给系统合成器，不重画），滑到头再把窗口缩成触发条那么高。

use std::time::{Duration, Instant};

use crate::board::ease;
use crate::config::{DockPlace, WorkArea};

/// 触发条高（DIP）
pub const STRIP: f32 = 5.0;
/// 松手时鼠标离工作区上缘不到这么多（DIP）算拖到了上缘；吸顶着拖动后窗口上沿离顶边不到这么多，算没有向下拖离
pub const SNAP: f32 = 3.0;
/// 鼠标在触发条上停多久滑出（毫秒，交给系统的计时器）、离开窗口多久收回
pub const HOVER_MS: u32 = 150;
pub const LEAVE: Duration = Duration::from_millis(300);
/// 滑出、收起各走多久（秒）
pub const OPEN_SECS: f32 = 0.2;
pub const CLOSE_SECS: f32 = 0.24;

/// 一段滑动：开始的时刻、起点和终点（展开的程度，0 收起、1 全展开）、走多久
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slide {
    start: Instant,
    from: f32,
    to: f32,
    secs: f32,
}

/// 吸顶着的窗口
#[derive(Clone, Debug, PartialEq)]
pub struct Dock {
    /// 贴在哪块显示器上：设备名和工作区
    mon: String,
    work: WorkArea,
    /// 窗口的左边、宽、展开时的高，触发条的高（像素），和算这些时的缩放比例
    x: i32,
    pub w: i32,
    pub h: i32,
    pub strip: i32,
    scale: f32,
    /// 展开到哪（0 收起、1 全展开）
    open: f32,
    /// 在滑；停着时为空
    slide: Option<Slide>,
}

/// 松手时怎么办
#[derive(Clone, Debug, PartialEq)]
pub enum Landing {
    /// 吸顶到这块显示器（设备名、工作区）的顶边：左边、宽、展开时的高（像素）
    Dock { mon: String, work: WorkArea, x: i32, w: i32, h: i32 },
    /// 解除吸顶，窗口留在放下的地方
    Undock,
    /// 什么都不变
    Nothing,
}

/// 窗口矩形：左、上、右、下（像素）
pub type Rect = (i32, i32, i32, i32);

/// 窗口的位置和大小：左、上、宽、高（像素）
pub type Bounds = (i32, i32, i32, i32);

/// 拖动窗口松手时该怎么办。`docked` 是拖之前吸顶着，`moved` 是窗口真的动过（只点了一下顶栏也会进系统的移动循环），
/// `cursor` 是松手时鼠标的位置、`cursor_mon` 是它所在显示器的设备名和工作区，`win` 是放下后的窗口矩形、`win_mon` 是它所在的显示器，
/// `edge` 是上缘的宽容（像素）。
/// - 鼠标在显示器工作区上缘（顶部任务栏上也算）：吸顶到鼠标那块显示器，左边对齐放下的位置（不出工作区），宽、高不超过工作区；
/// - 吸顶着、横着拖（窗口上沿还在顶边）：吸顶到窗口那块显示器的新位置；向下拖离顶边：解除；
/// - 别的：不变
pub fn on_drop(docked: bool, moved: bool, cursor: (i32, i32), cursor_mon: (&str, WorkArea), win: Rect, win_mon: (&str, WorkArea), edge: i32) -> Landing {
    let at = |(mon, work): (&str, WorkArea)| {
        let w = (win.2 - win.0).min(work.2 - work.0);
        let h = (win.3 - win.1).min(work.3 - work.1);
        Landing::Dock { mon: mon.to_string(), work, x: win.0.clamp(work.0, work.2 - w), w, h }
    };
    if !moved {
        Landing::Nothing
    } else if cursor.1 <= cursor_mon.1.1 + edge {
        at(cursor_mon)
    } else if docked && win.1 <= win_mon.1.1 + edge {
        at(win_mon)
    } else if docked {
        Landing::Undock
    } else {
        Landing::Nothing
    }
}

impl Dock {
    /// 刚吸顶：在 `mon` 这块显示器（工作区 `work`）上、左边 `x`、宽 `w`、展开时高 `h`（像素），缩放比例 `scale`，这时还是全展开的
    pub fn new(mon: String, work: WorkArea, (x, w, h): (i32, i32, i32), scale: f32) -> Dock {
        Dock { mon, work, x, w, h, strip: strip_px(scale), scale, open: 1.0, slide: None }
    }

    /// 记进设置的样子：显示器和窗口在它工作区里的左边、宽、高的比例
    pub fn place(&self) -> DockPlace {
        let (ww, wh) = ((self.work.2 - self.work.0) as f32, (self.work.3 - self.work.1) as f32);
        DockPlace { mon: self.mon.clone(), frac: [(self.x - self.work.0) as f32 / ww, self.w as f32 / ww, self.h as f32 / wh] }
    }

    /// 从设置里读回、收起着的吸顶：那块显示器还在才有。`monitors` 是现有各显示器的设备名和工作区，`min` 是窗口的最小宽、高（像素），
    /// `scale` 是缩放比例
    pub fn restore(p: &DockPlace, monitors: &[(String, WorkArea)], min: (i32, i32), scale: f32) -> Option<Dock> {
        let (mon, work) = monitors.iter().find(|(mon, _)| *mon == p.mon)?;
        let (ww, wh) = (work.2 - work.0, work.3 - work.1);
        let w = ((p.frac[1] * ww as f32).round() as i32).clamp(min.0.min(ww), ww);
        let h = ((p.frac[2] * wh as f32).round() as i32).clamp(min.1.min(wh), wh);
        let x = (work.0 + (p.frac[0] * ww as f32).round() as i32).clamp(work.0, work.2 - w);
        Some(Dock { open: 0.0, ..Dock::new(mon.clone(), *work, (x, w, h), scale) })
    }

    /// 展开时窗口的矩形：左、上、宽、高（像素）
    pub fn full_rect(&self) -> Bounds {
        (self.x, self.work.1, self.w, self.h)
    }

    /// 收起后窗口的矩形：只有触发条那么高
    pub fn strip_rect(&self) -> Bounds {
        (self.x, self.work.1, self.w, self.strip)
    }

    /// 收起了、没在滑：窗口只有触发条，画触发条
    pub fn collapsed(&self) -> bool {
        self.open == 0.0 && self.slide.is_none()
    }

    /// 全展开了、没在滑：和普通窗口一样能点
    pub fn expanded(&self) -> bool {
        self.open == 1.0 && self.slide.is_none()
    }

    /// 在滑
    pub fn sliding(&self) -> bool {
        self.slide.is_some()
    }

    /// 在往哪滑：真是滑出，假是收起；没在滑时为空
    pub fn heading_open(&self) -> Option<bool> {
        self.slide.map(|s| s.to > s.from)
    }

    /// 从现在的程度开始滑向 `open`（1 滑出、0 收起）；已经在那、或正往那滑时不变
    pub fn go(&mut self, open: bool, now: Instant) {
        let to = if open { 1.0 } else { 0.0 };
        if self.slide.map_or(self.open, |s| s.to) == to {
            return;
        }
        let secs = if open { OPEN_SECS } else { CLOSE_SECS };
        // 半路掉头时按剩下的路程算时长，速度和走完全程一样
        let secs = secs * (to - self.open).abs().max(0.05);
        self.slide = Some(Slide { start: now, from: self.open, to, secs });
    }

    /// 这一段滑动改从 `now` 起算（还没走过一步时用：滑出前画第一帧花的时间不算进去）
    pub fn restart(&mut self, now: Instant) {
        if let Some(s) = &mut self.slide {
            s.start = now;
        }
    }

    /// 滑一步到 `now`：返回还在不在滑（滑到头那一步返回假）
    pub fn step(&mut self, now: Instant) -> bool {
        let Some(s) = self.slide else { return false };
        let t = now.saturating_duration_since(s.start).as_secs_f32() / s.secs;
        self.open = s.from + (s.to - s.from) * ease(t);
        if t >= 1.0 {
            self.open = s.to;
            self.slide = None;
        }
        self.slide.is_some()
    }

    /// 画面此刻要往上移多少（像素，向上为负）：全展开时不移，收起时移到只剩最下面触发条那么高露在窗口顶上
    pub fn shift(&self) -> f32 {
        -((self.h - self.strip) as f32) * (1.0 - self.open)
    }

    /// 显示器变了（接上、拔下，分辨率、缩放比例、任务栏变了）：按在工作区里的比例重新贴到那块显示器的顶边，那块显示器没了就贴到 `here`
    /// （窗口现在所在的那块）上。`monitors` 是现有各显示器，`min` 是窗口的最小宽、高（像素），`scale` 是现在的缩放比例。展开到哪不变
    pub fn refit(&mut self, monitors: &[(String, WorkArea)], here: (&str, WorkArea), min: (i32, i32), scale: f32) {
        let mut p = self.place();
        let (mon, work) = monitors.iter().find(|(mon, _)| *mon == p.mon).map_or((here.0, here.1), |(mon, work)| (mon.as_str(), *work));
        p.mon = mon.to_string();
        if let Some(new) = Dock::restore(&p, &[(p.mon.clone(), work)], min, scale) {
            *self = Dock { open: self.open, slide: self.slide, ..new };
        }
    }

    /// 被拖着换到了缩放比例是 `to` 的显示器上：宽、高和触发条一起按比例换（和系统给的窗口矩形一致），不出工作区；松手时再按放下的地方重新吸顶
    pub fn rescale(&mut self, to: f32) {
        let k = to / self.scale;
        self.scale = to;
        self.w = ((self.w as f32 * k).round() as i32).min(self.work.2 - self.work.0);
        self.h = ((self.h as f32 * k).round() as i32).min(self.work.3 - self.work.1);
        self.strip = strip_px(to);
        self.x = self.x.clamp(self.work.0, self.work.2 - self.w);
    }
}

/// 触发条在缩放比例 `scale` 下有几个像素（至少 4 个，好让鼠标停得住）
pub fn strip_px(scale: f32) -> i32 {
    ((STRIP * scale).round() as i32).max(4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const WORK: WorkArea = (0, 0, 1920, 1032);
    const LEFT: WorkArea = (-1920, 40, 0, 1080);

    #[test]
    fn a_dock_refits_to_its_monitor_when_the_displays_change_and_moves_to_the_window_s_monitor_when_its_own_is_gone() {
        let main = ("\\\\.\\DISPLAY1".to_string(), WORK);
        let left = ("\\\\.\\DISPLAY2".to_string(), LEFT);
        let mut d = Dock::new(main.0.clone(), WORK, (960, 576, 1032), 1.0);
        d.go(false, Instant::now());
        // 分辨率变了（工作区变成 2560x1392）：照比例贴回原来那块的顶边，展开到哪不变，触发条按新比例
        let big: WorkArea = (0, 0, 2560, 1392);
        d.refit(&[(main.0.clone(), big), left.clone()], (&left.0, LEFT), (420, 300), 1.5);
        assert_eq!((d.full_rect(), d.strip), ((1280, 0, 768, 1392), 8));
        assert_eq!(d.heading_open(), Some(false));
        // 那块显示器拔掉了：贴到窗口现在所在的那块上，比例不变
        d.refit(std::slice::from_ref(&left), (&left.0, LEFT), (420, 300), 1.0);
        assert_eq!(d.place().mon, left.0);
        assert_eq!(d.full_rect(), (-1920 + 960, 40, 576, 1040));
    }

    #[test]
    fn letting_go_with_the_cursor_on_the_top_edge_docks_where_the_window_was_dropped_and_inside_the_display() {
        let main = ("\\\\.\\DISPLAY1", WORK);
        // 鼠标在上缘：吸顶，左边对齐放下的位置
        assert_eq!(on_drop(false, true, (800, 1), main, (700, -20, 1280, 1012), main, 3), Landing::Dock { mon: main.0.into(), work: WORK, x: 700, w: 580, h: 1032 });
        // 放下时窗口伸出了工作区右边：挪回来
        assert_eq!(on_drop(false, true, (1900, 0), main, (1700, 0, 2280, 600), main, 3), Landing::Dock { mon: main.0.into(), work: WORK, x: 1340, w: 580, h: 600 });
        // 顶部有任务栏：鼠标在任务栏上也算上缘
        let left = ("\\\\.\\DISPLAY5", LEFT);
        assert!(matches!(on_drop(false, true, (-900, 12), left, (-1000, 30, -420, 700), left, 3), Landing::Dock { x: -1000, .. }));
        // 窗口本来就贴着顶（默认是全屏高），横着拖、鼠标在顶栏中间松手：不吸顶
        assert_eq!(on_drop(false, true, (900, 20), main, (600, 0, 1180, 1032), main, 3), Landing::Nothing);
        // 只点了一下顶栏：不变
        assert_eq!(on_drop(false, false, (900, 0), main, (600, 0, 1180, 1032), main, 3), Landing::Nothing);
    }

    #[test]
    fn a_docked_window_dragged_along_the_top_stays_docked_and_dragged_down_comes_off() {
        let main = ("\\\\.\\DISPLAY1", WORK);
        let left = ("\\\\.\\DISPLAY5", LEFT);
        // 横着拖到另一块显示器上，窗口上沿还在那块的顶边：吸顶到那块
        assert_eq!(on_drop(true, true, (-1500, 60), left, (-1600, 40, -1020, 1072), left, 3), Landing::Dock { mon: left.0.into(), work: LEFT, x: -1600, w: 580, h: 1032 });
        // 向下拖离顶边：解除
        assert_eq!(on_drop(true, true, (900, 300), main, (600, 280, 1180, 1032), main, 3), Landing::Undock);
        // 只点了一下：还吸着
        assert_eq!(on_drop(true, false, (900, 20), main, (600, 0, 1180, 1032), main, 3), Landing::Nothing);
    }

    #[test]
    fn sliding_moves_the_picture_up_until_only_the_strip_shows_and_back_and_can_turn_around_midway() {
        let t0 = Instant::now();
        let mut d = Dock::new("m".into(), WORK, (100, 580, 1000), 1.0);
        assert!(d.expanded() && d.shift() == 0.0 && d.full_rect() == (100, 0, 580, 1000) && d.strip_rect() == (100, 0, 580, 5));
        d.go(false, t0);
        assert_eq!(d.heading_open(), Some(false));
        assert!(d.step(t0 + Duration::from_millis(100)) && d.sliding());
        let mid = d.shift();
        assert!(mid < 0.0 && mid > -995.0, "{mid}");
        // 掉头滑出：从半路开始，用不了全程的时长
        d.go(true, t0 + Duration::from_millis(100));
        assert!(!d.step(t0 + Duration::from_millis(100) + Duration::from_secs_f32(OPEN_SECS)));
        assert!(d.expanded());
        // 收到头：只剩触发条露着
        d.go(false, t0);
        assert!(!d.step(t0 + Duration::from_secs(1)));
        assert!(d.collapsed() && d.shift() == -995.0);
        // 已经收起时再收起不变
        d.go(false, t0);
        assert!(!d.sliding());
    }

    #[test]
    fn the_dock_is_remembered_as_fractions_of_its_display_and_comes_back_collapsed_while_that_display_is_there() {
        let d = Dock::new("\\\\.\\DISPLAY5".into(), LEFT, (-1440, 580, 1040), 1.0);
        let p = d.place();
        let monitors = vec![("\\\\.\\DISPLAY1".to_string(), WORK), ("\\\\.\\DISPLAY5".to_string(), LEFT)];
        let back = Dock::restore(&p, &monitors, (420, 200), 1.0).expect("那块显示器还在");
        assert_eq!((back.x, back.w, back.h, back.strip), (-1440, 580, 1040, 5));
        assert!(back.collapsed());
        assert_eq!(Dock::restore(&p, &monitors[..1], (420, 200), 1.0), None, "那块显示器不在了");
        // 那块显示器变小了：不超出工作区，也不小于最小尺寸
        let small = vec![("\\\\.\\DISPLAY5".to_string(), (-1280, 0, 0, 700))];
        let back = Dock::restore(&p, &small, (420, 200), 1.0).unwrap();
        assert!(back.x >= -1280 && back.x + back.w <= 0 && back.w >= 420 && back.h <= 700, "{back:?}");
    }

    #[test]
    fn the_strip_is_at_least_four_pixels_and_follows_the_scale() {
        assert_eq!((strip_px(1.0), strip_px(1.5), strip_px(2.0), strip_px(0.5)), (5, 8, 10, 4));
        let mut d = Dock::new("m".into(), WORK, (100, 580, 1000), 1.0);
        d.rescale(1.5);
        assert_eq!((d.w, d.h, d.strip), (870, 1032, 8), "高不超过工作区");
    }
}
