//! 只能问系统的事：找到 Orca 的主窗口、把一个窗口切到前台；系统现在是不是深色；接着哪些显示器、各自的工作区；自己占了多少内存。
//! Orca 没有把自己的窗口切到前台的入口，只能由 Deckline 按 Orca 的进程号找到窗口后来切。

use windows::Win32::Foundation::{ERROR_SUCCESS, FALSE, HANDLE, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

use crate::config::WorkArea;

/// 这个进程的内存计数：PROCESS_MEMORY_COUNTERS_EX2 的布局（`windows` 里这个结构所在的特性没有开，这里自己声明）
#[repr(C)]
#[derive(Default)]
pub struct Memory {
    cb: u32,
    page_faults: u32,
    peak_working_set: usize,
    working_set: usize,
    peak_paged_pool: usize,
    paged_pool: usize,
    peak_nonpaged_pool: usize,
    nonpaged_pool: usize,
    pagefile: usize,
    peak_pagefile: usize,
    /// 已提交的私有内存（任务管理器的「提交大小」）
    pub private: usize,
    /// 私有工作集：只有自己用、正在物理内存里的那部分（任务管理器「内存」一栏的数）
    pub private_working_set: usize,
    shared_commit: u64,
}

/// 读这个进程的内存计数；读不到时都是 0
pub fn memory() -> Memory {
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: HANDLE, counters: *mut Memory, cb: u32) -> BOOL;
    }
    let mut m = Memory { cb: size_of::<Memory>() as u32, ..Default::default() };
    if unsafe { K32GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut m, m.cb) }.as_bool() { m } else { Memory::default() }
}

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

/// 系统现在是不是深色模式：看个性化设置里「应用」用不用浅色，读不到时按深色
pub fn system_dark() -> bool {
    let (mut light, mut size) = (0u32, 4u32);
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut light as *mut u32 as _),
            Some(&mut size),
        )
    };
    !(read == ERROR_SUCCESS && light == 1)
}

/// 一块显示器的设备名（如 `\\.\DISPLAY1`）和工作区
fn monitor_info(h: HMONITOR) -> (String, WorkArea) {
    let mut mi = MONITORINFOEXW { monitorInfo: MONITORINFO { cbSize: size_of::<MONITORINFOEXW>() as u32, ..Default::default() }, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(h, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO);
    }
    let w = mi.monitorInfo.rcWork;
    (String::from_utf16_lossy(&mi.szDevice).trim_end_matches('\0').into(), (w.left, w.top, w.right, w.bottom))
}

/// 现在接着哪些显示器，各自能放窗口的区域：设备名（如 `\\.\DISPLAY1`）和工作区
pub fn monitors() -> Vec<(String, WorkArea)> {
    /// 每块显示器回调一次，收进列表
    unsafe extern "system" fn add(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        unsafe { (*(lp.0 as *mut Vec<HMONITOR>)).push(h) };
        TRUE
    }
    let mut all = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut all as *mut Vec<HMONITOR> as isize));
    }
    all.into_iter().map(monitor_info).collect()
}

/// 窗口现在在哪块显示器上：窗口矩形 `r` 所在（离它最近）的那块显示器的设备名和工作区
pub fn monitor_of(r: &RECT) -> (String, WorkArea) {
    monitor_info(unsafe { MonitorFromRect(r, MONITOR_DEFAULTTONEAREST) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_dark_is_the_opposite_of_the_apps_light_setting_and_dark_when_it_is_missing() {
        // 用系统自带的 reg 命令另读一遍同一个设置来对照：值为 1 是浅色，为 0 或没有这一项都按深色
        let out = std::process::Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme"]).output().expect("运行 reg 失败");
        let light = out.status.success() && String::from_utf8_lossy(&out.stdout).split_whitespace().last() == Some("0x1");
        assert_eq!(system_dark(), !light);
    }

    #[test]
    fn each_display_has_a_name_and_a_work_area_and_a_window_belongs_to_the_display_it_is_on() {
        let all = monitors();
        assert!(!all.is_empty(), "至少接着一块显示器");
        for (mon, work) in &all {
            assert!(mon.starts_with(r"\\.\"), "设备名 {mon}");
            assert!(work.2 > work.0 && work.3 > work.1, "工作区 {work:?}");
            // 整个落在这块工作区里的窗口属于它
            let r = RECT { left: work.0 + 10, top: work.1 + 10, right: work.0 + 110, bottom: work.1 + 110 };
            assert_eq!(monitor_of(&r), (mon.clone(), *work));
        }
        // 主显示器的工作区在其中
        let mut wa = RECT::default();
        unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut RECT as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).unwrap();
        }
        assert!(all.iter().any(|(_, work)| *work == (wa.left, wa.top, wa.right, wa.bottom)));
        // 离所有显示器都很远的窗口算最近的那块
        let far = RECT { left: -100_000, top: -100_000, right: -99_000, bottom: -99_000 };
        assert!(all.contains(&monitor_of(&far)));
    }
}
