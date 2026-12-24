//! 每个用户轮最多派单一次。只有工作台分配目标会话，下游没有派单凭据。
use std::{collections::HashMap,path::{Path,PathBuf},sync::{Mutex,OnceLock,mpsc},process::Command};
use windows::Win32::System::Com::CoCreateGuid;
pub(crate) mod pipe;

pub(crate) fn random()->Option<String> { Some(format!("{:?}",unsafe { CoCreateGuid() }.ok()?)) }

#[derive(Clone)]
pub struct Endpoint { name:String,token:String }

/// 去掉外层 AI 会话留下的标记，新开的客户端不会把自己当成别人的子任务。用户自己设的 `CLAUDE_CODE_*` 和配置目录原样留着。
pub fn detach(cmd:&mut Command) {
    Endpoint::configure(cmd,None);
    for k in ["CODEX_THREAD_ID","CODEX_SESSION_ID","CODEX_TOOL_CALL_ID","CLAUDECODE","CLAUDE_CODE_ENTRYPOINT","CLAUDE_CODE_SESSION_ID"] { cmd.env_remove(k); }
}

impl Endpoint {
    pub fn new()->Option<Self> {
        static NAME:OnceLock<Option<String>>=OnceLock::new();
        let name=NAME.get_or_init(||pipe::listen(random()?,|raw|vec![u8::from(accept(raw).is_some())])).clone()?;
        Some(Self {name,token:random()?})
    }

