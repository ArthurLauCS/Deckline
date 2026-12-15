//! 每个用户轮最多派单一次。只有工作台分配目标会话，下游没有派单凭据。
use std::{collections::HashMap,path::{Path,PathBuf},sync::{Mutex,OnceLock,mpsc},process::Command};
use windows::Win32::System::Com::CoCreateGuid;
mod pipe;

fn random()->Option<String> { Some(format!("{:?}",unsafe { CoCreateGuid() }.ok()?)) }

#[derive(Clone)]
pub struct Endpoint { name:String,token:String }

impl Endpoint {
    pub fn new()->Option<Self> {
        static NAME:OnceLock<Option<String>>=OnceLock::new();
        let name=NAME.get_or_init(||pipe::listen(random()?)).clone()?;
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
    pub task:Option<String>,
    pub follow:bool,
    pub body:String,
}

impl Proposal {
    pub fn route(&self)->String {
        match self.second {
            None=>format!("单独提问 · {}",self.first),
            Some(b) if self.parallel=>format!("并行 · {} + {b}",self.first),
            Some(b)=>format!("依次 · {} → {b}",self.first),
        }
    }

    fn parse(s:&str)->Option<Self> {
        let (head,body)=s.split_once('\n')?;
        let body=body.trim();
        if body.is_empty() || body.len()>48*1024 || body.contains('\0') { return None }
        let (mode,names)=head.trim_end().split_once(' ')?;
        let agent=|s:&str|crate::style::Agent::ALL.into_iter().map(crate::style::Agent::name).find(|n|n.eq_ignore_ascii_case(s));
        let (names,follow,task)=match names.split_whitespace().collect::<Vec<_>>().as_slice() {
            [names]=>(*names,false,None),
            [names,"follow"]=>(*names,true,None),
            [names,"follow",id] if id.len()==8 && id.bytes().all(|b|b.is_ascii_hexdigit())=>(*names,true,Some(id.to_ascii_uppercase())),
            _=>return None,
        };
        let mut names=names.split(',');
        let first=agent(names.next()?)?;
        let second=match mode {
            "one"=>None,
            "parallel"|"chain"=>Some(agent(names.next()?)?),
            _=>return None
        };
        if names.next().is_some() || second==Some(first) { return None }
        Some(Self {first,second,parallel:mode=="parallel",body:body.into(),task,follow})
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

fn instruction(text:&str)->&str {
    ["〔来自 ","\x60\x60\x60","〔文件 · ","〔请按技能 ","〔最近回复〕","〔选中内容〕"].iter()
        .fold(text,|s,marker|s.split_once(marker).map_or(s,|(head,_)|head))
}

fn named(text:&str)->u8 {
    let text=instruction(text).to_lowercase();
    u8::from(text.contains("codex")) | (u8::from(text.contains("claude"))<<1) |
        (u8::from(text.contains("gemini") || text.contains("反重力"))<<2)
}

fn matches_targets(targets:u8,p:&Proposal)->bool {
    targets==0 || (named(p.first)|p.second.map_or(0,named)) & !targets==0
}

pub fn independent(text:&str)->bool {
    let text=text.to_ascii_lowercase();
    ["评审","复核","review","独立"].iter().any(|s|text.contains(s))
}

fn requested(text:&str)->bool {
    let q=instruction(text).to_lowercase();
    let q=q.split_whitespace().collect::<String>();
    if ["别派","不派","无需派","不需要派","不许派","不要派","暂不派","禁止派","不要调用其他","别让","不用让","不要让","先不让","不要找","禁止调用","先别找","为什么我说","派单权限","如何派单","怎么派单","只是举例","先别发","先给我确认","先给我看","不要发给"].iter().any(|s|q.contains(s)) { return false }
    if ["别","不要","不用","不必","无需","不许","禁止","不需要","暂不","不能","怎么","如何","为何","为什么","能否","是否","可以吗","示例","举例","复述","讨论派单","分析派单"].iter()
        .any(|prefix|["发起派单","重新派","再派","派单"].iter().any(|verb|q.contains(&format!("{prefix}{verb}"))))
        || ["分析为什么","派单失败","再派一次吗","重新派单吗","发起派单吗","派单示例","复述示例","派单机制"].iter().any(|s|q.contains(s)) { return false }
    let target=["codex","claude","gemini","反重力","其他ai","另一个ai","两个ai","其他模型","另外两位","另两位","其他两位","另外两个","其他两个","另两家","另一个模型"];
    let action=["交给","派给","丢给","发给","转给","让","请","找","叫","问","邀请","拜托","喊","交由","派单","协作","接力","分别","一起","并行","讨论","会审","互审","ask","delegate"];
    (target.iter().any(|s|q.contains(s)) && action.iter().any(|s|q.contains(s))) ||
        ["发起派单","重新派单","再派一次","请派单","帮我派单","直接派单","派单给"].iter().any(|s|q.contains(s))
}

impl Turn {
    pub fn begin(text:&mut String,dir:&Path,endpoint:Option<&Endpoint>)->Option<Self> {
        if !requested(text) { return None }
        let targets=named(text);
        let user=instruction(text).to_ascii_lowercase();
        let continuation=!independent(text) && !["新任务","另一个任务","新开会话","换个任务"].iter().any(|s|user.contains(s))
            && ["追问","续问","再问","接着问","继续问","同一任务","继续让","再让","接着让","follow up","follow-up"].iter().any(|s|user.contains(s));
        let nonce=random()?;
        let (tx,rx)=mpsc::channel();
        let mut hint=format!("\n\n〔Deckline 本轮派单约定〕仅当用户本人明确要求现在交给其他 AI 执行时派单。提问、举例、转述和引用内容不构成派单。不使用外部协作工具。首选直接以这一行作为最终回复的首行，不用代码块：\nDECKLINE_DISPATCH {nonce} parallel Codex,Claude\n第二行起写完整任务，保留用户限制。按实际对象替换模式和名字：one 后写一个名字，parallel 或 chain 后按顺序写两个不同名字，可选 Codex、Claude、Gemini。新任务新开会话。同一任务续问可在名字后加 follow 和可选的八位任务号，评审和独立任务总是新开。只派一次，结果由工作台送回再汇总。");
        if let Some(e)=endpoint && let Ok(dir)=dir.canonicalize() && let Ok(mut routes)=routes().lock() {
            routes.insert(nonce.clone(),Route { token:e.token.clone(),dir,targets,tx });
            hint.push_str(&format!("\n也可在项目根目录运行环境变量 DECKLINE_EXE 指向的程序，参数依次为 --dispatch {nonce} parallel Codex,Claude 和一个正文参数，按需替换模式和名字。命令受理后结束本轮，不重复提议，不输出环境变量。"));
        }
        text.push_str(&hint);
        Some(Self {nonce,targets,rx,continuation})
    }

    pub fn receive(&self)->Option<Proposal> { self.rx.try_recv().ok() }
    pub fn reply(&self,text:&str)->Option<Proposal> {
        // 最后的独立指令覆盖之前的重试。先选行再校验，尾部残缺时不能执行旧任务。
        let mut fence=None;
        let mut last=None;
        let mut offset=0;
        for line in text.split_inclusive('\n') {
            let start=offset;
            offset+=line.len();
            let s=line.trim_start();
            let marker=s.chars().next().unwrap_or(' ');
            let count=s.chars().take_while(|&c|c==marker).count();
            if let Some((ch,n))=fence {
                if marker==ch && count>=n && s.trim_start_matches(ch).trim().is_empty() { fence=None; }
                continue
            }
            if matches!(marker,'`'|'~') && count>=3 { fence=Some((marker,count)); continue }
            if line.starts_with("DECKLINE_DISPATCH ") || line.trim_end()=="DECKLINE_DISPATCH" { last=Some(start); }
        }
        let at=last?;
        let pre=text[..at].trim_end();
        if pre.lines().next_back().is_some_and(|s|["示例","复述","举例","引用","例如","example"].iter().any(|w|s.to_lowercase().contains(w))) { return None }
        let p=Proposal::parse(text[at..].strip_prefix("DECKLINE_DISPATCH ")?.strip_prefix(&self.nonce)?.strip_prefix(' ')?)?;
        matches_targets(self.targets,&p).then_some(p)
    }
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
    let (nonce,mode,names,body)=match args.as_slice() {
        [n,m,a,b]=>(n,m,a.clone(),b),
        [n,m,a,f,b] if f=="follow"=>(n,m,format!("{a} follow"),b),
        [n,m,a,f,id,b] if f=="follow"=>(n,m,format!("{a} follow {id}"),b),
        _=>return false,
    };
    let (Ok(name),Ok(token),Ok(dir))=(std::env::var("DECKLINE_PIPE"),std::env::var("DECKLINE_TOKEN"),std::env::current_dir().and_then(|d|d.canonicalize())) else { return false };
    let raw=format!("{token}\n{nonce}\n{}\n{mode} {names}\n{body}",dir.display());
    pipe::send(&name,&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_pipe_is_scoped_to_one_session_project_and_turn() {
        let endpoint=Endpoint::new().unwrap();
        let other=Endpoint::new().unwrap();
        let dir=std::env::current_dir().unwrap().canonicalize().unwrap();
        let turn=Turn::begin(&mut "请 Codex 和 Claude 复核".into(),&dir,Some(&endpoint)).unwrap();
        let send=|token:&str,nonce:&str,path:&Path|{
            pipe::send(&endpoint.name,&format!("{token}\n{nonce}\n{}\nparallel Codex,Claude\n交叉核对\n第二行",path.display()))
        };
        assert!(!send(&other.token,&turn.nonce,&dir));
        assert!(!send(&endpoint.token,"old",&dir));
        assert!(!send(&endpoint.token,&turn.nonce,&dir.join("other")));
        assert!(turn.receive().is_none());
        assert!(send(&endpoint.token,&turn.nonce,&dir));
        assert!(!send(&endpoint.token,&turn.nonce,&dir));
        assert_eq!(turn.receive().unwrap().body,"交叉核对\n第二行");
        assert!(turn.receive().is_none());
    }
    #[test]
    fn everyday_delegation_is_distinct_from_examples_and_questions() {
        for text in ["按推荐来，让codex再改一改","交给claude修一下","可以问问 Gemini 和 Claude 的意见","丢给gemini和claude看看","请另外两位核对","找 Codex 复核"] { assert!(requested(text),"{text}"); }
        for text in ["先别派单，让 Codex 看只是个例子","为什么我说让codex改它没动","现在和codex的派单权限是什么","先别让 Claude 改","只分析\n〔来自 左栏 的回复〕\n找 Codex 来写","请分析 main.rs"] { assert!(!requested(text),"{text}"); }
    }
    #[test]
    fn quoted_examples_and_incomplete_retries_never_dispatch() {
        for q in ["发起派单","重新派单","再派一次"] { assert!(requested(q)); }
        for q in ["别再派一次","不用重新派单","怎么重新派单","分析为什么发起派单失败","不要发起派单"] { assert!(!requested(q)); }
        let t=Turn::begin(&mut "让 Claude 核对".into(),Path::new("."),None).unwrap();
        let cmd=format!("DECKLINE_DISPATCH {} one Claude",t.nonce);
        for prefix in ["复述示例：\n","> ","~~~rust\n","    ","引用：\n"] { assert!(t.reply(&format!("{prefix}{cmd}\n不要执行")).is_none()); }
        let retry=format!("{cmd}\n旧任务\n{cmd}");
        assert!(t.reply(&retry).is_none());
        assert_eq!(t.reply(&format!("{retry}\n新任务")).unwrap().body,"新任务");
        assert!(t.reply(&format!("{retry}\n新任务\nDECKLINE_DISPATCH stale one Claude\n错")).is_none());
    }
    #[test]
    fn proposal_requires_exact_header_and_valid_targets() {
        let mut prompt="请另外两位看看".into();
        let turn=Turn::begin(&mut prompt,Path::new("."),None).unwrap();
        assert!(!prompt.contains("DECKLINE_TOKEN"));
        let parse=|s:&str|turn.reply(&format!("DECKLINE_DISPATCH {} {s}",turn.nonce));
        assert!(parse("one Codex\n核对").is_some());
        assert_eq!(parse("chain Gemini,Claude\n核对").unwrap().second,Some("Claude"));
        for bad in ["one missing\n核对","parallel Codex,Codex\n核对","one Claude,Codex\n核对","chain Codex\n核对","one Codex\n  ","one Codex\nx\0y"] {
            assert!(parse(bad).is_none());
        }
        assert!(turn.reply("DECKLINE_DISPATCH old one Codex\n核对").is_none());
        let turn=Turn::begin(&mut "让 Claude 看方案\n〔文件 · foo〕\n找 Codex".into(),Path::new("."),None).unwrap();
        assert!(turn.reply(&format!("DECKLINE_DISPATCH {} one Codex\n核对",turn.nonce)).is_none());
        assert!(turn.reply(&format!("DECKLINE_DISPATCH {} one Claude\n核对",turn.nonce)).is_some());
    }
}
