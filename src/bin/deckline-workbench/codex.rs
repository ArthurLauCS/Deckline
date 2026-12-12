//! 每个工作台窗口持有独立的中文版 app-server。标准输入只写 JSON 行，模型增量不走终端转义序列。
use crate::{history::History, json::{Json,quote}};
use crate::history::operation::{Operation,Stream};
use std::{collections::HashMap,sync::Arc};
mod requests;
pub mod usage;
use usage::{Limits,Model,Settings,Usage};
pub use requests::{Plan,Reply,Request,RequestKind};
use std::{
    env, io::{BufRead,BufReader,Write}, os::windows::process::CommandExt, path::PathBuf,
    process::{ChildStdin,Command,Stdio}, sync::mpsc::{self,Receiver,Sender}, thread, time::Duration,
};

#[derive(Debug,Clone,PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub updated: u64,
    path: PathBuf,
    model: String,
    effort: String,
}

pub enum Event {
    Ready { model: String, effort:String, id: String },
    Models(Vec<Model>),
    Defaults(Settings),
    Limits(Option<Limits>),
    Rolling(Limits),
    Inspected,
    Settings(Settings),
    Rerouted(String),
    Usage(Usage),
    Duration(u64),
    Listed(Vec<Entry>),
    Restored { model: String, id: String, history: Box<History> },
    NotLoaded(String),
    Running,
    Text(String),
    Tool(Operation),
    Request(Arc<Request>,Box<History>),
    Resolved(Arc<Request>),
    Plan(Plan),
    Activity(String),
    Done,
    Stopped,
    Failed(String),
    Closed(String),
}

pub struct Prompt {
    pub text:String,
    pub images:Vec<Arc<str>>,
}

impl From<&str> for Prompt {
    fn from(text:&str) -> Self { Self { text:text.into(),images:Vec::new() } }
}

