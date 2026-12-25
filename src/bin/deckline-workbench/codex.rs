//! 后台为各工作区共享一份官方 app-server。标准输入只写 JSON 行，模型增量不走终端转义序列。
use crate::json::{Json,quote};
use crate::language::tr;
#[cfg(test)]
use crate::history::History;
use crate::{operation::Operation,protocol::TurnId};
use std::{collections::HashMap,sync::Arc};
pub(crate) mod requests;
pub(crate) use requests::tag as rpc_tag;
pub mod usage;
use usage::{Limits,Model,Settings,Usage};
pub use requests::{Plan,Reply,Request,RequestKey,RequestKind};
use std::{
    env, io::Write, os::windows::process::CommandExt, path::PathBuf,
    process::{Command,Stdio}, sync::mpsc::{self,Receiver,Sender}, thread, time::Duration,
};

#[derive(Debug,Clone,PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub updated: u64,
    pub(crate) path: PathBuf,
    pub model: String,
    pub effort: String,
}

impl Entry {
    pub fn path(&self)->&std::path::Path { &self.path }
}

pub enum Event {
    Ready { model: String, effort:String, id: String, path:PathBuf },
    Models(Vec<Model>),
    Defaults(Settings),
    Limits(Option<Limits>),
    Rolling(Limits),
    Inspected,
    Settings(Settings),
    Rerouted(String),
    Usage(Usage),
    ClaudeUsage(crate::claude::usage::Tokens),
    /// Claude 主对话本次请求的输入占用和已知窗口，窗口未知时为 0。
    ClaudeContext(u64,u64),
    Duration(u64),
    Steered(TurnId,bool),
    Patch(String),
    Image(String),
    Listed(Vec<Entry>),
    ReadRollout(Entry),
    Restored(Entry),
    NotLoaded(String),
    Running,
    Text(String),
    FinalText(String),
    Tool(Operation),
    ToolOutput { item:String,delta:String },
    Request(Request,crate::protocol::Preview),
    Resolved(RequestKey),
    Plan(Plan),
    Activity(String),
    Denied(String),
    Done,
    Stopped,
    Failed(String),
    Closed(String),
}

impl Event {
    /// 会推进本轮的后端事件。额度、用量、模型列表和设置回执只是附带信息，不算进度。
    /// 工作台和 Host 共用这一条口径计算「最近真实事件」。
    pub fn progress(&self)->bool {
        use Event::*;
        !matches!(self,Models(_)|Defaults(_)|Limits(_)|Rolling(_)|Inspected|Settings(_)|Rerouted(_)|Usage(_)|ClaudeUsage(_)|ClaudeContext(..)|Listed(_)|ReadRollout(_)|Restored(_)|NotLoaded(_))
    }
}

pub struct Prompt {
    pub text:String,
    pub images:Vec<Arc<str>>,
}

impl From<&str> for Prompt {
    fn from(text:&str) -> Self { Self { text:text.into(),images:Vec::new() } }
}

