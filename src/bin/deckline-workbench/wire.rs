
//! 固定小端、显式标签。每个连接先交换版本，绝不传 Rust 对象内存、指针或进程句柄。
use crate::{block::Block,claude::usage::Tokens,codex::{*,requests::Question,usage::*},json::Json,operation::*,protocol::*};
use std::{path::PathBuf,sync::Arc};

pub const VERSION:u32=1;
pub const MAX_FRAME:usize=128*1024*1024;
/// 后台能力位。协议号不变，新后台在接回时先发 `Data::Caps`；旧后台不发，工作台据此识别并拒发新消息。
pub mod caps {
    /// 完整权限与受守卫的 Codex 分进程，审批模式 untrusted 且核对执行规则。
    pub const ACCESS:u64=1;
    /// 接回后报告真实静默时长。
    pub const QUIET:u64=2;
    /// Start 携带稳定工作区身份，接回时按身份核对。
    pub const SPACE:u64=4;
    /// 按会话区分单人和团队。缺这一位的后台会把派单约定塞进每条消息。
    pub const PROFILE:u64=32;
    pub const ALL:u64=ACCESS|QUIET|SPACE|PROFILE;
    /// 可选能力。Claude 运行中追加。缺这一位时工作台对 Claude 改用「中断并改发」，不算旧后台。
    pub const STEER:u64=8;
    /// 可选能力：能收派单时列出的项目外文件。
    pub const FILES:u64=64;

    // 原有客户端只按位核对低位。保留低 16 位给能力标记，高 48 位只在标记存在时作为构建编号。
    pub const BUILD:u64=16;
    pub const BUILD_SHIFT:u32=16;
    pub fn current_build()->u64 { env!("DECKLINE_BUILD_MS").parse().unwrap() }
}

pub struct Hello { pub protocol_version:u32,pub host_instance_id:String,pub pid:u32 }
pub struct Cursor { pub session_id:u64,pub turn_id:u64,pub last_seq:u64,pub pane:u64 }
pub struct Command { pub instance:String,pub req_id:u64,pub session_id:u64,pub turn_id:u64,pub action:Action }
pub struct Start {
    pub agent:String,pub dir:PathBuf,pub id:String,pub resume:bool,pub temporary:bool,pub access:Access,
    pub settings:Option<Settings>,pub archive:String,pub title:String,pub pane:u64,pub prompt:Prompt,pub summary:String,
    pub dispatch:bool,pub previous:String,
    /// 稳定工作区身份。追加在帧尾，旧工作台不带时为空。
    pub space:String,
    /// 单人或团队的工作方式。追加在帧尾，旧工作台不带时按单人处理。
    pub profile:crate::profile::Profile,
    /// 派单时列出的项目外文件，只有 Gemini 用得上。追加在帧尾，旧工作台不带时为空。
    pub files:Vec<String>,
}
pub enum Action {
    Attach { previous:String,frame:u64,cursors:Vec<Cursor> },Window(u64),Start(Start),Stop,Close,ShutdownAll,
    AckTurn(u64),Decide(RequestKey,Reply),Steer(Prompt),Inspect,List,Open(Entry),Read(Entry,Option<String>),
    Reopen(String),New,Connect(PathBuf),Hold(bool),Models(bool),Status,Detach(String),Language(bool),
}
pub struct Packet { pub instance:String,pub session_id:u64,pub turn_id:u64,pub seq:u64,pub data:Data }
pub enum Data {
    Event(Event),Begin(String,Vec<Arc<str>>),Guard(String),Archive(String),Dispatch(String,u8,bool),Proposal(String),
    Missing,Attached(String),Process(u32),Stopping,Shutdown,Busy(bool),Deadline(u64,u64),Reset,Receipt(u64),Elapsed(u64),Steering(String,Vec<Arc<str>>),
    /// 接回时最近一次真实事件的时刻。在重放之后发，重放的旧事件不能把静默计时清零。
    /// 新后台发 Unix 毫秒时间戳，排队和传输的耗时不会被抹掉；更早的后台发距今毫秒。
    Quiet(u64),
    /// 后台能力位，见 `caps`。只在接回时、`Attached` 之前发一次。
    Caps(u64),
    /// 工作台内部标记，后台不发。连接重建后、游标重放开始前塞进每条保留的路由，之后的旧事件不算新进度，直到 `Quiet` 到达。
    Replay,
}