    pub fn configure(cmd:&mut Command,endpoint:Option<&Self>) {
        for var in ["DECKLINE_PIPE","DECKLINE_TOKEN","DECKLINE_EXE"] { cmd.env_remove(var); }
        if let Some(e)=endpoint && let Ok(exe)=std::env::current_exe() {
            cmd.env("DECKLINE_PIPE",&e.name).env("DECKLINE_TOKEN",&e.token).env("DECKLINE_EXE",exe);
        }
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Proposal {
    pub first:&'static str,
    pub second:Option<&'static str>,
    pub parallel:bool,
    /// 两位先各写各的，再互相反驳几轮。
    pub debate:bool,
    pub task:Option<String>,
    pub follow:bool,
    /// 队长明说要他们改文件还是只调查。没说的按任务书判断。
    pub read_only:Option<bool>,
    pub body:String,
}

impl Proposal {
    pub fn route(&self)->String {
        match self.second {
            None=>format!("单独提问 · {}",self.first),
            Some(b) if self.debate=>format!("拉群讨论 · {} + {b}",self.first),
            Some(b) if self.parallel=>format!("并行 · {} + {b}",self.first),
            Some(b)=>format!("依次 · {} → {b}",self.first),
        }
    }

    pub(crate) fn encode(&self)->String {
        let mode=if self.second.is_none() { "one" } else if self.debate { "debate" } else if self.parallel { "parallel" } else { "chain" };
        let second=self.second.map_or(String::new(),|s|format!(",{s}"));
        let follow=if self.follow { self.task.as_ref().map_or(" follow".into(),|id|format!(" follow {id}")) } else { String::new() };
        let access=match self.read_only { Some(true)=>" read",Some(false)=>" write",None=>"" };
        format!("{mode} {}{second}{access}{follow}\n{}",self.first,self.body)
    }
    pub(crate) fn parse(s:&str)->Option<Self> {
        let (head,body)=s.split_once('\n')?;
        let body=body.trim();
        if body.is_empty() || body.len()>48*1024 || body.contains('\0') { return None }
        let (mode,names)=head.trim_end().split_once(' ')?;
        let agent=|s:&str|["Codex","Claude","Gemini"].into_iter().find(|n|n.eq_ignore_ascii_case(s));
        let mut words=names.split_whitespace().collect::<Vec<_>>();
        let read_only=match words.get(1) { Some(&"read")=>Some(true),Some(&"write")=>Some(false),_=>None };
        if read_only.is_some() { words.remove(1); }
        let (names,follow,task)=match words.as_slice() {
            [names]=>(*names,false,None),
            [names,"follow"]=>(*names,true,None),
            [names,"follow",id] if id.len()==8 && id.bytes().all(|b|b.is_ascii_hexdigit())=>(*names,true,Some(id.to_ascii_uppercase())),
            _=>return None,
        };
        let mut names=names.split(',');
        let first=agent(names.next()?)?;
        let second=match mode {
            "one"=>None,
            "parallel"|"chain"|"debate"=>Some(agent(names.next()?)?),
            _=>return None
        };
        if names.next().is_some() || second==Some(first) { return None }
        Some(Self {first,second,parallel:matches!(mode,"parallel"|"debate"),debate:mode=="debate",body:body.into(),task,follow,read_only})
    }
}

struct Route { token:String,dir:PathBuf,targets:u8,tx:mpsc::Sender<Proposal> }
fn routes()->&'static Mutex<HashMap<String,Route>> {
    static ACTIVE:OnceLock<Mutex<HashMap<String,Route>>>=OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}

pub struct Turn {
    pub continuation:bool,
    nonce:String,
    targets:u8,
    rx:mpsc::Receiver<Proposal>,
}
impl Drop for Turn {
    fn drop(&mut self) { if let Ok(mut routes)=routes().lock() { routes.remove(&self.nonce); } }
}

// 跳过引用和围栏里的示例，继续核对用户写在示例之后的对象和限制。附加材料只在围栏外截断。
fn instruction(text:&str)->String {
    let mut user=String::new();
    let mut fence=None;
    for line in text.lines() {
        if !outside_fence(&mut fence,line) || line.trim_start().starts_with('>') { continue }
        let head=["〔来自 ","〔文件 · ","〔请按技能 ","〔最近回复〕","〔选中内容〕"].iter()
            .fold(line,|s,marker|s.split_once(marker).map_or(s,|(head,_)|head));
        if !user.is_empty() { user.push('\n'); }
        user.push_str(head);
        if head.len()!=line.len() { break }
    }
    user.make_ascii_lowercase();
    user
}

pub fn agent_bit(name:&str)->u8 {
    if name.eq_ignore_ascii_case("Codex") { 1 }
    else if name.eq_ignore_ascii_case("Claude") { 2 }
    else if name.eq_ignore_ascii_case("Gemini") || name=="反重力" { 4 }
    else { 0 }
}

fn assigned(text:&str,verbs:&[&str])->u8 {
    let mut targets=0;
    for &verb in verbs {
        for (at,_) in text.match_indices(verb) {
            let mut rest=text[at+verb.len()..].trim_start();
            while let Some(name)=["codex","claude","gemini","反重力"].into_iter().find(|s|rest.starts_with(s)) {
                let suffix=&rest[name.len()..];
                if suffix.starts_with(|c:char|c.is_ascii_alphanumeric() || c=='_') { break }
                rest=suffix.trim_start();
                if ["查出的","刚才说的","报告里","提供的","提到的","写的","发现的"].iter().any(|s|rest.starts_with(s)) { break }
                targets|=agent_bit(name);
                let Some(after)=["和","与","及","、",",","，","+","&"].iter().find_map(|s|rest.strip_prefix(s)) else { break };
                rest=after.trim_start();
            }
        }
    }
    targets
}

// 明确限定对象时，先前提到的其他人和“这两家”之类的泛称不扩大范围。
fn limited(text:&str)->Option<u8> {
    let mask=assigned(text,&["只给","仅给","只让","仅让","只交给","只派给","仅交给","仅派给","只派单给","仅派单给","改为交给","改成交给"]);
    (mask!=0).then_some(mask)
}

pub fn named(text:&str)->u8 {
    let text=instruction(text);
    if let Some(mask)=limited(&text) { return mask }
    let mut targets=0;
    for sentence in text.split(['。','！','？','!','?','\n']) {
        let compact=sentence.split_whitespace().collect::<String>();
        if ["按分工","并复审","交叉复核","另外两位","其他ai","其它ai","两家"].iter().any(|w|compact.contains(w)) { continue }
        targets|=assigned(sentence,&["让","交给","派给","派单给","找","请","丢给","发给","转给","问","叫","交由","单独给"]);
    }
    targets
}

pub(crate) fn matches_targets(targets:u8,p:&Proposal)->bool {
    targets==0 || (agent_bit(p.first)|p.second.map_or(0,agent_bit)) & !targets==0
}

/// 「只读」在说功能或现象，例如「只读模式下改不了」「变成只读」「只读的命令可以跑」，不是在提要求。
fn topic(before:&str,after:&str)->bool {
    if let Some(what)=after.strip_prefix('的') { return !["调查","核对","核查","检查","复核","审查","分析","任务","方式"].iter().any(|s|what.starts_with(s)) }
    if ["变成","成了","被","不是","当成","误判为","显示","显示为","还是","修复","优化"].iter().any(|s|before.ends_with(s)) { return true }
    let Some(rest)=["模式","权限","会话","状态","档","沙箱","限制","属性","字段","时","下","mode","permission","session","access","flag","field"].iter().find_map(|s|after.strip_prefix(s)) else { return false };
    // 「只读模式检查一下」「切到只读模式」是在交代怎么做。
    let rest=rest.trim_start_matches(['下','里','来','去']);
    let asks=["检查","核对","核查","核实","复核","审查","分析","调查","查","看","跑","评审","review","check"].iter().any(|s|rest.starts_with(s))
        || ["以","用","按","开","保持","全程","一律","都","in","use","with"].iter().any(|s|before.ends_with(s))
        || rest.is_empty() && ["设成","设为","设置为","切到","切换到","切换为","改成","改为","限制为","给"].iter().any(|s|before.ends_with(s));
    !asks
}

/// 「除了」后面的话。「删除」「移除」这些不算。
fn besides(text:&str)->Option<&str> {
    text.match_indices('除').find(|&(i,_)|!text[..i].ends_with(['删','移','清','解','排','去','免','卸','扣','根','废','消'])).map(|(i,s)|{ let rest=&text[i+s.len()..]; rest.strip_prefix('了').unwrap_or(rest) })
}
/// 「除了」后面紧跟着点名的几位队友。
fn spared(text:&str)->u8 {
    let names=["claude","codex","gemini","反重力"];
    let Some(rest)=besides(text).filter(|s|names.iter().any(|n|s.starts_with(n))) else { return 0 };
    let rest=rest.split_once('外').map_or(rest,|(s,_)|s);
    names.iter().filter(|n|rest.contains(**n)).fold(0,|v,n|v|agent_bit(n))
}

/// 禁止改动的是全部文件，不是「不要修改其他文件」这类只划范围的话。
fn everything(before:&str,after:&str)->bool {
    // 「其他人」说的是谁，「其他文件」说的才是哪些文件。
    let others=["其他","其它"].iter().any(|s|before.match_indices(s).any(|(i,_)|!["人","ai","两位","两家","队友","成员","会话"].iter().any(|w|before[i+s.len()..].starts_with(w))));
    if others || spared(before)==0 && (besides(before).is_some() || ["以外","之外"].iter().any(|s|before.contains(s))) { return false }
    // 括号里是补充，除非它在划范围。
    if let Some(note)=["","文件","任何文件","代码","任何代码"].iter().find_map(|s|after.strip_prefix(s)?.strip_prefix(['(','（'])) { return !["除","以外","之外","外的"].iter().any(|s|note.contains(s)) }
    ["","文件","任何文件","代码","任何代码","源码","项目","仓库","内容","任何内容","任何东西","files","anyfile","anyfiles","code","anycode","thecode","anything"].iter().filter_map(|s|after.strip_prefix(s))
        .any(|tail|tail.is_empty() || ["了","也","和","或","及","并","只","、",",",".","?","？",")","）","and","or","just"].iter().any(|s|tail.starts_with(s)))
}

// 自然语言只用于收紧当次协作权限。引文、技能和附件绝不提供放宽依据。
pub fn read_only(text:&str)->u8 {
    let mut compact=instruction(text);
    compact.retain(|c|c=='\n' || !c.is_whitespace());
    let names=["claude","codex","gemini","反重力"];
    let mut mask=0;
    let named=names.iter().filter(|s|compact.contains(**s)).fold(0,|v,name|v|agent_bit(name));
    let mut last="";
    for clause in compact.split(['\n','。','，','；',';','！','!','？','?']) {
        // 「除了甲，不要修改任何文件」划的也是范围。甲要是一位队友，说的就是除他以外的人都不能改。
        let before=std::mem::replace(&mut last,clause);
        let free=if before.starts_with('除') { spared(before) } else { 0 };
        let except=free==0 && before.starts_with('除');
        let first=|words:&[&str],asks:fn(&str,&str)->bool|words.iter().flat_map(|w|clause.match_indices(w).map(|(i,_)|(i,i+w.len())))
            .filter(|&(i,end)|!["为什么","为何","为啥","怎么"].iter().any(|s|clause[..i].contains(s)) && asks(&clause[..i],&clause[end..])).map(|m|m.0).min();
        let Some(at)=[
            first(&["只读","read-only","readonly"],|a,b|!topic(a,b)),
            first(&["仅限读取","仅做调查","只做调查","只查看","只检查不改","只检查不修改","只查不改","只看不改","noedits"],|_,_|true),
            first(&["不得更改","不要修改","禁止修改","不得修改","不许修改","不能修改","不要改动","禁止改动","不要写入","不得写入","禁止写入","donotmodify","donotedit"],everything).filter(|_|!except),
            first(&["不改文件","不修改文件","不要改代码"],|a,b|everything(a,b) && !["文件","代码"].iter().any(|s|b.starts_with(s))).filter(|_|!except),
        ].into_iter().flatten().min() else { continue };
        // 仅将「让甲修改，让乙只读」这类分工拆开。共用要求、主语不清时按全员只读。
        let prefix=&clause[..at];
        let free=free|spared(prefix);
        if free!=0 { mask|=7&!free; continue }
        let members=names.iter().filter(|s|prefix.contains(**s)).fold(0,|v,name|v|agent_bit(name));
        if named==members || members.count_ones()!=1 || !names.iter().any(|s|prefix.ends_with(s)) { return 7 }
        mask|=members;
    }
    mask
}

/// 这张单里谁只能看。`marked` 是队长写明的：写了只调查就全员只看；写了要改文件，任务书里单独点名只看的那一位照样只看。
/// 任务书把派出去的人全说成只看时，和写明的对不上，以写明的为准。用户原话里的限制另外算，不受它影响。
pub(crate) fn watchers(p:&Proposal,marked:Option<bool>)->u8 {
    let everyone=agent_bit(p.first)|p.second.map_or(0,agent_bit);
    match marked {
        Some(true)=>7,
        None=>read_only(&p.body),
        Some(false)=>Some(read_only(&p.body)).filter(|mask|everyone&!mask!=0).unwrap_or(0),
    }
}

pub fn independent(text:&str)->bool {
    let text=text.to_ascii_lowercase();
    ["评审","复核","盲验","review","独立"].iter().any(|s|text.contains(s))
}

fn withdrawn(q:&str)->bool {
    let objects=["codex","claude","gemini","反重力","其他ai","另一个ai","两个ai","其他模型","另外两位","另两位","其他两位","另两家","他们","它们"];
    for verb in ["别让","不用让","不要让","先不让","不要找","先别找","不要交给","别交给","不让"] {
        if q.match_indices(verb).any(|(i,_)|objects.iter().any(|name|q[i+verb.len()..].starts_with(name))) { return true }
    }
    ["别派","不派","无需派","不需要派","不许派","不要派","暂不派","禁止派","不用派","先别发","先给我确认","先给我看","不要发给","不要调用其他",
        "取消派单","撤回派单","停止派单","先别叫","先问我","先不要发","不必派","请勿派","不允许派","不能派","不要再派","不准派","不要委派","禁止委派","禁止转交","不要转交",
        "无需协作","不要协作","禁止再派","donotdispatch","don'tdispatch","donotdelegate","don'tdelegate"].iter().any(|s|q.contains(s))
}

// 追加只能缩小尚未执行的派单范围。没有点名限制则保留原分工，零表示撤回。
pub(crate) fn adjusted_targets(text:&str)->Option<u8> {
    let user=instruction(text);
    if withdrawn(&user.split_whitespace().collect::<String>()) { return Some(0) }
    limited(&user)
}

fn requested(text:&str)->bool {
    let q=instruction(text).split_whitespace().collect::<String>();
    if q.is_empty() || withdrawn(&q) { return false }
    if ["禁止调用","为什么我说","派单权限","如何派单","怎么派单","只是举例"].iter().any(|s|q.contains(s)) { return false }
    if ["别","不要","不用","不必","无需","不许","禁止","不需要","暂不","不能","怎么","如何","为何","为什么","能否","是否","可以吗","示例","举例","复述"].iter()
        .any(|prefix|["发起派单","重新派","再派","派单"].iter().any(|verb|q.contains(&format!("{prefix}{verb}"))))
        || ["讨论派单","分析派单","派单举例","派单是怎么","分析为什么派单","派单失败","再派一次吗","重新派单吗","发起派单吗","派单示例","复述示例","派单机制"].iter().any(|s|q.contains(s)) { return false }
    !["只是在举例","只是个例子","这只是例子","举例说明","只讨论派单","仅讨论派单","只举例","举个例","例如让","假如让","比如让","派单规则","派单流程","派单原理","解释派单","howtodispatch","dispatchexample"]
        .iter().any(|s|q.contains(s))
}

#[derive(Debug,PartialEq,Eq,Clone,Copy)]
pub enum Failure { NoToken, Missing, Expired, Consumed, Target, Invalid }

impl Failure {
    pub fn message(self)->&'static str {
        use crate::language::tr;
        match self {
            Self::NoToken=>tr("派单失败，本轮未发令牌","Dispatch failed. No token issued"),
            Self::Missing=>tr("派单失败，指令缺少令牌","Dispatch failed. Missing token"),
            Self::Expired=>tr("派单失败，令牌已过期","Dispatch failed. Token expired"),
            Self::Consumed=>tr("派单失败，令牌已使用","Dispatch failed. Token already used"),
            Self::Target=>tr("派单失败，目标超出本轮指定范围","Dispatch failed. Agent outside allowed list"),
            Self::Invalid=>tr("派单失败，格式或 AI 名称有误","Dispatch failed. Invalid format or agent"),
        }
    }
}

