//! 每条 Claude 会话只在用户提交时启动。临时会话纯文字，项目会话可按原编号恢复。
use crate::codex::{Access,Reply,Request};
mod approval;
mod checks;
use checks::Checks;
pub mod usage;
use crate::codex::usage::{Model,Settings};
use crate::{claude_exe,codex::Event,json::{Json,quote},history::operation::{Operation,State}};
pub mod project;
use project::Project;
use std::sync::Arc;
use std::{
    io::{BufRead,BufReader,Write},os::windows::process::CommandExt,
    process::{Command,Stdio},sync::mpsc::{self,Sender,Receiver,TryRecvError},
    thread,time::{Duration,Instant},
};

enum Input {
    Send(String,String), Reply(Arc<Request>,Reply), Checked(Arc<Request>,Result<(),&'static str>),
    Stop, Close, Line(String), Lost,
}

struct Worker {
    tx:Sender<Input>,
    events:Receiver<Event>,
    thread:Option<thread::JoinHandle<()>>,
}

// 关闭标签与立即从历史重开可能落在同一帧。按编号交接退出线程，等待只发生在后台。
thread_local! {
    static CLOSING:std::cell::RefCell<std::collections::HashMap<String,thread::JoinHandle<()>>>=Default::default();
}

#[derive(Default)]
pub struct Session {
    pub dispatch:Option<crate::dispatch::Endpoint>,
    worker:Option<Worker>,
    notify:Option<Arc<dyn Fn(usize)+Send+Sync>>,
    pub generation:usize,
    pub project:Option<Project>,
    sleeping:Option<thread::JoinHandle<()>>,
    pub exit_pending:bool,
    pub model:String,
    pub settings:Settings,
}

const MODELS:[(&str,&str);4]=[("opus","Opus"),("sonnet","Sonnet"),("fable","Fable"),("haiku","Haiku")];
const LEVELS:[&str;5]=["low","medium","high","xhigh","max"];

// 每个模型的上下文窗口只在轮次结束时返回。记在进程内，后续会话在运行中就能算出占比。
fn windows()->&'static std::sync::Mutex<std::collections::HashMap<String,u64>> {
    static WINDOWS:std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String,u64>>>=std::sync::OnceLock::new();
    WINDOWS.get_or_init(Default::default)
}
fn window(model:&str)->u64 { windows().lock().ok().and_then(|m|m.get(model).copied()).unwrap_or(0) }

// 启动参数禁用了用户设置，未选择时补上用户在 Claude 设置里的模型和推理档位，界面也能显示。
fn user_defaults(j:&Json)->Settings {
    let model=j.get("model").str().filter(|m|!m.starts_with('-') && m.len()<=64 &&
        m.bytes().all(|b|b.is_ascii_alphanumeric() || b"-._[]".contains(&b))).unwrap_or("");
    let effort=j.get("effortLevel").str().filter(|e|LEVELS.contains(e)).unwrap_or("");
    Settings { model:model.into(),effort:effort.into() }
}

fn defaults()->Settings {
    std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).filter(|p|p.is_absolute())
        .and_then(|home|std::fs::read_to_string(home.join(".claude/settings.json")).ok())
        .and_then(|s|Json::parse(s.trim_start_matches('\u{feff}'))).map(|j|user_defaults(&j)).unwrap_or_default()
}

pub fn models()->Vec<Model> {
    MODELS.iter().map(|&(id,name)|Model { id:id.into(),name:name.into(),default:String::new(),text_only:true,
        efforts:LEVELS.map(String::from).to_vec() }).collect()
}

impl Session {
    pub fn new(notify:impl Fn(usize)+Send+Sync+'static)->Self {
        let mut session=Self::default();
        session.notify=Some(Arc::new(notify));
        session
    }
    pub fn started(&self)->bool { self.worker.is_some() }

    #[cfg(test)]
    pub fn send(&mut self,text:String)->Result<(),String> { self.submit_with_settings(text.clone(),&text,None) }