/// `Data::Quiet` 大于它时按 Unix 毫秒时间戳读，否则按距今毫秒读。
pub const QUIET_ABSOLUTE:u64=1_000_000_000_000;

pub trait Wire:Sized {
    fn put(&self,b:&mut Vec<u8>);
    fn get(b:&mut &[u8])->Option<Self>;
    fn encode(&self)->Vec<u8> { let mut b=Vec::new(); self.put(&mut b); b }
    fn decode(mut b:&[u8])->Option<Self> { let v=Self::get(&mut b)?; b.is_empty().then_some(v) }
}
macro_rules! number {
    ($($t:ty),*)=>{$(impl Wire for $t {
        fn put(&self,b:&mut Vec<u8>) { b.extend(self.to_le_bytes()); }
        fn get(b:&mut &[u8])->Option<Self> { Some(Self::from_le_bytes(b.split_off(..size_of::<Self>())?.try_into().ok()?)) }
    })*}
}
number!(u8,u32,u64,usize,f64);
impl Wire for bool {
    fn put(&self,b:&mut Vec<u8>) { b.push(*self as u8); }
    fn get(b:&mut &[u8])->Option<Self> { match u8::get(b)? { 0=>Some(false),1=>Some(true),_=>None } }
}
impl Wire for String {
    fn put(&self,b:&mut Vec<u8>) { (self.len() as u32).put(b); b.extend(self.as_bytes()); }
    fn get(b:&mut &[u8])->Option<Self> { let n=u32::get(b)? as usize; Some(std::str::from_utf8(b.split_off(..n)?).ok()?.into()) }
}
impl Wire for Arc<str> {
    fn put(&self,b:&mut Vec<u8>) { (self.len() as u32).put(b); b.extend(self.as_bytes()); }
    fn get(b:&mut &[u8])->Option<Self> { String::get(b).map(Into::into) }
}
impl Wire for PathBuf {
    fn put(&self,b:&mut Vec<u8>) { self.to_string_lossy().into_owned().put(b); }
    fn get(b:&mut &[u8])->Option<Self> { String::get(b).map(Into::into) }
}
impl<T:Wire> Wire for Vec<T> {
    fn put(&self,b:&mut Vec<u8>) { (self.len() as u32).put(b); for v in self { v.put(b); } }
    fn get(b:&mut &[u8])->Option<Self> {
        let n=u32::get(b)? as usize;
        if n>b.len() || n>1_000_000 { return None }
        (0..n).map(|_|T::get(b)).collect()
    }
}
impl<T:Wire> Wire for Option<T> {
    fn put(&self,b:&mut Vec<u8>) { self.is_some().put(b); if let Some(v)=self { v.put(b); } }
    fn get(b:&mut &[u8])->Option<Self> { Some(if bool::get(b)? { Some(T::get(b)?) } else { None }) }
}
impl<A:Wire,B:Wire> Wire for (A,B) {
    fn put(&self,b:&mut Vec<u8>) { self.0.put(b); self.1.put(b); }
    fn get(b:&mut &[u8])->Option<Self> { Some((A::get(b)?,B::get(b)?)) }
}
impl<A:Wire,B:Wire,C:Wire> Wire for (A,B,C) {
    fn put(&self,b:&mut Vec<u8>) { self.0.put(b); self.1.put(b); self.2.put(b); }
    fn get(b:&mut &[u8])->Option<Self> { Some((A::get(b)?,B::get(b)?,C::get(b)?)) }
}
impl Wire for Block {
    fn put(&self,b:&mut Vec<u8>) { self.offsets.put(b); (self.bytes.len() as u32).put(b); b.extend(&self.bytes); }
    fn get(b:&mut &[u8])->Option<Self> {
        let offsets=Vec::get(b)?;
        if offsets.last().copied()? as usize>MAX_FRAME { return None }
        let n=u32::get(b)? as usize;
        Some(Self { offsets,bytes:b.split_off(..n)?.to_vec() })
    }
}
impl Wire for Json {
    fn put(&self,b:&mut Vec<u8>) {
        match self {
            Self::Null=>b.push(0),Self::Bool(v)=>{ b.push(1); v.put(b); },Self::Num(v)=>{ b.push(2); v.put(b); },
            Self::Str(v)=>{ b.push(3); v.put(b); },Self::Arr(v)=>{ b.push(4); v.put(b); },
            Self::Obj(v)=>{ b.push(5); (v.len() as u32).put(b); for (k,t) in v { k.put(b); t.put(b); } }
        }
    }
    fn get(b:&mut &[u8])->Option<Self> {
        fn read(b:&mut &[u8],depth:usize)->Option<Json> {
            if depth>128 { return None }
            Some(match u8::get(b)? {
                0=>Json::Null,1=>Json::Bool(bool::get(b)?),2=>Json::Num(f64::get(b)?),3=>Json::Str(String::get(b)?),
                4=>Json::Arr((0..u32::get(b)?).map(|_|read(b,depth+1)).collect::<Option<_>>()?),
                5=>Json::Obj((0..u32::get(b)?).map(|_|Some((String::get(b)?,read(b,depth+1)?))).collect::<Option<_>>()?),
                _=>return None,
            })
        }
        read(b,0)
    }
}
macro_rules! fields {
    ($t:ty,$($f:ident),+)=>{impl Wire for $t {
        fn put(&self,b:&mut Vec<u8>) { $(self.$f.put(b);)+ }
        fn get(b:&mut &[u8])->Option<Self> { Some(Self { $($f:Wire::get(b)?),+ }) }
    }}
}
macro_rules! tagged {
    (@read $b:ident $name:ident)=>{ Wire::get($b)? };
    ($t:ty,$($id:literal $v:ident $(($($f:ident),+))? $({$($s:ident),+})?),+ $(,)?)=>{impl Wire for $t {
        fn put(&self,b:&mut Vec<u8>) {
            match self { $(Self::$v $(($($f),+))? $({$($s),+})?=>{ b.push($id); $($($f.put(b);)+)? $($($s.put(b);)+)? }),+ }
        }
        fn get(b:&mut &[u8])->Option<Self> {
            Some(match u8::get(b)? { $($id=>Self::$v $(($(tagged!(@read b $f)),+))? $({$($s:Wire::get(b)?),+})?),+, _=>return None })
        }
    }}
}
fields!(Hello,protocol_version,host_instance_id,pid);
fields!(Cursor,session_id,turn_id,last_seq,pane);
fields!(Command,instance,req_id,session_id,turn_id,action);
// space、profile 和 files 依次追加在末尾：旧工作台发来的 Start 没有这一段时读为空，不拒收整帧。
impl Wire for Start {
    fn put(&self,b:&mut Vec<u8>) {
        self.agent.put(b); self.dir.put(b); self.id.put(b); self.resume.put(b); self.temporary.put(b); self.access.put(b); self.settings.put(b);
        self.archive.put(b); self.title.put(b); self.pane.put(b); self.prompt.put(b); self.summary.put(b); self.dispatch.put(b); self.previous.put(b);
        self.space.put(b); self.profile.put(b);
        // 上一版后台多收一个字节都会断开，没有文件时照原来的格式发。
        if !self.files.is_empty() { self.files.put(b); }
    }
    fn get(b:&mut &[u8])->Option<Self> {
        let (agent,dir,id,resume,temporary,access,settings)=(Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?);
        let (archive,title,pane,prompt,summary,dispatch,previous)=(Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?);
        let space=if b.is_empty() { String::new() } else { Wire::get(b)? };
        let profile=if b.is_empty() { Default::default() } else { Wire::get(b)? };
        let files=if b.is_empty() { Vec::new() } else { Wire::get(b)? };
        Some(Self { agent,dir,id,resume,temporary,access,settings,archive,title,pane,prompt,summary,dispatch,previous,space,profile,files })
    }
}
fields!(Packet,instance,session_id,turn_id,seq,data);
fields!(Prompt,text,images);
fields!(Entry,id,title,updated,path,model,effort);
fields!(Settings,model,effort);
fields!(Model,text_only,name,id,efforts,default);
fields!(Usage,context,window,input,cached,output,reasoning,total);
fields!(Tokens,input,read,write,output,duration,context);
fields!(Window,minutes,remaining,reset);
fields!(Limits,primary,secondary,allowed);
fields!(RequestKey,id,tag);
fields!(Question,id,title,text,options,custom);
fields!(Request,id,tag,item,kind);
fields!(Plan,steps,explanation);
// 工具类别追加在末尾。Operation 只出现在 Event::Tool 帧尾：旧 Host 不带这一段时按「命令」读入，不拒收整帧。
impl Wire for Operation {
    fn put(&self,b:&mut Vec<u8>) {
        self.id.put(b); self.agent.put(b); self.edits.put(b); self.title.put(b); self.state.put(b);
        self.test_failed.put(b); self.body.put(b); self.aggregate_bytes.put(b); self.summary.put(b); self.activity.put(b);
    }
    fn get(b:&mut &[u8])->Option<Self> {
        let (id,agent,edits,title,state)=(Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?);
        let (test_failed,body,aggregate_bytes,summary)=(Wire::get(b)?,Wire::get(b)?,Wire::get(b)?,Wire::get(b)?);
        let activity=if b.is_empty() { Default::default() } else { Wire::get(b)? };
        Some(Self { id,agent,edits,title,state,test_failed,body,aggregate_bytes,summary,activity })
    }
}
tagged!(crate::operation::Activity,0 Command,1 Test,2 Read,3 Edit,4 Search,5 List,6 Web,7 Agent,8 Tool);
fields!(AgentCall,role,workers,control);
fields!(Summary,start,test,stderr);
fields!(Edits,paths,lines);
impl Wire for Preview {
    fn put(&self,b:&mut Vec<u8>) { self.0.put(b); }
    fn get(b:&mut &[u8])->Option<Self> { Some(Self(Vec::get(b)?)) }
}
tagged!(Access,0 Read,1 Review,2 Full);
tagged!(State,0 Running,1 Passed,2 Failed,3 Declined,4 Stopped,5 Unknown);
tagged!(Body,0 Item(item),1 Packed(block));
tagged!(Line,0 Heading,1 Text,2 Label,3 Code,4 Add,5 Remove);
tagged!(Part,0 Line(kind,text),1 Patch(item));
tagged!(RequestKind,0 Relay{text},1 RelayEdit{path},2 Ask{questions,blocking},3 Approval{once,file},4 Permissions);
tagged!(Reply,0 Answer(answers),1 Accept,2 Decline);
tagged!(Action,0 Attach{previous,frame,cursors},1 Window(hwnd),2 Start(start),3 Stop,4 Close,5 ShutdownAll,6 AckTurn(seq),7 Decide(key,reply),
    8 Steer(prompt),9 Inspect,10 List,11 Open(entry),12 Read(entry,error),13 Reopen(id),14 New,15 Connect(dir),16 Hold(busy),17 Models(refresh),18 Status,19 Detach(jobs),20 Language(english));