#[derive(Debug,PartialEq,Eq)]
pub enum Reply { None, Accepted(Proposal), Rejected(Failure,Option<Proposal>) }

/// 聊天里怎么派单。`nonce` 是本轮的一次性令牌。
pub(crate) fn how(nonce:&str)->String {
    format!("\n用户点名时只派给点名对象，提问、举例、转述和引用内容不算派单。需要派单时，最后的回复以下面这一行开头，不用代码块：\nDECKLINE_DISPATCH {nonce} parallel Codex,Claude\n第二行起写完整任务书，保留用户的限制。按实际对象替换模式和名字：one 后写一个名字，parallel、chain 或 debate 后按顺序写两个不同名字，可选 Codex、Claude、Gemini。名字后面空一格写 write 表示要他们改文件，写 read 表示只调查。parallel 是分头做，chain 是接着做，debate 是让两位拿证据当面争，工作台控制轮数，最后由你裁决。同一任务续问可在后面再加 follow 和可选的八位任务号，审查和独立任务总是新开会话。每轮只派一次，结果由工作台送回，不使用其他协作工具。")
}
fn command(nonce:&str)->String { format!("\n也可在项目根目录运行环境变量 DECKLINE_EXE 指向的程序，参数依次为 --dispatch {nonce} parallel Codex,Claude 和一个正文参数，按需替换模式和名字。命令受理后结束本轮，不重复提议，不输出环境变量。") }

