//! `deckline` 命令的管道服务：命令行小程序连上来写一行请求（写法见 `link`），这里把它交给界面线程判断和执行，
//! 等界面线程交回回复，写回一行再断开。每个连接一个线程（休眠、删除要等 Orca，别的命令不用排队），只收本机的连接；
//! 管道名带当前用户名。默认的管道权限只让本用户（和管理员、系统）写入，别的用户最多以只读连上来，发不了命令；
//! 读请求、写回复都有时限（重叠读写），连上来不说话的连接到时就断开，不会一直占着线程。

use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{HSTRING, PCWSTR};

use crate::config::tr;
use crate::link;
use crate::sync::{self, Msg};

/// 等界面线程回复最多多久：休眠、删除要等 Orca 回复（每次最多等两分钟；关了删除安全保护时一条删除要等两次：查工作区、删除）
const REPLY_TIMEOUT: Duration = Duration::from_secs(300);
/// 连上来以后多久之内要把请求写完；回复写出去以后多久之内要被读走
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// 一行请求最长多少字节，超出的不读
const MAX_REQUEST: usize = 64 * 1024;
/// 建不了管道时隔多久再试
const RETRY: Duration = Duration::from_secs(5);

/// 启动管道服务线程：等连接，每来一个交给新线程去接，自己接着等下一个；请求经 `tx` 交给界面线程（并叫醒窗口 `hwnd`）
pub fn spawn(tx: Sender<Msg>, hwnd: usize) {
    std::thread::spawn(move || {
        let name = HSTRING::from(link::pipe_name());
        loop {
            let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
            let pipe = unsafe { CreateNamedPipeW(&name, PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED, mode, PIPE_UNLIMITED_INSTANCES, 4096, 4096, 0, None) };
            if pipe.is_invalid() {
                std::thread::sleep(RETRY);
                continue;
            }
            if connect(pipe) {
                // 句柄交给接这个连接的线程，只有它用
                let (tx, raw) = (tx.clone(), pipe.0 as usize);
                std::thread::spawn(move || serve(HANDLE(raw as _), &tx, hwnd));
            } else {
                unsafe {
                    let _ = CloseHandle(pipe);
                }
            }
        }
    });
}

/// 等一个客户连上管道 `pipe`（一直等）；连上了返回真
fn connect(pipe: HANDLE) -> bool {
    let Some(mut io) = Io::new() else { return false };
    match unsafe { ConnectNamedPipe(pipe, Some(&raw mut io.ov)) } {
        // 客户在这之前就连上了：这时事件不会被置位，不能去等它
        Ok(()) => true,
        Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => true,
        started => io.finish(pipe, started, None).is_some(),
    }
}

/// 接一个连接：限时读一行请求，交给界面线程，限时写回回复，断开。请求没读全（到时没写完、断开了）的不交给界面线程
fn serve(pipe: HANDLE, tx: &Sender<Msg>, hwnd: usize) {
    if let Some(mut io) = Io::new() {
        let deadline = Instant::now() + IO_TIMEOUT;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        while !buf.contains(&b'\n') && buf.len() < MAX_REQUEST {
            let started = unsafe { ReadFile(pipe, Some(&mut chunk), None, Some(&raw mut io.ov)) };
            match io.finish(pipe, started, Some(deadline)) {
                Some(n) if n > 0 => buf.extend_from_slice(&chunk[..n as usize]),
                _ => break,
            }
        }
        if let Some(end) = buf.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&buf[..end]).trim_end_matches('\r').to_string();
            let (reply_tx, reply_rx) = mpsc::channel();
            let reply = if sync::deliver(tx, Msg::Cli(line, reply_tx), hwnd) {
                reply_rx.recv_timeout(REPLY_TIMEOUT).unwrap_or_else(|_| link::reply(false, tr("Deckline 没有及时回复", "Deckline did not answer in time")))
            } else {
                link::reply(false, tr("Deckline 正在退出", "Deckline is closing"))
            };
            let out = format!("{reply}\n");
            let started = unsafe { WriteFile(pipe, Some(out.as_bytes()), None, Some(&raw mut io.ov)) };
            // 写进去了才等它被读走再断开（断开会丢掉没读的）
            if io.finish(pipe, started, Some(Instant::now() + IO_TIMEOUT)).is_some() {
                unsafe {
                    let _ = FlushFileBuffers(pipe);
                }
            }
        }
    }
    unsafe {
        let _ = DisconnectNamedPipe(pipe);
        let _ = CloseHandle(pipe);
    }
}

/// 一次重叠读写用的结构和它的事件（手动复位）；用完关掉事件
struct Io {
    ov: OVERLAPPED,
}

impl Io {
    fn new() -> Option<Io> {
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        Some(Io { ov: OVERLAPPED { hEvent: event, ..Default::default() } })
    }

    /// 等发起的这次读写（`started` 是发起它的结果）结束：最多等到 `deadline`（为空时一直等），到时没完就取消，
    /// 取消也要等它真的结束（`ov` 这时才能再用、才能放手）。返回读写了多少字节；失败、到时为空
    fn finish(&mut self, pipe: HANDLE, started: windows::core::Result<()>, deadline: Option<Instant>) -> Option<u32> {
        if let Err(e) = started
            && e.code() != ERROR_IO_PENDING.to_hresult()
        {
            return None;
        }
        let ms = deadline.map_or(INFINITE, |d| u32::try_from(d.saturating_duration_since(Instant::now()).as_millis()).unwrap_or(INFINITE - 1));
        let done = unsafe { WaitForSingleObject(self.ov.hEvent, ms) } == WAIT_OBJECT_0;
        if !done {
            unsafe {
                let _ = CancelIoEx(pipe, Some(&raw const self.ov));
            }
        }
        let mut n = 0;
        let ok = unsafe { GetOverlappedResult(pipe, &raw const self.ov, &mut n, true) }.is_ok();
        (done && ok).then_some(n)
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.ov.hEvent);
        }
    }
}