impl Prompt {
    // 图片已在读取线程转成数据 URL。直接写管道，避免为整条请求多次分配大字符串。
    fn write_turn(&self,out:&mut impl Write,id:usize,thread:&str,options:&str) -> std::io::Result<()> {
        let mut out=std::io::BufWriter::new(out);
        write!(out,r#"{{"id":{id},"method":"turn/start","params":{{"threadId":{}{options},"input":["#,quote(thread))?;
        let mut separator="";
        if !self.text.is_empty() {
            write!(out,r#"{{"type":"text","text":{},"text_elements":[]}}"#,quote(&self.text))?;
            separator=",";
        }
        for url in &self.images {
            write!(out,r#"{separator}{{"type":"image","url":"#)?;
            if url.bytes().any(|c|c<32 || c==b'"' || c==b'\\') {
                out.write_all(quote(url).as_bytes())?;
            } else {
                write!(out,r#""{url}""#)?;
            }
            out.write_all(b"}")?;
            separator=",";
        }
        out.write_all(b"]}}\n")?;
        out.flush()
    }
}

enum Input {
    Prompt(Prompt,bool,bool,Option<Settings>),
    Inspect,
    Reply(Arc<Request>,Reply),
    List,
    Resume(String),
    New,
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
        Self::launch(None)
    }

    fn launch(directory: Option<PathBuf>) -> Self {
        let (input,inbox) = mpsc::channel();
        let (tx,events) = mpsc::channel();
        let pipe = input.clone();
        let worker = thread::spawn(move || {
            if let Err(e) = run(pipe,inbox,&tx,directory) { let _ = tx.send(Event::Closed(e)); }
        });
        Self { input,events,worker: Some(worker) }
    }

    pub fn send(&self, text: Prompt, temporary: bool, review: bool, settings:Option<Settings>) -> bool {
        self.input.send(Input::Prompt(text,temporary,review,settings)).is_ok()
    }
    pub fn inspect(&self) -> bool { self.input.send(Input::Inspect).is_ok() }
    pub fn reply(&self, request: Arc<Request>, reply: Reply) -> bool { self.input.send(Input::Reply(request,reply)).is_ok() }
    pub fn list(&self) -> bool { self.input.send(Input::List).is_ok() }
    pub fn resume(&self, id: String) -> bool { self.input.send(Input::Resume(id)).is_ok() }
    pub fn new_thread(&self) { let _ = self.input.send(Input::New); }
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

fn run(pipe: Sender<Input>, inbox: Receiver<Input>, events: &Sender<Event>, directory: Option<PathBuf>) -> Result<(),String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let launcher = env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join("codex-zh.cmd"))
        .find(|p| p.is_file()).ok_or("找不到 codex-zh.cmd，请检查中文版 CLI 是否在 PATH 中")?;
    let cwd = match directory { Some(path)=>path, None=>workspace()? };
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

fn ours(t: &Json, cwd: &str) -> bool {
    let path = |p: &str| p.trim_start_matches(r"\\?\").replace('/',"\\");
    field(t,"originator")=="deckline_workbench" && t.get("ephemeral")==&Json::Bool(false)
        && path(field(t,"cwd")).eq_ignore_ascii_case(&path(cwd)) && !field(t,"id").is_empty()
}

fn entry(t: &Json, cwd: &str) -> Option<Entry> {
    if !ours(t,cwd) { return None }
    let name = field(t,"name").trim();
    let name = if name.is_empty() { field(t,"preview").trim() } else { name };
    let title = if name.is_empty() { "未命名会话".into() } else { name.lines().next()?.chars().take(100).collect() };
    Some(Entry { id:field(t,"id").into(), title, updated:t.get("updatedAt").u64(),
        path:PathBuf::from(field(t,"path")),model:field(t,"model").into(),effort:field(t,"reasoningEffort").into() })
}

fn release(out: &mut ChildStdin, seq: &mut usize, id: &str) -> Result<(),String> {
    if id.is_empty() { return Ok(()) }
    *seq += 1;
    request(out,*seq,"thread/unsubscribe",&format!(r#"{{"threadId":{}}}"#,quote(id)))
}

#[derive(Default)]
struct Turn {
    requests: HashMap<String,Arc<Request>>,
    submitted: HashMap<String,Arc<Request>>,
    patches: HashMap<String,Json>,
    tools: HashMap<String,Stream>,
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
        if name=="serverRequest/resolved" { return self.resolved(p) }
        let id = if name=="turn/completed" { field(p.get("turn"),"id") } else { field(p,"turnId") };
        if id!=self.id { return None }
        let item = p.get("item");
        match name {
            "thread/tokenUsage/updated" => Usage::parse(p.get("tokenUsage")).map(Event::Usage),
            "model/rerouted" => p.get("toModel").str().map(|m|Event::Rerouted(m.into())),
            "turn/plan/updated" => Some(Event::Plan(Plan::parse(p))),
            "item/agentMessage/delta" => self.text(field(p,"itemId"),field(p,"delta"),false),
            "item/completed" if field(item,"type")=="agentMessage" => self.text(field(item,"id"),field(item,"text"),true),
            "item/started" if field(item,"type")=="agentMessage" => Some(Event::Activity("正在回复".into())),
            "item/commandExecution/outputDelta" => {
                if let Some(out) = self.tools.get(field(p,"itemId")) && let Ok(mut buf) = out.lock() {
                    buf.push_str(field(p,"delta"));
                }
                None
            }
            "item/fileChange/patchUpdated" => {
                let id = field(p,"itemId");
                let stream = self.tools.get(id)?.clone();
                let item = Json::Obj(HashMap::from([
                    ("type".into(),Json::Str("fileChange".into())),("id".into(),Json::Str(id.into())),
                    ("changes".into(),p.get("changes").clone()),
                ]));
                Operation::new(Arc::new(item),stream,false).map(Event::Tool)
            }
            "item/started" | "item/completed" => {
                let done = name=="item/completed";
                let id = field(item,"id");
                let stream = self.tools.remove(id).unwrap_or_default();
                let op = Operation::new(Arc::new(item.clone()),stream,done)?;
                if !done {
                    self.any=false;
                    self.tools.insert(id.into(),op.stream.clone());
                }
                else if let Ok(mut log) = op.stream.lock() && log.len()<=field(item,"aggregatedOutput").len() {
                    *log=String::new();
                }
                Some(Event::Tool(op))
            }
            "error" if p.get("willRetry").bool() => Some(Event::Activity("连接中断，Codex 正在重试".into())),
            "turn/completed" => {
                self.requests.clear();
                self.submitted.clear();
                self.patches.clear();
                self.tools.clear();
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
    let mut initialized = false;
    let mut temporary = false;
    let mut review = false;
    let mut opening = None;
    let mut resume = String::new();
    let mut listing = false;
    let mut list_id = None;
    let mut cursor = String::new();
    let mut entries: Vec<Entry> = Vec::new();
    let mut inspect=usage::Inspect::default();
    let mut verify=None;
    let mut chosen=None;
    loop {
        let input=if let Some(deadline)=inspect.deadline {
            let wait=deadline.saturating_duration_since(std::time::Instant::now());
            if wait.is_zero() { inspect.expire(&emit); continue }
            match inbox.recv_timeout(wait) {
                Ok(input)=>input,
                Err(mpsc::RecvTimeoutError::Timeout)=>{ inspect.expire(&emit); continue }
                Err(mpsc::RecvTimeoutError::Disconnected)=>break,
            }
        } else if let Ok(input)=inbox.recv() { input } else { break };
        match input {
            Input::Quit => break,
            Input::Inspect => inspect.schedule(),
            Input::Eof => return Err("Codex 服务已退出，请重新连接".into()),
            Input::List => {
                entries.clear();
                cursor.clear();
                listing = true;
            }
            Input::New => {
                if prompt.is_none() && starting.is_none() && turn.id.is_empty() {
                    release(out,&mut seq,&thread_id)?;
                    thread_id.clear();
                    resume.clear();
                }
            }
            Input::Resume(id) => {
                let Some(selected) = entries.iter().find(|e| e.id==id) else {
                    emit(Event::NotLoaded("这条会话不可用，请刷新列表".into()));
                    continue
                };
                if !turn.id.is_empty() || starting.is_some() || opening.is_some() {
                    emit(Event::NotLoaded("请先等待当前操作完成".into()));
                    continue
                }
                // 浏览只打开选中的本地记录，直到实际发送才让服务重新加载上下文。
                match History::from_rollout(&selected.path) {
                    Ok(mut history) => {
                        release(out,&mut seq,&thread_id)?;
                        thread_id.clear();
                        resume = id.clone();
                        temporary = false;
                        if !selected.effort.is_empty() { history.last.settings.effort=selected.effort.clone(); }
                        emit(Event::Restored { model:selected.model.clone(),id,history:Box::new(history) });
                    }
                    Err(e) => emit(Event::NotLoaded(e)),
                }
            }
            Input::Reply(request,reply) => {
                if !stopping && let Some(line)=turn.answer(&request,reply) {
                    write(out,&line)?;
                }
            }
            Input::Prompt(text,temp,allow_review,settings) => {
                if prompt.is_some() || starting.is_some() || !turn.id.is_empty() { continue }
                if !thread_id.is_empty() && review!=allow_review { return Err("审批方式已改变，请新建会话".into()) }
                review=allow_review && resume.is_empty();
                temporary = temp;
                chosen=settings;
                verify=None;
                prompt = Some(text);
            }
            Input::Stop if prompt.is_some() => {
                prompt = None;
                // 建立或恢复连接的响应仍在路上。等它返回并解除订阅后再允许发下一轮。
                if opening.is_none() { emit(Event::Stopped); }
            }
            Input::Stop => stopping = starting.is_some() || !turn.id.is_empty(),
            Input::Line(line) => {
                let Some(j) = Json::parse(&line) else { continue };
                let method = field(&j,"method");
                let p = j.get("params");
                let id = j.get("id");
                if !method.is_empty() {
                    if !matches!(id,Json::Null) {
                        let Some(tag)=requests::tag(id) else { continue };
                        let ours=!thread_id.is_empty() && field(p,"threadId")==thread_id && field(p,"turnId")==turn.id;
                        if ours && !stopping && let Some(event)=turn.receive(method,tag.clone(),p,review) {
                            emit(event);
                        } else {
                            write(out,&format!(r#"{{"id":{tag},"error":{{"code":-32601,"message":"Unsupported or inactive request"}}}}"#))?;
                            if ours && !stopping { emit(Event::Activity("不支持该请求或涉及敏感信息，未授权".into())); }
                        }
                    } else if method=="account/rateLimits/updated" {
                        if let Some(limits)=Limits::parse(p) { emit(Event::Rolling(limits)); }
                    } else if !thread_id.is_empty() && field(p,"threadId")==thread_id {
                        if method=="thread/settings/updated" {
                            emit(Event::Settings(Settings::from_thread(p.get("threadSettings"))));
                        }
                        if method=="turn/started" && starting.is_some() && turn.id.is_empty() {
                            turn.id = field(p.get("turn"),"id").into();
                        }
                        if !turn.id.is_empty() && field(p,"turnId")==turn.id {
                            let item=p.get("item");
                            let patch=match method {
                                "item/started" if field(item,"type")=="fileChange" => Some((field(item,"id"),item)),
                                "item/fileChange/patchUpdated" => Some((field(p,"itemId"),p)),
                                "item/completed" => { turn.patches.remove(field(item,"id")); None }
                                _ => None,
                            };
                            if let Some((id,value))=patch {
                                for old in turn.replace_patch(id,value) {
                                    write(out,&Turn::cancel_request(&old))?;
                                    emit(Event::Resolved(old));
                                    emit(Event::Activity("补丁已经改变，原申请已拒绝".into()));
                                }
                            }
                        }
                        if method=="turn/completed" && !turn.id.is_empty() && field(p.get("turn"),"id")==turn.id
                            && let Some(ms)=p.get("turn").get("durationMs").num().filter(|n|*n>=0.) {
                            emit(Event::Duration(ms as u64));
                        }
                        if let Some(mut event) = turn.notification(method,p) {
                            if method=="item/completed" && let Event::Tool(op)=&mut event { op.pack(&line); }
                            if turn.id.is_empty() { starting = None; stopping = false; interrupt = None; }
                            emit(event);
                        }
                    }
                } else if let Some(n) = id.num().map(|n|n as usize) {
                    let err = field(j.get("error"),"message");
                    let result = j.get("result");
                    if inspect.handle(out,&mut seq,n,result,!matches!(j.get("error"),Json::Null),&emit)? { continue }
                    if verify==Some(n) {
                        verify=None;
                        let t=result.get("thread");
                        if !thread_id.is_empty() && field(t,"id")==thread_id {
                            emit(Event::Settings(Settings::from_thread(t)));
                        }
                        continue
                    }
                    if !matches!(j.get("error"),Json::Null) {
                        if n==1 { return Err(format!("Codex 初始化失败 · {err}")) }
                        if list_id==Some(n) {
                            list_id = None;
                            listing = false;
                            emit(Event::NotLoaded(format!("读取会话列表失败 · {err}")));
                        } else if opening==Some(n) {
                            opening = None;
                            if prompt.take().is_some() { emit(Event::Failed(err.into())); }
                            else { emit(Event::Stopped); }
                        }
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
                        initialized = true;
                    } else if list_id==Some(n) {
                        list_id = None;
                        for t in result.get("data").arr() {
                            if let Some(row) = entry(t,cwd) { entries.push(row); }
                        }
                        let next = field(result,"nextCursor");
                        if next.is_empty() || cursor==next {
                            listing = false;
                            entries.sort_by_key(|e|std::cmp::Reverse(e.updated));
                            emit(Event::Listed(entries.clone()));
                        } else { cursor = next.to_owned(); }
                    } else if opening==Some(n) {
                        opening = None;
                        let t = result.get("thread");
                        let id = field(t,"id").to_owned();
                        let model = field(result,"model").to_owned();
                        if field(result,"approvalPolicy")!=policy(review) || review && field(result,"approvalsReviewer")!="user" {
                            return Err("服务没有确认指定的审批方式，已断开".into())
                        }
                        if field(result.get("sandbox"),"type")!="readOnly" || result.get("sandbox").get("networkAccess")!=&Json::Bool(false)
                            || t.get("ephemeral")!=&Json::Bool(temporary) || id.is_empty() {
                            return Err("服务没有确认只读会话或保存方式，已断开".into())
                        }
                        if !resume.is_empty() && (id!=resume || !ours(t,cwd)) {
                            return Err("返回的会话与选择不符，已断开".into())
                        }
                        if field(t.get("status"),"type")=="active" {
                            return Err("会话仍在运行，未发送新消息".into())
                        }
                        if prompt.is_none() {
                            release(out,&mut seq,&id)?;
                            emit(Event::Stopped);
                            continue
                        }
                        resume.clear();
                        thread_id = id.clone();
                        emit(Event::Ready { model,effort:field(result,"reasoningEffort").into(),id });
                    } else if starting==Some(n) {
                        starting = None;
                        turn.id = field(result.get("turn"),"id").into();
                        if turn.id.is_empty() { return Err("服务未返回本轮编号".into()) }
                        emit(Event::Running);
                        // 本机服务不一定推送 settings/updated。只读回元数据，不下载历史正文。
                        if chosen.is_some() {
                            seq+=1;
                            verify=Some(seq);
                            request(out,seq,"thread/read",&format!(r#"{{"threadId":{},"includeTurns":false}}"#,quote(&thread_id)))?;
                        }
                    }
                }
            }
        }
        if !initialized { continue }
        if inspect.requested { inspect.start(out,&mut seq,cwd)?; }
        if listing && list_id.is_none() {
            seq += 1;
            list_id = Some(seq);
            let after = if cursor.is_empty() { "null".into() } else { quote(&cursor) };
            request(out,seq,"thread/list",&format!(r#"{{"cwd":{},"cursor":{after},"sortKey":"updated_at","limit":50,"archived":false}}"#,quote(cwd)))?;
        }
        if opening.is_none() && thread_id.is_empty() && prompt.is_some() {
            seq += 1;
            opening = Some(seq);
            let (method,selector) = if resume.is_empty() {
                ("thread/start",format!(r#""ephemeral":{temporary}"#))
            } else {
                ("thread/resume",format!(r#""threadId":{},"excludeTurns":true"#,quote(&resume)))
            };
            request(out,seq,method,&format!(r#"{{{selector},"sandbox":"read-only","approvalPolicy":"{}","approvalsReviewer":"user","cwd":{}}}"#,policy(review),quote(cwd)))?;
        }
        if opening.is_none() && !thread_id.is_empty() && let Some(text) = prompt.take() {
            turn = Turn::default();
            seq += 1;
            starting = Some(seq);
            let options=chosen.as_ref().map(Settings::overrides).unwrap_or_default();
            text.write_turn(out,seq,&thread_id,&options).map_err(|e|format!("无法写入 Codex · {e}"))?;
        }
        if stopping && !turn.id.is_empty() && interrupt.is_none() {
            seq += 1;
            interrupt = Some(seq);
            request(out,seq,"turn/interrupt",&format!(r#"{{"threadId":{},"turnId":{}}}"#,quote(&thread_id),quote(&turn.id)))?;
        }
    }
    Ok(())
}

fn policy(review: bool) -> &'static str { if review { "on-request" } else { "never" } }

#[cfg(test)]
pub fn sample_request(method:&str,data:&str) -> (Arc<Request>,History) {
    let mut turn=Turn { id:"t".into(),..Default::default() };
    let p=Json::parse(data).unwrap();
    if let Event::Request(request,history)=turn.receive(method,"0".into(),&p,true).unwrap() {
        (request,*history)
    } else { panic!() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn turn_input_preserves_text_and_image_only_requests() {
        let mut prompt=Prompt::from("");
        prompt.images.push("data:image/png;base64,AAAA".into());
        for text in ["","中文\n\"示例\" \\ 😀"] {
            prompt.text=text.into();
            let mut bytes=Vec::new();
            prompt.write_turn(&mut bytes,9,"id",r#","model":"sample""#).unwrap();
            let wire=String::from_utf8(bytes).unwrap();
            assert_eq!(wire.lines().count(),1);
            let json=Json::parse(&wire).unwrap();
            let params=json.get("params");
            assert_eq!(params.get("model").str(),Some("sample"));
            let input=params.get("input").arr();
            assert_eq!(input.len(),1+usize::from(!text.is_empty()));
            if !text.is_empty() { assert_eq!(input[0].get("text").str(),Some(text)); }
            let image=input.last().unwrap();
            assert_eq!(image.get("type").str(),Some("image"));
            assert_eq!(image.get("url").str(),Some(&*prompt.images[0]));
        }
    }

    #[test]
    #[ignore = "单独比较大图片请求编码，不连接服务"]
    fn image_cost() {
        let mut prompt=Prompt::from("你好");
        prompt.images.push(format!("data:image/png;base64,{}","A".repeat(16<<20)).into());
        let start=std::time::Instant::now();
        let mut line=Vec::new();
        prompt.write_turn(&mut line,1,"t","").unwrap();
        std::hint::black_box(line);
        eprintln!("16 MiB encode {:?}",start.elapsed());
    }

    use super::*;

    #[test]
    fn answers_are_exact_single_use_and_expire_with_the_turn() {
        let mut t=Turn { id:"t".into(),..Default::default() };
        let p=Json::parse(r#"{"turnId":"t","itemId":"a","questions":[{"id":"q","question":"选择颜色","options":[{"label":"蓝色"}]},{"id":"备注","question":"请补充"}]}"#).unwrap();
        let method="item/tool/requestUserInput";
        let Some(Event::Request(r,_))=t.receive(method,"0".into(),&p,false) else { panic!() };
        assert!(t.answer(&r,Reply::Accept).is_none());
        assert!(t.answer(&r,Reply::Answer(vec!["蓝色".into()])).is_none());
        assert!(t.answer(&r,Reply::Answer(vec!["红色".into(),"a".into()])).is_none());
        let text="中文\n\"你好\" 😀";
        let line=t.answer(&r,Reply::Answer(vec!["蓝色".into(),text.into()])).unwrap();
        let obj=Json::parse(&line).unwrap();
        assert_eq!(obj.get("id").num(),Some(0.));
        let answers=obj.get("result").get("answers");
        assert_eq!(answers.get("备注").get("answers").arr()[0].str(),Some(text));
        assert_eq!(answers.get("q").get("answers").arr()[0].str(),Some("蓝色"));
        assert!(t.answer(&r,Reply::Answer(vec!["蓝色".into(),text.into()])).is_none());
        assert!(t.notification("serverRequest/resolved",&Json::parse(r#"{"requestId":"0"}"#).unwrap()).is_none());
        assert!(matches!(t.notification("serverRequest/resolved",&Json::parse(r#"{"requestId":0}"#).unwrap()),Some(Event::Resolved(_))));
        let Some(Event::Request(next,_))=t.receive(method,"0".into(),&p,false) else { panic!() };
        assert!(t.answer(&r,Reply::Answer(vec!["蓝色".into(),text.into()])).is_none());
        let done=Json::parse(r#"{"turn":{"id":"t","status":"interrupted"}}"#).unwrap();
        assert!(matches!(t.notification("turn/completed",&done),Some(Event::Stopped)));
        assert!(t.answer(&next,Reply::Answer(vec!["蓝色".into(),text.into()])).is_none());
    }

    #[test]
    fn only_explicit_review_can_allow_one_command() {
        let method="item/commandExecution/requestApproval";
        for (review,extra,ok) in [(false,"",false),(true,"",true),(true,r#","kind":"writeStdin""#,false),
            (true,r#","availableDecisions":["decline"]"#,false),(true,r#","additionalPermissions":{"network":{"enabled":true}}"#,false)] {
            let mut t=Turn { id:"t".into(),..Default::default() };
            let p=Json::parse(&format!(r#"{{"turnId":"t","itemId":"a","command":"echo hello","cwd":"C:/sample"{extra}}}"#)).unwrap();
            let Some(Event::Request(r,h))=t.receive(method,quote("abc"),&p,review) else { panic!() };
            assert!(h.rows.iter().any(|r|r.text=="echo hello"));
            let payload=t.answer(&r,Reply::Accept);
            assert_eq!(payload.is_some(),ok);
            let line=payload.unwrap_or_else(||t.answer(&r,Reply::Decline).unwrap());
            assert_eq!(field(Json::parse(&line).unwrap().get("result"),"decision"),if ok { "accept" } else { "decline" });
            assert!(t.answer(&r,Reply::Accept).is_none());
        }
    }

    #[test]
    fn patch_needs_matching_preview_and_cannot_change_after_display() {
        let mut t=Turn { id:"t".into(),..Default::default() };
        let method="item/fileChange/requestApproval";
        let p=Json::parse(r#"{"turnId":"t","itemId":"a"}"#).unwrap();
        let Some(Event::Request(missing,_))=t.receive(method,"1".into(),&p,true) else { panic!() };
        assert!(t.answer(&missing,Reply::Accept).is_none());
        assert!(t.answer(&missing,Reply::Decline).is_some());
        let patch=|kind|Json::parse(&format!(r#"{{"changes":[{{"path":"a.txt","kind":{{"type":"{kind}"}},"diff":""}}]}}"#)).unwrap();
        t.replace_patch("a",&patch("add"));
        let Some(Event::Request(old,h))=t.receive(method,"2".into(),&p,true) else { panic!() };
        assert!(h.rows.iter().any(|r|r.text.starts_with("新增")));
        assert_eq!(t.replace_patch("a",&patch("delete")).len(),1);
        assert!(t.answer(&old,Reply::Accept).is_none());
        let Some(Event::Request(new,h))=t.receive(method,"3".into(),&p,true) else { panic!() };
        assert!(h.rows.iter().any(|r|r.text.starts_with("删除")));
        assert!(t.answer(&new,Reply::Accept).unwrap().contains(r#""decision":"accept""#));
    }

    #[test]
    fn ignores_waiting_and_secret_questions_but_keeps_structured_plan() {
        let mut t=Turn { id:"t".into(),..Default::default() };
        let p=Json::parse(r#"{"turnId":"t","itemId":"a","questions":[{"id":"s","question":"密码","isSecret":true}],"status":"waiting","plan":[{"step":"检查","status":"inProgress"}]}"#).unwrap();
        assert!(t.receive("item/tool/requestUserInput","0".into(),&p,true).is_none());
        assert!(t.notification("item/commandExecution/terminalInteraction",&p).is_none());
        assert!(t.requests.is_empty());
        let Some(Event::Plan(plan))=t.notification("turn/plan/updated",&p) else { panic!() };
        assert_eq!(plan.steps[0],("检查".into(),"inProgress".into()));
        let Some(Event::Request(r,_))=t.receive("item/permissions/requestApproval","1".into(),&p,true) else { panic!() };
        assert!(t.answer(&r,Reply::Accept).is_none());
        assert_eq!(t.answer(&r,Reply::Decline).unwrap(),r#"{"id":1,"result":{"permissions":{},"scope":"turn"}}"#);
    }

    #[test]
    #[ignore = "仅显式设置 DECKLINE_LIVE_CODEX，隔离目录中验证回答与拒绝，不授予写权限"]
    fn live_questions_and_decline() {
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let root=workspace().unwrap().join("target").join(format!("question-check-{}",std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let c=Client::launch(Some(root.clone()));
        assert!(c.send("空的临时测试目录。请先调用 request_user_input 工具询问我选红色还是蓝色，等我回答。收到后用 apply_patch 请求在当前目录新增 probe.txt 一行，内容是我选择的颜色。这是拒绝写入测试，收到拒绝后不重试，不调用其他工具，不读写其他文件，最后只回复所选颜色。".into(),true,true,None));
        let (mut asked,mut declined,mut resolved,mut text)=(false,false,0,String::new());
        loop {
            match c.events.recv_timeout(Duration::from_secs(90)).expect("等待 Codex 回应") {
                Event::Request(request,h) => {
                    let reply=match &request.kind {
                        RequestKind::Ask { questions,.. } => {
                            assert_eq!(questions.len(),1);
                            asked=true;
                            Reply::Answer(vec!["蓝色".into()])
                        }
                        RequestKind::Approval { file:true,once:true } => {
                            assert!(h.rows.iter().any(|r|r.text.contains("probe.txt")));
                            assert!(h.rows.iter().any(|r|r.text.contains("蓝色")));
                            Reply::Decline
                        }
                        _ => panic!("意外申请，未授权"),
                    };
                    eprintln!("{}",request.label());
                    assert!(c.reply(request,reply));
                }
                Event::Resolved(_) => resolved+=1,
                Event::Tool(op) if op.state==crate::history::operation::State::Declined => declined=true,
                Event::Text(s) => text.push_str(&s),
                Event::Done => break,
                Event::Failed(e) | Event::Closed(e) => panic!("{e}"),
                _ => {}
            }
        }
        c.shutdown();
        assert!(!root.join("probe.txt").exists());
        for _ in 0..40 {
            if std::fs::remove_dir(&root).is_ok() { break }
            thread::sleep(Duration::from_millis(100));
        }
        eprintln!("asked={asked}, declined={declined}, resolved={resolved}");
        assert!(asked && declined && resolved==2 && text.contains("蓝色"));
    }

    #[test]
    fn command_lifecycle_uses_ids_and_never_infers_success_from_output() {
        use crate::history::operation::State;
        let mut turn = Turn { id:"t".into(),..Default::default() };
        let mut h = History::default();
        let notify = |turn: &mut Turn,method: &str,body: &str| {
            let j = Json::parse(&format!(r#"{{"turnId":"t",{body}}}"#)).unwrap();
            turn.notification(method,&j)
        };
        for id in ["a","b"] {
            let Some(Event::Tool(op)) = notify(&mut turn,"item/started",&format!(r#""item":{{"id":"{id}","type":"commandExecution","command":"cargo test","status":"inProgress"}}"#)) else { panic!() };
            h.operation(op);
        }
        notify(&mut turn,"item/commandExecution/outputDelta",r#""itemId":"b","delta":"test result: FAILED. 2 passed; 1 failed;\nsrc/main.rs:78:4""#);
        let Some(Event::Tool(op)) = notify(&mut turn,"item/completed",r#""item":{"id":"b","type":"commandExecution","command":"cargo test","exitCode":7,"durationMs":1500,"status":"completed"}"#) else { panic!() };
        h.operation(op);
        assert_eq!(h.rows.len(),2);
        assert_eq!(h.rows[0].state,State::Running);
        assert_eq!(h.rows[1].state,State::Failed);
        assert!(h.rows[1].text.contains("退出码 7") && h.rows[1].text.contains("1.50 秒"));
        assert!(h.rows[1].text.contains("通过 2  失败 1") && h.rows[1].text.contains("src/main.rs:78"));
        assert!(h.outputs[&1].load().unwrap().last().unwrap().text.contains(":78"));
        h.finish(true);
        assert_eq!(h.rows[0].state,State::Stopped);
    }

    #[test]
    #[ignore = "只读临时会话，需显式指定 DECKLINE_LIVE_CODEX"]
    fn live_tools() {
        use crate::history::operation::State;
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let client=Client::start();
        let mut h=History::default();
        assert!(client.send("工作台只读验证。请用命令工具分别执行 Get-Content Cargo.toml -TotalCount 2 和 exit 7，第二条用于验证退出码。不要写文件，不要联网，最后只回复完成。".into(),true,false,None));
        loop {
            match client.events.recv_timeout(Duration::from_secs(100)).unwrap() {
                Event::Ready { model,.. } => eprintln!("model={model}"),
                Event::Tool(op) => { eprintln!("{:?} {}",op.state,op.title); h.operation(op); }
                Event::Done => break,
                Event::Closed(e) | Event::Failed(e) => panic!("{e}"),
                _ => {}
            }
        }
        client.shutdown();
        assert!(h.rows.iter().any(|r|r.state==State::Failed && r.text.contains("退出码 7")));
        assert!(h.outputs.iter().any(|(i,out)|h.rows[*i].state==State::Passed && out.load().unwrap().iter().any(|r|r.text=="[package]")));
    }

    #[test]
    #[ignore = "显式设置 DECKLINE_LIVE_MODELS，读取当前账号模型与用量，在临时只读会话切换两轮"]
    fn live_model_usage() {
        if env::var("DECKLINE_LIVE_MODELS").as_deref()!=Ok("1") { return }
        let c=Client::start();
        assert!(c.inspect());
        let next=||c.events.recv_timeout(Duration::from_secs(90)).expect("等待服务响应");
        let mut models=Vec::new();
        let mut quota=false;
        loop {
            match next() {
                Event::Models(rows) => { eprintln!("models={}",rows.len()); models=rows; }
                Event::Limits(Some(limits)) => {
                    quota=limits.primary.is_some() || limits.secondary.is_some();
                    eprintln!("quota={quota}");
                }
                Event::Defaults(cfg) => eprintln!("defaults={cfg:?}"),
                Event::Inspected => break,
                Event::Closed(e) => panic!("{e}"),
                _ => {}
            }
        }
        assert!(quota && models.len()>=2);
        let mut thread=None;
        for (model,effort) in models.iter().take(2).zip(["low","medium"]) {
            assert!(model.efforts.iter().any(|e|e==effort));
            let expected=Settings { model:model.id.clone(),effort:effort.into() };
            assert!(c.send("仅做显示验证，请只回复收到，不使用工具。".into(),true,false,Some(expected.clone())));
            let mut confirmed=false;
            let mut usage=None;
            let mut duration=None;
            loop {
                match next() {
                    Event::Ready { id,.. } => { assert!(thread.replace(id).is_none()); }
                    Event::Settings(s) => { eprintln!("read back {s:?}"); confirmed=s==expected; }
                    Event::Rerouted(m) => eprintln!("routed={m}"),
                    Event::Usage(stats) => usage=Some(stats),
                    Event::Duration(ms) => duration=Some(ms),
                    Event::Closed(e) | Event::Failed(e) => panic!("{e}"),
                    Event::Done => break,
                    _ => {}
                }
            }
            let u=usage.unwrap();
            eprintln!("context={:?}/{:?} total={:?} duration={duration:?}",u.context,u.window,u.total);
            assert!(confirmed && u.context_percent().is_some() && u.total>=u.context && duration.is_some());
        }
        c.shutdown();
    }

    #[test]
    fn list_excludes_other_clients_and_workspaces() {
        let t = Json::parse(r#"{"id":"test","originator":"deckline_workbench","ephemeral":false,"cwd":"D:\\Code\\Example","preview":"第一问\n说明","updatedAt":33}"#).unwrap();
        assert_eq!(entry(&t,"d:/code/example").unwrap().title,"第一问");
        assert_eq!(entry(&t,"D:/code/another"),None);
        for (client,temporary) in [("codex-tui",false),("deckline_workbench",true),("",false)] {
            let t = Json::parse(&format!(r#"{{"id":"test","originator":"{client}","ephemeral":{temporary},"cwd":"D:/Code/Example"}}"#)).unwrap();
            assert_eq!(entry(&t,"D:/Code/Example"),None);
        }
    }

    #[test]
    #[ignore = "仅显式指定独立的测试会话时，验证跨进程续聊"]
    fn live_resume() {
        let Ok(id) = env::var("DECKLINE_TEST_THREAD") else { return };
        let client = Client::start();
        let next = || client.events.recv_timeout(Duration::from_secs(90)).expect("等待 Codex 回应");
        assert!(client.list());
        match next() {
            Event::Listed(list) => {
                let test = list.iter().find(|t| t.id==id).expect("新进程未找到测试会话");
                eprintln!("listed={} selected title chars={}",list.len(),test.title.chars().count());
            }
            Event::Closed(s) | Event::NotLoaded(s) => panic!("{s}"),
            _ => panic!("未收到列表"),
        }
        let clicked = std::time::Instant::now();
        assert!(client.resume(id.clone()));
        match next() {
            Event::Restored { id:actual,history,.. } => {
                assert_eq!(actual,id);
                assert!(history.questions.first().is_some_and(|q|q.1.starts_with("仅验证独立会话保存")));
                assert!(history.rows.iter().any(|r|r.text.contains("竹影七三")));
                eprintln!("reloaded prompts={} after {:?}",history.questions.len(),clicked.elapsed());
            }
            Event::Closed(s) | Event::NotLoaded(s) => panic!("{s}"),
            _ => panic!("未收到历史记录"),
        }
        assert!(client.send("请仅回复本会话第一轮用户指定的验证词，不调用工具。".into(),false,false,None));
        let mut output = String::new();
        loop {
            match next() {
                Event::Text(s) => output.push_str(&s),
                Event::Ready {id:actual,..} => assert_eq!(actual,id),
                Event::Done => break,
                Event::Running | Event::Activity(_) | Event::Usage(_) | Event::Duration(_) | Event::Settings(_) | Event::Rolling(_) => {}
                Event::Closed(s) | Event::Failed(s) => panic!("{s}"),
                _ => panic!("未在恢复的会话内续聊"),
            }
        }
        assert!(output.contains("竹影七三"));
        client.new_thread();
        assert!(client.list());
        assert!(matches!(next(),Event::Listed(_)));
        client.shutdown();
    }

    #[test]
    fn filters_other_turns_and_merges_only_missing_suffixes() {
        let mut t = Turn { id:"t".into(), ..Default::default() };
        let p = Json::parse(r#"{"turnId":"other","itemId":"a","delta":"ignore"}"#).unwrap();
        assert!(t.notification("item/agentMessage/delta",&p).is_none());
        assert!(matches!(t.text("1","中文",false),Some(Event::Text(s)) if s=="中文"));
        assert!(matches!(t.text("1","中文完成",true),Some(Event::Text(s)) if s=="完成"));
        assert!(t.text("1","中文完成",true).is_none());
        assert!(matches!(t.text("2","下一段",false),Some(Event::Text(s)) if s=="\n\n下一段"));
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
            assert!(c.send(prompt.into(),true,false,None));
            let mut output = String::new();
            let mut chunks = 0;
            loop {
                let event = c.events.recv_timeout(Duration::from_secs(100)).unwrap();
                match event {
                    Event::Text(text) => { chunks+=1; output.push_str(&text); }
                    Event::Running if i==2 => c.stop(),
                    Event::Ready { model,.. } => eprintln!("model={model}"),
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
