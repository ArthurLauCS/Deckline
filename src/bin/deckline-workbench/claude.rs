//! 每条 Claude 会话只在用户提交时启动。临时会话纯文字，项目会话可按原编号恢复。
use crate::events::{Publisher,Subscription};
use crate::language::tr;
use crate::codex::{Access,Reply,Request,RequestKey};
mod approval;
pub mod usage;
use crate::codex::usage::{Model,Settings};
use crate::{claude_exe,codex::Event,json::{Json,quote},operation::{Operation,State}};
pub mod project;
use project::Project;
use std::{
    io::Write,os::windows::process::CommandExt,
    process::{Command,Stdio},sync::mpsc::{self,Sender,Receiver,TryRecvError},
    thread,time::{Duration,Instant},
};

enum Input {
    Send(String,String), Reply(RequestKey,Reply),
    /// 运行中追加。轮次编号原样回报给界面核对。
    Steer(u64,String),
    Stop, Close, Line(Result<String,&'static str>), Lost,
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
    dispatch:Option<crate::dispatch::Endpoint>,
    worker:Option<Worker>,
    // 前端镜像只记录连接是否存活，实际工作线程属于 Host。
    pub hosted:bool,
    subscription:Subscription,
    pub project:Option<Project>,
    sleeping:Option<thread::JoinHandle<()>>,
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
    let effort=preference(j,model);
    Settings { model:model.into(),effort:effort.into() }
}

fn preference<'a>(j:&'a Json,model:&str)->&'a str {
    let levels=j.get("modelSettings");
    [levels.get(model),levels.get(model.trim_end_matches("[1m]")),j].into_iter()
        .find_map(|v|v.get("effortLevel").str().filter(|e|LEVELS.contains(e))).unwrap_or("")
}

pub fn preferences()->Json {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from).filter(|p|p.is_absolute())
        .or_else(||std::env::var_os("USERPROFILE").map(|p|std::path::PathBuf::from(p).join(".claude")))
        .and_then(|dir|std::fs::read_to_string(dir.join("settings.json")).ok())
        .and_then(|s|Json::parse(s.trim_start_matches('\u{feff}'))).unwrap_or(Json::Null)
}

fn defaults()->Settings { user_defaults(&preferences()) }

