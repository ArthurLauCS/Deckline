//! 每个工作台窗口持有独立的中文版 app-server。标准输入只写 JSON 行，模型增量不走终端转义序列。
use crate::json::{Json,quote};
use std::{
    env, io::{BufRead,BufReader,Write}, os::windows::process::CommandExt, path::PathBuf,
    process::{ChildStdin,Command,Stdio}, sync::mpsc::{self,Receiver,Sender}, thread, time::Duration,
};

#[derive(Debug,PartialEq)]
pub enum Event {
    Ready(String),
    Running,
    Text(String),
    Activity(String),
    Done,
    Stopped,
    Failed(String),
    Closed(String),
}

enum Input {
    Prompt(String),
    Stop,
    Quit,
    Line(String),
    Eof,
}

pub struct Client {
    input: Sender<Input>,
    pub events: Receiver<Event>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Client {
    pub fn start() -> Self {
        let (input,inbox) = mpsc::channel();
        let (tx,events) = mpsc::channel();
        let pipe = input.clone();
        let worker = thread::spawn(move || {
            if let Err(e) = run(pipe,inbox,&tx) { let _ = tx.send(Event::Closed(e)); }
        });
        Self { input,events,worker: Some(worker) }
    }

    pub fn send(&self, text: String) -> bool { self.input.send(Input::Prompt(text)).is_ok() }
    pub fn stop(&self) { let _ = self.input.send(Input::Stop); }

    // 主窗口关掉后才等待自己启动的服务退出，不阻塞绘制。
    pub fn shutdown(mut self) {
        let _ = self.input.send(Input::Quit);
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

impl Drop for Client {
    fn drop(&mut self) { let _ = self.input.send(Input::Quit); }
}

pub fn workspace() -> Result<PathBuf,String> {
    // 从开发目录双击 exe 时，资源管理器传来的当前目录不一定是项目根目录。
    if let Ok(exe) = env::current_exe() {
        for dir in exe.ancestors().skip(1) {
            if dir.join("src/bin/deckline-workbench/main.rs").is_file() && dir.join("Cargo.toml").is_file() { return Ok(dir.to_owned()) }
        }
    }
    env::current_dir().map_err(|e| format!("无法确定工作目录 · {e}"))
}

fn run(pipe: Sender<Input>, inbox: Receiver<Input>, events: &Sender<Event>) -> Result<(),String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let launcher = env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join("codex-zh.cmd"))
        .find(|p| p.is_file()).ok_or("找不到 codex-zh.cmd，请检查中文版 CLI 是否在 PATH 中")?;
    let cwd = workspace()?;
    let mut child = Command::new(&launcher).args(["app-server","--stdio"]).current_dir(&cwd)
        .env_remove("CODEX_THREAD_ID").env_remove("CODEX_SESSION_ID").env_remove("CODEX_TOOL_CALL_ID")
        .creation_flags(0x08000000).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|e| format!("无法启动中文版 Codex · {e}"))?;
    let stdout = child.stdout.take().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if pipe.send(Input::Line(line)).is_err() { return }
        }
        let _ = pipe.send(Input::Eof);
    });
    let result = session(&mut stdin,&inbox,events,&cwd.to_string_lossy());
    drop(stdin);
    // 先让 stdio 服务通过 EOF 正常退出。超时只回收本次启动的子进程。
    for _ in 0..40 {
        if child.try_wait().ok().flatten().is_some() { return result }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn write(out: &mut ChildStdin, line: &str) -> Result<(),String> {
    writeln!(out,"{line}").and_then(|_|out.flush()).map_err(|e| format!("无法写入 Codex · {e}"))
}

fn request(out: &mut ChildStdin, id: usize, method: &str, params: &str) -> Result<(),String> {
    write(out,&format!(r#"{{"id":{id},"method":"{method}","params":{params}}}"#))
}

fn field<'a>(j: &'a Json,k: &str) -> &'a str { j.get(k).str().unwrap_or("") }

#[derive(Default)]
struct Turn {
    id: String,
    item: String,
    shown: String,
    any: bool,
}

impl Turn {
    // 部分版本只在完成时给整段消息，已经显示过的前缀不能再输出一次。
    fn text(&mut self, item: &str, text: &str, full: bool) -> Option<Event> {
        if self.item != item {
            self.shown.clear();
            self.item = item.into();
        }
        let chunk = if full { text.strip_prefix(&self.shown)? } else { text };
        if chunk.is_empty() { return None }
        let separate = self.any && self.shown.is_empty();
        self.shown.push_str(chunk);
        self.any = true;
        Some(Event::Text(if separate { format!("\n\n{chunk}") } else { chunk.into() }))
    }

    fn notification(&mut self, name: &str, p: &Json) -> Option<Event> {
        if self.id.is_empty() { return None }
        let id = if name=="turn/completed" { field(p.get("turn"),"id") } else { field(p,"turnId") };
        if id!=self.id { return None }
        let item = p.get("item");
        match name {
            "item/agentMessage/delta" => self.text(field(p,"itemId"),field(p,"delta"),false),
            "item/completed" if field(item,"type")=="agentMessage" => self.text(field(item,"id"),field(item,"text"),true),
            "item/started" => {
                let status = match field(item,"type") {
                    "commandExecution" => "执行命令",
                    "mcpToolCall" | "dynamicToolCall" => "调用工具",
                    "webSearch" => "查询资料",
                    "agentMessage" => "正在回复",
                    _ => return None,
                };
                Some(Event::Activity(status.into()))
            }
            "error" if p.get("willRetry").bool() => Some(Event::Activity("连接中断，Codex 正在重试".into())),
            "turn/completed" => {
                self.id.clear();
                let turn = p.get("turn");
                Some(match field(turn,"status") {
                    "completed" => Event::Done,
                    "interrupted" => Event::Stopped,
                    _ => Event::Failed(field(turn.get("error"),"message").into()),
                })
            }
            _ => None,
        }
    }
}

fn session(out: &mut ChildStdin, inbox: &Receiver<Input>, events: &Sender<Event>, cwd: &str) -> Result<(),String> {
    let emit = |event| { let _ = events.send(event); };
    request(out,1,"initialize",r#"{"clientInfo":{"name":"deckline_workbench","title":"Deckline Workbench","version":"0.3.0"},"capabilities":{"experimentalApi":false}}"#)?;
    let mut thread_id = String::new();
    let mut turn = Turn::default();
    let mut prompt = None;
    let mut seq = 2;
    let mut starting = None;
    let mut interrupt = None;
    let mut stopping = false;
    while let Ok(input) = inbox.recv() {
        match input {
            Input::Quit => break,
            Input::Eof => return Err("Codex 服务已退出，请重新连接".into()),
            Input::Prompt(text) => {
                if prompt.is_some() || starting.is_some() || !turn.id.is_empty() { continue }
                prompt = Some(text);
            }
            Input::Stop if prompt.is_some() => {
                prompt = None;
                emit(Event::Stopped);
            }
            Input::Stop => stopping = starting.is_some() || !turn.id.is_empty(),
            Input::Line(line) => {
                let Some(j) = Json::parse(&line) else { continue };
                let method = field(&j,"method");
                let p = j.get("params");
                let id = j.get("id");
                if !method.is_empty() {
                    if !matches!(id,Json::Null) {
                        // 只读试用不代替用户批准操作，也不伪造用户答复。
                        let tag = match id {
                            Json::Str(s) => quote(s),
                            Json::Num(_) => id.u64().to_string(),
                            _ => continue,
                        };
                        write(out,&format!(r#"{{"id":{tag},"error":{{"code":-32601,"message":"Unsupported request in read-only preview"}}}}"#))?;
                        emit(Event::Activity("只读会话暂不支持这项请求".into()));
                    } else if !thread_id.is_empty() && field(p,"threadId")==thread_id {
                        if method=="turn/started" && starting.is_some() && turn.id.is_empty() {
                            turn.id = field(p.get("turn"),"id").into();
                        }
                        if let Some(event) = turn.notification(method,p) {
                            if turn.id.is_empty() { starting = None; stopping = false; interrupt = None; }
                            emit(event);
                        }
                    }
                } else if let Some(n) = id.num().map(|n|n as usize) {
                    let err = field(j.get("error"),"message");
                    let result = j.get("result");
                    if !matches!(j.get("error"),Json::Null) {
                        if n<=2 { return Err(format!("Codex 初始化失败 · {err}")) }
                        if Some(n)==starting {
                            starting = None;
                            turn = Turn::default();
                            stopping = false;
                            emit(Event::Failed(err.into()));
                        } else if Some(n)==interrupt {
                            interrupt = None;
                            stopping = false;
                            emit(Event::Activity(format!("停止失败 · {err}")));
                        }
                    } else if n==1 {
                        write(out,r#"{"method":"initialized"}"#)?;
                        request(out,2,"thread/start",&format!(r#"{{"ephemeral":true,"sandbox":"read-only","approvalPolicy":"never","cwd":{}}}"#,quote(cwd)))?;
                    } else if n==2 {
                        if field(result.get("sandbox"),"type")!="readOnly" || !result.get("thread").get("ephemeral").bool() {
                            return Err("服务没有确认只读临时会话，已断开".into())
                        }
                        thread_id = field(result.get("thread"),"id").into();
                        if thread_id.is_empty() { return Err("服务未返回会话编号".into()) }
                        emit(Event::Ready(field(result,"model").into()));
                    } else if starting==Some(n) {
                        starting = None;
                        turn.id = field(result.get("turn"),"id").into();
                        if turn.id.is_empty() { return Err("服务未返回本轮编号".into()) }
                        emit(Event::Running);
                    }
                }
            }
        }
        if !thread_id.is_empty() && let Some(text) = prompt.take() {
            turn = Turn::default();
            seq += 1;
            starting = Some(seq);
            request(out,seq,"turn/start",&format!(r#"{{"threadId":{},"input":[{{"type":"text","text":{},"text_elements":[]}}]}}"#,quote(&thread_id),quote(&text)))?;
        }
        if stopping && !turn.id.is_empty() && interrupt.is_none() {
            seq += 1;
            interrupt = Some(seq);
            request(out,seq,"turn/interrupt",&format!(r#"{{"threadId":{},"turnId":{}}}"#,quote(&thread_id),quote(&turn.id)))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_other_turns_and_merges_only_missing_suffixes() {
        let mut t = Turn { id:"t".into(), ..Default::default() };
        let p = Json::parse(r#"{"turnId":"other","itemId":"a","delta":"ignore"}"#).unwrap();
        assert_eq!(t.notification("item/agentMessage/delta",&p),None);
        assert_eq!(t.text("1","中文",false),Some(Event::Text("中文".into())));
        assert_eq!(t.text("1","中文完成",true),Some(Event::Text("完成".into())));
        assert_eq!(t.text("1","中文完成",true),None);
        assert_eq!(t.text("2","下一段",false),Some(Event::Text("\n\n下一段".into())));
    }

    #[test]
    #[ignore = "显式设置 DECKLINE_LIVE_CODEX 才会使用本机账号做临时只读对话"]
    fn live_codex() {
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let c = Client::start();
        for (i,prompt) in [
            "只做对话连通性验证，不要使用工具。记住本会话的验证词是青松七号，仅回复这个验证词。",
            "不要使用工具。仅回复我上一条指定的验证词。",
            "不要使用工具。按行列举一到一百的中文数字。",
        ].into_iter().enumerate() {
            assert!(c.send(prompt.into()));
            let mut output = String::new();
            let mut chunks = 0;
            loop {
                let event = c.events.recv_timeout(Duration::from_secs(100)).unwrap();
                match event {
                    Event::Text(text) => { chunks+=1; output.push_str(&text); }
                    Event::Running if i==2 => c.stop(),
                    Event::Ready(model) => eprintln!("model={model}"),
                    Event::Done => { assert!(i<2 && output.contains("青松七号")); break }
                    Event::Stopped => { assert_eq!(i,2); break }
                    Event::Failed(err) | Event::Closed(err) => panic!("{err}"),
                    _ => {}
                }
            }
            eprintln!("turn={} chunks={chunks} bytes={}",i+1,output.len());
        }
        c.shutdown();
    }
}