    pub fn can_switch(&self)->bool {
        !self.started() || self.project.as_ref().is_some_and(|p|p.resume)
    }

    pub fn submit_with_settings(&mut self,text:String,summary:&str,choice:Option<Settings>)->Result<(),String> {
        if let Some(choice)=choice && choice!=self.settings {
            if !self.can_switch() { return Err("请新建 Claude 会话再选择模型".into()) }
            if !MODELS.iter().any(|&(id,_)|choice.model==id) || !choice.effort.is_empty() && !LEVELS.contains(&choice.effort.as_str()) {
                return Err("请重新选择 Claude 模型和推理档位".into())
            }
            // 项目会话沿用同一个会话编号，新线程会等原进程保存完记录再恢复。
            self.sleep();
            self.settings=choice;
            self.model.clear();
        }
        if self.worker.is_none() && self.settings.model.is_empty() && self.settings.effort.is_empty() && !cfg!(test) {
            self.settings=defaults();
        }
        if self.worker.is_none() {
            let (tx,rx)=mpsc::channel();
            let (out,events)=mpsc::channel();
            let pipe=tx.clone();
            let notify=self.notify.clone();
            self.generation=self.generation.wrapping_add(1);
            let generation=self.generation;
            let project=self.project.clone();
            let dispatch=self.dispatch.clone();
            let settings=self.settings.clone();
            let closing=self.sleeping.take().or_else(||project.as_ref().and_then(|p|CLOSING.with_borrow_mut(|m|m.remove(&p.id))));
            self.exit_pending=false;
            let thread=thread::Builder::new().spawn(move || {
                if let Some(old)=closing { let _=old.join(); }
                let result=claude_exe::find().ok_or("未找到 Claude Code，请先安装并登录")
                    .and_then(|exe|run(exe,pipe,rx,&out,project.as_ref(),&settings,dispatch.as_ref()));
                if let Err(e)=result {
                    let _=out.send(Event::Closed(e.into()));
                    if let Some(notify)=notify { notify(generation); }
                }
            }).map_err(|_|"无法启动 Claude 工作线程")?;
            self.worker=Some(Worker { tx,events,thread:Some(thread) });
        }
        if self.worker.as_ref().unwrap().tx.send(Input::Send(text,summary.to_owned())).is_err() {
            self.sleep();
            return Err(if self.asleep() { "连接已断开，草稿已保留，请重新发送" } else { "Claude 已退出，请重新打开会话" }.into())
        }
        Ok(())
    }

    pub fn asleep(&self)->bool { !self.started() && self.project.as_ref().is_some_and(|p|p.resume) }

    pub fn sleep(&mut self) {
        if self.project.as_ref().is_some_and(|p|p.resume) { self.begin_shutdown(); }
    }

    pub fn begin_shutdown(&mut self) {
        self.exit_pending=false;
        if let Some(w)=self.worker.take() {
            let _=w.tx.send(Input::Close);
            self.sleeping=w.thread;
        }
    }

    pub fn stop(&self) {
        if let Some(w)=&self.worker { let _=w.tx.send(Input::Stop); }
    }

    pub fn reply(&self,request:Arc<Request>,reply:Reply)->bool {
        self.worker.as_ref().is_some_and(|w|w.tx.send(Input::Reply(request,reply)).is_ok())
    }

    pub fn next(&mut self)->Result<Event,TryRecvError> {
        let Some(w)=&self.worker else { return Err(TryRecvError::Empty) };
        let event=w.events.try_recv()?;
        if matches!(event,Event::Done) && let Some(p)=&mut self.project { p.resume=true; }
        if let Event::Rerouted(name)=&event { self.model=name.clone(); }
        Ok(event)
    }

    pub fn finish_shutdown(&mut self,limit:Instant) {
        if let Some(handle)=self.sleeping.take() {
            while !handle.is_finished() && Instant::now()<limit { thread::sleep(Duration::from_millis(5)); }
            if handle.is_finished() { let _=handle.join(); }
        }
    }