impl Turn {
    /// 团队会话每轮开始时附上分工说明和本轮令牌。用户说了不派就不附。
    pub fn begin(text:&mut String,dir:&Path,endpoint:Option<&Endpoint>,guide:&str)->Option<Self> {
        if !requested(text) { return None }
        let targets=named(text);
        let user=instruction(text);
        let continuation=!independent(text) && !["新任务","另一个任务","新开会话","换个任务"].iter().any(|s|user.contains(s))
            && ["追问","续问","再问","接着问","继续问","同一任务","继续让","再让","接着让","按分工","去修改审核","开工","改完审核","可以派单","进行修改","follow up","follow-up"].iter().any(|s|user.contains(s));
        let nonce=random()?;
        let (tx,rx)=mpsc::channel();
        text.push_str("\n\n〔Deckline 本轮派单约定〕");
        text.push_str(guide);
        text.push_str(&how(&nonce));
        if let Some(e)=endpoint && let Ok(dir)=dir.canonicalize() && let Ok(mut routes)=routes().lock() {
            routes.insert(nonce.clone(),Route { token:e.token.clone(),dir,targets,tx });
            text.push_str(&command(&nonce));
        }
        Some(Self {nonce,targets,rx,continuation})
    }

    pub(crate) fn identity(&self)->(String,u8,bool) { (self.nonce.clone(),self.targets,self.continuation) }

