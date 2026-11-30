//! 系统窗口的小工具：找到 Orca 的主窗口，把一个窗口切到前台。
//! Orca 没有把自己的窗口切到前台的入口，只能由 Deckline 按 Orca 的进程号找到窗口后来切。

use windows::Win32::Foundation::{FALSE, HWND, LPARAM, TRUE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

/// 找到 Orca 的主窗口
pub fn orca_window(pid: u32) -> Option<HWND> {
    /// 枚举窗口时带着的东西：要找的进程号、找到的窗口
    struct Find(u32, Option<HWND>);
    /// 每个顶层窗口回调一次：属于这个进程、可见（最小化的也算）、没有所有者、有标题的就是主窗口，找到即停
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let f = &mut *(lp.0 as *mut Find);
            let mut p = 0;
            GetWindowThreadProcessId(w, Some(&mut p));
            if p == f.0 && IsWindowVisible(w).as_bool() && GetWindow(w, GW_OWNER).is_err() && GetWindowTextLengthW(w) > 0 {
                f.1 = Some(w);
                return FALSE;
            }
            TRUE
        }
    }
    let mut f = Find(pid, None);
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut Find as isize));
    }
    f.1
}

/// 把一个窗口切到前台，最小化的先还原。调用方自己的窗口随之失去激活，失活的消息会在这个调用里同步送回，
/// 所以界面线程只在没有借着界面状态时调用它
pub fn raise(w: HWND) -> bool {
    unsafe {
        if IsIconic(w).as_bool() {
            let _ = ShowWindow(w, SW_RESTORE);
        }
        SetForegroundWindow(w).as_bool()
    }
}