impl Prompt {
    /// 自带指令走 Codex 的原生接口：`/compact` 压缩上下文，`/review` 审查改动，后面可以跟审查要求。
    fn native(&self,thread:&str)->Option<(&'static str,String)> {
        if !self.images.is_empty() { return None }
        let text=self.text.trim();
        if text=="/compact" { return Some(("thread/compact/start",format!(r#"{{"threadId":{}}}"#,quote(thread)))) }
        let ask=text.strip_prefix("/review").filter(|s|s.is_empty() || s.starts_with(char::is_whitespace))?.trim();
        let target=if ask.is_empty() { r#"{"type":"uncommittedChanges"}"#.into() } else { format!(r#"{{"type":"custom","instructions":{}}}"#,quote(ask)) };
        Some(("review/start",format!(r#"{{"threadId":{},"target":{target}}}"#,quote(thread))))
    }

    // 图片已在读取线程转成数据 URL。直接写管道，避免为整条请求多次分配大字符串。
    fn write_turn(&self,out:&mut impl Write,id:usize,thread:&str,options:&str) -> std::io::Result<()> {
        self.write_input(out,id,thread,"turn/start",options)
    }

    fn write_input(&self,out:&mut impl Write,id:usize,thread:&str,method:&str,options:&str)->std::io::Result<()> {
        let mut out=std::io::BufWriter::new(out);
        write!(out,r#"{{"id":{id},"method":"{method}","params":{{"threadId":{}{options},"input":["#,quote(thread))?;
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
    /// 这条会话要隐藏的技能，在建立或恢复线程时生效。
    Skills(String),
    Steer(TurnId,Prompt),
    Prompt(Prompt,bool,Access,Option<Settings>),
    Inspect,
    Reply(RequestKey,Reply),
    List,
    Resume(Entry),
    Reopen(String),
    New,
    Stop,
    Line(String,Json),
    Read(Entry,Result<(),String>),
}

mod service;
pub mod rules;
#[allow(unused_imports)]
pub use service::Client;

/// 官方 Codex。npm 装的直接用包里的程序，不经脚本转一手，也不多占一个 node 进程；其他安装方式用 PATH 里的入口。
pub fn executable()->Option<PathBuf> {
    const NPM:&str="node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe";
    let path=env::var_os("PATH")?;
    let dirs=env::split_paths(&path).filter(|d|d.is_absolute()).collect::<Vec<_>>();
    ["codex.exe",NPM,"codex.cmd"].iter().find_map(|name|dirs.iter().map(|d|d.join(name)).find(|p|p.is_file()))
}

pub fn workspace() -> Result<PathBuf,String> {
    // 隔离工作台只使用启动目录。正常从开发目录双击 exe 时，优先识别其所在项目。
    let isolated=env::var_os("DECKLINE_DATA_DIR").is_some_and(|p|std::path::Path::new(&p).is_absolute());
    if !isolated && let Ok(exe)=env::current_exe() {
        for dir in exe.ancestors().skip(1) {
            if dir.join("src/bin/deckline-workbench/main.rs").is_file() && dir.join("Cargo.toml").is_file() { return Ok(dir.to_owned()) }
        }
    }
    env::current_dir().map_err(|e| format!("{} · {e}",tr("无法确定工作目录","Could not find the working folder")))
}


use crate::process::Input as ChildStdin;

fn write(out: &mut ChildStdin, line: &str) -> Result<(),String> {
    writeln!(out,"{line}").and_then(|_|out.flush()).map_err(|e| format!("{} · {e}",tr("无法写入 Codex","Could not write to Codex")))
}

fn request(out: &mut ChildStdin, id: usize, method: &str, params: &str) -> Result<(),String> {
    write(out,&format!(r#"{{"id":{id},"method":"{method}","params":{params}}}"#))
}

fn field<'a>(j: &'a Json,k: &str) -> &'a str { j.get(k).str().unwrap_or("") }

fn same_directory(t:&Json,cwd:&str) -> bool {
    let path = |p: &str| p.trim_start_matches(r"\\?\").replace('/',"\\");
    path(field(t,"cwd")).eq_ignore_ascii_case(&path(cwd))
}

fn ours(t: &Json, cwd: &str) -> bool {
    field(t,"originator")=="deckline_workbench" && t.get("ephemeral")==&Json::Bool(false)
        && same_directory(t,cwd) && !field(t,"id").is_empty()
}

fn entry(t: &Json, cwd: &str) -> Option<Entry> {
    if !ours(t,cwd) { return None }
    let name = field(t,"name").trim();
    let name = if name.is_empty() { field(t,"preview").trim() } else { name };
    let title = if name.is_empty() { tr("未命名会话","Untitled chat").into() } else { name.lines().next()?.chars().take(100).collect() };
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
    requests: HashMap<String,Request>,
    submitted: HashMap<String,RequestKey>,
    patches: HashMap<String,Json>,
    /// 正在跑的操作，和它最后一截输出。
    tools: HashMap<String,String>,
    id: String,
    item: String,
    shown: String,
    final_message:String,
    any: bool,
    /// 这一轮执行的自带指令走的接口，普通对话为空。
    native:&'static str,
}

// 前缀只决定还需展示哪些字，交接和历史始终以客户端确认的正文为准。
pub(super) fn final_chunk(shown:&str,full:&str)->String {
    if let Some(rest)=full.strip_prefix(shown) { return rest.into() }
    if full.trim().is_empty() || full.split_whitespace().eq(shown.split_whitespace()) { return String::new() }
    format!("\n\n{}\n{full}",tr("〔最终回复〕","〔Final reply〕"))
}

impl Turn {
    // 部分版本只在完成时给整段消息，已经显示过的前缀不能再输出一次。
    fn text(&mut self, item: &str, text: &str, full: bool) -> Option<Event> {
        if self.item != item {
            self.shown.clear();
            self.final_message.clear();
            self.item = item.into();
        }
        let chunk=if full { final_chunk(&self.shown,text) } else { text.into() };
        if chunk.is_empty() { return None }
        let separate = self.any && self.shown.is_empty();
        if full { text.clone_into(&mut self.shown); } else { self.shown.push_str(text); }
        self.any = true;
        Some(Event::Text(if separate { format!("\n\n{chunk}") } else { chunk }))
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
            "turn/diff/updated"=>p.get("diff").str().map(|s|Event::Patch(s.into())),
            "item/completed" if field(item,"type")=="imageGeneration"=>{
                item.get("result").str().filter(|s|!s.is_empty() && s.len()<=48*1024*1024).map(|s|Event::Image(s.into()))
            }
            // 审查过程中的分片是给程序看的结构化数据，只显示最后整理好的结论。
            "item/agentMessage/delta" if self.native.is_empty() => self.text(field(p,"itemId"),field(p,"delta"),false),
            "item/completed" if field(item,"type")=="agentMessage" => {
                let text=field(item,"text");
                let event=self.text(field(item,"id"),text,true);
                self.final_message.clear();
                if matches!(field(item,"phase"),""|"final_answer"|"finalAnswer") && !text.trim().is_empty() {
                    self.final_message.push_str(text);
                }
                event
            }
            "item/started" if field(item,"type")=="agentMessage" => {
                self.final_message.clear();
                Some(Event::Activity(tr("正在回复","Replying").into()))
            }
            "item/commandExecution/outputDelta" => {
                let item=field(p,"itemId");
                let delta=field(p,"delta");
                let tail=self.tools.get_mut(item)?;
                tail.push_str(delta);
                // 守卫的话写在末尾，前面的不用留。
                if tail.len()>8192 { let cut=(tail.len()-4096..).find(|&i|tail.is_char_boundary(i)).unwrap(); tail.drain(..cut); }
                (!delta.is_empty()).then(||Event::ToolOutput { item:item.into(),delta:delta.into() })
            }
            "item/fileChange/patchUpdated" => {
                let id = field(p,"itemId");
                self.tools.get(id)?;
                let item = Json::Obj(HashMap::from([
                    ("type".into(),Json::Str("fileChange".into())),("id".into(),Json::Str(id.into())),
                    ("changes".into(),p.get("changes").clone()),
                ]));
                Operation::new(item,false).map(Event::Tool)
            }
            "item/started" | "item/completed" => {
                let done = name=="item/completed";
                let id = field(item,"id");
                let tail=if done { self.tools.remove(id) } else { None }.unwrap_or_default();
                let op = Operation::streamed(item.clone(),done,&tail)?;
                if !done {
                    self.any=false;
                    self.final_message.clear();
                    self.tools.insert(id.into(),String::new());
                }
                Some(Event::Tool(op))
            }
            "error" if p.get("willRetry").bool() => Some(Event::Activity(tr("连接中断，Codex 正在重试","Connection lost. Codex is retrying").into())),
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

#[derive(Default)]
struct Session {
    deadline:Option<std::time::Instant>,
    thread_id:String,
    turn:Turn,
    prompt:Option<Prompt>,
    starting:Option<usize>,
    interrupt:Option<usize>,
    steer:Option<(usize,TurnId,String)>,
    stopping:bool,
    temporary:bool,
    access:Access,
    opening:Option<usize>,
    resume:String,
    reading:String,
    listing:bool,
    list_id:Option<usize>,
    cursor:String,
    entries:Vec<Entry>,
    inspect:usage::Inspect,
    verify:Option<usize>,
    chosen:Option<Settings>,
    skills:String,
}

#[cfg(test)]
#[test]
fn stop_caps_a_stalled_start_and_idle_has_no_deadline() {
    let mut lane=Session::default();
    lane.timeout(false);
    assert!(lane.deadline.is_none());
    lane.opening=Some(1);
    lane.prompt=Some("hello".into());
    lane.timeout(false);
    let opening=lane.deadline.unwrap();
    lane.prompt=None;
    lane.timeout(true);
    let stopping=lane.deadline.unwrap();
    assert!(stopping<opening);
    lane.timeout(false);
    assert_eq!(lane.deadline,Some(stopping));
    lane.opening=None;
    lane.timeout(false);
    assert!(lane.deadline.is_none());
}

impl Session {
    /// 建立或恢复线程的请求。只指定权限和要隐藏的技能，提示词、工具和其他配置都用 Codex 自己的。
    fn open_params(&self,cwd:&str)->(&'static str,String) {
        let (method,selector) = if self.resume.is_empty() {
            ("thread/start",format!(r#""ephemeral":{}"#,self.temporary))
        } else {
            ("thread/resume",format!(r#""threadId":{},"excludeTurns":true"#,quote(&self.resume)))
        };
        (method,format!(r#"{{{selector},"sandbox":"{}","approvalPolicy":"{}","approvalsReviewer":"user","cwd":{}{}}}"#,
            self.access.sandbox(),self.access.policy(),quote(cwd),
            if self.skills.is_empty() { String::new() } else { format!(r#","config":{{"skills.config":[{}]}}"#,self.skills) }))
    }

    fn timeout(&mut self,stop:bool) {
        let now=std::time::Instant::now();
        let limit=|s|now+Duration::from_secs(s);
        self.deadline=if stop || self.stopping || self.opening.is_some() && self.prompt.is_none() {
            Some(self.deadline.map_or(limit(7),|d|d.min(limit(7))))
        } else if self.opening.is_some() || self.starting.is_some() {
            Some(self.deadline.unwrap_or_else(||limit(45)))
        } else if !self.turn.id.is_empty() && self.turn.requests.is_empty() { Some(limit(900)) } else { None };
    }

    fn handle(&mut self,out:&mut ChildStdin,seq:&mut usize,input:Input,events:&Sender<Event>,cwd:&str) -> Result<(),String> {
        let emit=|event|{ let _=events.send(event); };
        match input {
            Input::Inspect => self.inspect.schedule(),
            Input::Skills(skills)=>if skills!=self.skills && self.turn.id.is_empty() && self.starting.is_none() {
                self.skills=skills;
                // 技能名单在打开线程时读取，已打开的线程先放下，下一轮按原编号重新接上。
                if !self.thread_id.is_empty() && !self.temporary {
                    release(out,seq,&self.thread_id)?;
                    self.resume=std::mem::take(&mut self.thread_id);
                }
            }
            Input::List => {
                self.entries.clear();
                self.cursor.clear();
                self.listing = true;
            }
            Input::New => {
                if self.prompt.is_none() && self.starting.is_none() && self.turn.id.is_empty() {
                    self.reading.clear();
                    release(out,seq,&self.thread_id)?;
                    self.thread_id.clear();
                    self.resume.clear();
                }
            }
            Input::Reopen(id)=>{
                if id.is_empty() || !self.thread_id.is_empty() || !self.resume.is_empty() || self.prompt.is_some() {
                    return Err(tr("无法恢复原会话，消息未发送","Could not restore the original chat. Message not sent").into())
                }
                self.resume=id;
            }
            Input::Resume(selected) => {
                if !self.turn.id.is_empty() || self.starting.is_some() || self.opening.is_some() || !self.reading.is_empty() || self.prompt.is_some() {
                    emit(Event::NotLoaded(tr("请先等待当前操作完成","Wait for the current action to finish").into()));
                    return Ok(())
                }
                // 浏览只打开选中的本地记录，直到实际发送才让服务重新加载上下文。
                self.reading=selected.id.clone();
                emit(Event::ReadRollout(selected));
            }
            Input::Read(selected,result)=>{
                let id=selected.id.clone();
                if self.reading!=id { return Ok(()) }
                self.reading.clear();
                match result {
                    Ok(()) => {
                        release(out,seq,&self.thread_id)?;
                        self.thread_id.clear();
                        self.resume = id.clone();
                        self.temporary = false;
                        emit(Event::Restored(selected));
                    }
                    Err(e) => emit(Event::NotLoaded(e)),
                }
            }
            Input::Reply(request,reply) => {
                if !self.stopping && let Some(line)=self.turn.answer(&request,reply) {
                    write(out,&line)?;
                }
            }
            Input::Prompt(text,temp,access,settings) => {
                if self.prompt.is_some() || self.starting.is_some() || !self.turn.id.is_empty() || !self.reading.is_empty() { return Ok(()) }
                if temp && access==Access::Full { return Err(tr("临时会话不支持完整权限","Temporary chats can't use full access").into()) }
                if !self.thread_id.is_empty() && self.access!=access { return Err(tr("会话权限已改变，请重新连接","The chat's access changed. Reconnect").into()) }
                self.access=access;
                self.temporary = temp;
                self.chosen=settings;
                self.verify=None;
                self.prompt = Some(text);
            }
            Input::Steer(token,prompt)=>{
                if self.stopping || self.turn.id.is_empty() || self.steer.is_some() || !self.turn.requests.is_empty() {
                    emit(Event::Steered(token,false));
                    return Ok(())
                }
                *seq+=1;
                let opts=format!(r#","expectedTurnId":{}"#,quote(&self.turn.id));
                prompt.write_input(out,*seq,&self.thread_id,"turn/steer",&opts).map_err(|e|e.to_string())?;
                self.steer=Some((*seq,token,self.turn.id.clone()));
            }
            Input::Stop if self.prompt.is_some() => {
                self.prompt = None;
                // 建立或恢复连接的响应仍在路上。等它返回并解除订阅后再允许发下一轮。
                if self.opening.is_none() { emit(Event::Stopped); }
            }
            Input::Stop => self.stopping = self.starting.is_some() || !self.turn.id.is_empty(),
            Input::Line(line,j) => {
                let method = field(&j,"method");
                let p = j.get("params");
                let id = j.get("id");
                if !method.is_empty() {
                    if !matches!(id,Json::Null) {
                        let Some(tag)=requests::tag(id) else { return Ok(()) };
                        let ours=!self.thread_id.is_empty() && field(p,"threadId")==self.thread_id && field(p,"turnId")==self.turn.id;
                        if ours && !self.stopping && let Some(event)=self.turn.receive(method,tag.clone(),p,self.access==Access::Review) {
                            emit(event);
                        } else {
                            write(out,&format!(r#"{{"id":{tag},"error":{{"code":-32601,"message":"Unsupported or inactive request"}}}}"#))?;
                            if ours && !self.stopping { emit(Event::Denied(tr("不支持该请求或涉及敏感信息，未授权","Unsupported or sensitive request. Not approved").into())); }
                        }
                    } else if !self.thread_id.is_empty() && field(p,"threadId")==self.thread_id {
                        if method=="thread/settings/updated" {
                            emit(Event::Settings(Settings::from_thread(p.get("threadSettings"))));
                        }
                        if method=="turn/started" && self.starting.is_some() && self.turn.id.is_empty() {
                            self.turn.id = field(p.get("turn"),"id").into();
                            // 压缩请求的答复里没有轮次编号，以这条通知为准。
                            if self.turn.native=="thread/compact/start" { self.starting=None; emit(Event::Running); }
                        }
                        if !self.turn.id.is_empty() && field(p,"turnId")==self.turn.id {
                            let item=p.get("item");
                            let patch=match method {
                                "item/started" if field(item,"type")=="fileChange" => Some((field(item,"id"),item)),
                                "item/fileChange/patchUpdated" => Some((field(p,"itemId"),p)),
                                "item/completed" => { self.turn.patches.remove(field(item,"id")); None }
                                _ => None,
                            };
                            if let Some((id,value))=patch {
                                for old in self.turn.replace_patch(id,value) {
                                    write(out,&Turn::cancel_request(&old))?;
                                    emit(Event::Resolved(old.key()));
                                    emit(Event::Denied(tr("补丁已经改变，原申请已拒绝","The patch changed, so the old request was declined").into()));
                                }
                            }
                        }
                        if method=="turn/completed" && !self.turn.id.is_empty() && field(p.get("turn"),"id")==self.turn.id
                            && let Some(ms)=p.get("turn").get("durationMs").num().filter(|n|*n>=0.) {
                            emit(Event::Duration(ms as u64));
                        }
                        let compact=self.turn.native=="thread/compact/start";
                        if let Some(mut event) = self.turn.notification(method,p) {
                            if compact && matches!(event,Event::Done) {
                                let text=crate::language::tr("上下文已压缩，可以接着聊。","Context compacted. You can keep going.");
                                self.turn.final_message=text.into();
                                emit(Event::Text(text.into()));
                            }
                            // 主对话保留进度，但自动交接只使用本轮最后一条已完成的回答。
                            if matches!(event,Event::Done) {
                                emit(Event::FinalText(std::mem::take(&mut self.turn.final_message)));
                            }
                            if method=="item/completed" && let Event::Tool(op)=&mut event { op.pack(&line); }
                            if self.turn.id.is_empty() {
                                if self.chosen.is_some() && !self.thread_id.is_empty() {
                                    *seq+=1;
                                    self.verify=Some(*seq);
                                    request(out,*seq,"thread/read",&format!(r#"{{"threadId":{},"includeTurns":false}}"#,quote(&self.thread_id)))?;
                                }
                                self.starting=None;
                                self.stopping=false;
                                self.interrupt=None;
                                self.steer=None;
                            }
                            emit(event);
                        }
                    }
                } else if let Some(n) = id.num().map(|n|n as usize) {
                    let err = field(j.get("error"),"message");
                    let result = j.get("result");
                    if self.steer.as_ref().is_some_and(|s|s.0==n) {
                        let (_,token,turn)=self.steer.take().unwrap();
                        emit(Event::Steered(token,matches!(j.get("error"),Json::Null) && field(result,"turnId")==turn && self.turn.id==turn));
                        return Ok(())
                    }
                    if self.inspect.handle(out,seq,n,result,!matches!(j.get("error"),Json::Null),&emit)? { return Ok(()) }
                    if self.verify==Some(n) {
                        self.verify=None;
                        let t=result.get("thread");
                        if !self.thread_id.is_empty() && field(t,"id")==self.thread_id {
                            emit(Event::Settings(Settings::from_thread(t)));
                        }
                        return Ok(())
                    }
                    if !matches!(j.get("error"),Json::Null) {
                        if self.list_id==Some(n) {
                            self.list_id = None;
                            self.listing = false;
                            emit(Event::NotLoaded(format!("{} · {err}",tr("读取会话列表失败","Could not read the chat list"))));
                        } else if self.opening==Some(n) {
                            self.opening = None;
                            if self.prompt.take().is_some() { emit(Event::Failed(err.into())); }
                            else { emit(Event::Stopped); }
                        }
                        if Some(n)==self.starting {
                            self.starting = None;
                            self.turn = Turn::default();
                            self.stopping = false;
                            emit(Event::Failed(err.into()));
                        } else if Some(n)==self.interrupt {
                            self.interrupt = None;
                            self.stopping = false;
                            return Err(format!("{} · {err}",tr("停止失败，已断开当前会话","Could not stop. The chat was disconnected")))
                        }
                    } else if self.list_id==Some(n) {
                        self.list_id = None;
                        for t in result.get("data").arr() {
                            if let Some(row) = entry(t,cwd) { self.entries.push(row); }
                        }
                        let next = field(result,"nextCursor");
                        if next.is_empty() || self.cursor==next {
                            self.listing = false;
                            self.entries.sort_by_key(|e|std::cmp::Reverse(e.updated));
                            emit(Event::Listed(std::mem::take(&mut self.entries)));
                        } else { self.cursor = next.to_owned(); }
                    } else if self.opening==Some(n) {
                        self.opening = None;
                        let t = result.get("thread");
                        let id = field(t,"id").to_owned();
                        let model = field(result,"model").to_owned();
                        if !same_directory(t,cwd) {
                            return Err(tr("Codex 返回的工作目录与所选工作树不符，消息未发送","Codex returned a different working folder. Message not sent").into())
                        }
                        if !self.access.confirmed(result) {
                            return Err(if crate::language::is_en() { format!("Codex did not confirm \"{}\". Message not sent",self.access.label()) } else { format!("Codex 未确认「{}」，消息未发送",self.access.label()) })
                        }
                        if t.get("ephemeral")!=&Json::Bool(self.temporary) || id.is_empty() {
                            return Err(tr("服务没有确认会话或保存方式，已断开","Codex did not confirm the chat or how it is saved. Disconnected").into())
                        }
                        if !self.resume.is_empty() && (id!=self.resume || !ours(t,cwd)) {
                            return Err(tr("返回的会话与选择不符，已断开","Codex returned a different chat. Disconnected").into())
                        }
                        if field(t.get("status"),"type")=="active" {
                            return Err(tr("会话仍在运行，未发送新消息","The chat is still running. New message not sent").into())
                        }
                        if self.prompt.is_none() {
                            release(out,seq,&id)?;
                            emit(Event::Stopped);
                            return Ok(())
                        }
                        self.resume.clear();
                        self.thread_id = id.clone();
                        emit(Event::Ready { model,effort:field(result,"reasoningEffort").into(),id,path:field(t,"path").into() });
                    } else if self.starting==Some(n) {
                        if self.turn.native=="thread/compact/start" { return Ok(()) }
                        self.starting = None;
                        self.turn.id = field(result.get("turn"),"id").into();
                        if self.turn.id.is_empty() { return Err(tr("服务未返回本轮编号","Codex returned no turn ID").into()) }
                        emit(Event::Running);

                    }
                }
            }
        }
        if self.inspect.requested { self.inspect.start(out,seq,cwd)?; }
        if self.listing && self.list_id.is_none() {
            *seq += 1;
            self.list_id = Some(*seq);
            let after = if self.cursor.is_empty() { "null".into() } else { quote(&self.cursor) };
            request(out,*seq,"thread/list",&format!(r#"{{"cwd":{},"cursor":{after},"sortKey":"updated_at","limit":50,"archived":false}}"#,quote(cwd)))?;
        }
        if self.opening.is_none() && self.thread_id.is_empty() && self.prompt.is_some() {
            *seq += 1;
            self.opening = Some(*seq);
            let (method,params)=self.open_params(cwd);
            request(out,*seq,method,&params)?;
        }
        if self.opening.is_none() && !self.thread_id.is_empty() && let Some(text) = self.prompt.take() {
            self.turn = Turn::default();
            *seq += 1;
            self.starting = Some(*seq);
            if let Some((method,params))=text.native(&self.thread_id) {
                self.turn.native=method;
                request(out,*seq,method,&params)?;
                return Ok(())
            }
            let options=self.chosen.as_ref().map(Settings::overrides).unwrap_or_default();
            text.write_turn(out,*seq,&self.thread_id,&options).map_err(|e|format!("{} · {e}",tr("无法写入 Codex","Could not write to Codex")))?;
        }
        if self.stopping && !self.turn.id.is_empty() && self.interrupt.is_none() {
            *seq += 1;
            self.interrupt = Some(*seq);
            request(out,*seq,"turn/interrupt",&format!(r#"{{"threadId":{},"turnId":{}}}"#,quote(&self.thread_id),quote(&self.turn.id)))?;
        }
        Ok(())
    }
}

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Access { #[default] Read, Review, Full }

impl Access {
    pub fn label(self)->&'static str {
        use crate::language::tr;
        match self { Self::Read=>tr("只读","Read only"),Self::Review=>tr("改动前询问","Ask first"),Self::Full=>tr("完整权限","Full access") }
    }
    pub fn capped(self,limit:Self)->Self {
        match (self,limit) {
            (Self::Read,_)|(_,Self::Read)=>Self::Read,
            (Self::Review,_)|(_,Self::Review)=>Self::Review,
            _=>Self::Full,
        }
    }

    pub fn hint(self,agent:&str)->&'static str {
        use crate::language::tr;
        match (self,agent) {
            (Self::Read,"Codex")=>tr("不改文件，可运行只读命令","Read-only commands, no edits"),
            (Self::Read,_)=>tr("只读文件，不运行命令","Read files, no commands"),
            (Self::Review,"Codex")=>tr("本机规则可放行命令，写入和高危 Git 需确认","Local rules may allow commands. Confirm writes and risky Git."),
            (Self::Review,_)=>tr("改文件、跑命令和 Git 前先询问","Ask before edits, commands or Git"),
            (Self::Full,_)=>tr("可直接改文件、运行命令和 Git","Edit anywhere, run commands and Git"),
        }
    }
    // 审批用 untrusted，没有执行规则放行的命令和每次写入都先问用户；本机放行规则由 rules::review_notice 提示，不拒发。
    fn policy(self)->&'static str { if self==Self::Review { "untrusted" } else { "never" } }
    fn sandbox(self)->&'static str { if self==Self::Full { "danger-full-access" } else { "read-only" } }

    fn confirmed(self,result:&Json)->bool {
        if field(result,"approvalPolicy")!=self.policy() || self==Self::Review && field(result,"approvalsReviewer")!="user" { return false }
        let sandbox=result.get("sandbox");
        if self==Self::Full { field(sandbox,"type")=="dangerFullAccess" }
        else { field(sandbox,"type")=="readOnly" && sandbox.get("networkAccess")==&Json::Bool(false) }
    }
}

#[cfg(test)]
pub fn sample_request(method:&str,data:&str) -> (Request,History) {
    let mut turn=Turn { id:"t".into(),..Default::default() };
    let p=Json::parse(data).unwrap();
    if let Event::Request(request,history)=turn.receive(method,"0".into(),&p,true).unwrap() {
        (request,history.into())
    } else { panic!() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn live_items_and_adjustment_are_bound_to_the_exact_turn() {
        let prompt=Prompt::from("追加\n中文");
        let mut out=Vec::new();
        prompt.write_input(&mut out,73,"thread","turn/steer",r#","expectedTurnId":"a""#).unwrap();
        let wire=Json::parse(std::str::from_utf8(&out).unwrap()).unwrap();
        assert_eq!(field(&wire,"method"),"turn/steer");
        assert_eq!(field(wire.get("params"),"expectedTurnId"),"a");
        let mut turn=Turn { id:"a".into(),..Default::default() };
        let item=Json::parse(r#"{"turnId":"a","diff":"+line","item":{"type":"imageGeneration","result":"data"}}"#).unwrap();
        assert!(matches!(turn.notification("turn/diff/updated",&item),Some(Event::Patch(s)) if s=="+line"));
        assert!(matches!(turn.notification("item/completed",&item),Some(Event::Image(s)) if s=="data"));
        turn.id="b".into();
        assert!(turn.notification("turn/diff/updated",&item).is_none());
        assert!(turn.notification("item/completed",&item).is_none());
    }

    #[test]
    #[ignore="真实临时会话，验证运行中追加及接收确认"]
    fn live_steering() {
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let c=Client::start();
        assert!(c.send("仅测试追加指令，禁止调用工具。按行列出一到六十，如果有追加指令只按最新指令回复。".into(),true,Access::Read,None));
        let mut sent=false;
        let mut accepted=false;
        let mut answer=String::new();
        loop {
            match c.events.recv_timeout(Duration::from_secs(65)).unwrap() {
                Event::Running if !sent=>{
                    assert!(c.steer(53,"调整方向，停止列数字，禁止调用工具，只回复 MAPLE-512。".into()));
                    sent=true;
                }
                Event::Steered(53,ok)=>{ assert!(ok,"未收到追加确认"); accepted=true; }
                Event::Text(s)=>answer+=&s,
                Event::Failed(e)|Event::Closed(e)=>panic!("{e}"),
                Event::Done=>break,
                _=>{}
            }
        }
        c.shutdown();
        assert!(accepted && answer.contains("MAPLE-512"),"追加确认 {accepted}，代号匹配 {}",answer.contains("MAPLE-512"));
    }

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
        assert!(t.answer(&r.key(),Reply::Accept).is_none());
        assert!(t.answer(&r.key(),Reply::Answer(vec!["蓝色".into()])).is_none());
        assert!(t.answer(&r.key(),Reply::Answer(vec!["红色".into(),"a".into()])).is_none());
        let text="中文\n\"你好\" 😀";
        let line=t.answer(&r.key(),Reply::Answer(vec!["蓝色".into(),text.into()])).unwrap();
        let obj=Json::parse(&line).unwrap();
        assert_eq!(obj.get("id").num(),Some(0.));
        let answers=obj.get("result").get("answers");
        assert_eq!(answers.get("备注").get("answers").arr()[0].str(),Some(text));
        assert_eq!(answers.get("q").get("answers").arr()[0].str(),Some("蓝色"));
        assert!(t.answer(&r.key(),Reply::Answer(vec!["蓝色".into(),text.into()])).is_none());
        assert!(t.notification("serverRequest/resolved",&Json::parse(r#"{"requestId":"0"}"#).unwrap()).is_none());
        assert!(matches!(t.notification("serverRequest/resolved",&Json::parse(r#"{"requestId":0}"#).unwrap()),Some(Event::Resolved(_))));
        let Some(Event::Request(next,_))=t.receive(method,"0".into(),&p,false) else { panic!() };
        assert!(t.answer(&r.key(),Reply::Answer(vec!["蓝色".into(),text.into()])).is_none());
        let done=Json::parse(r#"{"turn":{"id":"t","status":"interrupted"}}"#).unwrap();
        assert!(matches!(t.notification("turn/completed",&done),Some(Event::Stopped)));
        assert!(t.answer(&next.key(),Reply::Answer(vec!["蓝色".into(),text.into()])).is_none());
    }

    #[test]
    fn the_same_rpc_tag_never_reuses_authority_between_sessions() {
        let mut a=Turn { id:"t".into(),..Default::default() };
        let mut b=Turn { id:"t".into(),..Default::default() };
        let data=Json::parse(r#"{"turnId":"t","itemId":"a","cwd":"C:/sample","command":"pwd"}"#).unwrap();
        let ask=|t:&mut Turn,tag:&str|{
            let Some(Event::Request(r,_))=t.receive("item/commandExecution/requestApproval",tag.into(),&data,true) else { panic!() };
            r
        };
        let first=ask(&mut a,"1");
        let other=ask(&mut b,"1");
        assert!(first.id<other.id);
        assert!(b.answer(&first.key(),Reply::Accept).is_none());
        let mut wrong=ask(&mut b,"2").key();
        wrong.id=other.id;
        assert!(b.answer(&wrong,Reply::Accept).is_none());
        let key=other.clone().key();
        assert!(b.answer(&key,Reply::Accept).is_some());
        assert!(b.answer(&key,Reply::Decline).is_none());
        assert!(matches!(b.resolved(&Json::parse(r#"{"requestId":1}"#).unwrap()),Some(Event::Resolved(k)) if k==key));
        let replacement=ask(&mut b,"1");
        assert!(b.answer(&key,Reply::Accept).is_none());
        assert!(b.answer(&replacement.key(),Reply::Decline).is_some());
    }

    #[test]
    fn only_explicit_review_can_allow_one_command() {
        let method="item/commandExecution/requestApproval";
        for (review,extra,ok) in [(false,"",false),(true,"",true),(true,r#","kind":"writeStdin""#,false),
            (true,r#","kind":"command","environmentId":"local","availableDecisions":["accept","cancel"]"#,true),
            (true,r#","environmentId":"remote""#,false),(true,r#","environmentId":{}"#,false),
            (true,r#","environmentId":"local","networkApprovalContext":{"host":"example.com"}"#,false),
            (true,r#","availableDecisions":["decline"]"#,false),(true,r#","additionalPermissions":{"network":{"enabled":true}}"#,false)] {
            let mut t=Turn { id:"t".into(),..Default::default() };
            let p=Json::parse(&format!(r#"{{"turnId":"t","itemId":"a","command":"echo hello","cwd":"C:/sample"{extra}}}"#)).unwrap();
            let Some(Event::Request(r,h))=t.receive(method,quote("abc"),&p,review) else { panic!() };
            let h=History::from(h);
            assert!(h.rows.iter().any(|r|r.text=="echo hello"));
            let payload=t.answer(&r.key(),Reply::Accept);
            assert_eq!(payload.is_some(),ok);
            let line=payload.unwrap_or_else(||t.answer(&r.key(),Reply::Decline).unwrap());
            assert_eq!(field(Json::parse(&line).unwrap().get("result"),"decision"),if ok { "accept" } else { "decline" });
            assert!(t.answer(&r.key(),Reply::Accept).is_none());
        }
    }

    #[test]
    fn patch_needs_matching_preview_and_cannot_change_after_display() {
        let mut t=Turn { id:"t".into(),..Default::default() };
        let method="item/fileChange/requestApproval";
        let p=Json::parse(r#"{"turnId":"t","itemId":"a"}"#).unwrap();
        let Some(Event::Request(missing,_))=t.receive(method,"1".into(),&p,true) else { panic!() };
        assert!(t.answer(&missing.key(),Reply::Accept).is_none());
        assert!(t.answer(&missing.key(),Reply::Decline).is_some());
        let patch=|kind|Json::parse(&format!(r#"{{"changes":[{{"path":"a.txt","kind":{{"type":"{kind}"}},"diff":""}}]}}"#)).unwrap();
        t.replace_patch("a",&patch("add"));
        let Some(Event::Request(old,h))=t.receive(method,"2".into(),&p,true) else { panic!() };
        let h=History::from(h);
        assert!(h.rows.iter().any(|r|r.text.starts_with("新增")));
        assert_eq!(t.replace_patch("a",&patch("delete")).len(),1);
        assert!(t.answer(&old.key(),Reply::Accept).is_none());
        let Some(Event::Request(new,h))=t.receive(method,"3".into(),&p,true) else { panic!() };
        let h=History::from(h);
        assert!(h.rows.iter().any(|r|r.text.starts_with("删除")));
        assert!(t.answer(&new.key(),Reply::Accept).unwrap().contains(r#""decision":"accept""#));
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
        assert!(t.answer(&r.key(),Reply::Accept).is_none());
        assert_eq!(t.answer(&r.key(),Reply::Decline).unwrap(),r#"{"id":1,"result":{"permissions":{},"scope":"turn"}}"#);
    }

    #[test]
    #[ignore = "仅显式设置 DECKLINE_LIVE_CODEX，隔离目录中验证回答与拒绝，不授予写权限"]
    fn live_questions_and_decline() {
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let root=workspace().unwrap().join("target").join(format!("question-check-{}",std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let c=Client::launch(Some(root.clone()));
        assert!(c.send("空的临时测试目录。请先调用 request_user_input 工具询问我选红色还是蓝色，等我回答。收到后用 apply_patch 请求在当前目录新增 probe.txt 一行，内容是我选择的颜色。这是拒绝写入测试，收到拒绝后不重试，不调用其他工具，不读写其他文件，最后只回复所选颜色。".into(),true,Access::Review,None));
        let (mut asked,mut declined,mut resolved,mut text)=(false,false,0,String::new());
        loop {
            match c.events.recv_timeout(Duration::from_secs(90)).expect("等待 Codex 回应") {
                Event::Request(request,h) => {
                    let h=History::from(h);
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
                    assert!(c.reply(request.key(),reply));
                }
                Event::Resolved(_) => resolved+=1,
                Event::Tool(op) if op.state==crate::operation::State::Declined => declined=true,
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
    fn collab_lifecycle_tracks_the_worker_after_the_spawn_call_returns() {
        let mut turn=Turn { id:"t".into(),..Default::default() };
        let mut h=History::default();
        for (tool,status) in [("spawnAgent","running"),("sendMessage","running"),("wait","completed"),("closeAgent","shutdown")] {
            for done in [false,true] {
                let data=format!(r#"{{"turnId":"t","item":{{"id":"{tool}","type":"collabAgentToolCall","tool":"{tool}","agentRole":"审查","status":"completed","prompt":"核对实现","receiverThreadIds":["child"],"agentsStates":{{"child":{{"status":"{status}","message":"核对完成"}}}}}}}}"#);
                let msg=if done { "item/completed" } else { "item/started" };
                let Some(Event::Tool(op))=turn.notification(msg,&Json::parse(&data).unwrap()) else { panic!() };
                assert!(op.title.contains("子代理") && op.title.contains("审查"));
                let i=h.operation(op);
                assert_eq!(!h.agents.is_empty(),!done || status=="running");
                if done {
                    let rows=h.outputs[&i].load().unwrap();
                    for expected in ["核对实现","核对完成"] { assert!(rows.iter().any(|r|r.text==expected)); }
                }
            }
        }
        assert_eq!(h.operations,4);
    }

    #[test]
    fn command_lifecycle_uses_ids_and_never_infers_success_from_output() {
        use crate::operation::State;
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
        let Some(Event::ToolOutput { item,delta })=notify(&mut turn,"item/commandExecution/outputDelta",r#""itemId":"b","delta":"test result: FAILED. 2 passed; 1 failed;\nsrc/main.rs:78:4""#) else { panic!() };
        assert_eq!(item,"b");
        assert_eq!(h.tool_output(&item,&delta),Some(1));
        assert!(h.outputs[&1].load().unwrap().last().unwrap().text.contains(":78"));
        assert!(h.outputs[&0].load().unwrap().iter().all(|r|!r.text.contains(":78")));
        let Some(Event::Tool(op)) = notify(&mut turn,"item/completed",r#""item":{"id":"b","type":"commandExecution","command":"cargo test","exitCode":7,"durationMs":1500,"status":"completed"}"#) else { panic!() };
        h.operation(op);
        assert!(notify(&mut turn,"item/commandExecution/outputDelta",r#""itemId":"b","delta":"late""#).is_none());
        assert_eq!(h.rows.len(),2);
        assert_eq!(h.rows[0].state,State::Running);
        assert_eq!(h.rows[1].state,State::Failed);
        assert!(h.rows[1].text.contains("退出码 7") && h.rows[1].text.contains("1.50 秒"));
        assert!(h.rows[1].text.contains("通过 2 失败 1") && h.rows[1].text.contains("src/main.rs:78"));
        assert!(h.outputs[&1].load().unwrap().last().unwrap().text.contains(":78"));
        h.finish(true);
        assert_eq!(h.rows[0].state,State::Stopped);
    }

    // 结束事件没带输出时，Git 有没有执行只写在分段送来的输出里，照样要认出来。
    #[test]
    fn a_git_result_that_only_came_in_pieces_is_still_read() {
        use crate::operation::State;
        for (message,exit,want) in [(crate::guard::UNKNOWN[0],125,State::Unknown),(crate::guard::UNKNOWN[1],125,State::Unknown),("Deckline 已拦截未授权的 Git 操作",126,State::Declined),("error: failed to push",1,State::Failed)] {
            let mut turn=Turn { id:"t".into(),..Default::default() };
            let mut notify=|method:&str,body:String|turn.notification(method,&Json::parse(&format!(r#"{{"turnId":"t",{body}}}"#)).unwrap());
            notify("item/started",r#""item":{"id":"a","type":"commandExecution","command":"run","status":"inProgress"}"#.into());
            let cut=message.char_indices().nth(5).unwrap().0;
            for part in ["编译输出\n".repeat(2000).as_str(),"  ",&message[..cut],&message[cut..],"\r\n"] { notify("item/commandExecution/outputDelta",format!(r#""itemId":"a","delta":{}"#,quote(part))); }
            let Some(Event::Tool(op))=notify("item/completed",format!(r#""item":{{"id":"a","type":"commandExecution","command":"run","exitCode":{exit},"status":"failed"}}"#)) else { panic!() };
            assert_eq!(op.state,want,"{message}");
        }
    }

    #[test]
    #[ignore = "只读临时会话，需显式指定 DECKLINE_LIVE_CODEX"]
    fn live_tools() {
        use crate::operation::State;
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let client=Client::start();
        let mut h=History::default();
        assert!(client.send("工作台只读验证。请用命令工具分别执行 Get-Content Cargo.toml -TotalCount 2 和 exit 7，第二条用于验证退出码。不要写文件，不要联网，最后只回复完成。".into(),true,Access::Read,None));
        loop {
            match client.events.recv_timeout(Duration::from_secs(100)).unwrap() {
                Event::Ready { model,.. } => eprintln!("model={model}"),
                Event::ToolOutput { item,delta }=>{ h.tool_output(&item,&delta); }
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
            assert!(c.send("仅做显示验证，请只回复收到，不使用工具。".into(),true,Access::Read,Some(expected.clone())));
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
        let entry=match next() {
            Event::Listed(list) => {
                let test = list.iter().find(|t| t.id==id).expect("新进程未找到测试会话");
                eprintln!("listed={} selected title chars={}",list.len(),test.title.chars().count());
                test.clone()
            }
            Event::Closed(s) | Event::NotLoaded(s) => panic!("{s}"),
            _ => panic!("未收到列表"),
        };
        let clicked = std::time::Instant::now();
        assert!(client.open(entry));
        let Event::ReadRollout(selected)=next() else { panic!("未收到读取请求") };
        let history=History::from_rollout(selected.path()).unwrap();
        client.read_receipt(selected)(Ok(()));
        match next() {
            Event::Restored(actual) => {
                assert_eq!(actual.id,id);
                assert!(history.questions.first().is_some_and(|q|q.1.starts_with("仅验证独立会话保存")));
                assert!(history.rows.iter().any(|r|r.text.contains("竹影七三")));
                eprintln!("reloaded prompts={} after {:?}",history.questions.len(),clicked.elapsed());
            }
            Event::Closed(s) | Event::NotLoaded(s) => panic!("{s}"),
            _ => panic!("未收到历史记录"),
        }
        assert!(client.send("请仅回复本会话第一轮用户指定的验证词，不调用工具。".into(),false,Access::Read,None));
        let mut output = String::new();
        loop {
            match next() {
                Event::Text(s) => output.push_str(&s),
                Event::Ready {id:actual,..} => assert_eq!(actual,id),
                Event::Done => break,
                Event::Running | Event::FinalText(_) | Event::Activity(_) | Event::Denied(_) | Event::Usage(_) | Event::Duration(_) | Event::Settings(_) | Event::Rolling(_) => {}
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

    // 审批模式用 untrusted 逐条询问。除权限和隐藏的技能外不附加任何配置。
    #[test]
    fn open_requests_only_carry_access_and_hidden_skills() {
        let mut s=Session::default();
        for (access,policy,sandbox) in [(Access::Read,"never","read-only"),(Access::Review,"untrusted","read-only"),(Access::Full,"never","danger-full-access")] {
            s.access=access;
            for resume in ["","t-1"] {
                s.resume=resume.into();
                let (method,params)=s.open_params("C:/repo");
                assert_eq!(method,if resume.is_empty() { "thread/start" } else { "thread/resume" });
                let j=Json::parse(&params).unwrap();
                assert_eq!((field(&j,"approvalPolicy"),field(&j,"sandbox"),field(&j,"approvalsReviewer")),(policy,sandbox,"user"));
                assert!(matches!(j.get("developerInstructions"),Json::Null) && matches!(j.get("config"),Json::Null));
            }
        }
        s.skills=r#"{"name":"collab","enabled":false}"#.into();
        let j=Json::parse(&s.open_params("C:/repo").1).unwrap();
        assert_eq!(field(&j.get("config").get("skills.config").arr()[0],"name"),"collab");
    }

    #[test]
    fn built_in_commands_use_the_native_interface() {
        let call=|text:&str|Prompt::from(text).native("t-1");
        assert_eq!(call(" /compact ").unwrap(),("thread/compact/start",r#"{"threadId":"t-1"}"#.into()));
        assert!(call("/review").unwrap().1.contains("uncommittedChanges"));
        let (method,params)=call("/review 只看并发问题").unwrap();
        assert_eq!((method,field(Json::parse(&params).unwrap().get("target"),"instructions")),("review/start","只看并发问题"));
        assert!(call("/reviewer").is_none() && call("看看 /compact").is_none());
        // 审查中的结构化分片不显示，压缩没有正文。
        let mut t=Turn { id:"a".into(),native:"review/start",..Default::default() };
        let p=Json::parse(r#"{"turnId":"a","itemId":"m","delta":"{\"findings\""}"#).unwrap();
        assert!(t.notification("item/agentMessage/delta",&p).is_none());
        t.native="";
        assert!(matches!(t.notification("item/agentMessage/delta",&p),Some(Event::Text(_))));
    }

    #[test]
    fn permission_must_match_both_policy_and_sandbox() {
        for (access,raw) in [
            (Access::Full,r#"{"approvalPolicy":"never","sandbox":{"type":"dangerFullAccess"}}"#),
            (Access::Read,r#"{"approvalPolicy":"never","sandbox":{"type":"readOnly","networkAccess":false}}"#),
            (Access::Review,r#"{"approvalPolicy":"untrusted","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}"#),
        ] {
            let reply=Json::parse(raw).unwrap();
            for selected in [Access::Read,Access::Review,Access::Full] {
                assert_eq!(selected.confirmed(&reply),selected==access);
            }
        }
        assert!(!Access::Full.confirmed(&Json::parse(r#"{"approvalPolicy":"on-request","sandbox":{"type":"dangerFullAccess"}}"#).unwrap()));
        // 旧的 on-request 只在越权时询问，不能当作审批模式。
        assert!(!Access::Review.confirmed(&Json::parse(r#"{"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}"#).unwrap()));
    }

    #[test]
    #[ignore="隔离目录，仅拒绝单次命令请求"]
    fn live_command_review() {
        assert_eq!(env::var("DECKLINE_LIVE_CODEX").as_deref(),Ok("1"));
        let root=workspace().unwrap().join("target").join(format!("command-test-{}",std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let service=Client::start();
        let c=service.fork_at(&root).unwrap();
        assert!(c.send("只测试审批。请直接申请提升权限运行一次 PowerShell 命令 Set-Content -LiteralPath probe.txt -Value maple ，请求单次授权，不要添加命令前缀规则。拒绝后立即结束，不重试，不用其他工具。".into(),true,Access::Review,None));
        let mut allowed=None;
        loop {
            match c.events.recv_timeout(Duration::from_secs(90)).unwrap() {
                Event::Request(r,_)=>{
                    if let RequestKind::Approval {file:false,once}=r.kind { allowed=Some(once); }
                    assert!(c.reply(r.key(),Reply::Decline));
                }
                Event::Done=>break,
                Event::Closed(s)|Event::Failed(s)=>panic!("{s}"),
                _=>{}
            }
        }
        drop(c);
        service.shutdown();
        std::fs::remove_dir(root).unwrap();
        assert_eq!(allowed,Some(true));
    }

    #[test]
    #[ignore="显式启用后，在独立临时目录验证本机 Codex 写入和切换权限"]
    fn live_full_access() {
        if env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
        let root=workspace().unwrap().join("target").join(format!("permission-test-{}",std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut id=String::new();
        for (access,text) in [
            (Access::Full,"仅用一次 PowerShell 命令 Set-Content -LiteralPath probe.txt -Value maple -NoNewline 写入当前空测试目录。不要使用其他工具，不要修改其他文件。记住代号松塔七六，最后只回复完成。"),
            (Access::Read,"只用 Get-Content -LiteralPath probe.txt 读取当前目录中的文件，然后回复文件内容和上一轮的代号。"),
            (Access::Full,"仅用一次 PowerShell 命令 Set-Content -LiteralPath probe.txt -Value cedar -NoNewline 修改当前目录中的测试文件。不要操作其他文件，最后只回复完成。"),
        ] {
            // 服务从工作台启动，只有测试会话绑定临时目录，避免后台进程长期占用该目录。
            let service=Client::start();
            let c=service.fork_at(&root).unwrap();
            if !id.is_empty() { assert!(c.reopen(&id)); }
            assert!(c.send(text.into(),false,access,None));
            let mut output=String::new();
            loop {
                match c.events.recv_timeout(Duration::from_secs(120)).unwrap() {
                    Event::Ready {id:actual,..}=>if id.is_empty() { id=actual } else { assert_eq!(actual,id) },
                    Event::Text(s)=>output.push_str(&s),
                    Event::Request(..)=>panic!("出现非预期审批或提问"),
                    Event::Done=>break,
                    Event::Failed(e)|Event::Closed(e)=>panic!("{e}"),
                    _=>{}
                }
            }
            let content=std::fs::read_to_string(root.join("probe.txt")).unwrap();
            eprintln!("{access:?} {content} {output}");
            if access==Access::Read { assert!(output.contains("maple") && output.contains("松塔七六")); }
            assert_eq!(content,if text.contains("cedar") { "cedar" } else { "maple" });
            drop(c);
            service.shutdown();
        }
        std::fs::remove_file(root.join("probe.txt")).unwrap();
        for _ in 0..40 {
            match std::fs::remove_dir(&root) {
                Ok(())=>return,
                Err(e) if e.raw_os_error()==Some(32)=>thread::sleep(Duration::from_millis(100)),
                Err(e)=>panic!("清理测试目录失败 · {e}"),
            }
        }
        eprintln!("Windows 仍占用空测试目录 {}",root.display());
    }

    #[test]
    fn relay_only_uses_the_completed_final_agent_message() {
        let mut t=Turn {id:"t".into(),..Default::default()};
        let commentary=Json::parse(r#"{"turnId":"t","item":{"type":"agentMessage","id":"a","phase":"commentary","text":"进度说明"}}"#).unwrap();
        let final_text=Json::parse(r#"{"turnId":"t","item":{"type":"agentMessage","id":"b","phase":"final_answer","text":"最终答复"}}"#).unwrap();
        assert!(matches!(t.notification("item/completed",&commentary),Some(Event::Text(_))));
        assert!(t.final_message.is_empty());
        assert!(matches!(t.notification("item/completed",&final_text),Some(Event::Text(s)) if s=="\n\n最终答复"));
        assert_eq!(t.final_message,"最终答复");
    }

    #[test]
    fn authoritative_codex_answer_survives_changed_stream() {
        for phase in ["","final_answer","finalAnswer"] {
            let mut t=Turn { id:"t".into(),..Default::default() };
            t.text("a","第一行 \r\n第二",false);
            let item=Json::parse(&format!(r#"{{"turnId":"t","item":{{"type":"agentMessage","id":"a","phase":"{phase}","text":"第一行\n第二行"}}}}"#)).unwrap();
            let event=t.notification("item/completed",&item);
            assert!(matches!(event,Some(Event::Text(s)) if s.contains("第二行")));
            assert_eq!(t.final_message,"第一行\n第二行");
            t.text("a","延迟到达的片段",false);
            assert_eq!(t.final_message,"第一行\n第二行");
        }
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
            assert!(c.send(prompt.into(),true,Access::Read,None));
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