    pub(crate) fn mirror(nonce:String,targets:u8,continuation:bool)->Self {
        Self { nonce,targets,continuation,rx:mpsc::channel().1 }
    }

    pub fn receive_final(&self,finished:bool)->Option<Proposal> {
        // 关闭入口后再取最后一份提议，管道与正文共享一次额度。
        if finished && let Ok(mut map)=routes().lock() { map.remove(&self.nonce); }
        self.rx.try_recv().ok()
    }
    pub fn reply(&self,text:&str)->Reply {
        Self::parse_reply(text,self.targets,Ok(&self.nonce))
    }

    pub fn parse_reply(text:&str,targets:u8,token:Result<&str,Failure>)->Reply {
        // 最后的独立指令覆盖之前的重试。先选行再校验，尾部残缺时不能执行旧任务。
        let Some(&at)=candidates(text).last() else { return Reply::None };
        let pre=text[..at].trim_end();
        if pre.lines().next_back().is_some_and(|s|["示例","复述","举例","引用","例如","example"].iter().any(|w|s.to_lowercase().contains(w))) { return Reply::None }
        let raw=text[at+"DECKLINE_DISPATCH".len()..].trim_start_matches([' ','\t']);
        let Some((first,rest))=raw.split_once(' ') else { return Reply::Rejected(Failure::Invalid,None) };
        if first.contains(char::is_whitespace) { return Reply::Rejected(Failure::Invalid,None) }
        let missing=matches!(first,"one"|"chain"|"parallel"|"debate");
        let Some(p)=Proposal::parse(if missing { raw } else { rest }) else { return Reply::Rejected(Failure::Invalid,None) };
        if !matches_targets(targets,&p) { return Reply::Rejected(Failure::Target,None) }
        match token {
            Err(reason)=>Reply::Rejected(reason,Some(p)),
            Ok(_) if missing=>Reply::Rejected(Failure::Missing,Some(p)),
            Ok(nonce) if nonce!=first=>Reply::Rejected(Failure::Expired,Some(p)),
            Ok(_)=>Reply::Accepted(p),
        }
    }
}

fn outside_fence(fence:&mut Option<(char,usize)>,line:&str)->bool {
    let s=line.trim_start();
    let marker=s.chars().next().unwrap_or(' ');
    let count=s.chars().take_while(|&c|c==marker).count();
    if let Some((ch,n))=*fence {
        if marker==ch && count>=n && s.trim_start_matches(ch).trim().is_empty() { *fence=None; }
        return false
    }
    if matches!(marker,'`'|'~') && count>=3 { *fence=Some((marker,count)); return false }
    true
}

/// 逐行判断是否为派单指令候选行。围栏内、四格缩进或制表符开头的示例行不算。
/// 执行与阅读区折叠共用这一份判断，不改变执行规则。
pub(crate) fn candidate_line(fence:&mut Option<(char,usize)>,line:&str)->bool {
    if !outside_fence(fence,line) { return false }
    let s=line.trim_start();
    if line.starts_with("    ") || line.starts_with('\t') { return false }
    s.strip_prefix("DECKLINE_DISPATCH").is_some_and(|tail|tail.is_empty() || tail.starts_with(char::is_whitespace))
}

/// 全部候选行的位置。
pub(crate) fn candidates(text:&str)->Vec<usize> {
    let mut fence=None;
    let mut found=Vec::new();
    let mut offset=0;
    for line in text.split_inclusive('\n') {
        let start=offset;
        offset+=line.len();
        if candidate_line(&mut fence,line) { found.push(start+line.len()-line.trim_start().len()); }
    }
    found
}

