//! 贴合 Orca：锁定时 Deckline 贴在 Orca 主窗口的左边，两窗按可视外框（不算 Windows 给可缩放窗口四周留的透明缩放边）0 缝对齐、上下一样，
//! 一起挪、一起缩放，两窗都完整落在 Orca 那块显示器的工作区里。
//! 这里算两窗该在哪（像素，左、上、右、下），盯着 Orca 的主窗口（只报它那个进程的窗口事件、请它挪、认出它报来的位置是不是自己请的）；
//! 按事件摆两窗、挪 Deckline 自己在 main。

use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::WorkArea;
use crate::dock::Rect;
use crate::sys;

/// Orca 主窗口的窗口事件，投递给 Deckline 的窗口过程（wParam 是事件，lParam 是窗口）
pub const WM_APP_ORCA: u32 = WM_APP + 11;

/// 要的 Orca 窗口事件：到前台，被拖动、缩放的开始和结束，最小化、还原，没了、显示、藏起，挪了、改了大小
const EVENTS: [(u32, u32); 5] = [
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
];

/// 窗口事件投递给哪个窗口，和盯着的 Orca 主窗口（还没找到、没在盯时为 0）：回调里只读这两个
static TO: AtomicIsize = AtomicIsize::new(0);
static WIN: AtomicIsize = AtomicIsize::new(0);

/// 锁定贴合时盯着的 Orca：进程号、只报这个进程的窗口事件钩子，找到了的主窗口；丢掉时摘掉钩子
pub struct Pair {
    pid: u32,
    hooks: Vec<HWINEVENTHOOK>,
    win: Option<HWND>,
    /// Orca 正被拖动、缩放（在它自己的移动循环里）时，开始时它在哪（可视外框）：Deckline 只跟着，不纠正它（见 `trail`）
    pub moving: Option<Rect>,
    /// 解除了 Orca 的最大化，等它还原好了铺满剩下的工作区
    pub fill: bool,
    /// 上次 Deckline 藏到托盘时 Orca 吃进了它的位置：跟着回来时让回去（见 `back`）
    pub covered: bool,
    /// 请 Orca 挪去的地方（可视外框），从早到晚：请它挪不等它挪完，它报来的位置是这里面的就是自己请的。
    /// 第一个可能是它已经报到过的（同一个位置它会报两次）
    sent: Vec<Rect>,
}

impl Pair {
    /// 盯上进程 `pid` 的 Orca：挂上只报它的窗口事件钩子（投递给窗口 `to`），找它的主窗口（还没出来时为空，等它出来，见 `adopt`）
    pub fn new(pid: u32, to: HWND) -> Pair {
        TO.store(to.0 as isize, Relaxed);
        let hooks = EVENTS.iter().map(|&(lo, hi)| unsafe { SetWinEventHook(lo, hi, None, Some(hook), pid, 0, WINEVENT_OUTOFCONTEXT) }).collect();
        let mut p = Pair { pid, hooks, win: None, moving: None, fill: false, covered: false, sent: Vec::new() };
        p.set_win(sys::orca_window(pid));
        p
    }

    /// 盯着的 Orca 进程号
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// 盯着的主窗口
    pub fn win(&self) -> Option<HWND> {
        self.win
    }

    /// 换盯着的主窗口（为空是它没了）：从头来，不再等请它挪的那些
    pub fn set_win(&mut self, win: Option<HWND>) {
        WIN.store(win.map_or(0, |w| w.0 as isize), Relaxed);
        (self.win, self.moving, self.fill, self.covered) = (win, None, false, false);
        self.sent.clear();
    }

    /// 主窗口还没找到时出来（显示、到前台）了一个窗口 `w`：是 Orca 的主窗口就盯上它，返回真
    pub fn adopt(&mut self, w: HWND) -> bool {
        let main = sys::orca_window(self.pid) == Some(w);
        if main {
            self.set_win(Some(w));
        }
        main
    }