tagged!(Data,0 Event(event),1 Begin(summary,images),2 Guard(id),3 Archive(json),4 Dispatch(nonce,targets,follow),5 Proposal(text),
    6 Missing,7 Attached(busy),8 Process(pid),9 Stopping,10 Shutdown,11 Busy(busy),12 Deadline(id,expires),13 Reset,14 Receipt(seq),15 Elapsed(ms),16 Steering(summary,images),17 Quiet(ms),18 Caps(bits),19 Replay);
tagged!(Event,0 Ready{model,effort,id,path},1 Models(models),2 Defaults(settings),3 Limits(snapshot),4 Rolling(limits),5 Inspected,6 Settings(settings),
    7 Rerouted(model),8 Usage(usage),9 ClaudeUsage(tokens),10 ClaudeContext(used,size),11 Duration(ms),12 Steered(turn,accepted),13 Patch(diff),14 Image(data),
    15 Listed(entries),16 ReadRollout(entry),17 Restored(entry),18 NotLoaded(error),19 Running,20 Text(text),21 FinalText(text),22 Tool(op),
    23 ToolOutput{item,delta},24 Request(request,preview),25 Resolved(key),26 Plan(plan),27 Activity(text),28 Denied(text),29 Done,30 Stopped,31 Failed(error),32 Closed(error));

