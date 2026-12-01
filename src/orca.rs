//! 和 Orca 通信的唯一地方：从 Orca 的运行时文件找到本机命名管道，发一行 JSON 请求，读回这次请求的那一行回复。
//! 协议与 Orca 自带的命令行相同：一次请求一条连接，回复按行读，跳过保活帧和别的请求的帧，核对运行时编号。
//! 这里不解读业务字段，只区分成功、拒绝和断开。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::*;
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::Threading::CreateEventW;
use windows::core::PCWSTR;

use crate::json::{Json, quote};

/// Deckline 调用的 Orca 入口。前三个读工作树、项目和分组
pub const WORKTREE_PS: &str = "worktree.ps";
pub const REPO_LIST: &str = "repo.list";
pub const PROJECT_GROUP_LIST: &str = "projectGroup.list";
/// 后三个只让 Orca 的界面换一处显示：切到某个终端标签（同时切到它的工作树）、打开工作树、由面板标识取终端句柄
pub const TERMINAL_FOCUS: &str = "terminal.focus";
pub const WORKTREE_ACTIVATE: &str = "worktree.activate";
pub const TERMINAL_RESOLVE_PANE: &str = "terminal.resolvePane";
/// 这两个只由用户在通用对话栏里发起：往终端发一句话，启动代理（新开终端或新建工作树）
pub const TERMINAL_SEND: &str = "terminal.send";
pub const AGENT_LAUNCH: &str = "agent.launch";
/// 托管用的：休眠工作树、删除工作树（只在回收站到期或关了删除安全保护时）、读工作区状态、查分支是否已合并（后两个只读）
pub const WORKTREE_SLEEP: &str = "worktree.sleep";
pub const WORKTREE_RM: &str = "worktree.rm";
pub const GIT_STATUS: &str = "git.status";
pub const CLEANUP_SCAN: &str = "workspaceCleanup.scan";
/// 这两个自动取名用：读工作树的卡片标题和命名方式（只读）、改卡片标题
pub const WORKTREE_SHOW: &str = "worktree.show";
pub const WORKTREE_SET: &str = "worktree.set";

/// 一次调用平常最多等多久：连上、写出请求、读回回复合计
const TIMEOUT: Duration = Duration::from_secs(2);
/// 每次从管道读多少字节；一份完整的工作树回复约 50 KB
const CHUNK: usize = 64 * 1024;

/// 请求编号的计数器：进程内递增，每次请求都不同
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// 一次调用为什么没拿到结果
#[derive(Debug, PartialEq)]
pub enum Fail {
    /// 连不上、超过 2 秒、对方换了一次运行、令牌失效或回复读不懂：都当作 Orca 不在，下次重新找运行时
    Gone,
    /// Orca 收到了请求但拒绝执行，带它的错误码
    Refused(String),
}

/// 向 Orca 发一次请求的接口。正式运行时是 `Runtime`，测试里换成按脚本回答的假对象
pub trait Call {
    /// 调一个入口：`params` 是参数的 JSON 文本，返回 Orca 回复里的结果
    fn call(&mut self, method: &str, params: &str) -> Result<Json, Fail>;
    /// Orca 的进程号：跳转成功后界面靠它找到 Orca 的主窗口
    fn pid(&self) -> u32;
}

/// 某个入口最近一次调用的记录，只给 `--dump` 看：回复字节数、往返耗时、其中读懂 JSON 的耗时
pub struct Trace {
    pub method: String,
    pub bytes: usize,
    pub total: Duration,
    pub parse: Duration,
}

/// Orca 这一次运行的连接信息，来自它的运行时文件。
/// 令牌只在 `call` 里读，不打印也不写盘，所以这个类型不派生 Debug
pub struct Runtime {
    pipe: String,
    token: String,
    id: String,
    pid: u32,
    /// 一次调用最多等多久
    timeout: Duration,
    pub traces: Vec<Trace>,
}

