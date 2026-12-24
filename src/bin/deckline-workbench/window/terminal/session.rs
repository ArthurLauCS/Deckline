//! CLI 会话。同一时刻只有一方写会话：打开时从聊天的会话接着跑，新问答边答边存，聊天随时读得到。
use super::*;
use super::pty::Pty;
use crate::{claude::project::Project,codex::usage::Settings,gemini,json::Json,profile::Profile,projects::key};
use std::{fs::{self,File},io::{BufRead,BufReader,Read,Seek,SeekFrom},path::Path,process::Command,sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering::*}},time::{SystemTime,UNIX_EPOCH}};

pub(super) type Turns=Vec<(String,String)>;
pub(super) type Checked<T>=std::result::Result<T,String>;
const MISSING:&str="未找到本机 CLI，请先安装";
const RECORD:&str="CLI 里的新内容没能带回聊天，原记录仍在 CLI 的历史里";

/// `Menu` 是 Claude 报告的「有菜单开着」，不一定要用户处理。
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum State { Opening,Busy,Waiting,Menu,Idle }
/// `Asked` 是刚提的问题，`Turn` 表示有聊天还没读到的新问答，`Background` 是答完以后还有没有任务留在后台跑。
/// `Order` 是 CLI 里的队长叫队友干活。`Moved` 是 CLI 里用 /clear、/new 或 /resume 换了会话，带着原来那条还没单独保存过的问答。
pub(super) enum Output { Bytes(Vec<u8>),State(State),Started(String,PathBuf),Asked(String),Turn,Background(bool),Moved(String,PathBuf,Turns),Order(crate::ask::Order),End(Checked<Turns>) }
/// `Submit` 是替用户输入一条命令并回车。
pub(super) enum Input { Write(Vec<u8>),Submit(String),Resize((u16,u16)),Close }

/// 后台线程往窗口送数据。窗口还没处理完上一批时不重复催，忙时自动合并。
#[derive(Clone)]
pub(super) struct Out { pub(super) tx:SyncSender<Output>,pub(super) hwnd:Arc<std::sync::atomic::AtomicIsize>,pub(super) key:Arc<AtomicU64>,pub(super) posted:Arc<AtomicBool> }
impl Out {
    fn send(&self,item:Output)->bool {
        if self.tx.send(item).is_err() { return false }
        self.wake();
        true
    }
    pub(super) fn wake(&self) {
        if !self.posted.swap(true,AcqRel) { unsafe { let _=PostMessageW(Some(HWND(self.hwnd.load(Relaxed) as _)),OUTPUT,WPARAM(self.key.load(Relaxed) as usize),LPARAM(0)); } }
    }
}

pub(super) enum Target {
    Claude(Project,Settings),
    Codex { dir:PathBuf,file:PathBuf,id:String,access:Permission,profile:Profile,settings:Settings },
    Gemini { dir:PathBuf,id:String,access:gemini::Access,profile:Profile,settings:Settings },
}

impl Target {
    pub(super) fn new(chat:&chat::Chat,dir:&Path)->Checked<Self> {
        if !dir.is_dir() { return Err(tr("项目目录已移动，请重新打开项目","Project folder moved. Reopen it.").into()) }
        let settings=chat.cli_settings();
        if let Some(p)=chat.project() {
            let mut p=p.clone();
            p.access=chat.access;
            p.profile=chat.profile();
            // 聊天里还没发过消息时，CLI 直接用同一个编号开新会话，回来后仍是这一条。
            p.resume|=transcript(&p).is_some_and(|f|f.is_file());
            return Ok(Self::Claude(p,settings))
        }
        if chat.claude.is_some() { return Err(tr("临时会话没有项目，不能用 CLI 打开","Temporary chats have no project.").into()) }
        let id=workspace::relay::start_id(chat);
        if let Some(g)=&chat.gemini { return Ok(Self::Gemini { dir:dir.into(),id,access:g.access(),profile:chat.profile(),settings }) }
        Ok(Self::Codex { dir:dir.into(),file:chat.path.clone(),id,access:chat.access,profile:chat.profile(),settings })
    }