    /// Orca 开始（`on`）、结束被拖动、缩放：开始时记下它在哪；用户接手了它，不再等请它挪的那些
    pub fn dragging(&mut self, on: bool) {
        self.moving = if on { self.win.map(sys::visible) } else { None };
        if on {
            self.sent.clear();
        }
    }

    /// Orca 正去往（或已经在）的地方：可视外框
    pub fn heading(&self, orca: HWND) -> Rect {
        self.sent.last().copied().unwrap_or_else(|| sys::visible(orca))
    }

    /// 请 Orca 挪到可视外框 `to`（已经要去那就不再请），不等它挪完：它卡住时这边不跟着卡
    pub fn send(&mut self, orca: HWND, to: Rect) {
        if self.heading(orca) != to {
            sys::put(orca, to, false);
            self.sent.push(to);
        }
    }

    /// Orca 报来它在 `at`：是请它挪去的地方（半路上的、最后一个，或报过的又报一次）就返回真，不用理：Deckline 已经按最后一个摆好；
    /// 不是（用户、系统或它自己挪的）就不再等那些，返回假
    pub fn ours(&mut self, at: Rect) -> bool {
        let Some(i) = self.sent.iter().position(|&r| r == at) else {
            self.sent.clear();
            return false;
        };
        self.sent.drain(..i);
        true
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        for h in &self.hooks {
            unsafe {
                let _ = UnhookWinEvent(*h);
            }
        }
        WIN.store(0, Relaxed);
    }
}

/// 只报 Orca 进程的窗口事件（在界面线程上回调）：只要窗口本身的（不要窗口里的控件、光标），主窗口找到之前只要窗口出来、到前台的
/// （好认出主窗口），找到之后只要主窗口的，投递给窗口过程
unsafe extern "system" fn hook(_: HWINEVENTHOOK, ev: u32, w: HWND, obj: i32, child: i32, _: u32, _: u32) {
    let win = WIN.load(Relaxed);
    let wanted = if win == 0 { ev == EVENT_OBJECT_SHOW || ev == EVENT_SYSTEM_FOREGROUND } else { w.0 as isize == win };
    if obj == 0 && child == 0 && wanted {
        unsafe {
            let _ = PostMessageW(Some(HWND(TO.load(Relaxed) as _)), WM_APP_ORCA, WPARAM(ev as usize), LPARAM(w.0 as isize));
        }
    }
}

/// Deckline 藏到托盘时 Orca 该在哪：左缘挪到 Deckline（可视外框 `deck`）的左缘，吃进它的位置
pub fn cover(orca: Rect, deck: Rect) -> Rect {
    (deck.0, orca.1, orca.2, orca.3)
}

/// 吃进过 Deckline 位置的 Orca（见 `Pair::covered`）在 Deckline 再显示时该在哪：之后没挪（左缘还在 Deckline 的左缘上）就让回 Deckline 的宽；不然不动
pub fn back(orca: Rect, deck: Rect) -> Rect {
    if orca.0 == deck.0 { (deck.2, orca.1, orca.2, orca.3) } else { orca }
}

/// Deckline 贴在 Orca 左边时的可视外框：右缘贴 Orca 可视外框 `orca` 的左缘，上下和它一样，宽 `w`
pub fn beside(orca: Rect, w: i32) -> Rect {
    (orca.0 - w, orca.1, orca.0, orca.3)
}

/// Orca 该在哪（可视外框），好让宽 `w` 的 Deckline 贴在它左边、两窗都完整落在工作区 `work` 里：放得下就不动；
/// 左边不够先往右挪，挪到工作区右缘再收窄；出了上下边挪回来，比工作区高就压矮。
/// 解除最大化后铺满剩下的工作区：`orca` 给整个工作区
pub fn fit(orca: Rect, work: WorkArea, w: i32) -> Rect {
    let width = (orca.2 - orca.0).min(work.2 - work.0 - w);
    let height = (orca.3 - orca.1).min(work.3 - work.1);
    let left = orca.0.clamp(work.0 + w, work.2 - width);
    let top = orca.1.clamp(work.1, work.3 - height);
    (left, top, left + width, top + height)
}