fn known_model(id:&str)->bool {
    MODELS.iter().any(|&(name,_)|name==id) || id.len()<=64 && id.starts_with("claude-") &&
        id.trim_end_matches("[1m]").bytes().all(|b|b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

// 只取初始化答复。别名用于接回现有会话，版本号用于匹配该版本自己的推理偏好。
pub fn catalog(data:&Json,config:&Json)->Vec<Model> {
    let mut result=Vec::new();
    for entry in data.get("models").arr() {
        let Some(id)=entry.get("value").str().filter(|v|known_model(v)) else { continue };
        if result.iter().any(|m:&Model|m.id==id) { continue }
        let resolved=entry.get("resolvedModel").str().unwrap_or(id);
        let name=entry.get("displayName").str().unwrap_or(resolved);
        let mut efforts=Vec::new();
        for e in entry.get("supportedEffortLevels").arr().iter().filter_map(Json::str) {
            if LEVELS.contains(&e) && !efforts.iter().any(|v|v==e) { efforts.push(e.to_owned()); }
        }
        if efforts.is_empty() {
            if !matches!(entry.get("supportsEffort"),Json::Bool(false)) { continue }
            efforts.push(String::new());
        }
        let level=preference(config,resolved);
        let default=if efforts.iter().any(|e|e==level) { level } else { "" };
        result.push(Model { id:id.into(),name:name.into(),default:default.into(),text_only:true,efforts });
    }
    result
}

/// 测试用：首轮按会话设置启动 Claude 时实际带上的参数。
#[cfg(test)]
pub fn launch_args(settings:&Settings)->Vec<String> {
    command("claude.exe".into(),None,settings).map(|c|c.get_args().map(|a|a.to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

pub fn models()->Vec<Model> {
    MODELS.iter().map(|&(id,name)|Model { id:id.into(),name:name.into(),default:String::new(),text_only:true,
        efforts:LEVELS.map(String::from).to_vec() }).collect()
}

impl Session {
    pub fn new(subscription:Subscription)->Self {
        let mut session=Self::default();
        if !cfg!(test) { session.settings=defaults(); }
        session.subscription=subscription;
        session
    }
    pub fn current(&self,generation:usize)->bool { self.started() && self.subscription.current(generation) }

    pub fn dispatch_endpoint(&mut self)->Option<&crate::dispatch::Endpoint> {
        if self.dispatch.is_none() && !self.started() { self.dispatch=crate::dispatch::Endpoint::new(); }
        self.dispatch.as_ref()
    }

    pub fn started(&self)->bool { self.hosted || self.worker.is_some() }

    #[cfg(test)]
    pub fn send(&mut self,text:String)->Result<(),String> { self.submit_with_settings(text.clone(),&text,None) }

    pub fn can_switch(&self)->bool {
        !self.started() || self.project.as_ref().is_some_and(|p|p.resume)
    }

    pub fn submit_with_settings(&mut self,text:String,summary:&str,choice:Option<Settings>)->Result<(),String> {
        if let Some(choice)=choice && choice!=self.settings {
            if !self.can_switch() { return Err(tr("请新建 Claude 会话再选择模型","Start a new Claude chat to pick a model").into()) }
            if !known_model(&choice.model) || !choice.effort.is_empty() && !LEVELS.contains(&choice.effort.as_str()) {
                return Err(tr("请重新选择 Claude 模型和推理档位","Pick the Claude model and effort again").into())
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
            let (out,events)=self.subscription.channel();
            let pipe=tx.clone();
            let project=self.project.clone();
            let dispatch=self.dispatch.clone();
            let settings=self.settings.clone();
            let closing=self.sleeping.take().or_else(||project.as_ref().and_then(|p|CLOSING.with_borrow_mut(|m|m.remove(&p.id))));
            let thread=thread::Builder::new().spawn(move || {
                if let Some(old)=closing { let _=old.join(); }
                let result=claude_exe::find().ok_or(tr("未找到 Claude Code，请先安装并登录","Claude Code not found. Install it and sign in first"))
                    .and_then(|exe|run(exe,pipe,rx,&out,project.as_ref(),&settings,dispatch.as_ref()));
                if let Err(e)=result {
                    let _=out.send(Event::Closed(e.into()));
                }
            }).map_err(|_|tr("无法启动 Claude 工作线程","Could not start the Claude worker"))?;
            self.worker=Some(Worker { tx,events,thread:Some(thread) });
        }
        if self.worker.as_ref().unwrap().tx.send(Input::Send(text,summary.to_owned())).is_err() {
            self.sleep();
            return Err(if self.asleep() { tr("连接已断开，草稿已保留，请重新发送","Disconnected. Your draft is kept, send it again") } else { tr("Claude 已退出，请重新打开会话","Claude exited. Reopen the chat") }.into())
        }
        Ok(())
    }

    pub fn asleep(&self)->bool { !self.started() && self.project.as_ref().is_some_and(|p|p.resume) }

    pub fn sleep(&mut self) {
        if self.project.as_ref().is_some_and(|p|p.resume) { self.begin_shutdown(); }
    }

    pub fn begin_shutdown(&mut self) {
        self.hosted=false;
        if let Some(w)=self.worker.take() {
            let _=w.tx.send(Input::Close);
            self.sleeping=w.thread;
        }
    }

    pub fn stop(&self) {
        if let Some(w)=&self.worker { let _=w.tx.send(Input::Stop); }
    }

    /// 本机 Claude Code 的 stream-json 在运行中接收新的用户消息不会中断当前回合：
    /// 工具调用之间并入本回合，纯文字生成中则排在本回合之后接着处理。接收回执按 `Steered(turn,..)` 报回。
    pub fn steer(&self,turn:u64,text:String)->bool {
        self.worker.as_ref().is_some_and(|w|w.tx.send(Input::Steer(turn,text)).is_ok())
    }

    pub fn reply(&self,request:RequestKey,reply:Reply)->bool {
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

    /// 测试用：带一个替身工作线程的会话，记录收到的运行中追加，不启动 Claude。
    #[cfg(test)]
    pub fn local_steer()->(Self,impl Fn()->Option<(u64,String)>) {
        let (tx,rx)=mpsc::channel();
        let (_out,events)=Subscription::default().channel();
        let mut session=Self::default();
        session.worker=Some(Worker { tx,events,thread:None });
        (session,move ||loop {
            match rx.try_recv().ok()? { Input::Steer(turn,text)=>return Some((turn,text)),_=>continue }
        })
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

fn command(exe:std::path::PathBuf,project:Option<&Project>,settings:&Settings)->Result<Command,&'static str> {
    let mut cmd=Command::new(exe);
    crate::guard::plain(&mut cmd).map_err(|_|tr("无法隔离 Claude 命令入口，未发送","Could not isolate Claude's command path. Not sent"))?;
    cmd.creation_flags(0x08000000);
    cmd.args(["-p","--input-format","stream-json","--output-format","stream-json","--include-partial-messages","--verbose","--replay-user-messages"]);
    if !settings.model.is_empty() { cmd.args(["--model",&settings.model]); }
    if !settings.effort.is_empty() { cmd.args(["--effort",&settings.effort]); }
    if let Some(p)=project { p.configure(&mut cmd,false)?; }
    else {
        cmd.current_dir(std::env::temp_dir()).args(["--safe-mode","--strict-mcp-config","--disable-slash-commands","--setting-sources","","--tools","","--no-session-persistence",
            "--system-prompt",tr("你是 Deckline 里的 Claude 临时对话助手。只根据本次对话中用户提供的内容作答，默认使用简体中文。你没有文件、命令或其他工具权限，不要声称看过没有提供的内容。先写结论，再写依据。","You are Claude in a temporary chat inside Deckline. Answer only from what the user provides in this chat, in the language the user writes in. You have no access to files, commands or other tools, so never claim to have seen anything that was not provided. Give the conclusion first, then the reasons.")]);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(cmd)
}

fn message(text:&str)->String {
    format!(r#"{{"type":"user","message":{{"role":"user","content":{}}}}}"#,quote(text))
}

/// 运行中追加的消息带上编号，Claude 处理到它时按 `--replay-user-messages` 原样回显，据此确认已接收。
fn steer_message(text:&str,uuid:&str)->String {
    format!(r#"{{"type":"user","uuid":{},"message":{{"role":"user","content":{}}}}}"#,quote(uuid),quote(text))
}

fn steer_uuid()->String {
    use std::hash::{BuildHasher,Hasher};
    let mut h=std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    let a=h.finish();
    h.write_u64(a);
    let b=h.finish();
    format!("{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",a>>32,(a>>16)&0xffff,a&0xfff,(b>>48)&0xfff,b&0xffff_ffff_ffff)
}

struct Call {
    index:usize,
    name:String,
    title:String,
    path:String,
    original:Option<Json>,
    approved:Option<bool>,
    patch:Option<String>,
}

#[derive(Default)]
struct Turn {
    project:Option<Project>,
    question:String,
    tools:std::collections::HashMap<String,Call>,
    pending:Vec<approval::Approval>,
    actions:Vec<String>,
    detail_bytes:usize,
    busy:bool,
    running:bool,
    streamed:String,
    last_input:Option<(String,u64)>,
    interrupted:Option<Instant>,
    /// 已写入、尚未被 Claude 处理的运行中追加：(编号, 界面轮次, 原文)。
    steers:Vec<(String,u64,String)>,
}

/// 工具名和参数换成给人看的一行标题，以及点开时核对的对象。没见过的工具照样显示名字和第一段参数。
fn describe(tool:&str,input:&Json)->(String,String) {
    let field=|k:&str|input.get(k).str().unwrap_or("");
    let short=|s:&str|s.lines().next().unwrap_or("").chars().take(96).collect::<String>();
    let name=|p:&str|short(p.rsplit(['\\','/']).next().unwrap_or(p));
    let (verb,target,label)=match tool {
        "Read"=>("读取文件",field("file_path"),name(field("file_path"))),
        "Edit"|"MultiEdit"=>("修改文件",field("file_path"),name(field("file_path"))),
        "NotebookEdit"=>("修改文件",field("notebook_path"),name(field("notebook_path"))),
        "Write"=>("写入文件",field("file_path"),name(field("file_path"))),
        "Glob"=>("查找文件",field("pattern"),short(field("pattern"))),
        "Grep"=>("搜索内容",field("pattern"),short(field("pattern"))),
        "Bash"|"PowerShell"=>("运行命令",field("command"),short(field("command"))),
        "WebFetch"=>("访问网页",field("url"),short(field("url"))),
        "WebSearch"=>("搜索网页",field("query"),short(field("query"))),
        "Skill"=>("使用技能",field("skill"),short(field("skill"))),
        "ToolSearch"=>("查找工具",field("query"),short(field("query"))),
        "Agent"|"Task"=>{
            let role=input.get("subagent_type").str().or_else(||input.get("name").str()).unwrap_or("通用");
            ("子代理",field("prompt"),format!("{} · {}",short(role),short(input.get("description").str().unwrap_or(field("prompt")))))
        }
        "AskUserQuestion"=>{ let q=input.get("questions").arr().first().and_then(|q|q.get("question").str()).unwrap_or(""); ("提问",q,short(q)) }
        "EnterPlanMode"=>("先做计划","",String::new()),
        "ExitPlanMode"=>("提交计划",field("plan"),short(field("plan"))),
        _=>{
            let first=["description","query","path","name","prompt","command","url"].iter().find_map(|k|input.get(k).str()).unwrap_or("");
            let title=match tool.strip_prefix("mcp__").and_then(|s|s.split_once("__")) { Some((server,name))=>format!("{server} · {name}"),None=>tool.to_owned() };
            return (if first.is_empty() { title } else { format!("{title} · {}",short(first)) },first.to_owned())
        }
    };
    (if label.is_empty() { verb.into() } else { format!("{verb} · {label}") },target.to_owned())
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
            return format!(r#"[{},{},{},"",{},""]"#,quote(label),quote(name),quote(title),quote(tr("详情超过保存上限，仅保留摘要","Too long to save. Only a summary was kept")))
        }
        self.detail_bytes+=data.len();
        data
    }

    fn tool(&mut self,j:&Json,out:&Publisher)->Result<(),&'static str> {
        let kind=j.get("type").str().unwrap_or("");
        if !matches!(kind,"tool_use"|"tool_result") { return Ok(()) }
        if self.project.is_none() { return Err(tr("临时会话不允许工具操作","Temporary chats can't use tools")) }
        let op=if kind=="tool_use" {
            let id=j.get("id").str().ok_or(tr("缺少操作编号","An action came without an ID"))?;
            if self.tools.contains_key(id) { return Ok(()) }
            let input=j.get("input");
            let tool=j.get("name").str().unwrap_or("");
            let (title,path)=describe(tool,input);
            if !self.visible_stream().is_empty() && self.detail_bytes<2*1024*1024 {
                let text=quote(self.visible_stream());
                if self.detail_bytes+text.len()<=2*1024*1024 {
                    self.detail_bytes+=text.len();
                    self.actions.push(text);
                } else { self.actions.push(quote(tr("中间回复过长，未保存全文","An interim reply was too long to save in full"))); }
            }
            self.streamed.clear();
            let index=self.actions.len();
            self.actions.push(String::new());
            let original=matches!(tool,"Write"|"Edit").then(||input.clone());
            self.tools.insert(id.into(),Call { index,name:tool.into(),title:title.clone(),path:path.clone(),original,approved:None,patch:None });
            Operation::local(id,tool,title,State::Running,&path,"")
        } else {
            let id=j.get("tool_use_id").str().ok_or(tr("缺少操作结果编号","An action result came without an ID"))?;
            let Some(Call { index,name,title,path,approved,patch,.. })=self.tools.remove(id) else { return Ok(()) };
            let failed=j.get("is_error").bool();
            if let Some(a)=self.pending.iter().position(|a|a.item==id) {
                let _=out.send(Event::Resolved(self.pending.remove(a).request.key()));
            }
            let content=j.get("content");
            let mut detail=String::new();
            for s in content.str().into_iter().chain(content.arr().iter().filter_map(|v|v.get("text").str())) {
                detail.push_str(s);
            }
            let unknown=failed && detail.contains("Tool call interrupted:") && detail.contains("outcome is unknown");
            let (state,label)=if approved==Some(false) { (State::Declined,"拒绝") }
                else if unknown { (State::Unknown,"待核对") }
                else if failed { (State::Failed,"失败") } else { (State::Passed,"完成") };
            let diff=patch.as_deref().filter(|_|state==State::Passed).unwrap_or("");
            if !diff.is_empty() { let _=out.send(Event::Patch(diff.into())); }
            let (title,path)=if unknown {
                detail=tr("操作已发出，但未收到最终结果。先核对实际状态，不要直接重试。","The action was sent, but no result came back. Check the actual state before retrying.").into();
                ("结果未知，请先核对".into(),String::new())
            } else if state==State::Declined {
                detail=tr("用户已拒绝，未执行。","Declined by the user. Not run.").into();
                ("已拒绝 · 未执行".into(),String::new())
            } else { (title,path) };
            self.actions[index]=self.saved_tool(label,&name,&title,&path,&detail,diff);
            Operation::with_patch(id,&name,title,state,&path,&detail,diff)
        };
        if !self.running { let _=out.send(Event::Running); self.running=true; }
        let _=out.send(Event::Tool(op));
        Ok(())
    }

    fn save_partial(&self,usage:Option<usage::Tokens>) {
        if let Some(p)=&self.project && self.busy && !self.question.is_empty() {
            let answer=format!("{}\n\n{}",self.visible_stream(),crate::language::tr("本轮未完成，未自动重发","Interrupted. Not resent."));
            let _=p.save(&self.question,&answer,&self.actions,usage);
        }
    }

    fn line(&mut self,j:&Json,out:&Publisher)->Result<(),&'static str> {
        let emit=|event|{ let _=out.send(event); };
        if let Some(p)=&self.project && j.get("session_id").str().is_some_and(|id|id!=p.id) {
            return Err(tr("Claude 返回的会话编号不一致，已断开","Claude returned a different chat ID. Disconnected"))
        }
        match j.get("type").str().unwrap_or("") {
            "system" if j.get("subtype").str()==Some("init")=>{
                if let Some(p)=&self.project {
                    if j.get("session_id").str()!=Some(&p.id) { return Err(tr("Claude 返回的会话编号不符","Claude returned the wrong chat ID")) }
                    if p.access==Access::Full && j.get("permissionMode").str()!=Some("bypassPermissions") { return Err(tr("Claude 未确认完整权限，已断开","Claude did not confirm full access. Disconnected")) }
                } else if !tool_free_init(j) { return Err(tr("Claude 的工具范围与会话设置不符，已断开","Claude's tools do not match this chat's settings. Disconnected")) }
                if let Some(model)=j.get("model").str() { emit(Event::Rerouted(model.into())); }
            }
            // 回显的用户消息。只认自己写入的运行中追加，回显即说明 Claude 已开始处理它。
            "user" if j.get("isReplay").bool()=>{
                if let Some(uuid)=j.get("uuid").str() && let Some(i)=self.steers.iter().position(|s|s.0==uuid) {
                    let (_,token,text)=self.steers.remove(i);
                    if self.busy && self.interrupted.is_none() {
                        if self.question.is_empty() { self.question=text; }
                        else { self.question.push_str(&format!("\n\n{}\n{text}",tr("〔运行中追加〕","〔Added while running〕"))); }
                        emit(Event::Steered(token,true));
                    }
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
                            call.patch=crate::patch::file_patch(&call.path,None,new);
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
            // 纯文字生成中追加的消息排在本回合之后。这一段先如实收尾并保存，回合保持运行，等追加的部分回复完再结束。
            "result" if self.busy && self.interrupted.is_none() && !self.steers.is_empty() && !j.get("is_error").bool()
                && j.get("subtype").str()==Some("success") && self.tools.is_empty()
                && j.get("stop_reason").str().is_none_or(|s|s=="end_turn" || s=="stop_sequence")=>{
                let usage=usage::Tokens::parse(j);
                if let Some(u)=usage { emit(Event::ClaudeUsage(u)); }
                if let Some(full)=j.get("result").str().map(visible_reply).filter(|s|!s.trim().is_empty()) {
                    if !self.running { emit(Event::Running); self.running=true; }
                    let rest=crate::codex::final_chunk(self.visible_stream(),full);
                    if !rest.is_empty() { emit(Event::Text(rest)); }
                    if let Some(p)=&self.project && !self.question.is_empty() { let _=p.save(&self.question,full,&self.actions,usage); }
                }
                self.question.clear();
                self.actions.clear();
                self.detail_bytes=0;
                self.streamed.clear();
                self.last_input=None;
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
                // `/compact` 这类自带指令执行成功也可能没有文字。
                let silent=crate::profile::native_command(&self.question).then(||crate::language::tr("已执行。","Done."));
                let partial=self.interrupted.is_some() || j.get("is_error").bool() || j.get("subtype").str()!=Some("success")
                    || j.get("stop_reason").str().is_some_and(|s|s!="end_turn" && s!="stop_sequence") || !self.tools.is_empty()
                    || silent.is_none() && j.get("result").str().is_none_or(|s|visible_reply(s).trim().is_empty());
                if partial { self.save_partial(usage); }
                if self.interrupted.is_some() { emit(Event::Stopped); }
                else if j.get("is_error").bool() || j.get("subtype").str()!=Some("success") {
                    let why=j.get("result").str().unwrap_or("").to_ascii_lowercase();
                    let error=if why.contains("login") || why.contains("auth") || why.contains("401") { tr("请先在本机登录 Claude Code","Not signed in. Sign in to Claude Code on this PC first") }
                        else if why.contains("context window") || why.contains("prompt is too long") { tr("Claude 上下文过长，请缩短输入或新建会话","Claude's context is full. Shorten the input or start a new chat") }
                        else if why.contains("max turns") || j.get("subtype").str()==Some("error_max_turns") { tr("Claude 已达到本轮执行次数上限","Claude reached its step limit for this turn") }
                        else if ["429","quota","rate limit","rate_limit","usage limit","hit your limit","session limit","weekly limit","too many requests"].iter().any(|s|why.contains(s)) {
                            tr("Claude 用量受限，请稍后再试","Claude usage limit reached. Try again later")
                        }
                        else { tr("Claude 没能完成这轮，请检查网络和登录状态","Claude could not finish this turn. Check the network and your sign-in") };
                    emit(Event::Failed(error.into()));
                } else if j.get("stop_reason").str().is_some_and(|s|s!="end_turn" && s!="stop_sequence") {
                    emit(Event::Failed(tr("Claude 回复未完成","Claude's reply is incomplete").into()));
                } else if !self.tools.is_empty() {
                    emit(Event::Failed(tr("工具结果未知，已暂停排队。请先核对实际结果，不要直接重试","A tool result is unknown and the queue is paused. Check what happened before retrying").into()));
                } else if let Some(full)=j.get("result").str().map(visible_reply).filter(|s|!s.trim().is_empty()).or(silent) {
                    if !self.running { emit(Event::Running); }
                    let rest=crate::codex::final_chunk(self.visible_stream(),full);
                    if !rest.is_empty() { emit(Event::Text(rest)); }
                    emit(Event::Duration(j.get("duration_ms").u64()));
                    if self.project.as_ref().is_some_and(|p|p.save(&self.question,full,&self.actions,usage).is_err()) {
                        emit(Event::Failed(tr("已收到回复，但未能保存工作台历史","Reply received, but Deckline could not save it to history").into()));
                    } else {
                        emit(Event::FinalText(full.into()));
                        emit(Event::Done);
                    }
                } else { emit(Event::Failed(tr("Claude 未返回文字","Claude returned no text").into())); }
                let orphan=!self.steers.is_empty();
                *self=Self::default();
                // 停止或失败时仍有排着的追加：Claude 之后会接着处理它，关闭本次连接，不让它在界面之外继续运行。
                if orphan { return Err(tr("运行中追加的消息未被处理，已关闭本次 Claude 连接，请核对记录后再发","The message you added was not handled and the Claude connection was closed. Check the record before sending again")) }
            }
            _=>{}
        }
        Ok(())
    }
}

fn run(exe:std::path::PathBuf,tx:Sender<Input>,rx:Receiver<Input>,out:&Publisher,project:Option<&Project>,settings:&Settings,dispatch:Option<&crate::dispatch::Endpoint>)->Result<(),&'static str> {
    let mut cmd=command(exe,project,settings)?;
    crate::dispatch::Endpoint::configure(&mut cmd,dispatch);
    let (mut child,mut job)=crate::process::launch(&mut cmd,"Claude").map_err(|_|tr("无法启动 Claude Code，请检查本机安装","Could not start Claude Code. Check the installation"))?;
    let stdout=child.stdout.take().unwrap();
    let mut stdin=child.stdin.take().unwrap();
    let send=tx.clone();
    let reader=thread::spawn(move ||{
        for line in crate::process::lines(stdout) {
            if send.send(Input::Line(line)).is_err() { return }
        }
        let _=send.send(Input::Lost);
    });
    let (write,lines)=mpsc::channel::<String>();
    let writer=thread::spawn(move ||{
        while let Ok(line)=lines.recv() {
            if writeln!(stdin,"{line}").and_then(|_|stdin.flush()).is_err() { let _=tx.send(Input::Lost); return }
        }
    });
    let result=pump(rx,&write,out,project);
    drop(write);
    if project.is_some() && result.is_ok() {
        // 正常休眠先关闭输入，给 Claude 写完记录并执行 SessionEnd 的机会。
        let limit=Instant::now()+Duration::from_millis(1400);
        while Instant::now()<limit && matches!(child.try_wait(),Ok(None)) { thread::sleep(Duration::from_millis(15)); }
    }
    // 先结束自己启动的进程，释放两条可能正阻塞读写的管道。
    let _=child.kill();
    let _=child.wait();
    job.finish(result.is_err());
    let _=writer.join();
    let _=reader.join();
    result
}

/// 临时零工具会话在写入第一问之前，先用两条不调用模型的控制请求核对
/// 本进程真的没有任何工具和外部 MCP 服务；任何一项不能确认就不发出问题，直接断开。
/// 本机 Claude Code 2.1.347 实测：`--tools ""` 时 `get_context_usage` 没有 `system_tools` 分类、`mcpTools` 为空，
/// `toolSearch.reason` 为 `no_tools_in_request`；`mcp_status` 的 `mcpServers` 为空。
/// 启动回执 `system/init`只在收到第一条用户消息时才发。为在写入真正问题之前拿到这两项，
/// 先发一条本地斜杠命令 `/context` 作探针：`--disable-slash-commands` 下 CLI 直接以 `<synthetic>` 回复「不可用」，
/// 不调用模型、费用为 0，但会先发出 `system/init`。两项必须是明确存在的空数组，缺失或类型不对都按不能确认处理。
const GATE_MCP:&str=r#"{"type":"control_request","request_id":"deckline-gate-mcp","request":{"subtype":"mcp_status"}}"#;
const GATE_TOOLS:&str=r#"{"type":"control_request","request_id":"deckline-gate-tools","request":{"subtype":"get_context_usage"}}"#;
const GATE_PROBE:&str=r#"{"type":"user","message":{"role":"user","content":"/context"}}"#;
fn gate_refused()->&'static str { tr("未能确认 Claude 临时通道没有工具和 MCP 服务，问题未发出","Could not confirm that this temporary Claude chat has no tools or MCP servers. The question was not sent") }

#[derive(Default)]
struct Gate { pending:Option<(String,String)>, mcp:Option<bool>, tools:Option<bool>, init:Option<bool>, probed:bool, passed:bool, deadline:Option<Instant> }

impl Gate {
    /// 每次新开进程都从头核对：上一条通道的结论不能沿用。
    fn begin(&mut self,text:String,summary:String) {
        *self=Self { pending:Some((text,summary)),deadline:Some(Instant::now()+Duration::from_secs(20)),..Self::default() };
    }
    /// 核对一行输出。Some(true) 表示四项证据全部到齐且通过；
    /// Some(false) 表示任一项不通过或来了不该有的输出；None 表示还在等。
    fn check(&mut self,j:&Json)->Option<bool> {
        match j.get("type").str() {
            Some("control_response")=>{
                let response=j.get("response");
                let ok=response.get("subtype").str()==Some("success");
                let body=response.get("response");
                match response.get("request_id").str() {
                    Some("deckline-gate-mcp")=>self.mcp=Some(ok && tool_free_mcp(body)),
                    Some("deckline-gate-tools")=>self.tools=Some(ok && tool_free_context(body)),
                    _=>{}
                }
            }
            Some("system") if j.get("subtype").str()==Some("init")=>self.init=Some(tool_free_init(j)),
            // 探针只允许 CLI 本地合成的回复；出现真实模型输出就是探针被送进了模型，按不能确认处理。
            Some("assistant") if j.get("message").get("model").str()!=Some("<synthetic>")=>return Some(false),
            Some("result")=>{
                if self.init.is_none() { return Some(false) }
                self.probed=true;
            }
            // 核对完成前不接受任何控制请求。
            Some("control_request")=>return Some(false),
            _=>{}
        }
        if [self.mcp,self.tools,self.init].contains(&Some(false)) { return Some(false) }
        let verdict=self.mcp? && self.tools? && self.init? && self.probed;
        if !verdict { return None }
        self.passed=true;
        Some(true)
    }
}

/// 启动回执：`tools` 与 `mcp_servers` 都必须是明确存在的空数组。缺失、为 null 或类型不对都不当作空。
fn tool_free_init(j:&Json)->bool {
    matches!(j.get("tools"),Json::Arr(v) if v.is_empty()) && matches!(j.get("mcp_servers"),Json::Arr(v) if v.is_empty())
}

/// `mcp_status` 回执：必须明确给出空的服务列表。
fn tool_free_mcp(body:&Json)->bool { matches!(body.get("mcpServers"),Json::Arr(v) if v.is_empty()) }

/// `get_context_usage` 回执：没有系统工具与 MCP 工具，也没有子代理。缺字段一律按不能确认处理。
fn tool_free_context(body:&Json)->bool {
    let Json::Arr(categories)=body.get("categories") else { return false };
    // 每个分类都要有文字编号；工具类分类出现时计数必须明确为 0，缺计数不当作 0。
    let no_tools=categories.iter().all(|c|match c.get("id").str() {
        Some("system_tools"|"mcp_tools"|"custom_agents"|"skills")=>c.get("tokens").num()==Some(0.0),
        Some(_)=>true,
        None=>false,
    });
    no_tools && matches!(body.get("mcpTools"),Json::Arr(v) if v.is_empty())
        && body.get("toolSearch").get("reason").str()==Some("no_tools_in_request")
        && matches!(body.get("agents"),Json::Arr(v) if v.is_empty())
}

fn pump(rx:Receiver<Input>,write:&Sender<String>,out:&Publisher,project:Option<&Project>)->Result<(),&'static str> {
    let mut turn=Turn::default();
    let mut gate=Gate::default();
    let lost=tr("Claude 已断开。如有已发出的操作，请先核对实际结果，不要直接重试","Claude disconnected. If an action was already sent, check its result before retrying");
    let result=(||loop {
        let input=if let Some(deadline)=gate.deadline {
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_|gate_refused())?
        } else if let Some(deadline)=turn.interrupted {
            if Instant::now()>=deadline { return Err(tr("停止超时，已关闭本次 Claude 连接","Stopping took too long. The Claude connection was closed")) }
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_|tr("停止超时，已关闭本次 Claude 连接","Stopping took too long. The Claude connection was closed"))?
        } else if turn.busy && turn.pending.is_empty() {
            rx.recv_timeout(Duration::from_secs(900)).map_err(|_|tr("Claude 长时间无响应，已断开，请检查网络","Claude stopped responding and was disconnected. Check the network"))?
        } else { rx.recv().map_err(|_|lost)? };
        match input {
            Input::Close=>return Ok(()),
            Input::Lost=>return Err(lost),
            Input::Send(text,summary)=>{
                if turn.busy || gate.pending.is_some() { return Err(tr("上一轮仍在运行，Claude 连接已关闭","The previous turn was still running. The Claude connection was closed")) }
                if project.is_none() && !gate.passed {
                    // 临时零工具会话：先确认无工具与无 MCP，问题暂存在本线程，确认通过才写入。
                    gate.begin(text,summary);
                    write.send(GATE_MCP.into()).map_err(|_|lost)?;
                    write.send(GATE_TOOLS.into()).map_err(|_|lost)?;
                    write.send(GATE_PROBE.into()).map_err(|_|lost)?;
                    continue
                }
                turn.project=project.cloned();
                turn.question=summary;
                turn.busy=true;
                write.send(message(&text)).map_err(|_|lost)?;
            }
            Input::Steer(token,text)=>{
                if turn.busy && turn.interrupted.is_none() {
                    let uuid=steer_uuid();
                    write.send(steer_message(&text,&uuid)).map_err(|_|lost)?;
                    turn.steers.push((uuid,token,text));
                } else { let _=out.send(Event::Steered(token,false)); }
            }
            Input::Stop if turn.busy && turn.interrupted.is_none()=>{
                turn.interrupted=Some(Instant::now()+Duration::from_secs(4));
                turn.cancel(None,out);
                write.send(r#"{"type":"control_request","request_id":"deckline-stop","request":{"subtype":"interrupt"}}"#.into()).map_err(|_|lost)?;
            }
            Input::Stop=>{}
            Input::Reply(request,reply)=>turn.answer(&request,reply,write,out)?,
            Input::Line(line)=>{
                let line=line?;
                if let Some(j)=Json::parse(&line) {
                    match j.get("type").str() {
                        // 核对完成前的输出只用于核对，不转给界面。
                        _ if gate.pending.is_some()=>{
                            match gate.check(&j) {
                                Some(true)=>{
                                    let (text,summary)=gate.pending.take().unwrap();
                                    gate.deadline=None;
                                    // 告诉界面本通道已确认零工具、零 MCP，抽屉此后才显示「已确认」。
                                    let _=out.send(Event::Inspected);
                                    turn.project=None;
                                    turn.question=summary;
                                    turn.busy=true;
                                    write.send(message(&text)).map_err(|_|lost)?;
                                }
                                Some(false)=>return Err(gate_refused()),
                                None=>{}
                            }
                        }
                        Some("control_request")=>turn.ask(&j,write,out)?,
                        Some("control_cancel_request")=>{
                            if let Some(tag)=j.get("request_id").str() { turn.cancel(Some(tag),out); }
                        }
                        _=>turn.line(&j,out)?,
                    }
                }
            }
        }
    })();
    turn.save_partial(None);
    result
}

#[cfg(test)]
mod tests;