    /// 启动、转发输入输出、留意新问答，直到 CLI 退出。返回还没单独保存过的问答。
    /// `team` 是给队长的说明，单人会话没有。
    pub(super) fn run(self,size:(u16,u16),rx:Receiver<Input>,out:&Out,team:Option<String>)->Checked<Turns> {
        let mut watch=Watch::new(&self)?;
        let to=out.clone();
        let seat=team.and_then(|guide|crate::ask::Seat::open(guide,move |order|to.send(Output::Order(order))));
        let (mut cmd,dir,gate)=self.command(seat.as_ref())?;
        clean(&mut cmd);
        let (mut pty,mut read)=Pty::open(&cmd,&dir,size).map_err(|e|format!("{} · {e}",tr("无法打开 CLI","Cannot open the CLI")))?;
        let begin=Instant::now();
        let last=Arc::new(AtomicU64::new(0));
        let (seen,screen)=(last.clone(),out.clone());
        let _=thread::Builder::new().name("cli-read".into()).spawn(move ||{
            let mut buf=[0;16384];
            while let Ok(n)=read.read(&mut buf) {
                seen.store(begin.elapsed().as_millis() as u64+1,Relaxed);
                if n==0 || !screen.send(Output::Bytes(buf[..n].to_vec())) { break }
            }
        });
        let mut entered=None;
        let mut state=State::Opening;
        let mut spare=Spare::default();
        let mut checked=Instant::now();
        let mut closing:Option<(Instant,Instant)>=None;
        let code=loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Input::Write(data))=>{
                    let _=pty.write(&data);
                    if data.contains(&b'\r') { entered.get_or_insert_with(SystemTime::now); }
                }
                Ok(Input::Submit(text))=>{
                    // 输入框里写了一半的先清掉，不然会和命令连成一句发出去。Claude 里按 Ctrl+Y 能找回。
                    for (keys,wait) in [("\x15",120),(text.as_str(),120),("\r",0)] {
                        let _=pty.write(keys.as_bytes());
                        thread::sleep(Duration::from_millis(wait));
                    }
                    entered.get_or_insert_with(SystemTime::now);
                }
                Ok(Input::Resize(size))=>pty.resize(size),
                Ok(Input::Close)=>{
                    // 闲着的直接结束：问答早已逐条落盘，不用等它自己收尾。Gemini 要自己退出才写完整。
                    watch.poll(out,&pty.processes(),gate.as_ref(),&mut entered);
                    if state!=State::Busy && !watch.unfinished() && !watch.starting(begin.elapsed()) { break 0 }
                    closing.get_or_insert((Instant::now(),Instant::now()-Duration::from_secs(1)));
                }
                Err(mpsc::RecvTimeoutError::Timeout)=>{}
                Err(_)=>{ watch.poll(out,&[],None,&mut entered); return Ok(Vec::new()) }
            }
            if let Some(code)=pty.exited() { break code }
            // 三家 CLI 都是连按 Ctrl+C 退出：先清掉输入框，再确认退出。三秒还不走就直接结束，记录早已逐条落盘。
            if let Some((start,tick))=&mut closing {
                if start.elapsed()>Duration::from_secs(3) { break 0 }
                if tick.elapsed()>=Duration::from_millis(220) { let _=pty.write(b"\x03"); *tick=Instant::now(); }
                continue
            }
            if checked.elapsed()<Duration::from_millis(300) { continue }
            checked=Instant::now();
            let alive=pty.processes();
            // 换了会话，CLI 自带的那些进程也会跟着换，重新数。
            if watch.poll(out,&alive,gate.as_ref(),&mut entered) { spare=Spare { left:spare.left,..Default::default() }; }
            let at=last.load(Relaxed);
            let next=watch.state(state,(at!=0).then(||begin.elapsed().as_millis() as u64+1-at));
            // 先报后台还有任务，再报闲下来，中间不留会被直接收掉的空档。
            let own=seat.as_ref().map(|s|s.tools()).unwrap_or_default();
            if let Some(left)=spare.count(next,pty.working(&own),watch.shell()) { out.send(Output::Background(left)); }
            if next!=state { state=next; out.send(Output::State(state)); }
        };
        drop(pty);
        watch.poll(out,&[],gate.as_ref(),&mut entered);
        if code!=0 && closing.is_none() && begin.elapsed()<Duration::from_secs(8) { return Err(tr("CLI 没能启动","The CLI could not start").into()) }
        watch.finish(out)
    }

    fn command(&self,seat:Option<&crate::ask::Seat>)->Checked<(Command,PathBuf,Option<gemini::gate::Gate>)> {
        match self {
            Self::Claude(p,s)=>{
                let mut cmd=p.interactive()?;
                if !s.model.is_empty() { cmd.args(["--model",&s.model]); }
                if !s.effort.is_empty() { cmd.args(["--effort",&s.effort]); }
                if let Some(s)=seat { s.claude(&mut cmd); }
                Ok((cmd,p.dir.clone(),None))
            }
            Self::Codex { dir,id,access,profile,settings,.. }=>{
                let mut cmd=Command::new(crate::codex::executable().ok_or(MISSING)?);
                crate::guard::plain(&mut cmd)?;
                // 新会话也记成工作台建立的，回到聊天后能按同一条记录接着用。
                cmd.env("CODEX_INTERNAL_ORIGINATOR_OVERRIDE","deckline_workbench");
                if !id.is_empty() { cmd.arg("resume"); }
                // 历史留在终端里，滚动条、查找和选字都用得上。
                cmd.arg("--no-alt-screen");
                let (sandbox,approval)=match access {
                    Permission::Read=>("read-only","never"),
                    // 只读沙盒里读文件不用问，写入和越界的命令都会先问。
                    Permission::Review=>("read-only","on-request"),
                    Permission::Full=>("danger-full-access","never"),
                };
                cmd.args(["--sandbox",sandbox,"--ask-for-approval",approval]);
                if !settings.model.is_empty() { cmd.args(["--model",&settings.model]); }
                if !settings.effort.is_empty() { cmd.args(["-c",&format!("model_reasoning_effort={}",crate::json::quote(&settings.effort))]); }
                if !profile.hide.is_empty() { cmd.args(["-c",&format!("skills.config=[{}]",profile.hide.iter().map(|s|format!("{{name={},enabled=false}}",crate::json::quote(s))).collect::<Vec<_>>().join(","))]); }
                if let Some(s)=seat { s.codex(&mut cmd); }
                if !id.is_empty() { cmd.arg(id); }
                Ok((cmd,dir.clone(),None))
            }
            Self::Gemini { dir,id,access,profile,settings }=>{
                let mut cmd=Command::new(gemini::acp::executable().ok_or(MISSING)?);
                crate::guard::plain(&mut cmd)?;
                cmd.env("DECKLINE_GEMINI_DIR",dir);
                if !id.is_empty() { cmd.args(["--conversation",id]); }
                if let Some(dir)=profile.gemini_folder() { cmd.arg("--add-dir").arg(dir); }
                if !settings.model.is_empty() { cmd.args(["--model",&settings.model]); }
                if !settings.effort.is_empty() { cmd.args(["--effort",&settings.effort]); }
                let gate=gemini::gate::Gate::watch(&mut cmd,*access,&gemini::gate::scope()?,seat.and_then(|s|s.gemini()))?;
                Ok((cmd,dir.clone(),gate))
            }
        }
    }
}

