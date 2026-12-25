//! CLI 会话。同一时刻只有一方写会话：打开时从聊天的会话接着跑，新问答边答边存，聊天随时读得到。
use super::*;
use super::pty::Pty;
use crate::{claude::project::Project,codex::usage::Settings,gemini,json::Json,profile::Profile,projects::key};
use std::{fs::{self,File},io::{BufRead,BufReader,Read,Seek,SeekFrom},path::Path,process::Command,sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering::*}},time::{SystemTime,UNIX_EPOCH}};

pub(super) type Turns=Vec<(String,String)>;
pub(super) type Checked<T>=std::result::Result<T,String>;
fn missing()->&'static str { tr("未找到本机 CLI，请先安装","The CLI was not found on this PC. Install it first") }
fn unread()->&'static str { tr("CLI 里的新内容没能带回聊天，原记录仍在 CLI 的历史里","The new messages could not be brought back into the chat. They are still in the CLI's own history") }

/// `Menu` 是 Claude 报告的「有菜单开着」，不一定要用户处理。
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum State { Opening,Busy,Waiting,Menu,Idle }
/// `Asked` 是刚提的问题，`Turn` 表示有聊天还没读到的新问答，`Background` 是答完以后还有没有任务留在后台跑。
/// `Said` 是这一轮答完时它说了什么。`Order` 是 CLI 里的队长叫队友干活。`Moved` 是 CLI 里用 /clear、/new 或 /resume 换了会话，带着原来那条还没单独保存过的问答。
pub(super) enum Output { Bytes(Vec<u8>),State(State),Started(String,PathBuf),Asked(String),Turn,Said(Said),Background(bool),Moved(String,PathBuf,Turns),Order(crate::ask::Order),End(Checked<Turns>) }
/// `Submit` 是替用户输入一条命令并回车。`Files` 是从现在起能多读的项目外文件，空的就是全部收回。
pub(super) enum Input { Write(Vec<u8>),Submit(String),Resize((u16,u16)),Files(Vec<String>),Close }

/// 一轮里最后的答复、在那之前说过的，和是不是完整答完的。`question` 是这一轮问的话。
#[derive(Clone,Default,Debug,PartialEq,Eq)]
pub(super) struct Said { pub(super) last:String,pub(super) earlier:String,pub(super) whole:bool,pub(super) question:String }
impl Said {
    fn say(&mut self,text:&str) { if !self.last.is_empty() { self.last.push('\n'); } self.last.push_str(text); }
    /// 说完又去用工具，刚才那段就不是最后的答复。
    fn step(&mut self) {
        if self.last.is_empty() { return }
        self.earlier.push_str(&std::mem::take(&mut self.last));
        self.earlier.push_str("\n\n");
    }
}

