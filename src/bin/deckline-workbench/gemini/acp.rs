//! 每轮一个本机客户端。只按已保存的项目与会话编号恢复，不查“最近会话”。
use super::*;
use crate::language::tr;
use crate::codex::{Reply as Decision,Request,usage::Usage,rpc_tag};
use std::{io::Write,process::Child};
mod events;
#[cfg(test)]
mod tests;
/// 只回读指定会话。没有 session/prompt，也不为历史工具请求授予权限。
pub(crate) fn replay(dir:&Path,id:&str)->Checked<Vec<(String,String)>> { read_back(dir,id).map_err(said) }

fn read_back(dir:&Path,id:&str)->Checked<Vec<(String,String)>> {
    let error=UNREAD;
    if !valid(id) { return Err(error) }
    let mut pipe=Pipe::open(dir,Access::Read,&gate::scope()?,&Default::default(),None,false,Vec::new())?;
    let start=Instant::now();
    let mut pairs=Vec::<(String,String)>::new();
    let mut answering=false;
    for n in 1..=2 {
        if n==1 {
            pipe.send(r#""id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}"#)?;
        } else {
            pipe.send(&format!(r#""id":2,"method":"session/load","params":{{"sessionId":{},"cwd":{},"mcpServers":[]}}"#,quote(id),quote(dir.to_str().ok_or(error)?)))?;
        }
        loop {
            let remain=Duration::from_secs(25).checked_sub(start.elapsed()).ok_or(error)?;
            let j=pipe.lines.recv_timeout(remain).map_err(|_|error)??;
            if j.get("id").u64()==n && j.get("method").str().is_none() {
                if matches!(j.get("result"),Json::Null) { return Err(error) }
                break
            }
            if j.get("method").str()!=Some("session/update") { continue }
            let p=j.get("params");
            if field(p,"sessionId")!=id { return Err(error) }
            let u=p.get("update");
            let content=u.get("content");
            if field(content,"type")!="text" { continue }
            let text=field(content,"text");
            match field(u,"sessionUpdate") {
                "user_message_chunk"=>{
                    if answering || pairs.is_empty() { pairs.push((String::new(),String::new())); }
                    pairs.last_mut().unwrap().0.push_str(text);
                    answering=false;
                }
                "agent_message_chunk"=>if let Some((_,answer))=pairs.last_mut() { answering=true; answer.push_str(text); },
                _=>{}
            }
        }
    }
    Ok(pairs)
}


const LOST:&str="Gemini 连接已中断，请核对本轮结果。工作台不会自动重发";
const QUIET:&str="Gemini 超过一小时没有新进度，已断开。请核对本轮结果，工作台不会自动重发";
const MISSING:&str="未找到本机 Antigravity，请安装并登录 agy 后重试";
const MODE:&str="Gemini 未确认默认权限模式，未发送。请检查本机 Antigravity 设置";
const MODEL_ERROR:&str="Gemini 未确认所选模型，未发送。请刷新模型列表后重新选择";
const EFFORT:&str="Gemini 未确认推理档位，未发送。请重新选择档位";
const MISMATCH:&str="Gemini 会话或项目不匹配，未发送。请打开原项目或新建会话";
// 给原生客户端拼接的额外文字留出空间，超过这条线的正文仍在同一轮完整送达。
const INLINE_BYTES:usize=180*1024;
const STOP:&str="没有收到 Gemini 的停止确认，未继续发送。请核对原任务";
const LOGIN:&str="请先在本机登录 Antigravity，再回到 Gemini 继续";
const LIMIT_REACHED:&str="Gemini 请求受限，请检查可用额度，稍后再试或切换模型";
const OFFLINE:&str="Gemini 网络连接异常，请检查网络后再试";
const UNAVAILABLE:&str="Gemini 服务暂时不可用，请稍后再试";
const UNREAD:&str="Gemini 无法回读原会话，已保留聊天记录";
const NO_MODELS:&str="未能读取模型，请确认 agy 已登录后重试";
pub(super) const WORDS:&[(&str,&str)]=&[
    (LOST,"The connection to Gemini was lost. Check what this turn did. Nothing is resent automatically"),
    (QUIET,"No progress from Gemini for over an hour, so it was disconnected. Check what this turn did. Nothing is resent automatically"),
    (MISSING,"Antigravity was not found on this PC. Install it, sign in to agy and try again"),
    (MODE,"Gemini did not confirm the default permission mode. Not sent. Check the Antigravity settings on this PC"),
    (MODEL_ERROR,"Gemini did not confirm the chosen model. Not sent. Refresh the model list and choose again"),
    (EFFORT,"Gemini did not confirm the effort level. Not sent. Choose it again"),
    (MISMATCH,"This Gemini chat belongs to another project. Not sent. Open the original project or start a new chat"),
    (STOP,"Gemini did not confirm the stop. Nothing more was sent. Check the original task"),
    (LOGIN,"Not signed in. Sign in to Antigravity on this PC first, then come back to Gemini"),
    (LIMIT_REACHED,"Gemini hit a rate limit. Check your quota, try again later or switch models"),
    (OFFLINE,"Gemini could not reach the network. Check your connection and try again"),
    (UNAVAILABLE,"The Gemini service is temporarily unavailable. Try again later"),
    (UNREAD,"Gemini could not read back the original chat. Your chat history is kept"),
    (NO_MODELS,"Could not read the models. Make sure agy is signed in and try again"),
];

// 服务原文可能带命令、路径或登录信息。只返回能识别的固定提示，其他错误保留当前步骤的说明。
fn failure(error:&Json,fallback:&'static str)->&'static str {
    let message=field(error,"message").to_ascii_lowercase();
    let has=|markers:&[&str]|markers.iter().any(|m|message.contains(m));
    let code=error.get("code").num();
    if code==Some(401.) || has(&["unauthenticated","authentication required","not logged in","login required","invalid_grant"]) { LOGIN }
    else if code==Some(429.) || has(&["resource_exhausted","quota exceeded","rate limit","too many requests"]) { LIMIT_REACHED }
    else if code==Some(503.) || has(&["service unavailable","temporarily unavailable"]) { UNAVAILABLE }
    else if has(&["connection refused","connection reset","network is unreachable","no such host","i/o timeout","network timeout"]) { OFFLINE }
    else { fallback }
}
type Click=(crate::codex::RequestKey,Decision);

#[derive(Default)]
pub(super) struct Native {
    pub(super) btw:bool,
    pub(super) access:Access,
    pub(super) scope:String,
    pub(super) inflight:String,
    pub(super) answer:String,
    pub(super) tools:Vec<Tool>,
    decisions:Option<Sender<Click>>,
    thread:Option<thread::JoinHandle<()>>,
}
impl Native {
    pub(super) fn save_progress(&self)->String {
        if self.inflight.is_empty() { return String::new() }
        let calls=self.tools.iter().map(Tool::save).collect::<Vec<_>>().join(",");
        format!(r#","partial":{},"operations":[{calls}]"#,quote(&self.answer))
    }

    pub(super) fn reply(&self,r:crate::codex::RequestKey,choice:Decision)->bool {
        self.decisions.as_ref().is_some_and(|tx|tx.send((r,choice)).is_ok())
    }
    pub(super) fn shutdown(&mut self,limit:Instant) {
        if let Some(handle)=self.thread.take() {
            while !handle.is_finished() && Instant::now()<limit { thread::sleep(Duration::from_millis(8)); }
            if handle.is_finished() { let _=handle.join(); }
        }
    }
}

impl Session {
    #[cfg(test)]
    pub fn simulated_turn(&mut self,question:&str)->(Receiver<Click>,impl Fn(Event)+use<>) {
        let (decisions,clicks)=mpsc::channel();
        self.native.decisions=Some(decisions);
        let (tx,rx)=mpsc::channel();
        self.rx=Some(rx);
        tx.send(Update::Submitted(question.into())).unwrap();
        (clicks,move |e|tx.send(Update::Progress(e)).unwrap())
    }

    pub(super) fn start_native(&mut self,dir:&Path,text:String,summary:&str,choice:Option<Settings>,images:Vec<Arc<str>>)->Checked<()> {
        if !dir.is_absolute() || !dir.is_dir() || !self.link.id.is_empty() && self.link.tree!=key(dir) { return Err(MISMATCH) }
        let settings=choice.unwrap_or_else(||self.settings());
        if !valid_model(&settings.model) { return Err(MODEL_ERROR) }
        if !settings.effort.is_empty() && !valid_level(&settings.effort) { return Err(EFFORT) }
        let native=&mut self.native;
        if let Some(previous)=native.thread.take() {
            if self.rx.is_some() { native.thread=Some(previous); return Err(tr("上一轮 Gemini 尚未结束","The previous Gemini turn has not finished")) }
            let _=previous.join();
        }
        if !native.inflight.is_empty() { return Err(tr("上一轮 Gemini 尚未结束","The previous Gemini turn has not finished")) }
        if matches!(native.access,Access::Read|Access::Review) && native.scope.is_empty() { native.scope=gate::scope()?; }
        let (access,scope)=(native.access,native.scope.clone());
        let btw=native.btw;
        let (tx,rx)=mpsc::channel();
        let (decisions,clicks)=mpsc::channel();
        self.cancelled=Arc::new(AtomicBool::new(false));
        let mut turn=Turn { tx,clicks,title:Some(summary.into()),cancel:self.cancelled.clone(),link:self.link.clone(),submitted:false,state:Default::default() };
        let dir=dir.to_owned();
        self.archive.staged=images.clone();
        let dispatch=self.dispatch.clone();
        let profile=self.profile.clone();
        let files=std::mem::take(&mut self.files);
        let scope=if access==Access::Full { std::mem::take(&mut self.guard_id) } else { scope };
        native.thread=Some(thread::Builder::new().name("gemini-acp".into()).spawn(move ||{
            let result=turn.run(&dir,&settings,text,images,access,&scope,&profile,dispatch.as_ref(),btw,files);
            let end=match result {
                Ok(true)=>Event::Done,Ok(false)=>Event::Stopped,
                Err(_) if !turn.submitted && turn.cancelled()=>Event::Stopped,
                Err(_) if turn.submitted && turn.cancelled()=>Event::Failed(said(STOP).into()),
                Err(e)=>Event::Failed(said(e).into()),
            };
            let _=turn.emit(end);
        }).map_err(|_|tr("无法启动 Gemini 通信线程","Could not start the Gemini connection"))?);
        native.decisions=Some(decisions);
        self.rx=Some(rx);
        Ok(())
    }
}

pub(crate) fn executable()->Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(PathBuf::from).map(|p|p.join("agy/bin/agy.exe"))
        .filter(|p|p.is_absolute() && p.is_file())
        .or_else(||env::split_paths(&env::var_os("PATH")?).filter(|p|p.is_absolute()).map(|p|p.join("agy.exe")).find(|p|p.is_file()))
}

fn command()->Checked<Command> {
    let mut cmd=Command::new(executable().ok_or(MISSING)?);
    cmd.creation_flags(0x08000000).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(cmd)
}

fn catalog(text:&str)->Vec<Model> {
    let mut models=Vec::<Model>::new();
    let levels=["none","minimal","low","medium","high","xhigh","max"];
    for line in text.lines() {
        let Some((id,name))=line.split_once('\t') else { continue };
        let (id,level)=id.rsplit_once('-').filter(|(_,l)|levels.contains(l)).unwrap_or((id,""));
        if !valid_model(id) { continue }
        let i=models.iter().position(|m|m.id==id).unwrap_or_else(||{
            let label=if level.is_empty() { name } else { name.rsplit_once(" (").map_or(name,|p|p.0) };
            // 空档位保留本机会话的当前设置，发送后再显示客户端实际确认的值。
            let name=if id.starts_with("claude-") { format!("{} · agy",label.trim()) } else { label.trim().into() };
            models.push(Model { id:id.into(),name,text_only:false,efforts:vec![String::new()],default:String::new() });
            models.len()-1
        });
        let efforts=&mut models[i].efforts;
        if !level.is_empty() && !efforts.iter().any(|v|v==level) {
            efforts.push(level.into());
            efforts.sort_by_key(|v|levels.iter().position(|l|l==v));
        }
    }
    models
}

pub(crate) fn models(refresh:bool)->Checked<Vec<Model>> {
    // 只缓存模型目录。多个窗口并发打开时共用一次查询，点击刷新仍向本机重新取值。
    static CACHE:std::sync::Mutex<Option<(Instant,Vec<Model>)>>=std::sync::Mutex::new(None);
    let mut cache=CACHE.lock().unwrap_or_else(|e|e.into_inner());
    if !refresh && let Some((at,items))=&*cache && at.elapsed()<Duration::from_secs(300) { return Ok(items.clone()) }
    let items=query_models().map_err(said)?;
    *cache=Some((Instant::now(),items.clone()));
    Ok(items)
}

fn query_models()->Checked<Vec<Model>> {
    let (mut child,mut job)=crate::process::launch(command()?.arg("models"),"Gemini").map_err(|_|MISSING)?;
    let mut out=child.stdout.take().ok_or(NO_MODELS)?;
    let reader=thread::spawn(move ||{
        let mut s=String::new();
        out.by_ref().take(1024*1024).read_to_string(&mut s).ok()?;
        Some(catalog(&s))
    });
    let start=Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success()=>{ job.finish(false); return reader.join().ok().flatten().filter(|v|!v.is_empty()).ok_or(NO_MODELS) }
            Ok(None) if start.elapsed()<Duration::from_secs(25)=>thread::sleep(Duration::from_millis(80)),
            _=>{ let _=child.kill(); let _=child.wait(); job.finish(true); return Err(NO_MODELS) }
        }
    }
}

struct Pipe { child:Child, job:crate::process::Job, input:crate::process::Input, lines:Receiver<Checked<Json>>,gate:Option<gate::Gate> }
impl Drop for Pipe {
    fn drop(&mut self) { let _=self.child.kill(); let _=self.child.wait(); }
}
impl Pipe {
    fn open(dir:&Path,access:Access,scope:&str,profile:&crate::profile::Profile,dispatch:Option<&crate::dispatch::Endpoint>,btw:bool,files:Vec<String>)->Checked<Self> {
        let mut cmd=command()?;
        crate::guard::plain(&mut cmd).map_err(|_|tr("无法隔离 Gemini 命令入口，未发送","Could not isolate Gemini's command path. Not sent"))?;
        cmd.env("DECKLINE_GEMINI_DIR",dir);
        crate::dispatch::Endpoint::configure(&mut cmd,dispatch);
        cmd.args(["acp","--stdio","--disable-telemetry"]);
        if let Some(dir)=profile.gemini_folder() { cmd.arg("--add-dir").arg(dir); }
        let gate=Some(gate::Gate::attach(&mut cmd,access,scope,btw,dir,files)?);
        let (mut child,job)=crate::process::launch(cmd.current_dir(dir).stdin(Stdio::piped()),"Gemini").map_err(|_|MISSING)?;
        let (tx,lines)=mpsc::sync_channel(64);
        let stdout=child.stdout.take().unwrap();
        let pipe=Self { input:crate::process::Input::new(child.stdin.take().unwrap()),child,job,lines,gate };
        thread::Builder::new().spawn(move ||{
            for line in crate::process::lines(stdout) {
                let line=match line { Ok(line)=>line,Err(e)=>{ let _=tx.send(Err(e)); break } };
                if let Some(v)=Json::parse(&line) && tx.send(Ok(v)).is_err() { break }
            }
        }).map_err(|_|LOST)?;
        Ok(pipe)
    }
    fn send(&mut self,msg:&str)->Checked<()> {
        writeln!(self.input,r#"{{"jsonrpc":"2.0",{msg}}}"#).map_err(|_|LOST)
    }
}

struct Turn {
    link:Link,tx:Sender<Update>,cancel:Arc<AtomicBool>,clicks:Receiver<Click>,
    title:Option<String>,submitted:bool, state:events::Stream,
}
impl Turn {
    fn emit(&self,e:Event)->Checked<()> { self.tx.send(Update::Progress(e)).map_err(|_|LOST) }
    fn cancelled(&self)->bool { self.cancel.load(Ordering::Acquire) }

    fn call(&mut self,pipe:&mut Pipe,id:u64,method:&str,params:&str,err:&'static str)->Checked<Json> {
        if self.cancelled() && !self.submitted { return Err(STOP) }
        writeln!(pipe.input,r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{{params}}}}}"#).map_err(|_|LOST)?;
        if method=="session/prompt" {
            self.submitted=true;
            self.tx.send(Update::Submitted(self.title.take().ok_or(LOST)?)).map_err(|_|LOST)?;
        }
        let mut deadline=Instant::now()+Duration::from_secs(if self.submitted { 3600 } else { 45 });
        let mut stopping=None;
        let mut repeated=false;
        loop {
            if pipe.gate.as_ref().is_some_and(|g|g.blocked()) {
                self.emit(Event::Denied("BTW".into()))?;
                return Err(tr("顺便问已拦截工具调用","BTW questions can't use tools. Call blocked"))
            }
            if self.cancelled() && stopping.is_none() {
                if !self.submitted { return Err(STOP) }
                stopping=Some(Instant::now());
                pipe.send(&format!(r#""method":"session/cancel","params":{{"sessionId":{}}}"#,quote(&self.link.id)))?;
                deadline=Instant::now()+Duration::from_secs(7);
            }
            if self.submitted && stopping.is_none() && self.state.awaiting() { deadline=Instant::now()+Duration::from_secs(3600); }
            if Instant::now()>deadline { return Err(if stopping.is_some() { LOST } else if self.submitted { QUIET } else { tr("Gemini 启动超时，请检查登录和网络后重试","Gemini took too long to start. Check your sign-in and network, then retry") }) }
            // 极早停止时客户端可能还在注册取消处理器，仅补发一次停止通知。
            if !repeated && stopping.is_some_and(|start|start.elapsed()>Duration::from_millis(350)) {
                pipe.send(&format!(r#""method":"session/cancel","params":{{"sessionId":{}}}"#,quote(&self.link.id)))?;
                repeated=true;
            }
            self.decide(|s|pipe.send(s))?;
            let v=match pipe.lines.recv_timeout(Duration::from_millis(50)) {
                Ok(v)=>v?,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(_)=>return Err(LOST),
            };
            if let Some(m)=v.get("method").str() {
                let p=v.get("params");
                let ours=self.submitted && field(p,"sessionId")==self.link.id;
                if pipe.gate.as_ref().is_some_and(|g|g.btw) && (m=="session/request_permission" ||
                    matches!(field(p.get("update"),"sessionUpdate"),"tool_call"|"tool_call_update")) {
                    if let Some(tag)=rpc_tag(v.get("id")) {
                        pipe.send(&format!(r#""id":{tag},"result":{{"outcome":{{"outcome":"cancelled"}}}}"#))?;
                    }
                    self.emit(Event::Denied("BTW".into()))?;
                    return Err(tr("顺便问已拦截工具调用","BTW questions can't use tools. Call blocked"))
                }
                if ours && let Some(gate)=&mut pipe.gate && (m=="session/request_permission" ||
                    matches!(field(p.get("update"),"sessionUpdate"),"tool_call"|"tool_call_update"|"agent_message_chunk")) {
                    gate.verify()?;
                }
                if let Some(tag)=rpc_tag(v.get("id")) {
                    if m=="session/request_permission" {
                        self.permission(pipe,tag,p,ours && !self.cancelled())?;
                    } else {
                        pipe.send(&format!(r#""id":{tag},"error":{{"code":-32601,"message":"Unsupported method"}}"#))?;
                    }
                } else if ours && m=="session/update" {
                    if stopping.is_none() { deadline=Instant::now()+Duration::from_secs(3600); }
                    self.update(p.get("update"))?;
                }
            } else if v.get("id").num()==Some(id as f64) {
                if !matches!(v.get("error"),Json::Null) { return Err(failure(v.get("error"),err)) }
                if !matches!(v.get("result"),Json::Obj(_)) { return Err(err) }
                return Ok(v)
            }
        }
    }

    fn run(&mut self,dir:&Path,choice:&Settings,text:String,images:Vec<Arc<str>>,access:Access,scope:&str,profile:&crate::profile::Profile,dispatch:Option<&crate::dispatch::Endpoint>,btw:bool,files:Vec<String>)->Checked<bool> {
        self.emit(Event::Activity(tr("正在连接本机 Gemini…","Connecting to Gemini…").into()))?;
        self.exchange(Pipe::open(dir,access,scope,profile,dispatch,btw,files)?,dir,choice,text,images)
    }

    fn exchange(&mut self,mut pipe:Pipe,dir:&Path,choice:&Settings,text:String,images:Vec<Arc<str>>)->Checked<bool> {
        let result=self.exchange_inner(&mut pipe,dir,choice,text,images);
        pipe.job.finish(result.is_err());
        drop(pipe);
        result
    }

    fn configure(&mut self,pipe:&mut Pipe,dir:&Path,choice:&Settings,with_images:bool)->Checked<String> {
        self.state.access=pipe.gate.as_ref().map(|g|g.policy);
        let init=self.call(pipe,1,"initialize",r#""protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"deckline","version":"0.3.0"}"#,tr("Gemini 初始化失败，请检查 agy 版本和登录状态","Gemini failed to start. Check the agy version and your sign-in"))?;
        let caps=init.get("result").get("agentCapabilities");
        if with_images && !caps.get("promptCapabilities").get("image").bool() { return Err(tr("当前 Gemini 不支持图片，草稿已保留","This Gemini version can't take images. Your draft is kept")) }
        let mut params=format!(r#""cwd":{},"mcpServers":[{}]"#,quote(dir.to_str().ok_or(MISMATCH)?),pipe.gate.as_ref().map_or("",|g|&g.tools));
        let fresh=self.link.id.is_empty();
        if !fresh {
            if !valid(&self.link.id) || self.link.tree!=key(dir) { return Err(MISMATCH) }
            params+=&format!(r#","sessionId":{}"#,quote(&self.link.id));
        }
        let mut config=self.call(pipe,2,if fresh { "session/new" } else { "session/resume" },&params,
            if fresh { tr("Gemini 新建会话失败，请检查 agy 登录和项目权限","Gemini could not start a chat. Check the agy sign-in and project access") } else { tr("Gemini 无法恢复原会话，未发送。可另开会话","Gemini could not restore the original chat. Not sent. You can start a new one") })?;
        let sid=field(config.get("result"),"sessionId");
        if !valid(sid) || !fresh && sid!=self.link.id { return Err(MISMATCH) }
        self.link=Link { id:sid.into(),tree:key(dir) };
        let session=format!(r#""sessionId":{}"#,quote(sid));
        let options=[("mode","default",MODE),("model",&*choice.model,MODEL_ERROR),("thought_level",&*choice.effort,EFFORT)];
        for (i,(k,value,err)) in options.into_iter().enumerate() {
            if value.is_empty() || option(&config,k)==value { continue }
            let update=self.call(pipe,3+i as u64,"session/set_config_option",
                &format!(r#"{session},"configId":"{k}","value":{}"#,quote(value)),err)?;
            if option(&update,k)!=value { return Err(err) }
            merge_options(&mut config,&update);
        }
        let actual=confirmed(&config,choice)?;
        self.tx.send(Update::Configured(self.link.clone(),actual)).map_err(|_|LOST)?;
        Ok(session)
    }

    fn exchange_inner(&mut self,pipe:&mut Pipe,dir:&Path,choice:&Settings,text:String,images:Vec<Arc<str>>)->Checked<bool> {
        let session=self.configure(pipe,dir,choice,!images.is_empty())?;
        let mut prompt=format!(r#"{session},"prompt":["#);
        if text.len()>INLINE_BYTES {
            let header=pipe.gate.as_mut().ok_or(gate::MISSING)?.prepare_long(&self.link.id,&text)?;
            prompt+=&format!(r#"{{"type":"text","text":{}}}"#,quote(header));
        } else if !text.is_empty() { prompt+=&format!(r#"{{"type":"text","text":{}}}"#,quote(&text)); }
        for url in images {
            let Some((mime,data))=url.strip_prefix("data:").and_then(|s|s.split_once(";base64,")) else { return Err(tr("图片数据无效","Invalid image data")) };
            if !matches!(mime,"image/png"|"image/jpeg"|"image/webp"|"image/gif") || data.is_empty() ||
                !data.bytes().all(|b|b.is_ascii_alphanumeric() || matches!(b,b'+'|b'/'|b'=')) { return Err(tr("请选择支持的图片格式","Unsupported image format")) }
            if !prompt.ends_with('[') { prompt.push(','); }
            prompt+=&format!(r#"{{"type":"image","mimeType":"{mime}","data":""#);
            prompt+=data;
            prompt+=r#""}"#;
        }
        prompt.push(']');
        if self.cancelled() { return Ok(false) }
        let result=self.call(pipe,6,"session/prompt",&prompt,tr("Gemini 未完成本轮，请检查模型和额度，未自动重发","Gemini did not finish this turn. Check the model and quota. Nothing was resent"))?;
        let _=pipe.send(&format!(r#""id":7,"method":"session/close","params":{{{session}}}"#));
        let outcome=result.get("result");
        if field(outcome,"stopReason")=="end_turn" && let Some(gate)=&mut pipe.gate { gate.verify()?; }
        self.finish(outcome)
    }
}
fn merge_options(config:&mut Json,update:&Json) {
    let Json::Obj(root)=config else { return };
    let Some(Json::Obj(result))=root.get_mut("result") else { return };
    let Json::Arr(all)=result.entry("configOptions".into()).or_insert_with(||Json::Arr(vec![])) else { return };
    for opt in update.get("result").get("configOptions").arr() {
        all.retain(|o|field(o,"id")!=field(opt,"id"));
        all.push(opt.clone());
    }
}

fn confirmed(config:&Json,choice:&Settings)->Checked<Settings> {
    if option(config,"mode")!="default" { return Err(MODE) }
    if option(config,"model")!=choice.model { return Err(MODEL_ERROR) }
    let effort=option(config,"thought_level");
    if !choice.effort.is_empty() && effort!=choice.effort || !effort.is_empty() && !valid_level(effort) { return Err(EFFORT) }
    Ok(Settings { model:choice.model.clone(),effort:effort.into() })
}

fn option<'a>(config:&'a Json,key:&str)->&'a str {
    config.get("result").get("configOptions").arr().iter().find(|v|field(v,"id")==key).map_or("",|v|field(v,"currentValue"))
}