/// 去掉外层 CLI 会话留下的标记，新开的 CLI 不会把自己当成别人的子任务。
fn clean(cmd:&mut Command) {
    crate::dispatch::Endpoint::configure(cmd,None);
    for k in ["CODEX_THREAD_ID","CODEX_SESSION_ID","CODEX_TOOL_CALL_ID","CLAUDECODE","CLAUDE_CODE_ENTRYPOINT","CLAUDE_CODE_SESSION_ID","NO_COLOR"] { cmd.env_remove(k); }
    cmd.env("TERM","xterm-256color").env("COLORTERM","truecolor").env("FORCE_COLOR","3");
}

fn home(variable:&str,folder:&str)->Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from).or_else(||std::env::var_os("USERPROFILE").map(|p|PathBuf::from(p).join(folder))).filter(|p|p.is_absolute())
}

/// 当前目录和编号对应的那一份记录，不扫描其他项目。
fn transcript(p:&Project)->Option<PathBuf> {
    let folder=p.dir.to_str()?.chars().map(|c|if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>();
    Some(home("CLAUDE_CONFIG_DIR",".claude")?.join("projects").join(folder).join(format!("{}.jsonl",p.id)))
}

/// 从某个位置起逐行读一份还在增长的记录，没写完的半行留到下次。
struct Tail { path:PathBuf,at:u64,rest:Vec<u8> }
impl Tail {
    fn end(path:PathBuf)->Self { let at=fs::metadata(&path).map_or(0,|m|m.len()); Self { path,at,rest:Vec::new() } }
    fn lines(&mut self)->Vec<String> {
        let Ok(mut f)=File::open(&self.path) else { return Vec::new() };
        if f.metadata().is_ok_and(|m|m.len()<=self.at) || f.seek(SeekFrom::Start(self.at)).is_err() { return Vec::new() }
        let mut data=Vec::new();
        let Ok(n)=f.read_to_end(&mut data) else { return Vec::new() };
        self.at+=n as u64;
        self.rest.extend(data);
        let Some(end)=self.rest.iter().rposition(|&b|b==b'\n') else { return Vec::new() };
        let tail=self.rest.split_off(end+1);
        let done=std::mem::replace(&mut self.rest,tail);
        String::from_utf8_lossy(&done).lines().map(str::to_owned).collect()
    }
}

/// Claude 自己登记的运行情况：现在是哪条会话、忙不忙、答完以后还有没有命令在后台跑。/clear、/resume 换了会话也看得到。
type Seat=(String,State,bool);
fn registered(pid:u32,since:u64)->Option<Seat> { seat(&fs::read_to_string(home("CLAUDE_CONFIG_DIR",".claude")?.join(format!("sessions/{pid}.json"))).ok()?,since) }

/// CLI 自己是哪个进程。认准以后就不换：它跑的命令里可能又开了一个 Claude，也会登记，那不是换了会话。
fn own(pid:Option<u32>,alive:&[u32],known:impl Fn(u32)->bool)->Option<u32> {
    pid.filter(|p|alive.contains(p)).or_else(||alive.iter().copied().find(|&p|known(p)))
}

fn seat(text:&str,since:u64)->Option<Seat> {
    let v=Json::parse(text)?;
    // 进程号会重复使用，只认这次打开以后登记的。
    if v.get("startedAt").u64()<since { return None }
    let status=v.get("status").str()?;
    let state=match status {
        // `shell` 是答完了，还有命令在后台跑，随时可以接着输入。
        "idle"|"shell"=>State::Idle,
        "waiting" if v.get("waitingFor").str()==Some("dialog open")=>State::Menu,
        "waiting"=>State::Waiting,
        // 没见过的状态当成在忙：不误报等确认，也不会被当成闲着收掉。
        _=>State::Busy,
    };
    Some((v.get("sessionId").str()?.to_owned(),state,status=="shell"))
}

/// 答完以后比提问前多出来的进程，就是留在后台跑的任务。多出来几秒还在才算，收尾和状态栏脚本之类一闪而过的不算。
const STAY:u8=12;
#[derive(Default)]
struct Spare { calm:Option<usize>,asked:bool,more:u8,left:bool }
impl Spare {
    /// 有没有后台任务变了才返回。`shell` 是 CLI 自己说还有命令在后台跑，不用再数。
    fn count(&mut self,state:State,alive:usize,shell:bool)->Option<bool> {
        if state!=State::Idle { self.asked|=state==State::Busy; self.more=0; return None }
        let calm=self.calm.filter(|_|self.asked).map_or(alive,|n|n.min(alive));
        self.calm=Some(calm);
        self.more=if alive>calm { (self.more+1).min(STAY) } else { 0 };
        let left=shell || self.more==STAY || self.left && self.more>0;
        (std::mem::replace(&mut self.left,left)!=left).then_some(left)
    }
}

/// 标签之间的文字，用来从 Claude 记录里取出命令名和参数。
fn between<'a>(text:&'a str,tag:&str)->&'a str {
    text.split_once(&format!("<{tag}>")).and_then(|(_,rest)|rest.split_once(&format!("</{tag}>"))).map_or("",|(inner,_)|inner.trim())
}

