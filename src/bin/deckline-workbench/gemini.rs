//! 通过本机 Antigravity 直连 Gemini，按项目和会话编号恢复。
use crate::{codex::Event,protocol::Record,json::{Json,quote},projects::key};
use crate::language::tr;
mod progress;
mod receipt;
mod archive;
pub(crate) mod files;
#[cfg(test)]
pub use archive::display_note;
pub(crate) mod gate;
#[allow(unused_imports)]
pub use archive::{hold,fill};
pub use gate::Access;
pub(crate) mod acp;
use crate::codex::usage::{Model,Settings};
use progress::Tool;
use std::{env,io::Read,os::windows::process::CommandExt,path::{Path,PathBuf},process::{Command,Stdio},
    sync::{Arc,atomic::{AtomicBool,Ordering},mpsc::{self,Sender,Receiver,TryRecvError}},thread,time::{Duration,Instant}};

const MODEL:&str="gemini-4-neon";
type Checked<T>=Result<T,&'static str>;

/// 固定的失败说明在模块里用中文比对，交出去和显示时才换成界面语言。存下的记录里两种都可能有。
pub(crate) fn said(reason:&'static str)->&'static str { if crate::language::is_en() { english(reason).unwrap_or(reason) } else { reason } }
fn english(reason:&str)->Option<&'static str> { acp::WORDS.iter().chain(gate::WORDS).chain(gate::long_prompt::WORDS).find(|w|w.0==reason).map(|w|w.1) }

// 对话和历史里优先显示项目内的相对路径。审批仍用原始路径。
fn local_name(tree:&str,file:&Path)->String {
    let name=if !tree.is_empty() && key(file).strip_prefix(tree).is_some_and(|t|t.starts_with('\\')) {
        file.components().skip(Path::new(tree).components().count()).collect::<PathBuf>()
    } else { file.to_owned() };
    name.to_string_lossy().replace('\\',"/")
}

fn field<'a>(v:&'a Json,k:&str)->&'a str { v.get(k).str().unwrap_or("") }
pub(crate) fn valid(id:&str)->bool {
    id.len()==36 && id.bytes().enumerate().all(|(n,b)|if matches!(n,8|13|18|23) { b==b'-' } else { b.is_ascii_hexdigit() })
}

#[derive(Clone,Default)]
struct Link {
    id:String,
    tree:String,
}

enum Update {
    Progress(Event),
    Configured(Link,Settings), Submitted(String), Operation(usize,Tool,crate::operation::Operation), Completed,
}

#[derive(Default)]
pub struct Session {
    pub profile:crate::profile::Profile,
    /// 派单时列出的项目外文件，下一轮可以读。
    pub files:Vec<String>,
    dispatch:Option<crate::dispatch::Endpoint>,
    native:acp::Native,
    guard_id:String,
    link:Link,
    archive:archive::Archive,
    receipts:std::collections::BTreeMap<usize,receipt::Receipt>,
    turns:Vec<(String,String,Vec<Tool>)>,
    encoded:String,
    rx:Option<Receiver<Update>>,
    cancelled:Arc<AtomicBool>,
    settings:Settings,
}

impl Session {
    pub fn prepare_guard(&mut self)->&str {
        self.guard_id=gate::scope().unwrap_or_default();
        &self.guard_id
    }

    pub fn dispatch_endpoint(&mut self)->Option<&crate::dispatch::Endpoint> {
        if self.dispatch.is_none() { self.dispatch=crate::dispatch::Endpoint::new(); }
        self.dispatch.as_ref()
    }