/// 从 Orca 的运行时文件里读出本机管道的地址和令牌
pub fn locate() -> Option<Runtime> {
    let file = PathBuf::from(std::env::var_os("APPDATA")?).join("orca").join("orca-runtime.json");
    let meta = Json::parse(&std::fs::read_to_string(file).ok()?)?;
    let pipe = meta.get("transports").arr().iter().find(|t| t.get("kind").str() == Some("named-pipe"))?;
    Some(Runtime {
        pipe: pipe.get("endpoint").str()?.to_string(),
        token: meta.get("authToken").str()?.to_string(),
        id: meta.get("runtimeId").str()?.to_string(),
        pid: meta.get("pid").u64() as u32,
        timeout: TIMEOUT,
        traces: Vec::new(),
    })
}

/// 用完自动关闭的系统句柄
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// 离截止时刻还剩多少毫秒
fn left_ms(deadline: Instant) -> u32 {
    deadline.saturating_duration_since(Instant::now()).as_millis() as u32
}

/// 连上 Orca 的命名管道。管道的实例都被占用时等一个空出来，但不超过截止时刻
fn connect(pipe: &str, deadline: Instant) -> Result<Owned, Fail> {
    let name: Vec<u16> = pipe.encode_utf16().chain([0]).collect();
    // 重叠方式打开，读写才能限时；只允许对方识别身份，不允许它冒用本进程的身份
    let open = || unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )
    };
    let handle = match open() {
        Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
            // 等待时长传 0 表示「用服务端的默认值」，所以至少传 1
            let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), left_ms(deadline).max(1)) };
            open()
        }
        other => other,
    };
    handle.map(Owned).map_err(|_| Fail::Gone)
}

/// 等一次重叠读写做完，返回读写的字节数；到截止时刻还没做完就取消它，算断开
fn settle(pipe: &Owned, ov: &mut OVERLAPPED, started: windows::core::Result<()>, deadline: Instant) -> Result<u32, Fail> {
    if let Err(e) = started
        && e.code() != ERROR_IO_PENDING.to_hresult()
    {
        return Err(Fail::Gone);
    }
    let mut n = 0u32;
    unsafe {
        if GetOverlappedResultEx(pipe.0, ov, &mut n, left_ms(deadline), false).is_ok() {
            return Ok(n);
        }
        // 超时或出错：取消后还要等系统真正放手，之后缓冲区才能释放
        let _ = CancelIoEx(pipe.0, Some(ov));
        let _ = GetOverlappedResult(pipe.0, ov, &mut n, true);
    }
    Err(Fail::Gone)
}

impl Runtime {
    /// 同一个连接，但每次调用最多等 `timeout`：给要等 Orca 好一阵的活（启动代理、建工作树）用
    pub fn patient(self, timeout: Duration) -> Runtime {
        Runtime { timeout, ..self }
    }

    /// 记下某个入口这一次调用的字节数和耗时，每个入口只留最近一次
    fn trace(&mut self, t: Trace) {
        match self.traces.iter_mut().find(|old| old.method == t.method) {
            Some(old) => *old = t,
            None => self.traces.push(t),
        }
    }
}

impl Call for Runtime {
    /// 向 Orca 发一次请求并等回复；连不上、超时或对方换了一次运行都算断开
    fn call(&mut self, method: &str, params: &str) -> Result<Json, Fail> {
        let started = Instant::now();
        let deadline = started + self.timeout;
        let id = format!("deckline-{}", NEXT_ID.fetch_add(1, Relaxed));
        let request = format!("{{\"id\":{},\"authToken\":{},\"method\":{},\"params\":{}}}\n", quote(&id), quote(&self.token), quote(method), params);

        let pipe = connect(&self.pipe, deadline)?;
        let event = unsafe { CreateEventW(None, true, false, None) }.map(Owned).map_err(|_| Fail::Gone)?;
        let mut ov = OVERLAPPED { hEvent: event.0, ..Default::default() };
        let sent = unsafe { WriteFile(pipe.0, Some(request.as_bytes()), None, Some(&mut ov)) };
        if settle(&pipe, &mut ov, sent, deadline)? as usize != request.len() {
            return Err(Fail::Gone);
        }

        // 按行读：一行可能分几次到，也可能一次到好几行
        let mut buf = vec![0u8; CHUNK];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            let got = unsafe { ReadFile(pipe.0, Some(&mut buf), None, Some(&mut ov)) };
            let n = settle(&pipe, &mut ov, got, deadline)? as usize;
            if n == 0 {
                return Err(Fail::Gone);
            }
            pending.extend_from_slice(&buf[..n]);
            while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                let Ok(text) = std::str::from_utf8(&line) else { return Err(Fail::Gone) };
                let parse_started = Instant::now();
                if let Some(result) = reply(text, &id, &self.id) {
                    let parse = parse_started.elapsed();
                    self.trace(Trace { method: method.to_string(), bytes: line.len(), total: started.elapsed(), parse });
                    return result;
                }
            }
        }
    }

    fn pid(&self) -> u32 {
        self.pid
    }
}