/// Claude 记录里的新问答。最后一轮答完之前算运行中。
#[derive(Default)]
struct Parsed { turns:Turns,saved:usize,running:bool }
impl Parsed {
    /// 读一行，是新的提问时返回它。
    fn line(&mut self,id:&str,line:&str)->Option<String> {
        let v=Json::parse(line)?;
        let kind=v.get("type").str().unwrap_or("");
        // 压缩上下文写下的摘要不是用户的提问，也没有回答。
        if !matches!(kind,"user"|"assistant") || ["isSidechain","isMeta","isCompactSummary"].iter().any(|k|v.get(k).bool()) || v.get("sessionId").str()!=Some(id) { return None }
        let message=v.get("message");
        let body=message.get("content");
        let text=body.str().map(str::to_owned).unwrap_or_else(||body.arr().iter().filter(|b|b.get("type").str()==Some("text"))
            .filter_map(|b|b.get("text").str()).collect::<Vec<_>>().join("\n"));
        if kind=="user" {
            if text.trim().is_empty() || ["<local-command-","<command-name>","<bash-std"].iter().any(|s|text.starts_with(s)) { return None }
            self.running=!text.starts_with("[Request interrupted by user");
            if !self.running { return None }
            let text=if text.starts_with("<task-notification>") { tr("后台任务有了结果","A background task finished").into() }
                else if text.starts_with("<command-message>") { format!("{} {}",between(&text,"command-name"),between(&text,"command-args")).trim().to_owned() }
                else if text.starts_with("<bash-input>") { format!("! {}",between(&text,"bash-input")) }
                else { text };
            self.turns.push((text.clone(),String::new()));
            return Some(text)
        }
        if let Some((_,answer))=self.turns.last_mut() && !text.trim().is_empty() {
            if !answer.is_empty() { answer.push('\n'); }
            answer.push_str(&text);
        }
        if matches!(message.get("stop_reason").str(),Some("end_turn"|"stop_sequence"|"max_tokens"|"refusal")) { self.running=false; }
        None
    }

    /// 把答完的都存进聊天读得到的记录，返回有没有新存的。`all` 时连没答完的一起存。
    fn save(&mut self,project:&Project,all:bool)->bool {
        let (done,before)=(self.turns.len()-(self.running && !all) as usize,self.saved);
        while self.saved<done {
            let (q,a)=&self.turns[self.saved];
            if project.save(q,a,&[],None).is_err() { break }
            self.saved+=1;
        }
        self.saved>before
    }
}

/// 从 CLI 留下的记录里认出新问答。
enum Watch {
    Claude { project:Project,tail:Tail,parsed:Parsed,pid:Option<u32>,seat:Option<Seat>,since:u64,quiet:u8 },
    Codex { dir:PathBuf,tail:Tail,running:bool },
    Gemini { dir:PathBuf,id:String,before:Option<Replay>,seat:Option<gemini::gate::Seat>,left:Option<Replay> },
}
type Replay=thread::JoinHandle<Checked<Turns>>;

fn replay(dir:&Path,id:&str)->Checked<Replay> {
    let (dir,id)=(dir.to_owned(),id.to_owned());
    thread::Builder::new().name("cli-replay".into()).spawn(move ||gemini::acp::replay(&dir,&id).map_err(Into::into)).map_err(|_|RECORD.into())
}