    pub fn btw()->Self {
        let mut session=Self::direct();
        session.native.btw=true;
        session
    }
    pub fn direct()->Self { Self::with_access(Access::Read) }
    pub fn with_access(access:Access)->Self {
        let mut s=Self::default();
        s.native.access=access;
        s
    }
    pub fn access(&self)->Access { self.native.access }
    pub fn switch_access(&mut self,access:Access)->Checked<()> {
        let n=&mut self.native;
        if !n.inflight.is_empty() { return Err(tr("请等本轮结束再切换权限","Wait for this turn to end before changing access")) }
        if n.access!=access {
            n.scope=if matches!(access,Access::Read|Access::Review) { gate::scope().map_err(said)? } else { String::new() };
            n.access=access;
        }
        Ok(())
    }
    pub fn permission_key(&self)->Option<String> {
        Some(format!("{}/{}",self.native.access.tag(),self.native.scope))
    }
    pub fn reply(&self,r:crate::codex::RequestKey,choice:crate::codex::Reply)->bool {
        self.native.reply(r,choice)
    }
    pub fn shutdown(&mut self,limit:Instant) {
        self.stop();
        self.native.shutdown(limit);
    }
    pub fn id(&self)->&str { &self.link.id }
    pub fn settings(&self)->Settings {
        if self.settings.model.is_empty() { Settings { model:MODEL.into(),effort:String::new() } } else { self.settings.clone() }
    }
    /// 各轮问答原文。
    pub fn texts(&self)->impl Iterator<Item=(&str,&str)> { self.turns.iter().map(|(q,a,_)|(q.as_str(),a.as_str())) }
    pub fn usage(&self)->(usize,usize) { (self.turns.len(),self.turns.iter().map(|(_,_,calls)|calls.len()).sum()) }

    /// 在 CLI 里新建的会话接到这条聊天上。
    pub(crate) fn adopt(&mut self,id:&str,dir:&Path) { if self.link.id.is_empty() { self.link=Link { id:id.into(),tree:crate::projects::key(dir) }; } }

    pub(crate) fn import_cli(&mut self,turns:Vec<(String,String)>) {
        for (question,answer) in turns { self.append(question,answer,Vec::new()); }
    }

    fn append(&mut self,q:String,a:String,tools:Vec<Tool>) {
        if !self.encoded.is_empty() { self.encoded.push(','); }
        let data=tools.iter().map(Tool::save).collect::<Vec<_>>().join(",");
        self.encoded.push_str(&format!("[{},{},[{data}]]",quote(&q),quote(&a)));
        self.turns.push((q,a,tools));
    }

    #[cfg(test)]
    pub fn snapshot(&self)->String { let mut budget=[usize::MAX;2]; self.save_with_budget(&mut budget) }

    pub fn save_with_budget(&self,budget:&mut [usize;2])->String {
        let n=&self.native;
        format!(r#"{{"id":{},"tree":{},"turns":[{}],"transport":"acp","access":{},"scope":{},"inflight":{},"receipts":[{}]{}{}{}}}"#,
            quote(&self.link.id),quote(&self.link.tree),self.encoded,quote(n.access.tag()),quote(&n.scope),quote(&n.inflight),
            self.save_receipts(),n.save_progress(),self.archive.save(budget),self.settings.overrides())
    }

    pub fn load(v:&Json)->Option<Self> {
        if field(v,"transport")!="acp" { return None }
        let link=Link { id:field(v,"id").into(),tree:field(v,"tree").into() };
        if !link.id.is_empty() && (!valid(&link.id) || link.tree.is_empty()) { return None }
        let Json::Obj(fields)=v else { return None };
        let access=Access::load(fields.get("access"))?;
        if fields.get("scope").is_some_and(|s|s.str().is_none()) { return None }
        let scope=field(v,"scope");
        let gated=matches!(access,Access::Read|Access::Review);
        if !scope.is_empty() && (!valid(scope) || !gated) || gated && scope.is_empty() && !link.id.is_empty() { return None }
        let mut session=Self::with_access(access);
        session.native.scope=scope.into();
        session.link=link;
        let settings=Settings::from_thread(v);
        if !settings.model.is_empty() {
            if !valid_model(&settings.model) || !settings.effort.is_empty() && !valid_level(&settings.effort) { return None }
            session.settings=settings;
        }
        session.load_turns(v)?;
        if let Some(q)=v.get("inflight").str().filter(|q|!q.is_empty()) {
            let tools=v.get("operations").arr().iter().map(Tool::load).collect::<Option<Vec<_>>>()?;
            session.append(q.into(),field(v,"partial").into(),tools);
            session.stamp("上次退出时尚未收到最终结果，未自动重发。");
        }
        session.read_receipts(v.get("receipts"));
        session.archive.load(v,session.turns.len());
        Some(session)
    }

    // 仅导入可读的问答，不继承外部会话编号、权限或待执行指令。
    pub fn load_turns(&mut self,v:&Json)->Option<()> {
        for pair in v.get("turns").arr() {
            let (q,a,tools)=match pair.arr() {
                [q,a]=>(q,a,Vec::new()),
                [q,a,Json::Arr(calls)]=>(q,a,calls.iter().map(Tool::load).collect::<Option<Vec<_>>>()?),
                _=>return None,
            };
            self.append(q.str()?.into(),a.str()?.into(),tools);
        }
        Some(())
    }

