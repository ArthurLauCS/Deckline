//! CLI 里的队长叫队友干活。三家 CLI 打开时各接一个工作台自带的小工具，它经本机管道把任务交进来，
//! 工作台照聊天派单的同一套流程办，队友照常出现在队友栏，做完由小工具把答复交回 CLI。只读会话也能用。
use crate::{dispatch::{Proposal,pipe,random},json::quote,language::tr,profile::{Flow,Profile}};
use std::{collections::HashMap,path::PathBuf,process::Command,sync::{Arc,Mutex,OnceLock}};
mod serve;
#[allow(unused_imports)]
pub use serve::{answer,serve,text};

/// 一次提问里最多派几次。调查、实现、复核够用，又不会没完没了。
pub const LIMIT:u8=4;
/// 队友做完了、CLI 却没在等时，工作台替用户发的那句话。开头用来认出它不是用户自己的提问，中英文都要认。
const CALLS:[&str;2]=["队友做完了，任务 ","Your teammates finished task "];
pub fn call(id:&str)->String {
    if crate::language::is_en() { format!("{}{id}. Get the reply with deckline's wait tool, check it, then give me the full result.",CALLS[1]) }
    else { format!("{}{id}。请用 deckline 的 wait 工具取回答复，核对后给我完整的结果。",CALLS[0]) }
}
pub fn called(question:&str)->bool { CALLS.iter().any(|s|question.starts_with(s)) }
/// 一次交回多少字节。三家都会截断过长的工具结果，再长就分几次取。
const PART:usize=20*1024;
/// 一张单最多带几个项目外的文件。
const FILES:usize=32;
/// 分工说明随启动参数交给 Claude，太长会打不开。
const GUIDE:usize=20_000;
fn gone()->String { tr("!这个 CLI 和工作台断开了，请用户重新打开 CLI","!This CLI lost its connection to the workbench. Ask the user to open the CLI again").into() }

const HOW_EN:&str="You are in a terminal now. Dispatch with deckline's ask tool. It waits until your teammates finish and hands you their replies. When the user names people, dispatch only to them. A question, an example or a retelling is not a request to dispatch. \
In to, write the teammates' names. In mode, write one (a single teammate), parallel (two work side by side), chain (one after the other) or debate (two argue it out with evidence, the workbench controls the rounds and you decide at the end). \
In task, write the complete brief and keep the user's limits. Set read_only to true for research or review only, and to false when they should change files. For files outside the project, list every absolute path in files. Dispatch at most 4 times per question. If the wait is cut off, use wait to get the result and do not dispatch again. Do not use your built-in subagents in place of the teammates.";
const HOW:&str="你现在在终端里。派单用 deckline 的 ask 工具，它等队友做完，把答复直接交给你。用户点名时只派给点名对象，提问、举例、转述不算派单。\
to 写队友名字；mode 写 one（交给一位）、parallel（两位分头做）、chain（两位接着做）或 debate（两位拿证据当面争，工作台控制轮数，最后由你裁决）。\
task 写完整任务书，保留用户的限制；只调查或复核时 read_only 写 true，要他们改文件时写 false；要读项目外的文件，把绝对路径逐个写进 files。一次提问里最多派 4 次。等待中断了就用 wait 取结果，不要重派。队友的活不要用自带的子代理代替。";

const CALLING_EN:&str="ask and wait are ready to use. Call them with call_mcp_tool: ServerName is deckline, ToolName is ask, and Arguments takes to (an array of names), mode, task and read_only. Add files (an array of absolute paths) for files outside the project, and follow (the last eight-character task number) to go on with the same teammate. \
The Arguments of wait take id, plus part when the result comes in parts. There is no need to dig through settings or source code to find them. If deckline can't be called later on, the user has turned team mode off, and you finish the work yourself.";
/// Gemini 的工具要隔一层叫，开场清单里也看不到，得把叫法写全。
const CALLING:&str="ask 和 wait 已经接好，直接用 call_mcp_tool 叫：ServerName 写 deckline，ToolName 写 ask，Arguments 里写 to（名字数组）、mode、task、read_only，要读项目外的文件时加 files（绝对路径数组），接着问同一位时再加 follow（上次的八位任务号）；\
wait 的 Arguments 写 id，结果分段时加 part。不用去翻配置文件和源码找它。以后要是叫不到 deckline，就是用户关掉了团队模式，你自己做完。";