    #[cfg(test)]
    pub fn shutdown(&mut self) {
        self.begin_shutdown();
        self.finish_shutdown(Instant::now()+Duration::from_millis(1800));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.begin_shutdown();
        if let Some(p)=&self.project && let Some(handle)=self.sleeping.take() && !handle.is_finished() {
            let _=CLOSING.try_with(|m|{
                let mut map=m.borrow_mut();
                map.retain(|_,h|!h.is_finished());
                map.insert(p.id.clone(),handle);
            });
        }
    }
}

fn command(exe:std::path::PathBuf,project:Option<&Project>,checks:&Checks,settings:&Settings)->Result<Command,&'static str> {
    let mut cmd=Command::new(exe);
    cmd.creation_flags(0x08000000);
    cmd.args(["-p","--strict-mcp-config","--disable-slash-commands","--setting-sources","","--input-format","stream-json","--output-format","stream-json","--include-partial-messages","--verbose"]);
    if !settings.model.is_empty() { cmd.args(["--model",&settings.model]); }
    if !settings.effort.is_empty() { cmd.args(["--effort",&settings.effort]); }
    if let Some(p)=project { p.configure(&mut cmd,checks)?; }
    else {
        cmd.current_dir(std::env::temp_dir()).args(["--safe-mode","--tools","","--no-session-persistence",
            "--system-prompt","你是 Deckline 里的 Claude 临时对话助手。只根据本次对话中用户提供的内容作答，默认使用简体中文。你没有文件、命令或其他工具权限。不要声称已检查本地项目。"]);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    Ok(cmd)
}