/// Deckline 自己正被拖动、缩放时 Orca 该在哪：左缘跟着 Deckline（可视外框 `deck`）的右缘，上下和它一样；
/// 拖着走时 Orca 宽不变，缩放时 Orca 的右缘不动（拖 Deckline 右缘时 Orca 跟着让出、吃回宽度）
pub fn follow(deck: Rect, orca: Rect, sizing: bool) -> Rect {
    let right = if sizing { orca.2 } else { deck.2 + orca.2 - orca.0 };
    (deck.2, deck.1, right, deck.3)
}

/// Orca 自己正被拖动、缩放（开始时在 `from`，现在在 `orca`，可视外框）时 Deckline（可视外框 `deck`）该在哪：贴着 Orca 左边、上下和它一样。
/// 拖的是 Orca 左缘（左缘动了、右缘没动）就是拖两窗的分界：Deckline 左缘不动、宽跟着变，不窄于 `min`（再往左 Orca 盖在它上面，
/// 松手后 `fit` 让开）；别的（拖着走、拖别的边）Deckline 宽不变
pub fn trail(deck: Rect, from: Rect, orca: Rect, min: i32) -> Rect {
    if orca.0 != from.0 && orca.2 == from.2 { (deck.0, orca.1, orca.0.max(deck.0 + min), orca.3) } else { beside(orca, deck.2 - deck.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: WorkArea = (0, 0, 1920, 1032);

    #[test]
    fn deckline_sits_flush_on_orca_s_left_with_the_same_top_and_height() {
        assert_eq!(beside((422, 0, 1928, 1032), 420), (2, 0, 422, 1032));
        assert_eq!(beside((-1500, 40, -200, 900), 300), (-1800, 40, -1500, 900));
    }

    #[test]
    fn orca_with_room_on_its_left_stays_where_it_is() {
        assert_eq!(fit((600, 100, 1500, 900), WORK, 420), (600, 100, 1500, 900));
        assert_eq!(fit((420, 0, 1920, 1032), WORK, 420), (420, 0, 1920, 1032));
    }

    #[test]
    fn orca_without_room_moves_right_and_narrows_only_at_the_right_edge() {
        // 左边差一截：右挪，宽不变
        assert_eq!(fit((100, 50, 1100, 950), WORK, 420), (420, 50, 1420, 950));
        // 挪到右缘也放不下：收窄
        assert_eq!(fit((0, 0, 1800, 1032), WORK, 420), (420, 0, 1920, 1032));
        // 实测的样子：Orca 右边伸出工作区 8 像素
        assert_eq!(fit((422, 0, 1928, 1032), WORK, 420), (420, 0, 1920, 1032));
    }

    #[test]
    fn orca_outside_the_top_or_bottom_comes_back_and_a_too_tall_one_is_shortened() {
        assert_eq!(fit((600, -30, 1500, 700), WORK, 420), (600, 0, 1500, 730));
        assert_eq!(fit((600, 600, 1500, 1200), WORK, 420), (600, 432, 1500, 1032));
        assert_eq!(fit((600, -10, 1500, 1100), WORK, 420), (600, 0, 1500, 1032));
    }

    #[test]
    fn an_unmaximized_orca_fills_the_rest_of_the_work_area_on_its_own_display() {
        let left: WorkArea = (-1920, 40, 0, 1080);
        assert_eq!(fit(left, left, 420), (-1500, 40, 0, 1080));
        assert_eq!(fit(WORK, WORK, 420), (420, 0, 1920, 1032));
    }

    #[test]
    fn hiding_deckline_lets_orca_take_its_place_and_showing_it_gives_the_place_back() {
        let (orca, deck) = ((920, 0, 1920, 1032), (500, 0, 920, 1032));
        // 藏起：Orca 左缘挪到 Deckline 的左缘
        let grown = cover(orca, deck);
        assert_eq!(grown, (500, 0, 1920, 1032));
        // 再显示：Orca 让回 Deckline 的宽，两窗回到原样
        let again = fit(back(grown, deck), WORK, 420);
        assert_eq!((again, beside(again, 420)), (orca, deck));
        // 藏着时 Orca 挪走了：不让，照常贴到它左边
        assert_eq!(back((700, 0, 1600, 1032), deck), (700, 0, 1600, 1032));
    }

    #[test]
    fn orca_reporting_a_place_it_was_asked_to_go_is_an_echo_and_any_other_place_is_a_real_move() {
        let (a, b, c) = ((0, 0, 1, 1), (0, 0, 2, 2), (0, 0, 3, 3));
        let mut p = Pair { pid: 0, hooks: Vec::new(), win: None, moving: None, fill: false, covered: false, sent: vec![a, b, c] };
        // 半路上的位置：是自己请的，前面的不再等；同一个位置又报一次：还是自己请的
        assert!(p.ours(b) && p.sent == [b, c]);
        assert!(p.ours(b) && p.sent == [b, c]);
        assert!(p.ours(c) && p.sent == [c]);
        // 不是请它去的地方（用户、系统挪的）：不再等自己请的那些
        assert!(!p.ours((5, 5, 9, 9)) && p.sent.is_empty());
        assert!(!p.ours(a));
    }

    #[test]
    fn dragging_deckline_carries_orca_along_and_sizing_it_moves_only_orca_s_left_edge() {
        let orca = (420, 0, 1920, 1032);
        // 拖着走：Orca 宽不变
        assert_eq!(follow((100, 50, 520, 1082), orca, false), (520, 50, 2020, 1082));
        // 拖 Deckline 右缘变宽：Orca 左缘跟着让出，右缘不动
        assert_eq!(follow((0, 0, 500, 1032), orca, true), (500, 0, 1920, 1032));
        // 拖 Deckline 左缘：Orca 不动
        assert_eq!(follow((-80, 0, 420, 1032), orca, true), orca);
        // 拖 Deckline 下缘：Orca 跟着变矮
        assert_eq!(follow((0, 0, 420, 900), orca, true), (420, 0, 1920, 900));
    }

    #[test]
    fn dragging_orca_s_left_edge_moves_the_shared_edge_and_any_other_drag_carries_deckline_at_its_width() {
        let deck = (0, 0, 300, 1032);
        let from = (300, 0, 1920, 1032);
        // Orca 压在 Deckline 上面，两窗的分界常被它的左缘接住：往右拖，Deckline 左缘不动、变宽
        assert_eq!(trail(deck, from, (400, 0, 1920, 1032), 300), (0, 0, 400, 1032));
        // 往左拖过 Deckline 的最窄：Deckline 停在最窄，Orca 盖在它上面，松手后再让开（见 `fit`）
        assert_eq!(trail((0, 0, 400, 1032), from, (250, 0, 1920, 1032), 300), (0, 0, 300, 1032));
        // 拖 Orca 左上角：分界和上缘一起动
        assert_eq!(trail(deck, from, (350, 40, 1920, 1032), 300), (0, 40, 350, 1032));
        // 拖着 Orca 走、拖它右缘或下缘：Deckline 宽不变，贴着它
        assert_eq!(trail(deck, from, (500, 20, 2120, 1052), 300), (200, 20, 500, 1052));
        assert_eq!(trail(deck, from, (300, 0, 1700, 1032), 300), deck);
        assert_eq!(trail(deck, from, (300, 0, 1920, 900), 300), (0, 0, 300, 900));
    }
}
