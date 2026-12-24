//! 用默认程序打开文件，限时跑一个命令行程序。

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

/// 用系统给这种文件关联的默认程序打开 `path`；打不开时返回假
pub fn open(path: &Path) -> bool {
    let file = HSTRING::from(path.as_os_str());
    // 成功时返回值大于 32
    unsafe { ShellExecuteW(None, w!("open"), &file, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL).0 as isize > 32 }
}

/// 子进程不开控制台窗口
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 跑 `cmd`（不开控制台窗口），`input` 写进它的标准输入（没有时标准输入为空），最多等 `timeout`，超时就结束它。起不来或超时时返回原因
pub fn run(cmd: &mut Command, input: Option<&str>, timeout: Duration) -> Result<(), String> {
    let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    let mut child = cmd.creation_flags(CREATE_NO_WINDOW).stdin(stdin).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    // 输入另起一个线程写完就关上（它边读边写输出时不至于互相卡住；它不读就退出了，写失败也无妨）
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
        let bytes = text.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_runs_to_the_end_or_is_stopped_at_the_time_limit() {
        run(Command::new("cmd").args(["/c", "echo hi&& echo oops 1>&2&& exit 3"]), None, Duration::from_secs(10)).expect("跑得起来");
        let started = Instant::now();
        assert_eq!(run(Command::new("ping").args(["-n", "30", "127.0.0.1"]), None, Duration::from_millis(300)).err().as_deref(), Some("timed out"));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(run(&mut Command::new("no-such-program-deckline"), None, Duration::from_secs(1)).is_err());
        // 交给它的输入从标准输入读到
        run(Command::new("findstr").arg("x"), Some("ax\r\nb\r\n"), Duration::from_secs(10)).expect("跑得起来");
    }
}