fn message(text:&str)->String {
    format!(r#"{{"type":"user","message":{{"role":"user","content":{}}}}}"#,quote(text))
}

struct Call {
    index:usize,
    name:String,
    title:String,
    path:String,
    original:Option<Json>,
    reason:Option<&'static str>,
    approved:Option<bool>,
    patch:Option<String>,
}

#[derive(Default)]
struct Turn {
    project:Option<Project>,
    question:String,
    tools:std::collections::HashMap<String,Call>,
    pending:Vec<approval::Approval>,
    request_ids:std::collections::HashSet<String>,
    actions:Vec<String>,
    detail_bytes:usize,
    busy:bool,
    running:bool,
    streamed:String,
    last_input:Option<(String,u64)>,
    interrupted:Option<Instant>,
}

// 只过滤 Claude 在回复开头附带的状态。分片尚不能区分标签和正文时先暂存。
const MODE_HEADER:&str="<thinking_mode>disabled</thinking_mode>";
fn visible_reply(text:&str)->&str { text.strip_prefix(MODE_HEADER).unwrap_or(text) }

impl Turn {
    fn visible_stream(&self)->&str {
        if MODE_HEADER.starts_with(&self.streamed) { "" } else { visible_reply(&self.streamed) }
    }

    fn saved_tool(&mut self,label:&str,name:&str,title:&str,path:&str,output:&str,diff:&str)->String {
        let data=format!("[{},{},{},{},{},{}]",quote(label),quote(name),quote(title),quote(path),quote(output),quote(diff));
        if data.len()>1024*1024 || self.detail_bytes+data.len()>2*1024*1024 {
            return format!(r#"[{},{},{},"","详情超过保存上限，仅保留摘要",""]"#,quote(label),quote(name),quote(title))
        }
        self.detail_bytes+=data.len();
        data
    }

    fn tool(&mut self,j:&Json,out:&Sender<Event>)->Result<(),&'static str> {
        let kind=j.get("type").str().unwrap_or("");
        if !matches!(kind,"tool_use"|"tool_result") { return Ok(()) }
        if self.project.is_none() { return Err("临时会话不允许工具操作") }
        let op=if kind=="tool_use" {
            let id=j.get("id").str().ok_or("缺少操作编号")?;
            if self.tools.contains_key(id) { return Ok(()) }
            let input=j.get("input");
            let tool=j.get("name").str().unwrap_or("");
            let access=self.project.as_ref().unwrap().access;
            let review=access!=Access::Read;
            let (verb,field)=match tool {
                "Read"=>("读取文件","file_path"),
                "Glob"=>("查找文件","pattern"),
                "Grep"=>("搜索内容","pattern"),
                "Edit" if review=>("修改文件","file_path"),
                "Write" if review=>("写入文件","file_path"),
                "Agent"|"Task" if review=>("子代理","prompt"),
                "Bash" if review=>("运行命令","command"),
                "WebFetch" if access==Access::Full=>("访问网页","url"),
                "WebSearch" if access==Access::Full=>("搜索网页","query"),
                _=>return Err("只读会话收到了未开放的操作，已断开"),
            };
            let path=input.get(field).str().unwrap_or("");
            let name=if field=="file_path" { path.rsplit(['\\','/']).next().unwrap_or(path) } else { path };
            let title=if matches!(tool,"Agent"|"Task") {
                let role=input.get("subagent_type").str().or_else(||input.get("name").str()).unwrap_or("通用");
                let task=input.get("description").str().unwrap_or(name);
                format!("子代理 · {role} · {}",task.lines().next().unwrap_or("").chars().take(96).collect::<String>())
            } else { format!("{verb} · {}",name.lines().next().unwrap_or("").chars().take(96).collect::<String>()) };
            if !self.visible_stream().is_empty() && self.detail_bytes<2*1024*1024 {
                let text=quote(self.visible_stream());
                if self.detail_bytes+text.len()<=2*1024*1024 {
                    self.detail_bytes+=text.len();
                    self.actions.push(text);
                } else { self.actions.push(quote("中间回复过长，未保存全文")); }
            }
            self.streamed.clear();
            let index=self.actions.len();
            self.actions.push(String::new());
            let original=matches!(tool,"Agent"|"Task"|"Write"|"Edit"|"Bash").then(||input.clone());
            self.tools.insert(id.into(),Call { index,name:tool.into(),title:title.clone(),path:path.into(),original,reason:None,approved:None,patch:None });
            Operation::local(id,tool,title,State::Running,path,"")
        } else {
            let id=j.get("tool_use_id").str().ok_or("缺少操作结果编号")?;
            let Some(Call { index,name,title,path,approved,reason,patch,.. })=self.tools.remove(id) else { return Ok(()) };
            let failed=j.get("is_error").bool();
            if !failed && matches!(name.as_str(),"Agent"|"Task"|"Write"|"Edit"|"Bash") && approved!=Some(true) && self.project.as_ref().unwrap().access!=Access::Full {
                return Err("Claude 返回了未经确认的操作结果，已断开，请核对项目")
            }
            if let Some(a)=self.pending.iter().position(|a|a.item==id) {
                let _=out.send(Event::Resolved(self.pending.remove(a).request));
            }
            let content=j.get("content");
            let mut detail=reason.map(|reason|format!("{reason}\n")).unwrap_or_default();
            for s in content.str().into_iter().chain(content.arr().iter().filter_map(|v|v.get("text").str())) {
                detail.push_str(s);
            }
            let (state,label)=if approved==Some(false) { (State::Declined,"拒绝") }
                else if failed { (State::Failed,"失败") } else { (State::Passed,"完成") };
            let diff=patch.as_deref().filter(|_|state==State::Passed).unwrap_or("");
            if !diff.is_empty() { let _=out.send(Event::Patch(diff.into())); }
            let title=if let Some(s)=reason { format!("未授权 · {s}") }
                else if state==State::Declined { format!("已拒绝 · {title}") } else { title };
            self.actions[index]=self.saved_tool(label,&name,&title,&path,&detail,diff);
            Operation::with_patch(id,&name,title,state,&path,&detail,diff)
        };
        if !self.running { let _=out.send(Event::Running); self.running=true; }
        let _=out.send(Event::Tool(op));
        Ok(())
    }

    fn line(&mut self,j:&Json,out:&Sender<Event>)->Result<(),&'static str> {
        let emit=|event|{ let _=out.send(event); };
        if let Some(p)=&self.project && j.get("session_id").str().is_some_and(|id|id!=p.id) {
            return Err("Claude 返回的会话编号不一致，已断开")
        }
        match j.get("type").str().unwrap_or("") {
            "system" if j.get("subtype").str()==Some("init")=>{
                let tools=j.get("tools").arr();
                let valid=if let Some(p)=&self.project {
                    let (required,optional):(&[&str],&[&str])=if p.access==Access::Full {
                        if j.get("permissionMode").str()!=Some("bypassPermissions") { return Err("Claude 未确认完整权限，已断开") }
                        (&["Read","Glob","Grep","Write","Edit","Bash"],&["WebFetch","WebSearch"])
                    } else if p.access==Access::Review { (&["Read","Glob","Grep","Write","Edit","Bash"],&[]) }
                    else { (&["Read","Glob","Grep"],&[]) };
                    let mut seen=std::collections::HashSet::with_capacity(tools.len());
                    let mut agents=0usize;
                    let all_allowed=tools.iter().all(|t|match t.str() {
                        Some("Agent"|"Task")=>{ agents+=1; seen.insert("Agent") }
                        Some(name)=>seen.insert(name) && (required.contains(&name) || optional.contains(&name)),
                        None=>false,
                    });
                    j.get("session_id").str()==Some(&p.id) && all_allowed && agents<=usize::from(p.access!=Access::Read) &&
                        required.iter().all(|name|seen.contains(name))
                } else { tools.is_empty() };
                if !valid || !j.get("mcp_servers").arr().is_empty() {
                    return Err("Claude 的工具范围与会话设置不符，已断开")
                }
                if let Some(model)=j.get("model").str() { emit(Event::Rerouted(model.into())); }
            }
            "system" if self.busy && self.project.is_some() && j.get("subtype").str()==Some("hook_response")=>{
                let failed=j.get("exit_code").u64()!=0 || matches!(j.get("outcome").str(),Some("error"|"blocked"|"failed"));
                if failed && j.get("hook_event").str()==Some("PostToolUse") {
                    let detail=j.get("stderr").str().filter(|s|!s.is_empty()).unwrap_or("请核对本机检查脚本是否可用");
                    let id=j.get("hook_id").str().unwrap_or("post");
                    let title="操作后的检查未通过，展开查看详情";
                    let data=self.saved_tool("失败","检查",title,"",detail,"");
                    self.actions.push(data);
                    emit(Event::Tool(Operation::local(id,"检查",title.into(),State::Unknown,"",detail)));
                } else if failed {
                    return Err("Claude 钩子未通过，请检查项目和工作台路径")
                }
            }
            "assistant"|"user" if self.busy && self.interrupted.is_none()=>{
                let items=j.get("message").get("content").arr();
                // 完整权限不会经过审批快照，只采用同次返回、路径相符的工具差异。
                if let [item]=items && let Some(id)=item.get("tool_use_id").str()
                    && let Some(call)=self.tools.get_mut(id) && call.patch.is_none() && matches!(call.name.as_str(),"Edit"|"Write") {
                    let result=j.get("tool_use_result");
                    if result.get("filePath").str()==Some(&call.path) {
                        if let Some(old)=result.get("originalFile").str() && let Some(input)=call.original.as_ref()
                            && let Some(p)=&self.project {
                            call.patch=approval::patch(&p.dir,input,Some(old));
                        } else if result.get("type").str()==Some("create") && let Some(new)=result.get("content").str() {
                            call.patch=crate::history::file_patch(&call.path,None,new);
                        }
                    }
                }
                for item in items { self.tool(item,out)?; }
            }
            // 子代理的分片属于工具内部，既不计入主对话上下文，也不混进回复正文。
            "stream_event" if self.busy && self.interrupted.is_none() && j.get("parent_tool_use_id")==&Json::Null=>{
                let e=j.get("event");
                // 多次工具调用时 result.usage 是合计，只有最后一次模型请求的输入能代表当时的上下文。
                if e.get("type").str()==Some("message_start") {
                    let message=e.get("message");
                    let u=message.get("usage");
                    self.last_input=message.get("model").str().zip(u.get("input_tokens").num()).map(|(model,n)|{
                        let used=(n as u64).saturating_add(u.get("cache_read_input_tokens").u64()).saturating_add(u.get("cache_creation_input_tokens").u64());
                        (model.into(),used)
                    });
                    if let Some((model,used))=&self.last_input { emit(Event::ClaudeContext(*used,window(model))); }
                }
                let delta=e.get("delta");
                if e.get("type").str()==Some("content_block_delta") && delta.get("type").str()==Some("text_delta")
                    && let Some(s)=delta.get("text").str().filter(|s|!s.is_empty()) {
                    if !self.running { emit(Event::Running); self.running=true; }
                    let sent=self.visible_stream().len();
                    self.streamed.push_str(s);
                    let rest=&self.visible_stream()[sent..];
                    if !rest.is_empty() { emit(Event::Text(rest.into())); }
                }
            }
            "result" if self.busy=>{
                if let Ok(mut map)=windows().lock() && let Json::Obj(models)=j.get("modelUsage") {
                    for (model,u) in models { let size=u.get("contextWindow").u64(); if size>0 { map.insert(model.clone(),size); } }
                }
                let mut usage=usage::Tokens::parse(j);
                if let (Some(t),Some((model,used)))=(&mut usage,&self.last_input) {
                    let size=j.get("modelUsage").get(model).get("contextWindow").u64();
                    t.context=(size>0).then_some((*used,size));
                }
                // 停止和失败的轮次同样消耗了 Token，先上报再结束，界面才能计入。
                if let Some(u)=usage { emit(Event::ClaudeUsage(u)); }
                if self.interrupted.is_some() { emit(Event::Stopped); }
                else if j.get("is_error").bool() || j.get("subtype").str()!=Some("success") {
                    let why=j.get("result").str().unwrap_or("").to_ascii_lowercase();
                    let error=if why.contains("login") || why.contains("auth") || why.contains("401") { "请先在本机登录 Claude Code" }
                        else if why.contains("limit") || why.contains("429") { "Claude 用量受限，请稍后再试" }
                        else { "Claude 没能完成这轮，请检查网络和登录状态" };
                    emit(Event::Failed(error.into()));
                } else if j.get("stop_reason").str().is_some_and(|s|s!="end_turn" && s!="stop_sequence") {
                    emit(Event::Failed("Claude 回复未完成".into()));
                } else if !self.tools.is_empty() {
                    emit(Event::Failed("未收到完整的工具结果，已暂停排队".into()));
                } else if let Some(full)=j.get("result").str().map(visible_reply).filter(|s|!s.trim().is_empty()) {
                    if !self.running { emit(Event::Running); }
                    let rest=crate::codex::final_chunk(self.visible_stream(),full);
                    if !rest.is_empty() { emit(Event::Text(rest)); }
                    emit(Event::Duration(j.get("duration_ms").u64()));
                    if self.project.as_ref().is_some_and(|p|p.save(&self.question,full,&self.actions,usage).is_err()) {
                        emit(Event::Failed("已收到回复，但未能保存工作台历史".into()));
                    } else {
                        emit(Event::FinalText(full.into()));
                        emit(Event::Done);
                    }
                } else { emit(Event::Failed("Claude 未返回文字".into())); }
                *self=Self::default();
            }
            _=>{}
        }
        Ok(())
    }
}