/// 读懂 Orca 回的一行：保活帧跳过，核对请求编号和运行时编号，区分成功与失败
fn reply(line: &str, id: &str, runtime: &str) -> Option<Result<Json, Fail>> {
    if line.trim().is_empty() {
        return None;
    }
    let Some(Json::Obj(mut frame)) = Json::parse(line) else { return Some(Err(Fail::Gone)) };
    let null = Json::Null;
    let field = |k: &str| frame.get(k).unwrap_or(&null);
    if field("_keepalive").bool() || field("id").str() != Some(id) {
        return None;
    }
    // 运行时编号不同：Orca 重启过，这条连接用的是旧的运行时信息
    if field("_meta").get("runtimeId").str().is_some_and(|r| r != runtime) {
        return Some(Err(Fail::Gone));
    }
    if !field("ok").bool() {
        let error = field("error");
        let code = error.get("code").str().unwrap_or("");
        // 令牌失效也算断开：重读运行时文件才能拿到新令牌
        if code == "unauthorized" {
            return Some(Err(Fail::Gone));
        }
        // 通用的运行时错误：原因写在说明里（如删除工作树时「有未提交的改动」）
        let why = error.get("message").str().filter(|m| code == "runtime_error" && !m.is_empty()).unwrap_or(code);
        return Some(Err(Fail::Refused(why.to_string())));
    }
    // 把结果整块拿走，不复制
    Some(Ok(frame.remove("result").unwrap_or(Json::Null)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Storage::FileSystem::{PIPE_ACCESS_DUPLEX, ReadFile, WriteFile};
    use windows::Win32::System::Pipes::*;
    use windows::core::HSTRING;

    #[test]
    fn reply_skips_keepalive_frame() {
        assert_eq!(reply(r#"{"_keepalive":true}"#, "7", "rt-1"), None);
    }

    #[test]
    fn reply_skips_frame_of_another_request() {
        assert_eq!(reply(r#"{"id":"6","ok":true,"result":{"x":1},"_meta":{"runtimeId":"rt-1"}}"#, "7", "rt-1"), None);
    }

    #[test]
    fn reply_runtime_mismatch_is_gone() {
        assert_eq!(reply(r#"{"id":"7","ok":true,"result":{"x":1},"_meta":{"runtimeId":"rt-2"}}"#, "7", "rt-1"), Some(Err(Fail::Gone)));
    }

    #[test]
    fn reply_success_returns_result() {
        let r = reply(r#"{"id":"7","ok":true,"result":{"x":1},"_meta":{"runtimeId":"rt-1"}}"#, "7", "rt-1");
        assert_eq!(r, Some(Ok(Json::parse(r#"{"x":1}"#).unwrap())));
        // 不带运行时编号的帧照收（和 Orca 命令行一致）
        let r = reply(r#"{"id":"7","ok":true,"result":[]}"#, "7", "rt-1");
        assert_eq!(r, Some(Ok(Json::Arr(vec![]))));
    }

    #[test]
    fn reply_refusal_carries_code() {
        let r = reply(r#"{"id":"7","ok":false,"error":{"code":"selector_not_found","message":"x"},"_meta":{"runtimeId":"rt-1"}}"#, "7", "rt-1");
        assert_eq!(r, Some(Err(Fail::Refused("selector_not_found".into()))));
        // 通用的运行时错误带的是说明
        let line = r#"{"id":"7","ok":false,"error":{"code":"runtime_error","message":"Worktree has uncommitted or untracked changes."},"_meta":{"runtimeId":"rt-1"}}"#;
        assert_eq!(reply(line, "7", "rt-1"), Some(Err(Fail::Refused("Worktree has uncommitted or untracked changes.".into()))));
        // 令牌失效算断开：要重读运行时文件拿新令牌
        let r = reply(r#"{"id":"7","ok":false,"error":{"code":"unauthorized"}}"#, "7", "rt-1");
        assert_eq!(r, Some(Err(Fail::Gone)));
    }

    #[test]
    fn reply_unreadable_line_is_gone() {
        assert_eq!(reply("{not json", "7", "rt-1"), Some(Err(Fail::Gone)));
        assert_eq!(reply("42", "7", "rt-1"), Some(Err(Fail::Gone)));
        // 空行跳过
        assert_eq!(reply("  ", "7", "rt-1"), None);
    }

    /// 在测试里开一个管道服务端：建好一个实例后返回，线程里收下一行请求，
    /// 按 `answer` 给出的分段逐段写回；`answer` 返回空时收下请求不回，3 秒后才关
    fn serve(name: &str, answer: fn(&Json) -> Vec<String>) -> std::thread::JoinHandle<()> {
        let h = unsafe { CreateNamedPipeW(&HSTRING::from(name), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT, 1, 65536, 65536, 0, None) };
        assert!(!h.is_invalid());
        let raw = h.0 as usize;
        std::thread::spawn(move || unsafe {
            let h = HANDLE(raw as _);
            let _ = ConnectNamedPipe(h, None);
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.contains(&b'\n') {
                let mut n = 0;
                ReadFile(h, Some(&mut buf), Some(&mut n), None).unwrap();
                req.extend_from_slice(&buf[..n as usize]);
            }
            let req = Json::parse(std::str::from_utf8(&req).unwrap().trim()).unwrap();
            let parts = answer(&req);
            if parts.is_empty() {
                std::thread::sleep(Duration::from_secs(3));
            }
            for p in parts {
                let mut n = 0;
                WriteFile(h, Some(p.as_bytes()), Some(&mut n), None).unwrap();
                std::thread::sleep(Duration::from_millis(30));
            }
            std::thread::sleep(Duration::from_millis(200));
            let _ = CloseHandle(h);
        })
    }

    #[test]
    fn call_reads_its_frame_and_gives_up_after_two_seconds() {
        let name = format!(r"\\.\pipe\deckline-test-{}", std::process::id());
        let rt = || Runtime { pipe: name.clone(), token: "fake-token".into(), id: "rt-1".into(), pid: 0, timeout: TIMEOUT, traces: Vec::new() };

        // 服务端先回保活帧和别的请求的帧，再把这次的帧拆成两段写回
        let server = serve(&name, |req| {
            assert_eq!(req.get("authToken").str(), Some("fake-token"));
            assert_eq!(req.get("method").str(), Some(WORKTREE_PS));
            assert_eq!(req.get("params").get("a").num(), Some(1.0));
            let id = req.get("id").str().unwrap().to_string();
            vec![
                "{\"_keepalive\":true}\n".into(),
                "{\"id\":\"other\",\"ok\":true,\"result\":1}\n".into(),
                format!("{{\"id\":\"{id}\",\"ok\":true,\"result\":{{\"name\":\"demo-"),
                "app\"},\"_meta\":{\"runtimeId\":\"rt-1\"}}\n".into(),
            ]
        });
        let mut first = rt();
        assert_eq!(first.call(WORKTREE_PS, r#"{"a":1}"#), Ok(Json::parse(r#"{"name":"demo-app"}"#).unwrap()));
        assert_eq!(first.traces.len(), 1);
        assert_eq!(first.traces[0].method, WORKTREE_PS);
        server.join().unwrap();

        // 服务端收下请求不回：2 秒后放弃，算断开
        let server = serve(&name, |_| Vec::new());
        let t = Instant::now();
        assert_eq!(rt().call(WORKTREE_PS, "{}"), Err(Fail::Gone));
        let waited = t.elapsed();
        assert!(waited >= Duration::from_millis(1900) && waited < Duration::from_millis(2800), "{waited:?}");
        server.join().unwrap();

        // 没有服务端：立即算断开
        let t = Instant::now();
        assert_eq!(rt().call(WORKTREE_PS, "{}"), Err(Fail::Gone));
        assert!(t.elapsed() < Duration::from_millis(500));
    }
}