/// 工作台派给队友的 CLI：不当队长，任务一口气做完不留到后台，`files` 是可以多读的项目外文件。
pub(super) struct Hire { pub(super) files:Vec<String> }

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
    pub(super) fn run(self,size:(u16,u16),rx:Receiver<Input>,out:&Out,team:Option<String>,hire:Option<Hire>)->Checked<Turns> {
        let mut watch=Watch::new(&self)?;
        let to=out.clone();
        let seat=team.and_then(|guide|crate::ask::Seat::open(guide,move |order|to.send(Output::Order(order))));
        // 守着 Git 的入口要留到 CLI 关掉。
        let (mut cmd,dir,gate,_guard)=self.command(seat.as_ref(),hire.as_ref())?;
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
                    let _=if gate.is_some() { pty.write(&keyed(&data)) } else { pty.write(&data) };
                    if data.contains(&b'\r') { entered.get_or_insert_with(SystemTime::now); }
                }
                Ok(Input::Submit(text))=>{
                    // 输入框里写了一半的先清掉，不然会和命令连成一句发出去。Claude 里按 Ctrl+Y 能找回。
                    for (keys,wait) in [("\x15",120),(text.as_str(),120),("\r",0)] {
                        let _=if gate.is_some() { pty.write(&keyed(keys.as_bytes())) } else { pty.write(keys.as_bytes()) };
                        thread::sleep(Duration::from_millis(wait));
                    }
                    entered.get_or_insert_with(SystemTime::now);
                }
                Ok(Input::Resize(size))=>pty.resize(size),
                Ok(Input::Files(files))=>{ if let Some(g)=&gate { g.lend(&files); } }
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
            if let Some(left)=spare.count(next,pty.working(),watch.shell()) { out.send(Output::Background(left)); }
            if next!=state { state=next; out.send(Output::State(state)); }
        };
        drop(pty);
        watch.poll(out,&[],gate.as_ref(),&mut entered);
        if code!=0 && closing.is_none() && begin.elapsed()<Duration::from_secs(8) { return Err(tr("CLI 没能启动","The CLI could not start").into()) }
        watch.finish(out)
    }

    fn command(&self,seat:Option<&crate::ask::Seat>,hire:Option<&Hire>)->Checked<(Command,PathBuf,Option<gemini::gate::Gate>,Option<crate::guard::Commands>)> {
        match self {
            Self::Claude(p,s)=>{
                let mut cmd=p.interactive()?;
                if !s.model.is_empty() { cmd.args(["--model",&s.model]); }
                if !s.effort.is_empty() { cmd.args(["--effort",&s.effort]); }
                if let Some(s)=seat { s.claude(&mut cmd); }
                if hire.is_some() { cmd.env("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS","1"); }
                Ok((cmd,p.dir.clone(),None,None))
            }
            Self::Codex { dir,id,access,profile,settings,.. }=>{
                let exe=crate::codex::executable().ok_or(missing())?;
                let mut cmd=Command::new(&exe);
                // 和聊天里一样：不是完整权限的，高危 Git 由工作台弹窗确认，本机规则放行了也照问。
                let guard=if *access==Permission::Full { crate::guard::plain(&mut cmd)?; None } else { Some(crate::guard::codex(&mut cmd)?) };
                // 新会话也记成工作台建立的，回到聊天后能按同一条记录接着用。
                cmd.env("CODEX_INTERNAL_ORIGINATOR_OVERRIDE","deckline_workbench");
                if !id.is_empty() { cmd.arg("resume"); }
                // 历史留在终端里，滚动条、查找和选字都用得上。
                cmd.arg("--no-alt-screen");
                if shares_server(&exe) { cmd.arg("--no-daemon"); }
                let (sandbox,approval)=match access {
                    Permission::Read=>("read-only","never"),
                    // 只读沙盒里读文件不用问，写入和越界的命令都会先问。聊天用的 untrusted 在命令行里已经不能选。
                    Permission::Review=>("read-only","on-request"),
                    Permission::Full=>("danger-full-access","never"),
                };
                cmd.args(["--sandbox",sandbox,"--ask-for-approval",approval]);
                // 用户自己的配置可能让另一个模型替他点头，这里要由用户来点。
                if *access==Permission::Review { cmd.args(["-c",r#"approvals_reviewer="user""#]); }
                if !settings.model.is_empty() { cmd.args(["--model",&settings.model]); }
                if !settings.effort.is_empty() { cmd.args(["-c",&format!("model_reasoning_effort={}",crate::json::quote(&settings.effort))]); }
                if !profile.hide.is_empty() { cmd.args(["-c",&format!("skills.config=[{}]",profile.hide.iter().map(|s|format!("{{name={},enabled=false}}",crate::json::quote(s))).collect::<Vec<_>>().join(","))]); }
                if let Some(s)=seat { s.codex(&mut cmd); }
                if !id.is_empty() { cmd.arg(id); }
                Ok((cmd,dir.clone(),None,guard))
            }
            Self::Gemini { dir,id,access,profile,settings }=>{
                let mut cmd=Command::new(gemini::acp::executable().ok_or(missing())?);
                crate::guard::plain(&mut cmd)?;
                cmd.env("DECKLINE_GEMINI_DIR",dir);
                if !id.is_empty() { cmd.args(["--conversation",id]); }
                if let Some(dir)=profile.gemini_folder() { cmd.arg("--add-dir").arg(dir); }
                if !settings.model.is_empty() { cmd.args(["--model",&settings.model]); }
                if !settings.effort.is_empty() { cmd.args(["--effort",&settings.effort]); }
                let tools=seat.and_then(|s|s.gemini()).or_else(||hire.filter(|_|*access==gemini::Access::Read).and_then(|_|gemini::files::watched(dir)));
                let gate=gemini::gate::scope().and_then(|id|gemini::gate::Gate::watch(&mut cmd,*access,&id,tools)).map_err(gemini::said)?;
                if let (Some(g),Some(h))=(&gate,hire) { g.lend(&h.files); }
                Ok((cmd,dir.clone(),gate,None))
            }
        }
    }
}

/// 新版 Codex 有一个各处共用的后台服务，命令会跑到它那里去，工作台就守不住 Git，也看不到还有没有命令在跑。认得这个开关的就不接它。
fn shares_server(exe:&Path)->bool {
    static KNOWN:std::sync::Mutex<Option<(PathBuf,Option<SystemTime>,bool)>>=std::sync::Mutex::new(None);
    let at=fs::metadata(exe).and_then(|m|m.modified()).ok();
    let mut known=KNOWN.lock().unwrap_or_else(|e|e.into_inner());
    if let Some((path,time,yes))=&*known && path==exe && *time==at { return *yes }
    use std::os::windows::process::CommandExt;
    let yes=Command::new(exe).arg("--help").creation_flags(0x08000000).output().is_ok_and(|o|String::from_utf8_lossy(&o.stdout).contains("--no-daemon"));
    *known=Some((exe.into(),at,yes));
    yes
}

fn clean(cmd:&mut Command) {
    crate::dispatch::detach(cmd);
    cmd.env_remove("NO_COLOR");
    cmd.env("TERM","xterm-256color").env("COLORTERM","truecolor").env("FORCE_COLOR","3");
}

fn home(variable:&str,folder:&str)->Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from).or_else(||std::env::var_os("USERPROFILE").map(|p|PathBuf::from(p).join(folder))).filter(|p|p.is_absolute())
}