/// 一张派单。`read_only` 是队长明说的，没写时按任务书的字面判断。`files` 是任务要读、但不在项目里的文件。
pub struct Order { pub id:String,pub proposal:Proposal,pub read_only:Option<bool>,pub files:Vec<String> }

enum Step { Open(String),Done(String),Failed(String) }
struct Slip { id:String,owner:String,step:Step,taken:bool }
type Deliver=Arc<dyn Fn(Order)->bool+Send+Sync>;

/// 开着的 CLI，和它们派出去的单。
#[derive(Default)]
struct Desk { seats:HashMap<String,(String,Deliver)>,slips:Vec<Slip> }

fn desk()->std::sync::MutexGuard<'static,Desk> {
    static DESK:OnceLock<Mutex<Desk>>=OnceLock::new();
    DESK.get_or_init(Default::default).lock().unwrap_or_else(|e|e.into_inner())
}

/// 给 CLI 里队长的说明：和聊天里同一份分工约定，外加在终端里怎么派。
/// `lead` 是这个 CLI 是哪一家。
pub fn guide(flow:Flow,lead:&str)->String {
    let mut text=Profile::new(Some(flow),Vec::new(),lead).guide;
    if let Some((at,_))=text.char_indices().nth(GUIDE) {
        text.truncate(at);
        text.push_str(tr("\n（分工约定太长，后面的没放进来，完整内容见工作台的分工约定文件。）","\n(The team rules are too long, so the rest was left out. The workbench's team rules file has all of it.)"));
    }
    format!("{text}\n{}",tr(HOW,HOW_EN))
}

/// 实际会发给队长的全文，给用户看。CLI 和聊天派单的办法不一样，聊天里的令牌每轮都换。
pub fn shown(flow:Flow,lead:&str,cli:bool)->String {
    if !cli { return format!("{}{}",Profile::new(Some(flow),Vec::new(),lead).guide,crate::dispatch::how(crate::language::tr("〔本轮令牌〕","[token]"))) }
    let text=guide(flow,lead);
    if lead=="Gemini" { format!("{text}\n{}",tr(CALLING,CALLING_EN)) } else { text }
}

/// 一个开着的 CLI。关掉以后它的工具就叫不动人了。
pub struct Seat { pass:String,pipe:String,guide:String }

impl Seat {
    pub fn open(guide:String,deliver:impl Fn(Order)->bool+Send+Sync+'static)->Option<Self> {
        static PIPE:OnceLock<Option<String>>=OnceLock::new();
        let pipe=PIPE.get_or_init(||pipe::listen(random()?,|raw|reply(raw).into_bytes())).clone()?;
        let pass=random()?;
        desk().seats.insert(pass.clone(),(guide.clone(),Arc::new(deliver)));
        Some(Self { pass,pipe,guide })
    }

    /// 这个 CLI 启动的小工具是哪几个进程。它们一直开着，不算 CLI 留在后台的任务。

    /// 小工具的启动命令。`how` 是 `told` 时说明已经另外给过，工具里不再重复；是 `short` 时这家等不了太久，要分几次等。
    fn server(&self,how:&str)->Option<(String,String)> {
        let exe:PathBuf=std::env::current_exe().ok()?.with_file_name("deckline-host.exe");
        let args=["--team",&self.pipe,&self.pass,how].map(quote).join(",");
        Some((quote(exe.to_str()?),args))
    }