#[test]
fn tool_frames_keep_output_deltas_and_large_payloads() {
    let delta="汉字\n".repeat(300000);
    let frame=Data::Event(Event::ToolOutput { item:"tool".into(),delta:delta.clone() }).encode();
    let Some(Data::Event(Event::ToolOutput{item,delta:got}))=Data::decode(&frame) else { panic!() };
    assert_eq!((item.as_str(),got.as_str()),("tool",delta.as_str()));
    let mut extra=frame;
    extra.push(0);
    assert!(Data::decode(&extra).is_none());
}

// 工具类别随帧传到前端；旧 Host 的帧没有这一段时仍能读入，按命令显示。
#[test]
fn tool_frames_carry_the_real_activity_and_old_frames_still_decode() {
    use crate::operation::Activity;
    let mut op=Operation::local("r","读取",String::from("读取 a.rs"),State::Running,"","");
    op.activity=(Activity::Read,"a.rs".into());
    let frame=Data::Event(Event::Tool(op)).encode();
    let Some(Data::Event(Event::Tool(got)))=Data::decode(&frame) else { panic!() };
    assert_eq!(got.activity,(Activity::Read,"a.rs".into()));
    // 旧格式：去掉末尾的类别。
    let old=&frame[..frame.len()-9];
    let Some(Data::Event(Event::Tool(got)))=Data::decode(old) else { panic!("旧帧应能读入") };
    assert_eq!(got.activity,(Activity::Command,String::new()));
    assert!(Data::decode(&frame[..frame.len()-1]).is_none(),"截断的新帧仍拒收");
}