/// Claude 自己还留着这条会话的记录，能接着用。
pub(in crate::window) fn kept(p:&Project)->bool { transcript(p).is_some_and(|f|f.is_file()) }

/// 当前目录和编号对应的那一份记录，不扫描其他项目。
fn transcript(p:&Project)->Option<PathBuf> {
    let folder=p.dir.to_str()?.chars().map(|c|if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>();
    Some(home("CLAUDE_CONFIG_DIR",".claude")?.join("projects").join(folder).join(format!("{}.jsonl",p.id)))
}

/// 从某个位置起逐行读一份还在增长的记录，没写完的半行留到下次。
struct Tail { path:PathBuf,at:u64,rest:Vec<u8> }
impl Tail {
    fn end(path:PathBuf)->Self { let at=fs::metadata(&path).map_or(0,|m|m.len()); Self { path,at,rest:Vec::new() } }
    fn start(path:PathBuf)->Self { Self { path,at:0,rest:Vec::new() } }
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
/// 打开后闲着不到约六秒就开始第一轮的，CLI 自带的助手可能还没起齐：这一轮的头五秒里起来的也算它自带的，AI 这么快还跑不了命令。
const SETTLE:u8=20;
const EARLY:u8=17;
#[derive(Default)]
struct Spare { calm:Option<usize>,asked:bool,more:u8,left:bool,idle:u8,early:u8 }
impl Spare {
    /// 有没有后台任务变了才返回。`shell` 是 CLI 自己说还有命令在后台跑，不用再数。
    fn count(&mut self,state:State,alive:usize,shell:bool)->Option<bool> {
        if state==State::Busy && self.idle<SETTLE && self.early<EARLY && let Some(calm)=&mut self.calm { *calm=alive; self.early+=1; }
        if state!=State::Idle { self.asked|=state==State::Busy; self.more=0; return None }
        if !self.asked { self.idle=self.idle.saturating_add(1); }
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
struct Parsed { turns:Turns,saved:usize,running:bool,said:Said }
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
            if text.trim().is_empty() { self.said.step(); return None }
            if ["<local-command-","<command-name>","<bash-std"].iter().any(|s|text.starts_with(s)) { return None }
            self.running=!text.starts_with("[Request interrupted by user");
            if !self.running { return None }
            let text=if text.starts_with("<task-notification>") { tr(super::NOTICE[0],super::NOTICE[1]).into() }
                else if text.starts_with("<command-message>") { format!("{} {}",between(&text,"command-name"),between(&text,"command-args")).trim().to_owned() }
                else if text.starts_with("<bash-input>") { format!("! {}",between(&text,"bash-input")) }
                else { text };
            self.said=Said { question:text.clone(),..Default::default() };
            self.turns.push((text.clone(),String::new()));
            return Some(text)
        }
        if let Some((_,answer))=self.turns.last_mut() && !text.trim().is_empty() {
            if !answer.is_empty() { answer.push('\n'); }
            answer.push_str(&text);
        }
        if !text.trim().is_empty() { self.said.say(&text); }
        if body.arr().iter().any(|b|b.get("type").str()==Some("tool_use")) { self.said.step(); }
        let stop=message.get("stop_reason").str();
        if matches!(stop,Some("end_turn"|"stop_sequence"|"max_tokens"|"refusal")) {
            self.running=false;
            // 接口报错也写成一条「答复」，不能当成答完。
            self.said.whole=matches!(stop,Some("end_turn"|"stop_sequence")) && !v.get("isApiErrorMessage").bool();
        }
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
    Codex { dir:PathBuf,tail:Tail,running:bool,said:Said },
    /// `due` 是答完以后还要再看几次记录。
    Gemini { dir:PathBuf,id:String,before:Option<Replay>,seat:Option<gemini::gate::Seat>,left:Option<Replay>,due:u8,tail:Tail,reply:Reply },
}
type Replay=thread::JoinHandle<Checked<Turns>>;

fn replay(dir:&Path,id:&str)->Checked<Replay> {
    let (dir,id)=(dir.to_owned(),id.to_owned());
    thread::Builder::new().name("cli-replay".into()).spawn(move ||gemini::acp::replay(&dir,&id).map_err(Into::into)).map_err(|_|unread().into())
}

/// 只有记录能看的 CLI：记录说在答就是在忙，画面停住说明在等用户。
fn recorded(running:bool,was:State,ms:u64)->State {
    if running { if ms>2500 { State::Waiting } else { State::Busy } } else if was!=State::Opening || ms>600 { State::Idle } else { State::Opening }
}

impl Watch {
    fn new(target:&Target)->Checked<Self> {
        Ok(match target {
            Target::Claude(p,_)=>Self::Claude { project:p.clone(),tail:Tail::end(transcript(p).ok_or(unread())?),parsed:Default::default(),pid:None,seat:None,
                since:SystemTime::now().duration_since(UNIX_EPOCH).map_or(0,|d|d.as_millis() as u64),quiet:0 },
            Target::Codex { dir,file,id,.. }=>{
                if !id.is_empty() { workspace::restore::codex_record(dir,id,file).ok_or(tr("找不到这条会话的本地记录，请从历史恢复","Session record not found. Restore it from history."))?; }
                Self::Codex { dir:dir.clone(),tail:Tail::end(file.clone()),running:false,said:Said::default() }
            }
            // 回读旧问答要几秒，和打开 CLI 同时进行，不让人等。
            Target::Gemini { dir,id,.. }=>Self::Gemini { dir:dir.clone(),id:id.clone(),before:if id.is_empty() { None } else { Some(replay(dir,id)?) },seat:None,left:None,due:0,
                tail:Tail::end(gemini_record(id)),reply:Reply::default() },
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
                let was=parsed.running;
                let asked=tail.lines().iter().filter_map(|line|parsed.line(&project.id,line)).last();
                let began=asked.is_some();
                if let Some(q)=asked.filter(|_|parsed.running) { out.send(Output::Asked(q)); }
                // 中断的那轮没有结束标记。登记说闲下来了，记录也不再增长，就按答完处理。
                *quiet=if parsed.running && seat.as_ref().is_some_and(|s|s.1==State::Idle) { quiet.saturating_add(1) } else { 0 };
                if *quiet>5 { parsed.running=false; }
                if (was || began) && !parsed.running { out.send(Output::Said(parsed.said.clone())); }
                if parsed.save(project,false) { out.send(Output::Turn); }
                if let Some((id,..))=seat && *id!=project.id && let Some(mut next)=Project::reopen(&project.dir,id,project.access) && let Some(path)=transcript(&next) {
                    parsed.save(project,true);
                    next.profile=project.profile.clone();
                    // 工作台里没有存过的会话从头读，聊天里才看得到完整内容。特别大的只读新增的。
                    *tail=if next.saved() || fs::metadata(&path).is_ok_and(|m|m.len()>64<<20) { Tail::end(path) } else { Tail::start(path) };
                    *parsed=Parsed::default();
                    out.send(Output::Moved(id.clone(),PathBuf::new(),Vec::new()));
                    *project=next;
                    changed=true;
                }
            }
            Self::Codex { dir,tail,running,said }=>{
                // 第一次提问，或 /new、/clear、/fork 以后再提问，都会新建一份记录。
                if entered.is_some_and(|t|t.elapsed().map_or(true,|d|d.as_secs()>60)) { *entered=None; }
                if let Some(start)=*entered && let Some((id,path))=fresh_rollout(dir,start,&tail.path,alive) {
                    *entered=None;
                    let first=tail.path.as_os_str().is_empty();
                    changed=!first;
                    *tail=Tail::start(path.clone());
                    *running=false;
                    out.send(if first { Output::Started(id,path) } else { Output::Moved(id,path,Vec::new()) });
                }
                let mut asked=None;
                for line in tail.lines() {
                    let has=|names:&[&str]|names.iter().any(|n|line.contains(&format!(r#""type":"{n}""#)));
                    if has(&["event_msg"]) {
                        // 刚才那下回车是在这条会话里提问，不会再新建记录。
                        if has(&["task_started","turn_started"]) { *running=true; *said=Said::default(); *entered=None; }
                        else if has(&["agent_message"]) && let Some(v)=Json::parse(&line) { said.step(); said.say(v.get("payload").get("message").str().unwrap_or_default()); }
                        else if has(&["task_complete","turn_complete","turn_aborted"]) {
                            *running=false;
                            out.send(Output::Turn);
                            if let Some(last)=Json::parse(&line).as_ref().and_then(|v|v.get("payload").get("last_agent_message").str()) && said.last!=last { said.step(); said.last=last.into(); }
                            // 出错收尾的那轮也报「完成」，但没有最后的答复。
                            said.whole=!has(&["turn_aborted"]) && !said.last.trim().is_empty();
                            out.send(Output::Said(std::mem::take(said)));
                        }
                    } else if has(&["response_item"]) && line.contains(r#""role":"user""#) && let Some(v)=Json::parse(&line) {
                        let text=crate::history::user_text(v.get("payload"));
                        if !text.trim().is_empty() { said.question=text.clone(); asked=Some(text); }
                    }
                }
                if let Some(q)=asked.filter(|_|*running) { out.send(Output::Asked(q)); }
            }
            Self::Gemini { dir,id,before,seat,left,due,tail,reply }=>{
                if let Some(now)=gate.and_then(|g|g.seat()) {
                    let fresh_id=*id!=now.0 && left.is_none();
                    if fresh_id { (*tail,*reply)=(Tail::start(gemini_record(&now.0)),Reply::default()); }
                    let question=seat.as_ref().map(|s|s.3.clone()).unwrap_or_default();
                    for v in tail.lines().iter().filter_map(|l|Json::parse(l)) {
                        // 下一问已经写进来了，上一问的答复就到此为止。
                        if let Some(said)=reply.row(&v) && (*due>0 || said.whole) { *due=0; out.send(Output::Said(Said { question:question.clone(),..said })); }
                    }
                    // 换过来的会话里都是以前的问答，等这一问写进来再算。
                    if fresh_id && !same_question(&reply.said.question,&now.3) { *reply=Reply::default(); }
                    match (seat.as_ref().is_some_and(|s|s.1),now.1) {
                        (false,true)=>{ *due=0; out.send(Output::Asked(now.3.clone())); }
                        (true,false)=>{ *due=LATE; out.send(Output::Turn); }
                        // 两次查看之间就答完的一轮，补上开头和结尾。
                        (false,false) if seat.as_ref().is_none_or(|s|s.2!=now.2)=>{
                            *due=LATE;
                            for o in [Output::Asked(now.3.clone()),Output::State(State::Busy),Output::Turn,Output::State(State::Idle)] { out.send(o); }
                        }
                        _=>{}
                    }
                    if id.is_empty() { out.send(Output::Started(now.0.clone(),PathBuf::new())); *id=now.0.clone(); }
                    else if *id!=now.0 && left.is_none() {
                        // 换了会话：原来那条的新问答从它自己的记录里读回来，读好再告诉界面。
                        let (from,old,before)=(dir.clone(),std::mem::replace(id,now.0.clone()),before.take());
                        *left=thread::Builder::new().name("cli-replay".into()).spawn(move ||fresh(&from,&old,before)).ok();
                    }
                    // 钩子报「答完」时记录还没写齐，等最后那段答复真的在里面再交。
                    if *due>0 {
                        *due-=1;
                        if reply.said.whole { *due=0; }
                        // 等到头还没认出这一问，就按记录里最后那一问算，不白白丢掉已经写好的答复。
                        if *due==0 && !reply.asked { for v in Tail::start(gemini_record(&now.0)).lines().iter().filter_map(|l|Json::parse(l)) { reply.row(&v); } }
                        if *due==0 { out.send(Output::Said(Said { question:now.3.clone(),..std::mem::take(reply).said })); }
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
                if parsed.running { out.send(Output::Said(parsed.said.clone())); }
                // 中途退出的最后一轮也留下已经写出的部分。
                if parsed.save(&project,true) { out.send(Output::Turn); }
                if parsed.saved<parsed.turns.len() { Err(unread().into()) } else { Ok(Vec::new()) }
            }
            Self::Codex { running,said,.. }=>{ if running { out.send(Output::Said(said)); } Ok(Vec::new()) }
            Self::Gemini { dir,id,before,seat,mut left,.. }=>{
                moved(&id,&mut left,out);
                if seat.is_none() { return Ok(Vec::new()) }
                fresh(&dir,&id,before)
            }
        }
    }
}

/// 这条会话里打开 CLI 以后新增的问答。
fn fresh(dir:&Path,id:&str,before:Option<Replay>)->Checked<Turns> {
    let before=before.map_or(Ok(Ok(Vec::new())),|t|t.join()).map_err(|_|unread().to_owned())??;
    let mut after=gemini::acp::replay(dir,id)?;
    if !after.starts_with(&before) { return Err(unread().into()) }
    Ok(after.split_off(before.len()))
}

/// agy 收不到终端照原样送的 ·、≤、±、→、引号、破折号这类符号，任务书里的「≤150」会变成「150」。改成按键事件送，就都收得到。
fn keyed(data:&[u8])->Vec<u8> {
    let Ok(text)=std::str::from_utf8(data) else { return data.into() };
    let mut out=String::with_capacity(text.len());
    for c in text.chars() {
        // 中日韩文字和表情本来就收得到。
        if c.is_ascii() || c>='\u{2e80}' { out.push(c); } else { out.push_str(&format!("\x1b[0;0;{};1;0;1_",c as u32)); }
    }
    out.into_bytes()
}

/// 答完以后最多再看这么多次记录，约十二秒。
const LATE:u8=40;

/// Gemini 自己写的完整记录。
fn gemini_record(id:&str)->PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".gemini/antigravity-cli/brain").join(id).join(".system_generated/logs/transcript_full.jsonl")
}

/// Gemini 记录里正在写的这一轮。看到提问才开始算，之前的都是旧的。
#[derive(Default)]
struct Reply { asked:bool,said:Said }
impl Reply {
    /// 读一行。读到下一问时，返回上一问写下的答复。
    fn row(&mut self,v:&Json)->Option<Said> {
        let words=v.get("content").str().unwrap_or_default().trim();
        match v.get("type").str().unwrap_or_default() {
            "USER_INPUT"=>{
                let was=std::mem::replace(self,Self { asked:true,said:Said { question:words.into(),..Default::default() } });
                return was.asked.then_some(was.said)
            }
            _ if !self.asked=>{}
            "PLANNER_RESPONSE"=>{
                if !words.is_empty() { self.said.say(words); }
                let done=v.get("tool_calls").arr().is_empty();
                if !done { self.said.step(); }
                self.said.whole=done && !words.is_empty() && v.get("status").str()==Some("DONE");
            }
            _=>{ self.said.whole=false; self.said.step(); }
        }
        None
    }
}

/// 两段话是不是同一次提问。只比文字和数字：空格、换行和符号各家记得不一样，前后可能带着客户端自己的标记，也可能只记下开头。
pub(super) fn same_question(seen:&str,asked:&str)->bool {
    let tight=|s:&str|s.chars().filter(|c|c.is_alphanumeric()).collect::<String>();
    let (seen,asked)=(tight(seen),tight(asked));
    let head=asked.chars().take(60).collect::<String>();
    !head.is_empty() && (seen.contains(&head) || seen.chars().count()>=12 && asked.starts_with(&seen))
}

fn moved(id:&str,left:&mut Option<Replay>,out:&Out) {
    if let Some(t)=left.take() { out.send(Output::Moved(id.into(),PathBuf::new(),t.join().ok().and_then(|r|r.ok()).unwrap_or_default())); }
}

/// 哪些进程正打开着这个文件。查不了时为空。
fn holders(path:&Path)->Vec<u32> {
    use windows::{core::{PCWSTR,PWSTR},Win32::System::RestartManager::*};
    use std::os::windows::ffi::OsStrExt;
    let name=path.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (mut session,mut key)=(0,[0u16;CCH_RM_SESSION_KEY as usize+1]);
    unsafe {
        if RmStartSession(&mut session,None,PWSTR(key.as_mut_ptr())).is_err() { return Vec::new() }
        let mut found:[RM_PROCESS_INFO;8]=std::mem::zeroed();
        let (mut need,mut n,mut why)=(0,found.len() as u32,0);
        let ok=RmRegisterResources(session,Some(&[PCWSTR(name.as_ptr())]),None,None).is_ok() && RmGetList(session,&mut need,&mut n,Some(found.as_mut_ptr()),&mut why).is_ok();
        let _=RmEndSession(session);
        found[..if ok { n as usize } else { 0 }].iter().map(|p|p.Process.dwProcessId).collect()
    }
}

/// CLI 刚新建的那份 Codex 记录：按下回车以后写的、同一目录、由工作台的 CLI 打开。聊天和子代理新建的不算。
/// `alive` 是这个终端里的进程。Codex 一直打开着自己的记录，被别的进程打开着的是另一个终端的。
fn fresh_rollout(dir:&Path,since:SystemTime,current:&Path,alive:&[u32])->Option<(String,PathBuf)> {
    let root=home("CODEX_HOME",".codex")?.join("sessions");
    let newest=|dir:PathBuf|{ let mut all=fs::read_dir(dir).into_iter().flatten().flatten().map(|e|e.path()).collect::<Vec<_>>(); all.sort(); all.pop() };
    let day=newest(newest(newest(root)?)?)?;
    // 同一个文件夹里开着两条 Codex 时，一份记录只归先认领的那条。
    static TAKEN:std::sync::Mutex<Vec<PathBuf>>=std::sync::Mutex::new(Vec::new());
    let mut taken=TAKEN.lock().unwrap_or_else(|e|e.into_inner());
    let found=fs::read_dir(day).ok()?.flatten().filter(|e|e.path()!=current && !taken.contains(&e.path()) && e.metadata().and_then(|m|m.created()).is_ok_and(|t|t>=since)).find_map(|e|{
        let mut line=String::new();
        BufReader::new(File::open(e.path()).ok()?.take(4<<20)).read_line(&mut line).ok()?;
        let v=Json::parse(&line)?;
        let meta=v.get("payload");
        let id=meta.get("id").str().filter(|s|gemini::valid(s))?;
        let ours=meta.get("originator").str()==Some("deckline_workbench") && meta.get("source").str()==Some("cli") && key(Path::new(meta.get("cwd").str()?))==key(dir);
        let held=if ours { holders(&e.path()) } else { Vec::new() };
        (ours && (held.is_empty() || held.iter().any(|p|alive.contains(p)))).then(||(id.to_owned(),e.path()))
    });
    if let Some((_,path))=&found { taken.push(path.clone()); }
    found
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
        for n in [1,3].into_iter().chain([4;SETTLE as usize]) { assert_eq!(s.count(State::Idle,n,false),None); }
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
        // 刚打开就派活：自带的助手在头几秒才起齐，不算；之后多出来的照样算。
        for (late,left) in [(6,None),(7,Some(true))] {
            let mut s=Spare::default();
            assert_eq!(s.count(State::Idle,1,false),None);
            for i in 0..60 { assert_eq!(s.count(State::Busy,if i<8 { 2 } else if i<EARLY { 6 } else { late },false),None); }
            assert_eq!((0..STAY).filter_map(|_|s.count(State::Idle,late,false)).last(),left);
        }
        // CLI 自己说还有命令在后台跑的，当场就算；跑完、进程也走了才撤掉。
        assert_eq!([true,true,false].map(|shell|s.count(State::Idle,if shell { 5 } else { 4 },shell)),[Some(true),None,Some(false)]);
    }

    #[test]
    fn a_silent_screen_means_waiting_only_while_a_turn_is_running() {
        let codex=|running|Watch::Codex { dir:PathBuf::new(),tail:Tail::end(PathBuf::new()),running,said:Said::default() };
        assert_eq!(codex(false).state(State::Opening,None),State::Opening);
        assert_eq!(codex(false).state(State::Opening,Some(700)),State::Idle);
        assert_eq!((codex(true).state(State::Idle,Some(100)),codex(true).state(State::Busy,Some(2600))),(State::Busy,State::Waiting));
        // 打字引起的重画不算在回答。
        let agy=|busy|Watch::Gemini { dir:PathBuf::new(),id:String::new(),before:None,seat:busy,left:None,due:0,tail:Tail::end(PathBuf::new()),reply:Reply::default() };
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
        let mut agy=Watch::Gemini { dir:PathBuf::new(),id:id.into(),before:None,seat:None,left:None,due:0,tail:Tail::end(PathBuf::new()),reply:Reply::default() };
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
    fn the_final_answer_of_each_client_is_told_from_what_it_said_on_the_way() {
        let id="0a1b2c3d-0000-4000-8000-000000000001";
        let said=|earlier:&str,last:&str,whole:bool|Said { last:last.into(),earlier:earlier.into(),whole,..Default::default() };
        let asked=|q:&str,s:Said|Said { question:q.into(),..s };
        // Claude：说完又去用工具的不是最后答复；被打断和接口报错都不算答完。
        let user=|content:&str|format!(r#"{{"type":"user","sessionId":"{id}","message":{{"role":"user","content":{content}}}}}"#);
        let reply=|blocks:&str,stop:&str,more:&str|format!(r#"{{"type":"assistant","sessionId":"{id}"{more},"message":{{"role":"assistant","content":[{blocks}],"stop_reason":"{stop}"}}}}"#);
        let text=|s:&str|format!(r#"{{"type":"text","text":"{s}"}}"#);
        let tool=r#"{"type":"tool_use","id":"t","name":"Read","input":{}}"#;
        let claude=|lines:&[String]|{ let mut p=Parsed::default(); for l in lines { p.line(id,l); } (p.running,p.said) };
        let first=|s:Said|asked("查原因",s);
        let begin=[user(r#""查原因""#),reply(&text("我先看看"),"tool_use",""),reply(tool,"tool_use",""),user(r#"[{"type":"tool_result","tool_use_id":"t","content":"内容"}]"#)];
        let with=|l:String|begin.iter().cloned().chain([l]).collect::<Vec<_>>();
        assert_eq!(claude(&with(reply(&text("结论"),"end_turn",""))),(false,first(said("我先看看\n\n","结论",true))));
        assert_eq!(claude(&with(user(r#"[{"type":"text","text":"[Request interrupted by user]"}]"#))),(false,first(said("我先看看\n\n","",false))));
        assert_eq!(claude(&with(reply(&text("API Error: 500"),"stop_sequence",r#","isApiErrorMessage":true"#))),(false,first(said("我先看看\n\n","API Error: 500",false))));
        // 下一问从头算。
        assert_eq!(claude(&[with(reply(&text("结论"),"end_turn","")),vec![user(r#""再查""#),reply(&text("第二份"),"end_turn","")]].concat()).1,asked("再查",said("","第二份",true)));

        // Codex：收尾事件里写着最后的答复。
        let path=std::env::temp_dir().join(format!("deckline-said-{}.jsonl",std::process::id()));
        let (tx,rx)=mpsc::sync_channel(32);
        let out=Out { tx,hwnd:Default::default(),key:Default::default(),posted:Default::default() };
        let codex=|body:&str|{
            fs::write(&path,"").unwrap();
            let mut w=Watch::Codex { dir:PathBuf::new(),tail:Tail::end(path.clone()),running:false,said:Said::default() };
            fs::write(&path,body).unwrap();
            w.poll(&out,&[],None,&mut None);
            rx.try_iter().filter_map(|o|match o { Output::Said(s)=>Some(s),_=>None }).collect::<Vec<_>>()
        };
        let event=|body:&str|format!(r#"{{"type":"event_msg","payload":{{{body}}}}}"#)+"\n";
        let started=event(r#""type":"task_started""#)+&event(r#""type":"agent_message","message":"先查一处""#)+&event(r#""type":"agent_message","message":"结论""#);
        assert_eq!(codex(&(started.clone()+&event(r#""type":"task_complete","last_agent_message":"结论""#))),[said("先查一处\n\n","结论",true)]);
        assert_eq!(codex(&(started.clone()+&event(r#""type":"turn_aborted","reason":"interrupted""#))),[said("先查一处\n\n","结论",false)]);
        // 出错收尾也报「完成」，没有写出答复的不算答完。
        assert_eq!(codex(&(event(r#""type":"task_started""#)+&event(r#""type":"task_complete","last_agent_message":null"#))),[said("","",false)]);
        // 这一轮问的是什么一起报出来，派单靠它认是不是自己的。
        let question=r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"查一处"}]}}"#.to_owned()+"\n";
        assert_eq!(codex(&(started.replacen('\n',&format!("\n{question}"),1)+&event(r#""type":"task_complete","last_agent_message":"结论""#))),[asked("查一处",said("先查一处\n\n","结论",true))]);
        fs::remove_file(&path).unwrap();

        // Gemini：看到提问才开始算；说完又去用工具的不是最后的答复；下一问写进来，上一问就到此为止。
        let row=|kind:&str,more:&str|Json::parse(&format!(r#"{{"type":"{kind}","status":"DONE"{more}}}"#)).unwrap();
        let mut reply=Reply::default();
        assert!(reply.row(&row("PLANNER_RESPONSE",r#","content":"旧答复""#)).is_none() && reply.said==Said::default());
        assert!(reply.row(&row("USER_INPUT",r#","content":"这一问""#)).is_none());
        reply.row(&row("PLANNER_RESPONSE",r#","content":"我先看看","tool_calls":[{"name":"read_file"}]"#));
        reply.row(&row("GENERIC",r#","content":"文件""#));
        assert_eq!(reply.said,asked("这一问",said("我先看看\n\n","",false)));
        reply.row(&row("PLANNER_RESPONSE",r#","content":"结论""#));
        assert_eq!(reply.row(&row("USER_INPUT",r#","content":"下一问""#)),Some(asked("这一问",said("我先看看\n\n","结论",true))));
        assert_eq!(reply.said,asked("下一问",Said::default()));
    }

    #[test]
    fn symbols_reach_agy_as_key_presses() {
        assert_eq!(keyed("\x1b[200~甲 ≤1「é」😀\n\x1b[201~\r".as_bytes()),"\x1b[200~甲 \x1b[0;0;8804;1;0;1_1「\x1b[0;0;233;1;0;1_」😀\n\x1b[201~\r".as_bytes());
        assert_eq!(keyed(b"\x1b[M\xf0  "),b"\x1b[M\xf0  ","老式鼠标坐标不是文字，原样送");
    }

    #[test]
    fn a_question_is_recognized_through_wrapping_and_cuts() {
        let task="任务：查一处。\n\n背景很长，".to_owned()+&"写了又写。".repeat(40);
        assert!(same_question(&format!("<USER_REQUEST>\n{}\n</USER_REQUEST>",task.replace('\n'," \n ")),&task));
        assert!(same_question(&format!("先用中文。{task}"),&task),"用户在前面加了话");
        assert!(same_question(&task,&task.replace('\n',"\0\n\0").replace('。',"")),"夹着看不见的字符，少了符号");
        assert!(same_question(&task.chars().take(30).collect::<String>(),&task),"只记下开头");
        for other in ["","任务","另外查一下别的地方，和这份没有关系"] { assert!(!same_question(other,&task),"{other}"); }
        assert!(!same_question("任务：查一处。",""));
    }

    #[test]
    fn the_program_holding_a_record_open_is_found() {
        let path=std::env::temp_dir().join(format!("deckline-held-{}.jsonl",std::process::id()));
        let file=File::create(&path).unwrap();
        assert!(holders(&path).contains(&std::process::id()));
        drop(file);
        assert!(holders(&path).is_empty());
        fs::remove_file(path).unwrap();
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