fn accept(raw:&str)->Option<()> {
    let mut fields=raw.splitn(4,'\n');
    let (token,nonce,dir)=(fields.next()?,fields.next()?,fields.next()?);
    let proposal=Proposal::parse(fields.next()?)?;
    let mut map=routes().lock().ok()?;
    let route=map.get(nonce)?;
    if route.token!=token || route.dir!=Path::new(dir) || !matches_targets(route.targets,&proposal) { return None }
    map.remove(nonce)?.tx.send(proposal).ok()
}

pub fn submit()->bool {
    let Ok(args)=std::env::args_os().skip(2).map(|s|s.into_string()).collect::<Result<Vec<_>,_>>() else { return false };
    // 名字后面可以跟 write 或 read，再跟 follow 和任务号，和写在回复里的一样，由收的那边核对。
    let [nonce,mode,names @ ..,body]=args.as_slice() else { return false };
    let names=names.join(" ");
    if names.is_empty() || Proposal::parse(&format!("{mode} {names}\n{body}")).is_none() { return false }
    let (Ok(name),Ok(token),Ok(dir))=(std::env::var("DECKLINE_PIPE"),std::env::var("DECKLINE_TOKEN"),std::env::current_dir().and_then(|d|d.canonicalize())) else { return false };
    let raw=format!("{token}\n{nonce}\n{}\n{mode} {names}\n{body}",dir.display());
    pipe::send(&name,&raw)
}

