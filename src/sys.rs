//! 只能问系统的事：找到 Orca 的主窗口、把一个窗口切到前台；系统现在是不是深色；接着哪些显示器、各自的工作区；自己占了多少内存；
//! 本地时间；用默认程序打开文件；限时跑一个命令行程序。
//! Orca 没有把自己的窗口切到前台的入口，只能由 Deckline 按 Orca 的进程号找到窗口后来切。

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SUCCESS, FALSE, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT, SYSTEMTIME, TRUE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, w};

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

/// 把一个窗口切到前台，最小化的先还原（不等它还原完：别的程序卡住时不跟着卡）。调用方自己的窗口随之失去激活，
/// 失活的消息会在这个调用里同步送回，所以界面线程只在没有借着界面状态时调用它
pub fn raise(w: HWND) -> bool {
    unsafe {
        if IsIconic(w).as_bool() {
            let _ = ShowWindowAsync(w, SW_RESTORE);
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

/// 屏幕上的一点（像素）在哪块显示器上（不在任何一块上时取最近的）：设备名和工作区
pub fn monitor_at(x: i32, y: i32) -> (String, WorkArea) {
    monitor_info(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
}

/// Unix 毫秒换成本地时间：年、月、日、时、分、秒；换不了时全是 0
pub fn local_time(ms: i64) -> [u16; 6] {
    // FILETIME 从 1601 年起，每 100 纳秒一格
    let ticks = (ms.max(0) as u64 + 11_644_473_600_000) * 10_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return [0; 6];
        }
    }
    [local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond]
}

/// 屏幕上 (`x`, `y`) 所在（或最近的）显示器的缩放比例（1 是 100%）；读不到时按 1
pub fn scale_at(x: i32, y: i32) -> f32 {
    let mut dpi = (0u32, 0u32);
    let mon = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    if unsafe { GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi.0, &mut dpi.1) }.is_ok() && dpi.0 > 0 { dpi.0 as f32 / 96.0 } else { 1.0 }
}

/// 用系统给这种文件关联的默认程序打开 `path`；打不开时返回假
pub fn open(path: &Path) -> bool {
    let file = HSTRING::from(path.as_os_str());
    // 成功时返回值大于 32
    unsafe { ShellExecuteW(None, w!("open"), &file, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL).0 as isize > 32 }
}

/// 一个命令行程序跑完的结果：正常结束（退出码 0）与否、退出码，和两路输出
pub struct Ran {
    pub ok: bool,
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// 程序结束后，等它的输出读完最多再等多久（它留下的子进程还拿着输出管道时不至于一直等）
const PIPE_GRACE: Duration = Duration::from_secs(5);

/// 把 `text` 整个写进文件 `path`：先写到旁边的「文件名.tmp」、落到盘上，再换过去。写到一半断电、崩溃时原来的文件还是完整的
pub fn save_file(path: &Path, text: &str) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::File::create(&tmp).and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))?;
    std::fs::rename(&tmp, path)
}

/// 子进程不开控制台窗口
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 子进程新开一个控制台窗口（要用户在里面操作的：登录、SSH 配置）
pub const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// 跑 `cmd`（不开控制台窗口，两路输出接回来），`input` 写进它的标准输入（没有时标准输入为空），最多等 `timeout`，超时就结束它。
/// 输出里不是 UTF-8 的字节换成替换字符。起不来、超时、结束后标准输出迟迟读不完时返回原因
pub fn run(cmd: &mut Command, input: Option<&str>, timeout: Duration) -> Result<Ran, String> {
    let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    let mut child = cmd.creation_flags(CREATE_NO_WINDOW).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    // 输入另起一个线程写完就关上（它边读边写输出时不至于互相卡住；它不读就退出了，写失败也无妨）
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
        let bytes = text.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    // 两路输出各一个线程读完（免得一路写满了卡住子进程），读到的经通道送回：第一项为真是标准输出
    let (read_tx, read_rx) = mpsc::channel::<(bool, String)>();
    let pipes: [(bool, Option<Box<dyn Read + Send>>); 2] =
        [(true, child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>)), (false, child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>))];
    for (is_out, pipe) in pipes {
        let tx = read_tx.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            let _ = tx.send((is_out, String::from_utf8_lossy(&buf).into_owned()));
        });
    }
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".into());
            }
        }
    };
    let (mut out, mut err) = (None, String::new());
    let until = Instant::now() + PIPE_GRACE;
    for _ in 0..2 {
        match read_rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok((true, s)) => out = Some(s),
            Ok((false, s)) => err = s,
            Err(_) => break,
        }
    }
    let out = out.ok_or("output not read")?;
    Ok(Ran { ok: status.success(), code: status.code(), out, err })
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
        // 一点在哪块上，和一个落在那里的小窗口一样
        for (mon, work) in &all {
            assert_eq!(monitor_at(work.0 + 5, work.1 + 5), (mon.clone(), *work));
        }
    }

    #[test]
    fn local_time_agrees_with_the_unix_clock_up_to_the_time_zone() {
        // 2026-12-01 03:04:05 UTC：各时区（UTC-12 到 UTC+14）的本地日期是 11 月 30 日或 12 月 1 日，偏移是整刻钟
        let [y, mo, d, _, mi, s] = local_time(1_796_094_245_000);
        assert!(y == 2026 && matches!((mo, d), (11, 30) | (12, 1)), "{y}-{mo}-{d}");
        assert_eq!((mi % 15, s), (4, 5));
    }

    #[test]
    fn a_program_runs_to_the_end_with_its_output_or_is_stopped_at_the_time_limit() {
        let done = run(Command::new("cmd").args(["/c", "echo hi&& echo oops 1>&2&& exit 3"]), None, Duration::from_secs(10)).expect("跑得起来");
        assert_eq!((done.ok, done.code, done.out.trim(), done.err.trim()), (false, Some(3), "hi", "oops"));
        let started = Instant::now();
        assert_eq!(run(Command::new("ping").args(["-n", "30", "127.0.0.1"]), None, Duration::from_millis(300)).err().as_deref(), Some("timed out"));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(run(&mut Command::new("no-such-program-deckline"), None, Duration::from_secs(1)).is_err());
        // 交给它的输入从标准输入读到
        let found = run(Command::new("findstr").arg("x"), Some("ax\r\nb\r\n"), Duration::from_secs(10)).expect("跑得起来");
        assert_eq!((found.ok, found.out.trim()), (true, "ax"));
        // 输出里不是 UTF-8 的字节换成替换字符，其余照读
        let dir = crate::config::temp_path();
        let _dir = crate::config::TempDir(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("bytes.txt");
        std::fs::write(&file, b"a\xffb").unwrap();
        let typed = run(Command::new("cmd").arg("/c").arg("type").arg(&file), None, Duration::from_secs(10)).expect("跑得起来");
        assert_eq!(typed.out, "a\u{fffd}b");
    }
}