fn run(exe:std::path::PathBuf,tx:Sender<Input>,rx:Receiver<Input>,out:&Sender<Event>,project:Option<&Project>,settings:&Settings,dispatch:Option<&crate::dispatch::Endpoint>)->Result<(),&'static str> {
    let checks=if project.is_some_and(|p|p.access==Access::Review) { Checks::load() } else { Checks::default() };
    let mut cmd=command(exe,project,&checks,settings)?;
    crate::dispatch::Endpoint::configure(&mut cmd,dispatch);
    let mut child=cmd.spawn().map_err(|_|"无法启动 Claude Code，请检查本机安装")?;
    let stdout=child.stdout.take().unwrap();
    let mut stdin=child.stdin.take().unwrap();
    let send=tx.clone();
    let reader=thread::spawn(move ||{
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if send.send(Input::Line(line)).is_err() { return }
        }
        let _=send.send(Input::Lost);
    });
    let (write,lines)=mpsc::channel::<String>();
    let callback=tx.clone();
    let writer=thread::spawn(move ||{
        while let Ok(line)=lines.recv() {
            if writeln!(stdin,"{line}").and_then(|_|stdin.flush()).is_err() { let _=tx.send(Input::Lost); return }
        }
    });
    let result=pump(rx,&write,out,project,Arc::new(checks),callback);
    drop(write);
    if project.is_some() && result.is_ok() {
        // 正常休眠先关闭输入，给 Claude 写完记录并执行 SessionEnd 的机会。
        let limit=Instant::now()+Duration::from_millis(1400);
        while Instant::now()<limit && matches!(child.try_wait(),Ok(None)) { thread::sleep(Duration::from_millis(15)); }
    }
    // 先结束自己启动的进程，释放两条可能正阻塞读写的管道。
    let _=child.kill();
    let _=child.wait();
    let _=writer.join();
    let _=reader.join();
    result
}