    /// Claude 会截断工具自带的长说明，所以说明走系统提示。
    pub fn claude(&self,cmd:&mut Command) {
        let Some((exe,args))=self.server("told") else { return };
        cmd.args(["--allowedTools","mcp__deckline__ask,mcp__deckline__wait","--mcp-config",&format!(r#"{{"mcpServers":{{"deckline":{{"command":{exe},"args":[{args}]}}}}}}"#),
            "--append-system-prompt",&self.guide]);
    }

    /// Codex 接着旧会话时不认新的开场说明，工具自带的说明每次都会更新。
    pub fn codex(&self,cmd:&mut Command) {
        let Some((exe,args))=self.server("long") else { return };
        cmd.args(["-c",&format!(r#"mcp_servers.deckline={{command={exe},args=[{args}],default_tools_approval_mode="approve",startup_timeout_sec=30,tool_timeout_sec=7200}}"#)]);
    }

    /// Gemini 从附加目录读工具配置。返回那份配置，和放进会话里的说明。
    pub fn gemini(&self)->Option<(String,String)> {
        let (exe,args)=self.server("short")?;
        Some((format!(r#"{{"mcpServers":{{"deckline":{{"command":{exe},"args":[{args}]}}}}}}"#),format!("{}\n{}\n{}",tr("〔工作台 · 团队模式〕","〔Workbench · team mode〕"),self.guide,tr(CALLING,CALLING_EN))))
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        desk().seats.remove(&self.pass);
    }
}

/// 回答小工具的一次询问。开头一个字符说明结果：`+` 收下，`W` 还在做，`D` 做完，`F` 没做成，`!` 没法办。
fn reply(raw:&str)->String {
    let Some((pass,rest))=raw.split_once('\n') else { return gone() };
    let (head,body)=rest.split_once('\n').unwrap_or((rest,""));
    let mut words=head.split_whitespace();
    let mut d=desk();
    let Some((guide,deliver))=d.seats.get(pass).cloned() else { return gone() };
    match words.next() {
        Some("guide")=>format!("+{guide}"),
        Some("ask")=>{
            if let Some(s)=d.slips.iter().rev().find(|s|s.owner==pass && matches!(s.step,Step::Open(_))) { return tr("!任务 {} 还没做完，先用 wait 取它的结果","!Task {} is not finished. Use wait to get its result first").replace("{}",&s.id) }
            // 第一行后面可以写 readonly 或 writable 和文件个数，接着一行一个文件，再往后才是派单。
            let flags=words.collect::<Vec<_>>();
            let count=flags.iter().find_map(|s|s.parse::<usize>().ok()).unwrap_or(0);
            if count>FILES { return tr("!没有派出去：files 最多写 {} 个","!Not sent: files takes at most {} paths").replace("{}",&FILES.to_string()) }
            let (mut files,mut body)=(Vec::new(),body);
            for _ in 0..count {
                let (path,rest)=body.split_once('\n').unwrap_or((body,""));
                if !crate::gemini::gate::plain_file(path) { return tr("!没有派出去：files 里的「{}」用不了。要写本机已有文件的绝对路径，不能是目录或链接，也不能带 ..","!Not sent: \"{}\" in files can't be used. Give the absolute path of a file that exists on this PC. It can't be a folder or a link, or contain ..").replace("{}",path) }
                files.push(path.into());
                body=rest;
            }
            let Some(proposal)=Proposal::parse(body) else { return tr("!没有派出去：to 写一到两个不同的名字（Codex、Claude、Gemini），parallel、chain、debate 要写两个，task 不能空，也不能超过 48 KB","!Not sent: to takes one or two different names (Codex, Claude, Gemini), and parallel, chain and debate need two. task can't be empty or longer than 48 KB").into() };
            if let Some(why)=crate::members::refuse(&proposal) { return format!("{}{why}",tr("!没有派出去：","!Not sent: ")) }
            let Some(id)=random().map(|s|s[..8].to_owned()) else { return tr("!工作台没能建立任务号","!The workbench could not create a task number").into() };
            // 留最近的三十多张，断线重取用得上。
            if d.slips.len()>32 { d.slips.remove(0); }
            d.slips.push(Slip { id:id.clone(),owner:pass.into(),step:Step::Open(tr("正在派单","Dispatching").into()),taken:false });
            drop(d);
            // 界面在另一条线程，锁着表等它会互相卡住。
            if deliver(Order { id:id.clone(),proposal,read_only:flags.iter().find_map(|s|match *s { "readonly"=>Some(true),"writable"=>Some(false),_=>None }),files }) { format!("+{id}") } else { fail(&id,tr("CLI 正在关闭","The CLI is closing")); gone() }
        }
        Some("poll")=>{
            let (id,part)=(words.next().unwrap_or("-"),words.next().and_then(|s|s.parse::<usize>().ok()).unwrap_or(1));
            let Some(s)=d.slips.iter_mut().rev().find(|s|if id=="-" { s.owner==pass } else { s.id.eq_ignore_ascii_case(id) }) else { return tr("!没有这个任务，或者它的结果已经过期","!No such task, or its result has expired").into() };
            match &s.step {
                Step::Open(status)=>format!("W{} · {status}",s.id),
                Step::Failed(reason)=>{ s.taken=true; format!("F{reason}") }
                Step::Done(text)=>{
                    s.taken=true;
                    let parts=split(text);
                    let n=part.clamp(1,parts.len());
                    if parts.len()==1 { return format!("D{text}") }
                    let more=if n==parts.len() { tr("这是最后一段。","This is the last part.").into() }
                        else if crate::language::is_en() { format!("There is more. Use wait for the next part: id {}, part {}. Read all of it before you act.",s.id,n+1) }
                        else { format!("还没完，接着用 wait 取下一段：id 写 {}，part 写 {}。全部读完再动手。",s.id,n+1) };
                    let head=if crate::language::is_en() { format!("Part {n} of {}",parts.len()) } else { format!("第 {n} 段，共 {} 段",parts.len()) };
                    format!("D〔{head}〕\n{}\n\n〔{more}〕",parts[n-1])
                }
            }
        }
        _=>gone(),
    }
}

/// 按行切开，一行太长时按字切。
fn split(text:&str)->Vec<&str> {
    let (mut parts,mut rest)=(Vec::new(),text);
    while rest.len()>PART {
        let end=rest.floor_char_boundary(PART);
        let at=rest[..end].rfind('\n').map_or(end,|i|i+1);
        parts.push(&rest[..at]);
        rest=&rest[at..];
    }
    parts.push(rest);
    parts
}

fn update(id:&str,f:impl FnOnce(&mut Slip)) { if let Some(s)=desk().slips.iter_mut().find(|s|s.id==id) { f(s) } }

/// 队友做到哪一步了，CLI 里等着的时候看得到。
pub fn progress(id:&str,text:&str) { update(id,|s|if let Step::Open(old)=&mut s.step && old!=text { *old=text.into() }) }

/// 登记结果，已经交回过的不改。工作台重开过的任务这里没有登记，补一张。
fn close(id:&str,step:Step) {
    let mut d=desk();
    match d.slips.iter_mut().find(|s|s.id==id) {
        Some(s)=>if matches!(s.step,Step::Open(_)) { s.step=step; }
        None=>d.slips.push(Slip { id:id.into(),owner:String::new(),step,taken:false }),
    }
}

/// 做完了，等 CLI 来取。没做完但手里有正文的也这样交，太长能分段取。
pub fn done(id:&str,text:String) { close(id,Step::Done(text)); }

/// 没做成，一个字都没有。
pub fn fail(id:&str,reason:&str) { close(id,Step::Failed(reason.into())); }

/// 结果取走了没有。还没做完或没有这张单时为空。
pub fn taken(id:&str)->Option<bool> { desk().slips.iter().find(|s|s.id==id && !matches!(s.step,Step::Open(_))).map(|s|s.taken) }

/// 改走别的路送回，CLI 不用再取。
pub fn forget(id:&str) { desk().slips.retain(|s|s.id!=id); }

#[cfg(test)]
/// 测试里替小工具问一句。
pub fn say(pass:&str,text:&str)->String { reply(&format!("{pass}\n{text}")) }

#[cfg(test)]
impl Seat { pub fn pass(&self)->&str { &self.pass } }

#[test]
fn a_cli_can_only_use_its_own_open_seat_and_gets_long_answers_in_parts() {
    use std::sync::mpsc;
    let (tx,rx)=mpsc::channel();
    let seat=Seat::open("说明".into(),move |o|tx.send(o).is_ok()).unwrap();
    let pass=seat.pass().to_owned();
    assert_eq!(say(&pass,"guide"),"+说明");
    assert!(say("别人","guide").starts_with('!'));
    assert!(say(&pass,"ask\nparallel Codex\n任务").starts_with('!'),"两位的派法只写一个名字不收");
    let id=say(&pass,"ask readonly\nparallel Codex,Claude\n查清原因")[1..].to_owned();
    let order=rx.try_recv().unwrap();
    assert_eq!((order.id.as_str(),order.read_only,order.proposal.parallel,order.proposal.body.as_str()),(id.as_str(),Some(true),true,"查清原因"));
    assert!(say(&pass,"ask\none Codex\n再来一个").contains("还没做完"),"一次只跑一张单");
    assert!(order.files.is_empty());
    progress(&id,"Codex 正在做");
    assert_eq!((say(&pass,"poll -"),taken(&id)),(format!("W{id} · Codex 正在做"),None));
    let long=format!("{}\n{}尾","甲".repeat(6000),"乙".repeat(9000));
    done(&id,long.clone());
    assert_eq!(taken(&id),Some(false));
    let parts=split(&long);
    assert!(parts.len()==3 && parts.iter().all(|p|p.len()<=PART) && parts.concat()==long);
    let first=say(&pass,"poll -");
    assert!(first.starts_with("D〔第 1 段，共 3 段〕") && first.contains("part 写 2") && taken(&id)==Some(true));
    assert!(say(&pass,&format!("poll {} 3",id.to_lowercase())).contains("最后一段"));
    fail(&id,"晚到的失败");
    done(&id,"晚到的半份".into());
    assert!(say(&pass,"poll -").starts_with('D'),"交回过的结果不会再变成失败");
    forget(&id);
    assert!(say(&pass,"poll -").starts_with('!'));
    // 项目外的文件逐个核对，有一个不对就不派。
    let (exe,dir)=(std::env::current_exe().unwrap(),std::env::temp_dir());
    let exe=exe.to_str().unwrap();
    for bad in [dir.to_str().unwrap(),"note.md",&format!("{exe}.none"),&format!("{}\\..\\{}",exe.rsplit_once('\\').unwrap().0,exe.rsplit_once('\\').unwrap().1)] {
        assert!(say(&pass,&format!("ask readonly 1\n{bad}\none Codex\n查")).contains("用不了"),"{bad}");
    }
    assert!(rx.try_recv().is_err());
    let id=say(&pass,&format!("ask readonly 1\n{exe}\none Codex\n查"))[1..].to_owned();
    let order=rx.try_recv().unwrap();
    assert_eq!((order.files,order.read_only,order.proposal.body.as_str()),(vec![exe.to_owned()],Some(true),"查"));
    done(&id,"查完了".into());
    assert_eq!(say(&pass,"poll -"),"D查完了");
    // 工作台重开以后，做完和没做成的凭任务号都能取回。
    done("ABCD1234","结果".into());
    fail("ABCD5678","连接断开");
    assert_eq!((say(&pass,"poll ABCD1234 1"),say(&pass,"poll ABCD5678 1")),("D结果".into(),"F连接断开".into()));
    drop(seat);
    assert!(say(&pass,"guide").starts_with('!'));
}

#[test]
fn every_client_gets_the_team_tool_in_its_own_format() {
    use crate::json::Json;
    let seat=Seat::open(guide(Flow::Auto,"Claude"),|_|true).unwrap();
    let args=|f:&dyn Fn(&mut Command)|{ let mut c=Command::new("x"); f(&mut c); c.get_args().map(|s|s.to_str().unwrap().to_owned()).collect::<Vec<_>>() };
    let claude=args(&|c|seat.claude(c));
    let config=Json::parse(&claude[3]).unwrap();
    let server=config.get("mcpServers").get("deckline");
    assert!(server.get("command").str().unwrap().ends_with("deckline-host.exe") && server.get("args").arr().len()==4);
    assert!(claude[5].contains("你是这条会话的队长") && claude[5].contains("ask 工具"));
    let codex=args(&|c|seat.codex(c));
    assert!(codex[1].starts_with("mcp_servers.deckline={command=\"") && codex[1].contains(r#"default_tools_approval_mode="approve""#));
    assert_eq!(Json::parse(&seat.gemini().unwrap().0).unwrap().get("mcpServers").get("deckline").get("args").arr()[3].str(),Some("short"));
}