    pub fn replay(&self,mut emit:impl FnMut(Record)) {
        for (i,(q,a,tools)) in self.turns.iter().enumerate() {
            self.replay_turn(&mut emit,i,q,a,tools);
        }
    }

    #[cfg(test)]
    pub fn submit(&mut self,dir:&Path,text:String,summary:&str)->Checked<()> { self.submit_with_settings(dir,text,summary,None) }

    #[cfg(test)]
    pub fn submit_with_settings(&mut self,dir:&Path,text:String,summary:&str,choice:Option<Settings>)->Checked<()> {
        self.submit_message(dir,text,summary,choice,Vec::new())
    }

    pub fn submit_message(&mut self,dir:&Path,text:String,summary:&str,choice:Option<Settings>,images:Vec<Arc<str>>)->Checked<()> {
        if text.contains('\0') { return Err(tr("消息含无效字符，请检查内容","The message contains invalid characters")) }
        self.receipts.remove(&self.turns.len());
        self.start_native(dir,text,summary,choice,images).map_err(said)
    }

    pub fn stop(&self) { self.cancelled.store(true,Ordering::Release); }

    fn end_native(&mut self,note:Option<&str>)->String {
        let n=&mut self.native;
        if n.inflight.is_empty() { return String::new() }
        let question=std::mem::take(&mut n.inflight);
        let answer=std::mem::take(&mut n.answer);
        let tools=std::mem::take(&mut n.tools);
        // 只有完整结束才能回传。工具之前的文字仅用于阅读。
        let mut final_text=String::new();
        if note.is_none() {
            let at=tools.last().and_then(|t|t.at).unwrap_or(0);
            if let Some(body)=answer.get(at..) { final_text.push_str(body); }
        }
        self.append(question,answer,tools);
        if let Some(note)=note { self.stamp(note); }
        final_text
    }

    pub fn next(&mut self)->Result<Event,TryRecvError> {
        let update=match self.rx.as_ref().ok_or(TryRecvError::Disconnected)?.try_recv() {
            Err(TryRecvError::Disconnected) if !self.native.inflight.is_empty()=>
                Update::Progress(Event::Failed(tr("Gemini 通信中断，已保留收到的内容，未自动重发","Lost the connection to Gemini. What arrived is kept. Nothing was resent").into())),
            other=>other?,
        };
        Ok(match update {
            Update::Configured(link,settings)=>{
                self.link=link;
                self.settings=settings.clone();
                Event::Settings(settings)
            }
            Update::Submitted(question)=>{
                self.native.inflight=question;
                self.archive.submitted(self.turns.len());
                Event::Running
            }
            Update::Operation(index,mut tool,op)=>{
                self.archive.detail((self.turns.len(),index),std::mem::take(&mut tool.detail));
                {
                    let n=&mut self.native;
                    if let Some(prior)=n.tools.get_mut(index) {
                        tool.at=prior.at;
                        *prior=tool;
                    } else {
                        tool.at=Some(n.answer.len());
                        n.tools.push(tool);
                    }
                }
                Event::Tool(op)
            }
            Update::Completed=>Event::FinalText(self.end_native(None)),
            Update::Progress(e)=>{
                if matches!(e,Event::Stopped|Event::Done|Event::Failed(_)) { self.rx=None; self.archive.staged.clear(); }
                if let Event::Text(chunk)=&e && !self.native.inflight.is_empty() { self.native.answer+=chunk; }
                match &e {
                    Event::Stopped=>{ self.end_native(Some("本轮已停止")); }
                    Event::Failed(reason)=>{ self.end_native(Some(&format!("本轮未完成 · {reason}"))); }
                    _=>{}
                }
                e
            }
        })
    }
}

impl Drop for Session { fn drop(&mut self) { self.stop(); } }

fn valid_model(id:&str)->bool {
    (id.starts_with("gemini-") || id.starts_with("claude-")) && id.len()<=128 &&
        id.bytes().all(|b|b.is_ascii_alphanumeric() || matches!(b,b'-'|b'.'|b'_'))
}

fn valid_level(value:&str)->bool { !value.is_empty() && value.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'-') }