fn pump(rx:Receiver<Input>,write:&Sender<String>,out:&Sender<Event>,project:Option<&Project>,checks:Arc<Checks>,callback:Sender<Input>)->Result<(),&'static str> {
    let mut turn=Turn::default();
    let lost="Claude 已断开，请检查登录状态后重新打开会话";
    loop {
        let input=if let Some(deadline)=turn.interrupted {
            if Instant::now()>=deadline { return Err("停止超时，已关闭本次 Claude 连接") }
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_|"停止超时，已关闭本次 Claude 连接")?
        } else { rx.recv().map_err(|_|lost)? };
        match input {
            Input::Close=>return Ok(()),
            Input::Lost=>return Err(lost),
            Input::Send(text,summary)=>{
                if turn.busy { return Err("上一轮仍在运行，Claude 连接已关闭") }
                turn.project=project.cloned();
                turn.question=summary;
                turn.busy=true;
                write.send(message(&text)).map_err(|_|lost)?;
            }
            Input::Stop if turn.busy && turn.interrupted.is_none()=>{
                turn.interrupted=Some(Instant::now()+Duration::from_secs(4));
                turn.cancel(None,out);
                write.send(r#"{"type":"control_request","request_id":"deckline-stop","request":{"subtype":"interrupt"}}"#.into()).map_err(|_|lost)?;
            }
            Input::Stop=>{}
            Input::Reply(request,reply)=>{
                if matches!(reply,Reply::Accept) && let Some(cmd)=turn.command_to_check(&request) {
                    let Some(p)=project else { return Err("缺少项目目录，已取消命令") };
                    let (checks,tx,dir)=(checks.clone(),callback.clone(),p.dir.clone());
                    // 守卫未返回时，消息循环仍能立即处理停止、关闭和服务撤回。
                    thread::Builder::new().spawn(move ||{
                        let result=checks.guard(&dir,&cmd);
                        let _=tx.send(Input::Checked(request,result));
                    }).map_err(|_|"无法启动命令检查")?;
                } else { turn.answer(&request,reply,write,out)?; }
            }
            Input::Checked(request,result)=>turn.checked(&request,result,write,out)?,
            Input::Line(line)=>{
                if let Some(j)=Json::parse(&line) {
                    match j.get("type").str() {
                        Some("control_request")=>turn.ask(&j,write,out)?,
                        Some("control_cancel_request")=>{
                            if let Some(tag)=j.get("request_id").str() { turn.cancel(Some(tag),out); }
                        }
                        _=>turn.line(&j,out)?,
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