// Start 帧尾的工作区身份可往返；旧工作台不带时读为空，截断的新帧仍拒收。能力位可往返。
#[test]
fn start_frames_carry_the_workspace_identity_and_old_frames_still_decode() {
    let start=Start { agent:"Gemini".into(),dir:"C:/repo".into(),id:"g1".into(),resume:false,temporary:false,access:Access::Review,settings:None,
        archive:String::new(),title:"t".into(),pane:3,prompt:Prompt::from("hi"),summary:"hi".into(),dispatch:true,previous:String::new(),space:"c:\\repo\\<general>".into(),
        profile:crate::profile::Profile { team:false,hide:vec!["collab".into()],guide:String::new() },files:vec!["C:/a.md".into()] };
    let frame=Action::Start(start).encode();
    let Some(Action::Start(got))=Action::decode(&frame) else { panic!() };
    assert_eq!((got.space.as_str(),got.id.as_str()),("c:\\repo\\<general>","g1"));
    assert_eq!((got.profile.hide.as_slice(),got.files.as_slice()),(["collab".to_owned()].as_slice(),["C:/a.md".to_owned()].as_slice()));
    let plain=&frame[..frame.len()-got.files.encode().len()];
    assert!(matches!(Action::decode(plain),Some(Action::Start(s)) if s.files.is_empty() && s.profile==got.profile),"不带文件清单的旧帧应能读入");
    // 没有文件时一个字节都不多，上一版后台照样收。
    let Some(Action::Start(old))=Action::decode(plain) else { panic!() };
    assert_eq!(Action::Start(old).encode(),plain);
    let earlier=&plain[..plain.len()-got.profile.encode().len()];
    let Some(Action::Start(got))=Action::decode(earlier) else { panic!("旧帧应能读入") };
    assert!(got.profile==Default::default() && !got.space.is_empty());
    let old=&earlier[..earlier.len()-4-got.space.len()];
    let Some(Action::Start(got))=Action::decode(old) else { panic!("旧帧应能读入") };
    assert!(got.space.is_empty());
    assert!(Action::decode(&frame[..frame.len()-1]).is_none());
    assert!(matches!(Data::decode(&Data::Caps(caps::ALL).encode()),Some(Data::Caps(caps::ALL))));
}

#[test]
fn frame_round_trip_rejects_invalid_or_truncated_approval() {
    let r=Request::local_approval("tag","item",true);
    let key=r.key();
    let bytes=Data::Event(Event::Request(r,Preview::default())).encode();
    for n in 0..bytes.len() { assert!(Data::decode(&bytes[..n]).is_none()); }
    let Some(Data::Event(Event::Request(r,_)))=Data::decode(&bytes) else { panic!() };
    assert!(r.matches(&key));
    assert!(Action::decode(&[255]).is_none());
}