/// 只有记录能看的 CLI：记录说在答就是在忙，画面停住说明在等用户。
fn recorded(running:bool,was:State,ms:u64)->State {
    if running { if ms>2500 { State::Waiting } else { State::Busy } } else if was!=State::Opening || ms>600 { State::Idle } else { State::Opening }
}

impl Watch {
    fn new(target:&Target)->Checked<Self> {
        Ok(match target {
            Target::Claude(p,_)=>Self::Claude { project:p.clone(),tail:Tail::end(transcript(p).ok_or(RECORD)?),parsed:Default::default(),pid:None,seat:None,
                since:SystemTime::now().duration_since(UNIX_EPOCH).map_or(0,|d|d.as_millis() as u64),quiet:0 },
            Target::Codex { dir,file,id,.. }=>{
                if !id.is_empty() { workspace::restore::codex_record(dir,id,file).ok_or(tr("找不到这条会话的本地记录，请从历史恢复","Session record not found. Restore it from history."))?; }
                Self::Codex { dir:dir.clone(),tail:Tail::end(file.clone()),running:false }
            }
            // 回读旧问答要几秒，和打开 CLI 同时进行，不让人等。
            Target::Gemini { dir,id,.. }=>Self::Gemini { dir:dir.clone(),id:id.clone(),before:if id.is_empty() { None } else { Some(replay(dir,id)?) },seat:None,left:None },
        })
    }

    /// 现在在做什么。`quiet` 是画面停了多少毫秒，还没输出过时为空。
    fn state(&self,was:State,quiet:Option<u64>)->State {
        let Some(ms)=quiet else { return State::Opening };
        match self {
            Self::Claude { seat:Some((_,state,_)),.. }=>*state,
            // 登记之前就停住不动，是在问要不要信任这个目录之类的。
            Self::Claude { parsed,.. } if parsed.turns.is_empty() && home("CLAUDE_CONFIG_DIR",".claude").is_some_and(|d|d.join("sessions").is_dir())=>
                if ms>1500 { State::Waiting } else { State::Opening },
            Self::Claude { parsed,.. }=>recorded(parsed.running,was,ms),
            Self::Codex { running,.. }=>recorded(*running,was,ms),
            // 被打断的那轮可能不报结束，画面停很久就按答完处理。
            Self::Gemini { seat,.. }=>if seat.as_ref().is_some_and(|s|s.1) && ms<=10000 { State::Busy } else if was!=State::Opening || ms>600 { State::Idle } else { State::Opening },
        }
    }

    /// Claude 打开十秒内被直接结束，会被它记成全屏画面没启动成功，攒够几次就不再给用户用全屏。这段时间里让它自己退。
    fn starting(&self,age:Duration)->bool { matches!(self,Self::Claude { .. }) && age<Duration::from_secs(12) }

    /// Claude 说自己答完了，还有命令在后台跑。
    fn shell(&self)->bool { matches!(self,Self::Claude { seat:Some((_,_,true)),.. }) }

    /// 直接结束会丢内容，要让它自己退出。
    fn unfinished(&self)->bool { matches!(self,Self::Gemini { seat:Some(_),.. }) }