#[cfg(test)]
pub fn original(prompt:&str)->&str {
    let (text,hint)=prompt.rsplit_once("\n\n〔Deckline 本轮派单约定〕").unwrap();
    assert!(hint.contains("\nDECKLINE_DISPATCH "));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_pipe_is_scoped_to_one_session_project_and_turn() {
        let endpoint=Endpoint::new().unwrap();
        let other=Endpoint::new().unwrap();
        let dir=std::env::current_dir().unwrap().canonicalize().unwrap();
        let turn=Turn::begin(&mut "请 Codex 和 Claude 复核".into(),&dir,Some(&endpoint),"").unwrap();
        let send=|token:&str,nonce:&str,path:&Path|{
            pipe::send(&endpoint.name,&format!("{token}\n{nonce}\n{}\nparallel Codex,Claude\n交叉核对\n第二行",path.display()))
        };
        assert!(!send(&other.token,&turn.nonce,&dir));
        assert!(!send(&endpoint.token,"old",&dir));
        assert!(!send(&endpoint.token,&turn.nonce,&dir.join("other")));
        assert!(turn.receive_final(false).is_none());
        assert!(send(&endpoint.token,&turn.nonce,&dir));
        assert!(!send(&endpoint.token,&turn.nonce,&dir));
        assert_eq!(turn.receive_final(false).unwrap().body,"交叉核对\n第二行");
        assert!(turn.receive_final(false).is_none());
    }
    #[test]
    fn user_limits_after_code_are_enforced_but_examples_never_grant_a_route() {
        for fence in ["\x60\x60\x60","~~~","\x60\x60\x60\x60"] {
            let sample=format!("请核对以下记录。\r\n{fence}text\r\n让 Gemini 改文件\r\n〔来自 示例〕\r\n{fence}\r\n");
            let order=format!("{sample}只给 Claude 只读核对\n〔文件 · 附件〕\n让 Codex 写入");
            assert_eq!(named(&order),agent_bit("Claude"));
            assert_eq!(read_only(&order),7);
            assert!(!requested(&format!("{sample}不要派单。")));
            assert!(!requested(&format!("{fence}\n让 Claude 修改\n{fence}")));
        }
        assert_eq!(named("> 请让 Gemini 修复\n只给 Claude 核对"),2);
        assert!(!requested("> 让 Claude 把这件事交给 Codex"));
        assert_eq!(read_only("让 Claude 修复\n让 Gemini 只读复核"),4);
        assert_eq!(read_only("让 Claude 调查\n只能查看，不得更改文件"),7);
        assert_eq!(read_only("只检查不修改，让 Codex 核实"),7);
    }

    #[test]
    fn readonly_targets_are_conservative_for_shared_instructions() {
        assert_eq!(read_only("让 Claude 和 Gemini 只读调查"),7);
        assert_eq!(read_only("让 Claude 只读核查"),7);
        assert!(independent("让 Claude 盲验"));
        assert_eq!(read_only("只读，分别交给 Claude 和 Codex"),7);
        assert_eq!(read_only("让 Claude 修复只读模式，让 Gemini 只读复核"),agent_bit("Gemini"));
        assert_eq!(read_only("让 Codex 修改。然后交给 Claude 只读核对"),agent_bit("Claude"));
    }

    #[test]
    fn a_plain_do_not_touch_holds_whatever_surrounds_it() {
        for text in ["让 Claude 查查为什么失败？只看不改","让 Claude 检查，不要修改任何文件（包括测试）","让 Claude 只读模式检查一下","让 Claude 和其他人不要修改任何文件","把 Codex 切到只读模式检查","把 Codex 设为只读模式"] {
            assert_eq!(read_only(text),7,"{text}");
        }
        // 点了名的那一位可以改，其余的不行。
        for text in ["让 Codex 修，除了 Codex，其他人不要修改任何文件","除 Codex 外其他人都不要修改文件","除 Codex 以外都只读"] { assert_eq!(read_only(text),6,"{text}"); }
        for (text,want) in [("删除旧代码后不要修改文件",7),("除了 Codex 和 Claude，其他人只读",4)] { assert_eq!(read_only(text),want,"{text}"); }
        for text in ["设成只读模式以后按钮不见了，修一下","不要修改任何文件（src 以外的）","为什么只读？修一下"] { assert_eq!(read_only(text),0,"{text}"); }
        let p=|s:&str|Proposal::parse(s).unwrap();
        let chain=p("chain Codex,Claude write\nCodex 实现。Claude 只看不改，独立复核。");
        assert_eq!(watchers(&chain,chain.read_only),agent_bit("Claude"),"写明要改，单独说了只看的那位照样只看");
        assert_eq!(watchers(&p("one Codex\n只读配置文件来显示"),Some(false)),0,"和写明的对不上，以写明的为准");
        assert_eq!((watchers(&chain,Some(true)),watchers(&p("one Codex\n只读调查"),None)),(7,7));
    }

    #[test]
    fn describing_a_bug_or_fencing_a_scope_does_not_turn_the_whole_order_read_only() {
        for text in ["只读模式下 Gemini 改不了文件，修一下","Gemini 总是变成只读，查出来并修好","把 a.rs 改好，不要修改其他文件","除了 a.rs，不要修改任何文件","名单以外的文件不要修改",
            "不做任何 Git 写操作（add、commit 都不行）。只读的 git diff、git show 可以。","不要修改 Cargo.toml","不要改动代码风格","修复会话重开后变成只读","查一下为什么 Gemini 只读","Fix read-only mode","do not modify other files"] {
            assert_eq!(read_only(text),0,"{text}");
        }
        for text in ["只读调查","以只读模式检查","用只读权限打开","全程只读","做一次只读的核对","查清原因，不要修改","不要修改任何文件","不要修改文件，也不要运行命令","先看看，不要修改代码","不要改动","查原因，只查不改","read-only please","run in read-only mode","do not modify anything"] {
            assert_eq!(read_only(text),7,"{text}");
        }
    }

    #[test]
    fn a_limited_order_only_counts_the_people_after_the_limit() {
        for (text,want) in [("之前让 Gemini 看过，这里只给 Claude",2),("这次只派单给 Codex 和 Claude 两家",3),
            ("让 Claude 先看过了。现在改为交给 Gemini",4),("只让 Claude 检查，请 Gemini 报告里提到的人确认",2)] {
            assert_eq!(adjusted_targets(text),Some(want),"{text}");
            assert_eq!(named(text),want,"{text}");
        }
        assert_eq!(adjusted_targets("请问 Claude 的结论。只给我看报告"),None);
        assert_eq!(adjusted_targets("仅让 ClaudeBot 检查"),None);
        assert_eq!(adjusted_targets("只给 Gemini。\n> 只给 Claude"),Some(4));
        assert_eq!(adjusted_targets("不用派单，只给我看结果"),Some(0));
    }

    #[test]
    fn only_explicit_assignments_limit_the_route() {
        for text in ["把 Codex 查出的 2 处问题修复并复审","按 Claude 刚才说的修改","针对 Gemini 报告里的建议处理",
            "让 Claude 按分工处理","请 Codex 修改并复审","让 Gemini 和另外两位交叉复核","请 Claude 和其他 AI 一起看","找 Codex，两家一起处理","请 Codex 报告里的作者说明"] {
            assert_eq!(named(text),0,"{text}");
        }
        for (text,mask) in [("把 Codex 查出的问题交给 Claude 修",2),("让 Claude 看方案\n〔文件 · foo〕\n找 Codex",2),
            ("派单给 Claude 和 Codex",3),("只给 Gemini",4),("先请 Codex 改，再转给 Claude",3),("问问反重力和 Claude",6),("单独问 Codex",1)] {
            assert_eq!(named(text),mask,"{text}");
        }
        let p=Proposal::parse("chain Claude,Codex\n复核").unwrap();
        assert!(matches_targets(named("把 Codex 查出的问题修复并复审"),&p));
        assert!(!matches_targets(named("只给 Claude"),&p));
    }

    #[test]
    fn conversational_turns_receive_fresh_tokens() {
        let mut last=String::new();
        for s in ["请分析 main.rs","没问题，进行修改吧。按分工去修改审核","可以派单","开工","改完审核","继续让 Claude 做"] {
            let mut prompt=s.to_owned();
            let t=Turn::begin(&mut prompt,Path::new("."),None,"").expect(s);
            assert_ne!(last,t.nonce);
            assert_eq!(t.targets,if s.contains("Claude") { 2 } else { 0 });
            last=t.nonce.clone();
        }
    }
    #[test]
    fn negative_phrases_only_block_an_agent_object() {
        for s in ["不要让这个软件变重","别让窗口太挤","先让 Codex 审查，不要让界面变复杂","不要找借口","不用让按钮变大","先不让他改","不要交给服务端","先别找图标","别交给系统"] {
            let mut prompt=s.to_owned();
            let turn=Turn::begin(&mut prompt,Path::new("."),None,"").expect(s);
            assert!(prompt.contains(&turn.nonce));
        }
        for verb in ["不要让","先别让","不用让","先不让","不要找","先别找","不要交给","别交给"] {
            for who in ["Codex","CLAUDE","Gemini","反重力","其他 AI","另一个 AI","两个 AI","其他模型","另外两位","另两位","其他两位","另两家","他们","它们"] {
                let mut prompt=format!("{verb} {who} 改");
                assert!(Turn::begin(&mut prompt,Path::new("."),None,"").is_none(),"{prompt}");
            }
        }
    }
    #[test]
    fn everyday_delegation_is_distinct_from_examples_and_questions() {
        for text in ["请分析 main.rs","分析为什么这个文件加载失败","按推荐来，让codex再改一改","交给claude修一下","可以问问 Gemini 和 Claude 的意见","丢给gemini和claude看看","请另外两位核对","找 Codex 复核"] { assert!(requested(text),"{text}"); }
        for text in ["先别派单，让 Codex 看只是个例子","为什么我说让codex改它没动","现在和codex的派单权限是什么","先别让 Claude 改","禁止再派单","只讨论派单机制","举个例子"] { assert!(!requested(text),"{text}"); }
    }
    #[test]
    fn quoted_examples_and_incomplete_retries_never_dispatch() {
        for q in ["发起派单","重新派单","再派一次"] { assert!(requested(q)); }
        for q in ["别再派一次","不用重新派单","怎么重新派单","分析为什么发起派单失败","不要发起派单"] { assert!(!requested(q)); }
        let t=Turn::begin(&mut "让 Claude 核对".into(),Path::new("."),None,"").unwrap();
        let cmd=format!("DECKLINE_DISPATCH {} one Claude",t.nonce);
        for prefix in ["复述示例：\n","> ","~~~rust\n","    ","引用：\n"] { assert_eq!(t.reply(&format!("{prefix}{cmd}\n不要执行")),Reply::None); }
        let retry=format!("{cmd}\n旧任务\n{cmd}");
        assert_eq!(t.reply(&retry),Reply::Rejected(Failure::Invalid,None));
        assert!(matches!(t.reply(&format!("{retry}\n新任务")),Reply::Accepted(p) if p.body=="新任务"));
        assert!(matches!(t.reply(&format!("{retry}\n新任务\nDECKLINE_DISPATCH stale one Claude\n错")),Reply::Rejected(Failure::Expired,Some(_))));
        assert_eq!(Turn::parse_reply(&format!("> {cmd}\n> 引用"),2,Err(Failure::NoToken)),Reply::None);
        assert!(matches!(Turn::parse_reply(&format!("{cmd}\n继续"),2,Err(Failure::Consumed)),Reply::Rejected(Failure::Consumed,Some(_))));
        assert!(matches!(t.reply("DECKLINE_DISPATCH one Claude\n任务"),Reply::Rejected(Failure::Missing,Some(_))));
    }
    #[test]
    fn proposal_requires_exact_header_and_valid_targets() {
        let mut prompt="请另外两位看看".into();
        let turn=Turn::begin(&mut prompt,Path::new("."),None,"").unwrap();
        assert!(!prompt.contains("DECKLINE_TOKEN"));
        let parse=|s:&str|turn.reply(&format!("DECKLINE_DISPATCH {} {s}",turn.nonce));
        assert!(matches!(parse("one Codex\n核对"),Reply::Accepted(_)));
        for (head,want) in [("one Codex write",Some(false)),("one Codex read follow",Some(true)),("one Codex follow",None)] {
            let p=Proposal::parse(&format!("{head}\n改")).unwrap();
            assert_eq!((p.read_only,p.follow,p.encode().lines().next()),(want,head.ends_with("follow"),Some(head)));
        }
        assert!(matches!(parse("chain Gemini,Claude\n核对"),Reply::Accepted(p) if p.second==Some("Claude")));
        for bad in ["one missing\n核对","parallel Codex,Codex\n核对","one Claude,Codex\n核对","chain Codex\n核对","one Codex\n  ","one Codex\nx\0y"] {
            assert_eq!(parse(bad),Reply::Rejected(Failure::Invalid,None));
        }
        assert!(matches!(turn.reply("DECKLINE_DISPATCH old one Codex\n核对"),Reply::Rejected(Failure::Expired,Some(_))));
        let turn=Turn::begin(&mut "让 Claude 看方案\n〔文件 · foo〕\n找 Codex".into(),Path::new("."),None,"").unwrap();
        assert_eq!(turn.reply(&format!("DECKLINE_DISPATCH {} one Codex\n核对",turn.nonce)),Reply::Rejected(Failure::Target,None));
        assert!(matches!(turn.reply(&format!("DECKLINE_DISPATCH {} one Claude\n核对",turn.nonce)),Reply::Accepted(_)));
    }
}