    /// `alive` 是终端里的进程，`entered` 是最近按下回车的时刻，用来认出 CLI 刚新建的会话。返回是不是换了会话。
    fn poll(&mut self,out:&Out,alive:&[u32],gate:Option<&gemini::gate::Gate>,entered:&mut Option<SystemTime>)->bool {
        let mut changed=false;
        match self {
            Self::Claude { project,tail,parsed,pid,seat,since,quiet }=>{
                *pid=own(*pid,alive,|p|registered(p,*since).is_some());
                if let Some(now)=pid.and_then(|p|registered(p,*since)) { *seat=Some(now); }
                let asked=tail.lines().iter().filter_map(|line|parsed.line(&project.id,line)).last();
                if let Some(q)=asked.filter(|_|parsed.running) { out.send(Output::Asked(q)); }
                // 中断的那轮没有结束标记。登记说闲下来了，记录也不再增长，就按答完处理。
                *quiet=if parsed.running && seat.as_ref().is_some_and(|s|s.1==State::Idle) { quiet.saturating_add(1) } else { 0 };
                if *quiet>5 { parsed.running=false; }
                if parsed.save(project,false) { out.send(Output::Turn); }
                if let Some((id,..))=seat && *id!=project.id && let Some(mut next)=Project::reopen(&project.dir,id,project.access) && let Some(path)=transcript(&next) {
                    parsed.save(project,true);
                    next.profile=project.profile.clone();
                    // 工作台里没有存过的会话从头读，聊天里才看得到完整内容。特别大的只读新增的。
                    *tail=if next.saved() || fs::metadata(&path).is_ok_and(|m|m.len()>64<<20) { Tail::end(path) } else { Tail { path,at:0,rest:Vec::new() } };
                    *parsed=Parsed::default();
                    out.send(Output::Moved(id.clone(),PathBuf::new(),Vec::new()));
                    *project=next;
                    changed=true;
                }
            }
            Self::Codex { dir,tail,running }=>{
                // 第一次提问，或 /new、/clear、/fork 以后再提问，都会新建一份记录。
                if entered.is_some_and(|t|t.elapsed().map_or(true,|d|d.as_secs()>60)) { *entered=None; }
                if let Some(start)=*entered && let Some((id,path))=fresh_rollout(dir,start,&tail.path) {
                    *entered=None;
                    let first=tail.path.as_os_str().is_empty();
                    changed=!first;
                    *tail=Tail { path:path.clone(),at:0,rest:Vec::new() };
                    *running=false;
                    out.send(if first { Output::Started(id,path) } else { Output::Moved(id,path,Vec::new()) });
                }
                let mut asked=None;
                for line in tail.lines() {
                    let has=|names:&[&str]|names.iter().any(|n|line.contains(&format!(r#""type":"{n}""#)));
                    if has(&["event_msg"]) {
                        if has(&["task_started","turn_started"]) { *running=true; }
                        else if has(&["task_complete","turn_complete","turn_aborted"]) { *running=false; out.send(Output::Turn); }
                    } else if has(&["response_item"]) && line.contains(r#""role":"user""#) && let Some(v)=Json::parse(&line) {
                        let text=crate::history::user_text(v.get("payload"));
                        if !text.trim().is_empty() { asked=Some(text); }
                    }
                }
                if let Some(q)=asked.filter(|_|*running) { out.send(Output::Asked(q)); }
            }
            Self::Gemini { dir,id,before,seat,left }=>{
                if let Some(now)=gate.and_then(|g|g.seat()) {
                    match (seat.as_ref().is_some_and(|s|s.1),now.1) {
                        (false,true)=>{ out.send(Output::Asked(now.3.clone())); }
                        (true,false)=>{ out.send(Output::Turn); }
                        // 两次查看之间就答完的一轮，补上开头和结尾。
                        (false,false) if seat.as_ref().is_none_or(|s|s.2!=now.2)=>
                            for o in [Output::Asked(now.3.clone()),Output::State(State::Busy),Output::Turn,Output::State(State::Idle)] { out.send(o); },
                        _=>{}
                    }
                    if id.is_empty() { out.send(Output::Started(now.0.clone(),PathBuf::new())); *id=now.0.clone(); }
                    else if *id!=now.0 && left.is_none() {
                        // 换了会话：原来那条的新问答从它自己的记录里读回来，读好再告诉界面。
                        let (from,old,before)=(dir.clone(),std::mem::replace(id,now.0.clone()),before.take());
                        *left=thread::Builder::new().name("cli-replay".into()).spawn(move ||fresh(&from,&old,before)).ok();
                    }
                    *seat=Some(now);
                }
                if left.as_ref().is_some_and(|t|t.is_finished()) { moved(id,left,out); changed=true; }
            }
        }
        changed
    }

    fn finish(self,out:&Out)->Checked<Turns> {
        match self {
            Self::Claude { project,mut parsed,.. }=>{
                // 中途退出的最后一轮也留下已经写出的部分。
                if parsed.save(&project,true) { out.send(Output::Turn); }
                if parsed.saved<parsed.turns.len() { Err(RECORD.into()) } else { Ok(Vec::new()) }
            }
            Self::Codex {..}=>Ok(Vec::new()),
            Self::Gemini { dir,id,before,seat,mut left }=>{
                moved(&id,&mut left,out);
                if seat.is_none() { return Ok(Vec::new()) }
                fresh(&dir,&id,before)
            }
        }
    }
}

/// 这条会话里打开 CLI 以后新增的问答。
fn fresh(dir:&Path,id:&str,before:Option<Replay>)->Checked<Turns> {
    let before=before.map_or(Ok(Ok(Vec::new())),|t|t.join()).map_err(|_|RECORD.to_owned())??;
    let mut after=gemini::acp::replay(dir,id)?;
    if !after.starts_with(&before) { return Err(RECORD.into()) }
    Ok(after.split_off(before.len()))
}

fn moved(id:&str,left:&mut Option<Replay>,out:&Out) {
    if let Some(t)=left.take() { out.send(Output::Moved(id.into(),PathBuf::new(),t.join().ok().and_then(|r|r.ok()).unwrap_or_default())); }
}

/// CLI 刚新建的那份 Codex 记录：按下回车以后写的、同一目录、由工作台的 CLI 打开。聊天和子代理新建的不算。
fn fresh_rollout(dir:&Path,since:SystemTime,current:&Path)->Option<(String,PathBuf)> {
    let root=home("CODEX_HOME",".codex")?.join("sessions");
    let newest=|dir:PathBuf|{ let mut all=fs::read_dir(dir).into_iter().flatten().flatten().map(|e|e.path()).collect::<Vec<_>>(); all.sort(); all.pop() };
    let day=newest(newest(newest(root)?)?)?;
    fs::read_dir(day).ok()?.flatten().filter(|e|e.path()!=current && e.metadata().and_then(|m|m.created()).is_ok_and(|t|t>=since)).find_map(|e|{
        let mut line=String::new();
        BufReader::new(File::open(e.path()).ok()?.take(4<<20)).read_line(&mut line).ok()?;
        let v=Json::parse(&line)?;
        let meta=v.get("payload");
        let id=meta.get("id").str().filter(|s|gemini::valid(s))?;
        (meta.get("originator").str()==Some("deckline_workbench") && meta.get("source").str()==Some("cli") && key(Path::new(meta.get("cwd").str()?))==key(dir)).then(||(id.to_owned(),e.path()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_turns_wait_for_the_answer_and_skip_tools_and_commands() {
        let id="11111111-2222-4333-8444-555555555555";
        let line=|kind:&str,extra:&str,content:&str,stop:&str|format!(r#"{{"type":"{kind}","sessionId":"{id}"{extra},"message":{{"content":{content},"stop_reason":{stop}}}}}"#);
        let mut p=Parsed::default();
        p.line(id,&line("user","",r#""<command-name>/model</command-name>""#,"null"));
        assert!(!p.running && p.turns.is_empty());
        p.line(id,&line("user","",r#""改一下标题""#,"null"));
        p.line(id,&line("assistant","",r#"[{"type":"text","text":"先看文件"},{"type":"tool_use","name":"Read"}]"#,r#""tool_use""#));
        p.line(id,&line("user","",r#"[{"type":"tool_result","content":"x"}]"#,"null"));
        p.line(id,&line("assistant",r#","isSidechain":true"#,r#"[{"type":"text","text":"子代理"}]"#,r#""end_turn""#));
        assert!(p.running);
        p.line(id,&line("assistant","",r#"[{"type":"text","text":"改好了"}]"#,r#""end_turn""#));
        assert!(!p.running);
        p.line("另一条",&line("user","",r#""别的会话""#,"null"));
        assert_eq!(p.turns,[("改一下标题".to_owned(),"先看文件\n改好了".to_owned())]);
        // 手动压缩上下文会写一条摘要，没有回答；算成提问就会一直停在「等你确认」。
        assert_eq!(p.line(id,&line("user",r#","isCompactSummary":true"#,r#""This session is being continued""#,"null")),None);
        assert!(!p.running && p.turns.len()==1);
        // 技能、后台任务和 ! 命令都会引出一轮回答，提问写成人看得懂的样子。
        for (raw,shown) in [(r#""<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>src</command-args>""#,"/review src"),
            (r#""<bash-input>git status</bash-input>""#,"! git status"),(r#""<task-notification>x</task-notification>""#,"后台任务有了结果")] {
            assert_eq!(p.line(id,&line("user","",raw,"null")).as_deref(),Some(shown));
            assert_eq!(p.line(id,&line("user","",r#""<bash-stdout>x</bash-stdout>""#,"null")),None);
            p.line(id,&line("assistant","",r#"[{"type":"text","text":"好"}]"#,r#""end_turn""#));
            assert!(!p.running);
        }
        p.turns.truncate(1);
        p.line(id,&line("user","",r#""再来""#,"null"));
        p.line(id,&line("user","",r#"[{"type":"text","text":"[Request interrupted by user]"}]"#,"null"));
        assert!(!p.running && p.turns.len()==2);
    }

    #[test]
    fn claude_reports_its_own_session_and_state() {
        let text=|id:&str,status:&str|format!(r#"{{"pid":7,"sessionId":"{id}","startedAt":1000,"status":"{status}"}}"#);
        assert_eq!(seat(&text("a","busy"),900),Some(("a".into(),State::Busy,false)));
        assert_eq!(seat(&text("b","idle"),900),Some(("b".into(),State::Idle,false)));
        // 答完了，命令还在后台跑：不是等确认。
        assert_eq!(seat(&text("b","shell"),900),Some(("b".into(),State::Idle,true)));
        assert_eq!(seat(&text("b","以后新增的"),900),Some(("b".into(),State::Busy,false)));
        assert_eq!(seat(&text("b","waiting"),900),Some(("b".into(),State::Waiting,false)));
        assert_eq!(seat(r#"{"sessionId":"b","status":"waiting","waitingFor":"dialog open","startedAt":1000}"#,900),Some(("b".into(),State::Menu,false)));
        assert_eq!(seat(r#"{"sessionId":"b","status":"waiting","waitingFor":"permission prompt","startedAt":1000}"#,900),Some(("b".into(),State::Waiting,false)));
        // 进程号重复使用时，别人留下的旧登记不算；还没写完整的也不算。
        assert_eq!(seat(&text("b","busy"),1001),None);
        assert_eq!(seat(r#"{"pid":7,"sessionId":"a","startedAt":1000}"#,900),None);
    }

    #[test]
    fn another_claude_started_by_a_command_is_not_taken_for_a_switch() {
        // 7 是 CLI 自己，9 是它跑的命令里又开的一个，两个都登记过。
        let known=|p:u32|p==7 || p==9;
        assert_eq!(own(None,&[3,7],known),Some(7));
        assert_eq!(own(Some(7),&[9,3,7],known),Some(7),"排在前面也不换过去");
        assert_eq!(own(Some(7),&[3,9],known),Some(9),"原来的进程没了才重新认");
        assert_eq!(own(None,&[3],known),None);
    }

    #[test]
    fn work_left_in_the_background_is_told_apart_from_the_clients_own_helpers() {
        let mut s=Spare::default();
        // 提问之前陆续起来的是 CLI 自带的。
        for n in [1,3,4] { assert_eq!(s.count(State::Idle,n,false),None); }
        assert_eq!(s.count(State::Busy,6,false),None);
        // 答完多出一个，过几秒还在才算。
        for _ in 1..STAY { assert_eq!(s.count(State::Idle,5,false),None); }
        assert_eq!([5,5].map(|n|s.count(State::Idle,n,false)),[Some(true),None]);
        assert_eq!(s.count(State::Busy,6,false),None);
        assert_eq!(s.count(State::Idle,5,false),None);
        assert_eq!(s.count(State::Idle,4,false),Some(false));
        // 换了会话重新数，新会话自带的不算。
        s=Spare { left:s.left,..Default::default() };
        assert_eq!(s.count(State::Busy,9,false),None);
        for _ in 0..STAY+1 { assert_eq!(s.count(State::Idle,7,false),None); }
        s.calm=Some(4);
        // 一闪而过的脚本不算。
        assert_eq!([5,4,5,5,4].map(|n|s.count(State::Idle,n,false)),[None;5]);
        // CLI 自己说还有命令在后台跑的，当场就算；跑完、进程也走了才撤掉。
        assert_eq!([true,true,false].map(|shell|s.count(State::Idle,if shell { 5 } else { 4 },shell)),[Some(true),None,Some(false)]);
    }

    #[test]
    fn a_silent_screen_means_waiting_only_while_a_turn_is_running() {
        let codex=|running|Watch::Codex { dir:PathBuf::new(),tail:Tail::end(PathBuf::new()),running };
        assert_eq!(codex(false).state(State::Opening,None),State::Opening);
        assert_eq!(codex(false).state(State::Opening,Some(700)),State::Idle);
        assert_eq!((codex(true).state(State::Idle,Some(100)),codex(true).state(State::Busy,Some(2600))),(State::Busy,State::Waiting));
        // 打字引起的重画不算在回答。
        let agy=|busy|Watch::Gemini { dir:PathBuf::new(),id:String::new(),before:None,seat:busy,left:None };
        assert_eq!(agy(None).state(State::Idle,Some(10)),State::Idle);
        assert_eq!(agy(Some(("a".into(),true,1,String::new()))).state(State::Idle,Some(3000)),State::Busy);
        assert_eq!(agy(Some(("a".into(),false,1,String::new()))).state(State::Busy,Some(10)),State::Idle);
    }

    #[test]
    fn an_agy_turn_shorter_than_one_check_is_still_noticed() {
        let id="0a1b2c3d-0000-4000-8000-000000000001";
        let root=std::env::temp_dir().join(format!("deckline-seat-{}",std::process::id()));
        let (tx,rx)=mpsc::sync_channel(16);
        let out=Out { tx,hwnd:Default::default(),key:Default::default(),posted:Default::default() };
        let mut agy=Watch::Gemini { dir:PathBuf::new(),id:id.into(),before:None,seat:None,left:None };
        let mut say=|text:&str|{
            agy.poll(&out,&[],Some(&gemini::gate::Gate::told(root.join("a"),&format!("{id} {text}"))),&mut None);
            rx.try_iter().map(|o|match o { Output::Asked(q)=>q,Output::Turn=>"新问答".into(),Output::State(s)=>format!("{s:?}"),_=>"别的".into() }).collect::<Vec<_>>()
        };
        assert_eq!(say("busy 1 第一问"),["第一问"]);
        assert_eq!(say("idle 2 第一问"),["新问答"]);
        assert!(say("idle 2 第一问").is_empty());
        assert_eq!(say("idle 9 第二 问"),["第二 问","Busy","新问答","Idle"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn growing_record_is_read_once_and_half_lines_wait() {
        let path=std::env::temp_dir().join(format!("deckline-tail-{}.jsonl",std::process::id()));
        fs::write(&path,"旧\n").unwrap();
        let mut tail=Tail::end(path.clone());
        let add=|s:&str|{ use std::io::Write; fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(s.as_bytes()).unwrap(); };
        assert!(tail.lines().is_empty());
        add("一\n二的前");
        assert_eq!(tail.lines(),["一"]);
        add("半\n三\n");
        assert_eq!(tail.lines(),["二的前半","三"]);
        assert!(tail.lines().is_empty());
        fs::remove_file(path).unwrap();
    }
}
