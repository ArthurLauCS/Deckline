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
        // 从别的会话复制过来的答复，前面有一行「〔Codex · 最近回复〕」，后面不是用户自己说的话。
        if line.trim().strip_prefix('〔').and_then(|s|s.strip_suffix('〕')).is_some_and(|s|["最近回复","选中内容","Latest reply","Selection"].iter().any(|w|s.ends_with(w))) { break }
        let head=["〔来自 ","〔文件 · ","〔请按技能 ","〔最近回复〕","〔选中内容〕","〔Reply from ","〔File · ","〔Use the skill "].iter()
            .fold(line,|s,marker|s.split_once(marker).map_or(s,|(head,_)|head));
        if !user.is_empty() { user.push('\n'); }
        user.push_str(head);
        if head.len()!=line.len() { break }
    }
    user.make_ascii_lowercase();
    user
}

/// 去掉空白，好认固定说法。「分别派」里没有「别派」。
fn flat(user:&str)->String { user.split_whitespace().collect::<String>().replace("分别","各自") }

const BREAK:&[char]=&['。','，','；','！','？','.',',',';','!','?'];

/// 去掉引号里的话。引的是界面文字、报错或例子，不是在提要求。引号里只有名字的留着，前后都断开、自成一句的也留着。
/// 去掉的地方留个记号，「不要动 `a.rs`」不会读成什么都不要动。
fn unquoted(user:&str)->String {
    const PAIRS:[(char,char);7]=[('「','」'),('『','』'),('“','”'),('‘','’'),('"','"'),('`','`'),('\'','\'')];
    let letter=|c:Option<char>|c.is_some_and(char::is_alphanumeric);
    let mut out=String::new();
    let (mut copied,mut at)=(0,0);
    while let Some((i,(open,close)))=user[at..].char_indices().find_map(|(i,c)|PAIRS.into_iter().find(|p|p.0==c).map(|p|(at+i,p))) {
        let start=i+open.len_utf8();
        at=start;
        // 「don't」「Codex's」里的撇号挨着字母，不是引号。
        if open=='\'' && letter(user[..i].chars().next_back()) { continue }
        // 两头一样的引号只在同一行里配对。分得清两头的可以跨行，中间又开了一个的，前一个是没关上的。
        let rest=&user[start..];
        let rest=&rest[..rest.find(if open==close { '\n' } else { open }).unwrap_or(rest.len())];
        let Some(end)=rest.match_indices(close).map(|m|m.0).find(|n|!matches!(close,'\''|'’') || !letter(rest[n+close.len_utf8()..].chars().next())) else { continue };
        at=start+end+close.len_utf8();
        let alone=user[..i].trim_end().chars().next_back().is_none_or(|c|BREAK.contains(&c)) && user[at..].trim_start().chars().next().is_none_or(|c|BREAK.contains(&c)) && !worded(&user[..i]);
        out.push_str(&user[copied..i]);
        out.push_str(if alone || names_only(&rest[..end]) { &rest[..end] } else { "◇" });
        copied=at;
    }
    out.push_str(&user[copied..]);
    if out.chars().any(char::is_alphanumeric) { out } else { user.into() }
}

/// 这一句在说界面上的字、要翻译的词，后面引号里的都是材料。
fn worded(before:&str)->bool {
    let said=tail(before).rsplit(['。','！','？','!','?','\n']).next().unwrap_or("");
    ["翻译","文案","按钮","标签","字样","措辞","文字","提示","标题","label","button","translate","wording","caption","title","string"].iter().any(|s|said.contains(s))
}

fn names_only(text:&str)->bool {
    let mut rest=text.trim();
    let mut any=false;
    while let Some((_,after))=person(rest) {
        any=true;
        let after=after.trim_start_matches(|c:char|c=='#' || c==' ' || c.is_ascii_digit());
        rest=JOIN.iter().find_map(|s|after.strip_prefix(s)).unwrap_or(after).trim_start();
    }
    any && rest.is_empty()
}

pub fn agent_bit(name:&str)->u8 {
    if name.eq_ignore_ascii_case("Codex") { 1 }
    else if name.eq_ignore_ascii_case("Claude") { 2 }
    else if name.eq_ignore_ascii_case("Gemini") || name=="反重力" { 4 }
    else { 0 }
}

const NAMES:[&str;4]=["codex","claude","gemini","反重力"];
/// 把几个名字连在一起的词。
const JOIN:[&str;13]=["和","与","及","或者","或","、",", and ",",","，","+","&","and ","or "];

/// 开头是哪一位的名字，后面还剩什么。「codexbot」这类更长的词不算。
fn person(text:&str)->Option<(&'static str,&str)> {
    let name=NAMES.into_iter().find(|s|text.starts_with(s))?;
    let rest=&text[name.len()..];
    (!rest.starts_with(|c:char|c.is_ascii_alphanumeric() || c=='_')).then(||(name,rest.trim_start()))
}

/// 英文词要整个对上，「outlet codex」里的 let 不算。
fn whole(text:&str,at:usize,word:&str)->bool { !word.starts_with(|c:char|c.is_ascii_alphabetic()) || !text[..at].ends_with(|c:char|c.is_ascii_alphanumeric()) }

/// 叫人做事的词。
const CALL:&[&str]=&["让","交给","派给","派单给","找","请","丢给","发给","转给","问","叫","交由","单独给",
    "ask","let","have","get","tell","hand it to","hand this to","hand that to","give it to","give this to","send it to","send this to","assign it to","assign this to","delegate to","dispatch to"];

/// 只看最后一小段，整篇没有标点的长文也不用每次从头找。不切在字中间。
fn tail(text:&str)->&str { &text[(text.len().saturating_sub(240)..).find(|&i|text.is_char_boundary(i)).unwrap()..] }
/// 只看最前一小段。
fn head(text:&str)->&str { &text[..(0..=text.len().min(240)).rfind(|&i|text.is_char_boundary(i)).unwrap()] }

/// 最后一句里的英文，隔了标点就是另一句。
fn clause_en(text:&str)->&str { text.rsplit(|c:char|!c.is_ascii_alphabetic() && !matches!(c,'\''|'’'|' ')).next().unwrap_or("") }

/// 到这里为止的最后一句。「a.rs」里的点不断句。
fn sentence(text:&str)->&str {
    let at=text.char_indices().rfind(|&(i,c)|c=='\n' || BREAK.contains(&c) && (!matches!(c,'.'|','|';') || text[i+1..].starts_with(char::is_whitespace)));
    text[at.map_or(0,|(i,c)|i+c.len_utf8())..].trim_start()
}

/// 叫人做事的词前面在说「不」的，返回「不」从哪开始。「别把任务派给」中间隔着要派的东西，看「把」前面说没说。
fn refused(before:&str)->Option<usize> {
    let text=tail(before);
    let held=||{
        let at=text.rfind(['把','将'])?;
        let what=&text[at..];
        // 「a.rs」里的点不断句。
        let broken=what.char_indices().any(|(i,c)|c=='\n' || BREAK.contains(&c) && (c!='.' || !what[i+1..].starts_with(|c:char|c.is_ascii_alphanumeric())));
        if broken { None } else { denied(&text[..at]) }
    };
    denied(text).or_else(held).map(|i|before.len()-text.len()+i)
}

/// 紧挨着的说没说「不」。「分别让」「要不让」「能不能让」「why not ask」都不是。
fn denied(before:&str)->Option<usize> {
    // 夹在中间、不改变意思的词。「只」和 only 不在内，「不要只让 Codex 看」是还要别人看。
    const SOFT:&[&str]=&["先","再","又","去","来","转","直接","马上","立刻","现在","急着","随便","擅自","自己","主动","继续"];
    const SOFT_EN:&[&str]=&["ever","even","also","again","please","now","directly","actually","really","to","need","want","have","bother","try","go","and"];
    let mut text=before.trim_end();
    while let Some(head)=SOFT.iter().find_map(|s|text.strip_suffix(s)) { text=head.trim_end(); }
    for word in ["不需要","不可以","不应该","不要","不用","不必","不需","无需","不许","不准","不能","不想","不该","禁止","勿","别","不"] {
        let Some(head)=text.strip_suffix(word) else { continue };
        let last=head.chars().next_back();
        return match word {
            "别"=>last.is_none_or(|c|!"分特个级区类各性".contains(c)),
            "不"=>last.is_none_or(|c|!"要何用".contains(c)),
            // 「要不要」「能不能」是在问。
            _=>last.is_none_or(|c|word.chars().nth(1)!=Some(c)),
        }.then_some(head.len())
    }
    let mut words=clause_en(text).rsplit(' ').filter(|w|!w.is_empty()).skip_while(|w|SOFT_EN.contains(w));
    let no=words.next().filter(|w|matches!(*w,"don't"|"don’t"|"dont"|"not"|"never"|"shouldn't"|"shouldn’t"))?;
    if matches!(words.next(),Some("why"|"did"|"have"|"has"|"had"|"if"|"is"|"are"|"was"|"were"|"it's"|"it’s"|"that's"|"that’s")) { return None }
    text.rfind(no)
}

/// 名字前面就在说不要它，返回从哪说起：「不要用 Codex」「任务别给 Codex」「替 Codex 复核」「without Codex」「don't give this task to Codex」。
fn unwanted(before:&str,after:&str)->Option<usize> {
    const WITH:&[&str]=&["使用","调用","启用","动用","麻烦","选择","用","给","选","靠","带"];
    const GIVE:&[&str]=&["give ","hand ","send ","pass ","assign ","delegate ","dispatch ","route ","show "];
    let part=tail(before);
    let text=part.trim_end();
    let clause=clause_en(text);
    let last=clause.rsplit(' ').next().unwrap_or("");
    let head=&text[..text.len()-last.len()];
    // 「The app crashes without Codex」说的是现象，「This time, fix it without Codex」不是。
    let telling=||{
        let mut words=sentence(text);
        while let Some(rest)=["this time ","this round ","this turn ","and ","but ","so ","then "].iter().find_map(|s|words.strip_prefix(s)) { words=rest.trim_start(); }
        matches!(words.split(|c:char|!c.is_ascii_alphabetic()).next(),Some("the"|"it"|"this"|"that"|"there"|"while"|"my"|"our"|"a"|"an"|"what"|"does"|"is"|"are"|"after"|"before"|"once"|"running"|"starting"|"opening"))
            || words.split(' ').any(|w|matches!(w,"why"|"how"|"when"|"whenever"|"if"|"whether"))
    };
    let at=if let Some(head)=["跳过","避开","绕开","排除","代替","替换","取代","顶替","接替","替"].iter().find_map(|s|text.strip_suffix(s)) { Some(head.len()) }
        else { match last {
            "without"|"no" if telling()=>None,
            "without"|"no"|"skip"|"skipping"|"excluding"|"except"=>Some(head.len()),
            "leave"|"keep"=>after.starts_with("out").then_some(head.len()),
            "of"|"than"|"for"=>["instead of","rather than","no need for"].iter().find_map(|s|text.strip_suffix(s)).map(str::len),
            "use"|"using"|"involve"|"include"|"pick"|"choose"|"call"=>refused(head),
            "to"=>GIVE.iter().filter_map(|w|clause.rfind(w)).max().filter(|&i|i==0 || clause[..i].ends_with(' ')).and_then(|i|refused(&text[..text.len()-clause.len()+i])),
            // 「要不用 Codex 查」是在提议，「不」和「用」不能连着看。
            _=>refused(WITH.iter().find_map(|s|text.strip_suffix(s)).unwrap_or(text)),
        } };
    at.filter(|_|stands(after)).map(|i|before.len()-part.len()+i)
}

/// 名字后面断开，或接着说来不来、干什么、什么时候。「不要用 Codex 图标」说的是图标，不是这位队友。
fn stands(after:&str)->bool {
    const NEXT:&[&str]=&["了","来","去","做","改","写","修","查","看","审","干","跑","帮","弄","搞","动","碰","测","试","画","补","管","复核","检查","核对","核实","处理","参与","参加","插手","分析","调查","研究","讨论","实现","负责","再","和","跟","与","或","及","也不","这","那","现在","先","吧","啊","哈","呢"];
    const NEXT_EN:&[&str]=&["out","for","to","this","here","on","in","at","again","anymore","now","yet","and","or","please","today","either","but","as","then","just","only","because","if","until","unless","while","when","since","with"];
    let word=after.split(|c:char|!c.is_ascii_alphabetic()).next().unwrap_or("");
    after.is_empty() || after.starts_with(|c:char|!c.is_alphanumeric() && !matches!(c,'\''|'’'|'_'|'-'|'.')) || after.starts_with('.') && !after[1..].starts_with(|c:char|c.is_ascii_alphanumeric())
        || NEXT.iter().any(|s|after.starts_with(s)) || NEXT_EN.contains(&word)
}

/// 名字后面说了它不参加：「Codex 别参与」「Codex 就不用了」。「让 Codex 别管样式」不是。
fn sits_out(mut after:&str)->bool {
    while let Some((_,rest))=JOIN.iter().find_map(|s|after.strip_prefix(s)).and_then(|s|person(s.trim_start())) { after=rest; }
    while let Some(rest)=["这次","这轮","这回","这一次","这一轮","本次","本轮","今天","现在","暂时","那边","就","先","也","都","全"].iter().find_map(|s|after.strip_prefix(s)) { after=rest.trim_start(); }
    ["不用了","不要了","算了","歇着","歇会","休息","不用来","不要来","别来","不参与","不要参与","别参与","不用参与","不参加","不要参加","别参加","不用参加","不要插手","别插手","不要管","别管","不用管","不需要","不用","不要"].iter()
        .find_map(|s|after.strip_prefix(s)).is_some_and(|rest|rest.is_empty() || rest.starts_with(|c:char|!c.is_alphanumeric()) || rest.starts_with(['了','这']))
}

/// 怎么说的「不」。
#[derive(Clone,Copy,PartialEq)]
enum No {
    /// 「别让 Codex 查了」：不让它做。
    Stop,
    /// 「别让 Codex 改」：叫过它的就是只看不改，没叫过的就是不用它。
    Edit,
    /// 「别让 Codex 动后端」「底栏别让 Codex 碰」：说的是哪一处，它照样能做别的。
    Scope,
    /// 「Codex 别参与」。
    Out,
    /// 「不要用 Codex」「without Codex」。
    Aside,
    /// 「Codex 额度不多，别派给它」：没叫过那一位才算。
    It,
}

/// 叫了一次人：从哪说到哪，叫的是哪几位，说「不」的是怎么说的。
struct Call { from:usize,to:usize,who:u8,no:Option<No> }

/// 名字前后都没有要紧的话才是不用它，说到某一处的只是划了范围。
fn what_not(before:&str,after:&str)->No {
    const MORE:&[&str]=&["查","看","做","干","弄","搞","审","来","去","复核","检查","核对","参与","参加","插手","掺和","处理","管","这个","这件事","这次","这轮","再","也","都","了","吧","啊","呢","哈"];
    const EDIT:&[&str]=&["改代码","动代码","动手","改","动","碰","写","修"];
    const MORE_EN:&[&str]=&["to","do","it","this","that","about","on","with","anymore","again","now","yet","please","for","me","time","here","either","help"];
    const EDIT_EN:&[&str]=&["change","edit","modify","touch","fix","write","anything","any","the","code","files"];
    let end=|c:char|c=='\n' || BREAK.contains(&c);
    let lead=tail(before).rsplit(end).next().unwrap_or("").split_whitespace().collect::<String>();
    if !back(plain(&lead),&["算了","还是","那","哦","嗯","不对","等等","actually","wait","ok","sorry","no","do","you","we"]).is_empty() { return No::Scope }
    let said=head(after).split(end).next().unwrap_or("").trim();
    if said.is_ascii() {
        if !said.split_whitespace().all(|w|MORE_EN.contains(&w) || EDIT_EN.contains(&w)) { return No::Scope }
        return if said.split_whitespace().any(|w|EDIT_EN.contains(&w)) { No::Edit } else { No::Stop }
    }
    let mut rest=said;
    while let Some(s)=EDIT.iter().chain(MORE).find_map(|w|rest.strip_prefix(w)) { rest=s.trim_start(); }
    // 「别让 Codex 改了」是不让它接着做。
    if !rest.is_empty() { No::Scope } else if EDIT.iter().any(|w|said.contains(w)) && !said.contains('了') { No::Edit } else { No::Stop }
}

/// 跟在这些词后面的几位。没有这些词、直接说「不要 Codex」「Codex 别参与」的，也算说了不要它。
fn calls(text:&str,verbs:&[&str])->Vec<Call> {
    let after=verbs.iter().flat_map(|verb|text.match_indices(verb).filter(|m|whole(text,m.0,verb)).map(|(at,_)|(at,at+verb.len(),refused(&text[..at]).map(|i|(i,No::Stop)))));
    let direct=NAMES.iter().flat_map(|name|text.match_indices(name).filter(|m|whole(text,m.0,name))).filter_map(|(at,_)|{
        let after=person(&text[at..])?.1;
        Some((at,at,Some(if sits_out(after) { (at,No::Out) } else { (unwanted(&text[..at],after)?,No::Aside) })))
    });
    // 「Codex 额度不多，别派给它」说的是刚提到的那位。
    let it=['它','他','她'].into_iter().flat_map(|c|text.match_indices(c)).filter_map(|(at,s)|{
        let before=text[..at].trim_end();
        let from=["派给","交给","用","找","叫","给"].iter().find_map(|w|refused(before.strip_suffix(w)?))?;
        let who=NAMES.iter().filter_map(|n|Some((tail(&text[..from]).rfind(n)?,agent_bit(n)))).max()?.1;
        (what_not("",&text[at+s.len()..])!=No::Scope).then_some(Call { from,to:at+s.len(),who,no:Some(No::It) })
    });
    after.chain(direct).map(|(at,start,no)|{
        let mut call=Call { from:no.map_or(at,|n|n.0),to:start,who:0,no:no.map(|n|n.1) };
        let mut rest=text[start..].trim_start();
        while let Some((name,after))=person(rest) {
            if ["查出的","刚才说的","报告里","提供的","提到的","写的","发现的","'s","’s"].iter().any(|s|after.starts_with(s)) { break }
            call.who|=agent_bit(name);
            call.to=text.len()-after.len();
            let Some(next)=JOIN.iter().find_map(|s|after.strip_prefix(s)).map(str::trim_start) else { break };
            // 「别让 Codex，Gemini 来查」逗号后面是另一句，「don't ask Codex, Gemini or Claude」才是一串名字。
            if call.no.is_some() && after.starts_with([',','，']) && person(next).is_some_and(|(_,s)|!s.is_empty() && !s.starts_with(['。','.','！','!','\n']) && !JOIN.iter().any(|j|s.starts_with(j))) { break }
            rest=next;
        }
        if call.no==Some(No::Stop) { call.no=Some(what_not(&text[..call.from],&text[call.to..])); }
        call
    }).chain(it).collect()
}

fn people(calls:&[Call])->u8 { calls.iter().filter(|c|c.no.is_none()).fold(0,|v,c|v|c.who) }
fn assigned(text:&str,verbs:&[&str])->u8 { people(&calls(text,verbs)) }

/// 说了不要、后来也没改口的，各是哪几位。先说不要、后来又叫了的，还是要。先叫了、后来又说不要的，听后面的。
/// 「让 Codex 查为什么不装 Codex 会报错」是同一句话里的事，不算改口。
fn turned_down<'a>(text:&str,calls:&'a [Call])->Vec<(&'a Call,No,u8)> {
    let doing=doers(text);
    // 每一位最后一次是在哪里叫的，之后从哪里起另说了一句。
    let asked=[1,2,4].map(|w|(w,calls.iter().filter(|c|c.no.is_none() && c.who & w!=0).map(|c|c.to).max().map(|to|
        (to,["。","！","？","!","?","\n",". ","算了","不对","哦不","actually"].iter().filter_map(|s|text[to..].find(s)).min().map_or(usize::MAX,|i|to+i)))));
    calls.iter().filter_map(|c|{
        let no=c.no?;
        let who=asked.iter().filter(|(w,last)|c.who & w!=0 && match *last {
            None=>!matches!(no,No::Edit|No::Scope) || doing & w==0,
            Some((to,turn))=>match no { No::Stop | No::Out=>to<=c.from,No::Aside=>turn<c.from,No::Edit | No::Scope | No::It=>false },
        }).map(|a|a.0).sum();
        (who!=0).then_some((c,no,who))
    }).collect()
}

/// 明确说了不要找的几位。
fn barred(text:&str)->u8 { turned_down(text,&calls(text,CALL)).iter().fold(0,|v,c|v|c.2) }

/// 没跟在「让」后面、但说了要干活的人：「Codex 来写，写完让 Gemini 复核」「让 Codex 写，Gemini 复核」。
/// 「Gemini 写的」「Gemini 查过」说的是做过的事，「不要 Gemini」说的是不参加，都不算。
fn doers(text:&str)->u8 {
    const LEAD:&[&str]=&["那边","这边","来","去","先","再","就","也","都","则","以","用","只读","方式","权限","只","可以","负责","接着","然后","最后","同时","继续","帮忙","帮","顺便","分头","各自","独立","单独","重新","一起","主要","专门"];
    const WORK:&[&str]=&["写","改","做","修","查","审","测","看","跑","画","补","盯","出","实现","开发","复核","核对","核实","检查","测试","评审","验证","验收","调研","调查","分析","整理","汇总","设计","翻译","重构","优化","处理","收尾","挑错","把关","兜底","对比","排查","研究","讨论","反驳"];
    const DONE:&[&str]=&["的","了","过","出的","到","错","坏","漏","掉","丢","成","崩","不到","不出","不了","不懂","不见","不清","不完","不动"];
    const BEFORE:&[&str]=&["由","用","给","归","喊","拉","换","轮到","加上","再加","留给","要","@"];
    const NOT:&[&str]=&["不要","不用","不让","不给","不找","不必","不需要","无需","别","别让","别给","别找","别叫","别用","禁止","除","除了","没有"];
    const FILLER:&[&str]=&["to","should","then","also","can","will","each","both","please","just","only"];
    const VERBS:&[&str]=&["write","review","check","verify","test","fix","build","implement","investigate","look","read","find","compare","draft","propose","design","do","run","audit","research","handle","take","debug","refactor","explore","summarize","argue","try","make","code","trace","inspect","analyze"];
    // 「不要交给 Codex 改」「别让 Codex 和 Gemini 去改」「do not let Gemini edit this」里的几位都没被叫。
    let off=calls(text,CALL).into_iter().filter(|c|c.no.is_some()).map(|c|c.from..c.to).collect::<Vec<_>>();
    let mut targets=0;
    for name in NAMES {
        for (at,_) in text.match_indices(name).filter(|m|whole(text,m.0,name)) {
            let Some((_,mut rest))=person(&text[at..]) else { continue };
            let before=text[..at].trim_end();
            let last=before.rsplit(|c:char|!c.is_ascii_alphabetic() && c!='\'').next().unwrap_or("");
            if off.iter().any(|c|c.contains(&at)) || NOT.iter().any(|s|before.ends_with(s)) || matches!(last,"without"|"not"|"except"|"no"|"never"|"don't") { continue }
            let given=!rest.starts_with(['的','\'','’']) && (BEFORE.iter().any(|s|before.ends_with(s)) || matches!(last,"use"|"with"));
            // 「Codex 和 Gemini 分头查」里的前一位，看后一位后面写的是干什么。
            while let Some((_,after))=JOIN.iter().find_map(|s|rest.strip_prefix(s)).and_then(|s|person(s.trim_start())) { rest=after; }
            let mut told=false;
            while let Some((word,after))=LEAD.iter().find_map(|s|Some((*s,rest.strip_prefix(s)?.trim_start()))) { told|=matches!(word,"来"|"负责") && !after.starts_with('的'); rest=after; }
            let work=WORK.iter().filter(|s|rest.starts_with(**s)).max_by_key(|s|s.len()).is_some_and(|s|!DONE.iter().any(|d|rest[s.len()..].starts_with(d)));
            let verb=rest.split(' ').map(|s|s.trim_end_matches(|c:char|!c.is_ascii_alphabetic())).find(|s|!FILLER.contains(s))
                .is_some_and(|w|w=="verifies" || VERBS.iter().any(|v|w.strip_prefix(v).is_some_and(|s|matches!(s,""|"s"|"es"))));
            if given || told || work || verb { targets|=agent_bit(name); }
        }
    }
    targets
}

// 明确限定对象时，先前提到的其他人和“这两家”之类的泛称不扩大范围。
fn limited(text:&str)->Option<u8> {
    let mask=assigned(text,&["只给","仅给","只让","仅让","只交给","只派给","仅交给","仅派给","只派单给","仅派单给","改为交给","改成交给",
        "only ask","only let","only have","only use","ask only","let only","have only","use only","only to"]);
    // 「只用 Gemini 查」算，「只用 Codex 的方案」不算。
    let mask=calls(text,&["只用","仅用"]).iter().filter(|c|c.no.is_none() && stands(text[c.to..].trim_start())).fold(mask,|v,c|v|c.who);
    (mask!=0).then_some(mask)
}

pub fn named(text:&str)->u8 {
    let text=unquoted(&instruction(text));
    if let Some(mask)=limited(&text) { return mask }
    let mut targets=0;
    for sentence in text.split(['。','！','？','!','?','\n']) {
        let compact=sentence.split_whitespace().collect::<String>();
        if ["按分工","并复审","交叉复核","另外两位","其他ai","其它ai","两家","othertwo","otherai","bothteammates","myteammates","theteammates"].iter().any(|w|compact.contains(w)) { continue }
        targets|=assigned(sentence,CALL);
    }
    // 点了人才有限制。同一句里还说了要干活的另一位也算点了名，不然一起派出去会被退回。说了不要的那位不算。
    if targets==0 { 0 } else { (targets | doers(&text)) & !barred(&text) }
}

/// 这一轮能派给哪几位，零表示没有限制。没点名、只说了不要谁的，是除它以外的几位。
pub fn allowed(text:&str)->u8 {
    let mask=named(text);
    if mask!=0 { return mask }
    let no=barred(&unquoted(&instruction(text)));
    if no==0 { 0 } else { 7 & !no }
}

pub(crate) fn matches_targets(targets:u8,p:&Proposal)->bool {
    targets==0 || (agent_bit(p.first)|p.second.map_or(0,agent_bit)) & !targets==0
}

/// 「只读」在说功能或现象，例如「只读模式下改不了」「变成只读」「只读的命令可以跑」，不是在提要求。
fn topic(before:&str,after:&str)->bool {
    if let Some(what)=after.strip_prefix('的') { return !["调查","核对","核查","检查","复核","审查","分析","任务","方式"].iter().any(|s|what.starts_with(s)) }
    if ["变成","成了","被","不是","当成","误判为","显示","显示为","还是","修复","优化"].iter().any(|s|before.ends_with(s)) { return true }
    // 「把设置页改成只读」「make this field read-only」是要做成这样，「把权限设成只读」才是要求。
    let what=before.rsplit_once(['把','将']).map(|v|v.1).filter(|s|["改成","改为","做成","设成","设为","变为"].iter().any(|w|s.ends_with(w)))
        .or_else(||before.rsplit_once("make").map(|v|v.1).filter(|s|!s.is_empty() && !s.starts_with("sure") && !matches!(*s,"it"|"this"|"that"|"them")));
    if what.is_some_and(|s|!NAMES.iter().chain(&["权限","模式","会话","队友","他们","它们","你们","任务","它","access","session","mode","chat"]).any(|w|s.contains(w))) { return true }
    let Some(rest)=["模式","权限","会话","状态","档","沙箱","限制","属性","字段","开关","选项","按钮","标记","标签","参数","视图","预览","提示","图标","副本","接口","变量","时","下","mode","permission","session","access","file","disk","memory","view","flag","field","bug","issue","problem","error","option","setting","checkbox","property","attribute"].iter().find_map(|s|after.strip_prefix(s)) else { return false };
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

/// 前面没有划范围。「不要修改其他文件」「除了 a.rs 都别改」划了。
fn unscoped(before:&str)->bool {
    // 「其他人」说的是谁，「其他文件」说的才是哪些文件。
    let others=["其他","其它"].iter().any(|s|before.match_indices(s).any(|(i,_)|!["人","ai","两位","两家","队友","成员","会话"].iter().any(|w|before[i+s.len()..].starts_with(w))));
    !others && (spared(before)!=0 || besides(before).is_none() && !["以外","之外"].iter().any(|s|before.contains(s)))
}

/// 说到这里就完了，或者接着说另一件事、说到什么时候为止、说的是整个项目。后面又划了范围的不算。
fn closes(tail:&str)->bool {
    // 括号里是补充，除非它在划范围。
    if let Some(note)=tail.strip_prefix(['(','（']) { return !["除","以外","之外","外的"].iter().any(|s|note.contains(s)) }
    // 「不改代码也能换肤」说的是功能。
    if ["也能","也可以","也会","也行"].iter().any(|s|tail.starts_with(s)) { return false }
    let place=tail.strip_prefix("in").and_then(|s|["this","the","my","our"].iter().find_map(|w|s.strip_prefix(w))).is_some_and(|s|["repo","project","codebase","workspace","worktree","branch","folder","directory"].iter().any(|w|s.starts_with(w)));
    place || tail.is_empty() || ["了","就行","就好","就可以","即可","啦","呢","哟","喔","嘛","也","和","或","及","并","只","先","吧","啊","哈","哦","等我","直到","、",",",".","?","？",")","）",
        "and","or","just","yet","please","now","today","here","until","till","unlessi","beforei","while","atall","atthis","atthemoment","rightnow","thistime","whatsoever","fornow","forthis","forthetime","forthemoment","fortoday"].iter().any(|s|tail.starts_with(s))
}

/// 写明了改的是全部文件，返回后面剩下的话。「代码风格」会剩下「风格」。
fn files(after:&str)->impl Iterator<Item=&str> {
    let mut rest=after;
    while let Some(s)=["任何","所有","全部","一切","一个","一行","我的","我们的","项目里的","仓库里的","项目里","仓库里"].iter().find_map(|s|rest.strip_prefix(s)) { rest=s; }
    ["文件","代码","源码","源文件","源代码","项目","仓库","内容","东西","files","thefiles","myfiles","anyfile","anyfiles","anyofthefiles","anyofmyfiles","asinglefile","asingleline","code","anycode","thecode","mycode","anyofthecode","sourcecode","anysourcecode","anysourcefiles","thesourcecode","thecodebase",
        "theproject","therepo","myproject","myrepo","thisproject","thisrepo","anything","source","thesource","sourcefiles","thesourcefiles","工程","工作区","工作树"].iter().filter_map(move |s|rest.strip_prefix(s))
}

/// 禁止改动的是全部文件，不是「不要修改其他文件」这类只划范围的话。
fn everything(before:&str,after:&str)->bool { unscoped(before) && (closes(after) || files(after).any(closes)) }

/// 去掉末尾这些词。
fn back<'a>(mut s:&'a str,words:&[&str])->&'a str { while let Some(rest)=words.iter().find_map(|w|s.strip_suffix(w)) { s=rest; } s }

/// 前面只说了是谁、什么时候，没说是哪一处。
fn plain(before:&str)->&str {
    const SKIP:&[&str]=&["请","先","暂时","现在","目前","这次","本次","这轮","本轮","全程","也","都","就","但是","但","千万","绝对","一定","记得","麻烦","你们","你","他们","它们","大家","两位","两家","谁","其他人","任何人","所有人","那边","这边",
        "什么","啥","一个字","一行","一处","一点","和","跟","让","叫","给","claude","codex","gemini","反重力","please","but","and","just"];
    back(before.trim_end_matches(|c:char|c=='#' || c.is_ascii_digit()),SKIP)
}

/// 没说改什么的，前面也不能是某一处。「先别改」「代码先别动」「看完不要改」说的是全部，「标题栏别改」不是。
fn general(before:&str)->bool {
    let rest=plain(before);
    rest.is_empty() || spared(before)!=0 || files(rest).any(str::is_empty)
        || { let rest=back(rest,&["完","到","了","一下","下","清楚","原因","问题","方案","就行","就好","即可","的时候","时"]); ["查","看","审","核","分析","讨论","了解","研究","定位","发现","有"].iter().any(|s|rest.ends_with(s)) && !rest.ends_with("没有") }
}

/// 开头是文件名、路径，或者「这个文件」。引号里的文件名换成了记号。
fn file_first(text:&str)->bool {
    let name=&text[..text.find(|c:char|!c.is_ascii() || c.is_ascii_punctuation() && !matches!(c,'.'|'/'|'\\'|'_'|'-'|':'|'*')).unwrap_or(text.len())];
    text.starts_with('◇') || name.trim_end_matches('.').contains(['.','/','\\']) || ["这个文件","这几个文件","这些文件","这一个文件"].iter().any(|s|text.starts_with(s))
}

/// 说到最后是只看：「只看」「仅分析原因」「只出方案」，返回从哪说起。「我只看」说的是用户自己，「不要只看代码」是还要做别的。
/// `idle` 是没安排谁动手，「只看 a.rs」就是只看，不是只改那一个文件。
fn only_look(text:&str,idle:bool)->Option<usize> {
    let (at,c)=text.char_indices().rev().find(|c|matches!(c.1,'只'|'仅'|'光'))?;
    let mut rest=&text[at+c.len_utf8()..];
    while let Some(s)=["是","需要","需","要","负责","管","给我","帮我","帮忙","做","去","来","出","给","提","说"].iter().find_map(|s|rest.strip_prefix(s)) { rest=s; }
    let mut rest=["检查","核对","核查","复核","审查","审阅","评审","分析","调查","调研","研究","讨论","定位","了解","诊断","排查","报告","汇报","查看","看","查","审","方案","思路","建议","意见","原因","结论"].iter().find_map(|s|rest.strip_prefix(s))?;
    while let Some(s)=["一下","一遍","一眼","下","看","查","了","原因","问题","情况","代码","方案","思路","就好","就行","即可"].iter().find_map(|s|rest.strip_prefix(s)) { rest=s; }
    ((rest.is_empty() || idle && file_first(rest)) && !text[..at].ends_with(['我','你']) && denied(&text[..at]).is_none()).then_some(at)
}

/// 「做任何修改」「对代码进行改动」：改的是什么，没说就是空的，和后面剩下的话。
fn making(rest:&str)->Option<(&str,&str)> {
    fn made(s:&str)->Option<&str> {
        let mut s=["做出","做","作出","作","进行","产生"].iter().find_map(|w|s.strip_prefix(w))?;
        while let Some(rest)=["任何","任意","一点","什么","代码","文件"].iter().find_map(|w|s.strip_prefix(w)) { s=rest; }
        ["修改","改动","更改","变更","变动","编辑"].iter().find_map(|w|s.strip_prefix(w))
    }
    if let Some(after)=made(rest) { return Some(("",after)) }
    let what=["对","给"].iter().find_map(|w|rest.strip_prefix(w))?;
    what.char_indices().find_map(|(i,_)|made(&what[i..]).map(|after|(&what[..i],after)))
}

/// 这一句不让改文件，返回「不」从哪开始。「标题栏别改」「不要改回去」只说一处，「保存后不写文件」「the colors don't change」说的是现象，都不算。
/// `earlier` 是前一句，「只看，不改」要连起来看。`idle` 是没安排谁动手，「看看 a.rs，别改它」说的就是只看。
fn forbids(clause:&str,earlier:&str,idle:bool)->Option<usize> {
    const THIS:&[&str]=&["它们","它","这个文件","这些文件","这个","这些","这里","这段代码","这段","it","them","thisfile","thesefiles","this","that","these","those"];
    const NO:&[&str]=&["不要","别","不得","禁止","不许","不准","不能","不可以","不允许","请勿","切勿","先不","暂不","暂时不","不"];
    const EDIT:&[&str]=&["修改","改动","更改","写入","编辑","动手","改","动","碰","写"];
    const FIX:&[&str]=&["修复","修","实现"];
    const NO_EN:&[&str]=&["donot","dont","shouldnot","shouldnt","mustnot","mustnt","maynot","butnot","never","without"];
    const EDIT_EN:&[&str]=&["modifying","modify","editing","edit","touching","touch","altering","alter","coding","code"];
    const MAKE_EN:&[&str]=&["makechanges","makeanychanges","makeachange","makeanychange","makecodechanges","makeanycodechanges","makefilechanges","makeanyfilechanges","makeedits","makeanyedits","makeanymodifications","makingchanges","makinganychanges","makinganyedits"];
    // 夹在中间、不改变意思的词。
    let soft=|mut s|{ while let Some(rest)=["先","再","去","直接","马上","现在","急着","动手","自己","让它们","让他们","让它","ever","even","actually","really","please","start","begin"].iter().find_map(|w|str::strip_prefix(s,w)).filter(|s|!s.is_empty()) { s=rest; } s };
    // 「不要新建或修改文件」「don't commit or change anything」，前半截说的是别的事。
    let also=|mut s|{
        const OTHER:&[&str]=&["新建","新增","创建","添加","删除","移动","重命名","运行","执行","提交","commit","push","add","create","delete","remove","run","move","rename","install"];
        while let Some(rest)=OTHER.iter().find_map(|w|str::strip_prefix(s,w)).map(|s|["命令","文件","代码","files","code","commands"].iter().find_map(|w|s.strip_prefix(w)).unwrap_or(s)).and_then(|s|["或者","或","和","以及","、","or","and"].iter().find_map(|w|s.strip_prefix(w))) { s=rest; }
        s
    };
    let pick=|s:&str,words:&[&'static str]|words.iter().find_map(|w|Some((*w,s.len()-s.strip_prefix(w)?.len())));
    let this=|s:&str|idle && THIS.iter().filter_map(|w|s.strip_prefix(w)).any(closes);
    clause.char_indices().map(|(at,_)|at).find(|&at|{
        let (before,here)=clause.split_at(at);
        if let Some((no,n))=pick(here,NO) {
            let rest=also(soft(&here[n..]));
            if let Some((what,after))=making(rest) { return unscoped(before) && closes(after) && if what.is_empty() { general(before) } else { files(what).any(str::is_empty) } }
            // 「先别修」「先别实现」。「别修了，重写一遍」是换个做法。
            if let Some((_,n))=pick(rest,FIX).filter(|_|no!="不" && !rest.starts_with("修改")) { return unscoped(before) && !rest[n..].starts_with('了') && closes(&rest[n..]) && general(before) }
            let Some((verb,n))=pick(rest,EDIT) else { return false };
            let after=&rest[n..];
            let named=files(after).any(closes) || !matches!(no,"不"|"不能"|"不可以") && this(after);
            // 「别改了，重写一遍」是换个做法。
            let bare=closes(after) && general(before) && (idle || !after.starts_with('了'));
            return unscoped(before) && match no {
                "别" if before.ends_with(['分','特','个','级','区','类','各','性','差','识'])=>false,
                "不"=>named && matches!(verb,"修改"|"改动"|"改"|"动") && ["文件","代码","源"].iter().any(|s|after.contains(s))
                    || (named || bare) && only_look(if before.is_empty() { earlier } else { before },idle).is_some(),
                // 「Gemini 不能改文件」多半是在说毛病，写明「任何」的才是要求。
                "不能"|"不可以" if !before.is_empty() && !["也","都","但","但是","你们","绝对","先","暂时"].iter().any(|s|before.ends_with(s))=>named && (after.starts_with("任何") || after.starts_with("所有")),
                _=>named || bare,
            }
        }
        let Some((_,n))=pick(here,NO_EN) else { return false };
        let rest=also(soft(&here[n..]));
        if let Some((_,n))=pick(rest,EDIT_EN) { return everything(before,&rest[n..]) || unscoped(before) && this(&rest[n..]) }
        if let Some((_,n))=pick(rest,&["fixing","fix","implementing","implement"]) {
            let after=&rest[n..];
            return everything(before,after) || unscoped(before) && ["it","them","this","that","thebug","theissue","theproblem"].iter().filter_map(|w|after.strip_prefix(w)).any(closes)
        }
        if let Some((_,n))=pick(rest,MAKE_EN) { return unscoped(before) && changes(&rest[n..]) }
        // 后面要写明改什么。
        pick(rest,&["changing","change","writeto","write"]).is_some_and(|(_,n)|rest[n..].starts_with(|c:char|c.is_ascii_alphabetic()) && (everything(before,&rest[n..]) || unscoped(before) && this(&rest[n..])))
    })
}

/// 不让谁做事的说法，后面跟着名字。
const LET_NOT:&[&str]=&["别让","不要让","不能让","别叫","不要叫","不许","不准","禁止","dontlet","donotlet","neverlet","donthave","donothave"];

/// 「别让 Codex 改代码」「don't let Gemini edit files」：只管住说到的那几位。
fn kept_off(clause:&str)->u8 {
    // 「底栏别让 Codex 碰」只说了一处。
    NAMES.iter().filter_map(|name|clause.find(name)).filter(|&at|LET_NOT.iter().find_map(|s|clause[..at].strip_suffix(s)).is_some_and(general)).fold(0,|v,at|{
        let (mut who,mut rest)=(0,&clause[at..]);
        while let Some((name,after))=person(rest).or_else(||NAMES.iter().find_map(|n|Some((*n,rest.strip_prefix(n)?)))) { who|=agent_bit(name); rest=JOIN.iter().find_map(|s|after.strip_prefix(s.trim())).unwrap_or(after); }
        while let Some(s)=["直接","自己","再","去","来"].iter().find_map(|s|rest.strip_prefix(s)) { rest=s; }
        let after=["修改","改动","更改","编辑","动手","改","动","碰","写","edit","change","modify","touch"].iter().find_map(|s|rest.strip_prefix(s));
        if after.is_some_and(|s|closes(s) || files(s).any(closes)) { v|who } else { v }
    })
}

/// 「no changes」「don't make changes」后面没有限定改哪里。
fn changes(after:&str)->bool { after.strip_prefix("to").map_or_else(||everything("",after),|what|!what.is_empty() && everything("",what)) }

/// 「No changes」放在句首才是要求，「there are no changes」说的是现象。
fn opening(before:&str,after:&str)->bool {
    let before=back(before,&["absolutely","strictly","definitely","remember","again","still"]);
    (before.is_empty() || ["make","with","please","but","and"].iter().any(|s|before.ends_with(s))) && changes(after)
}

// 自然语言只用于收紧当次协作权限。引文、技能和附件绝不提供放宽依据。
pub fn read_only(text:&str)->u8 {
    let said=unquoted(&instruction(text));
    let called=assigned(&said,CALL)!=0;
    limits(said,called)
}

/// 「修登录」「把按钮改成圆的」「查清原因并修好」「fix it」是要动手改东西。「写方案」「做检查」不是。
fn edits(mut part:&str)->bool {
    const EDIT:&[&str]=&["修","改","写","做","实现","开发","重构","重写","重做","优化","补","弄","搞","加","删","换","挪","移","调整","去掉","清理","升级","合并","拆","翻译",
        "fix","write","implement","build","make","refactor","change","edit","update","add","create","code","patch","rewrite","rename","move","remove","delete","replace","translate","convert","upgrade","merge","split"];
    const NOTE:&[&str]=&["sure","review","方案","报告","总结","计划","建议","分析","清单","思路","意见","结论","提纲","大纲","调查","调研","检查","复核","审查","核对","plan","report","proposal","summary","list"];
    while let Some(rest)=["来","去","先","再","就","也","负责","接着","然后","最后","继续","重新","帮忙","帮我","帮","直接","动手","请","麻烦","你","to","should","then","will","please","canyou","couldyou"].iter().find_map(|s|part.strip_prefix(s)) { part=rest; }
    EDIT.iter().find_map(|s|part.strip_prefix(s)).is_some_and(|rest|{ let what=rest.chars().take(9).collect::<String>(); !NOTE.iter().any(|s|what.contains(s)) })
        || part.starts_with(['把','将']) && ["修","改","写","实现","加","删"].iter().any(|s|part.contains(s))
        || ["并修","并改","再修","再改","后修","后改","修好","改好","修掉","改掉","andfix","thenfix","andchange","andimplement"].iter().any(|s|part.contains(s))
}

/// 提到的每一位：在哪、是谁、是不是安排它动手。
fn cast(said:&str)->Vec<(usize,u8,bool)> {
    let mut seen=NAMES.iter().flat_map(|name|said.match_indices(name).map(|(at,_)|(at,at+name.len(),agent_bit(name)))).collect::<Vec<_>>();
    seen.sort();
    let (mut all,mut start,mut n)=(Vec::new(),0,0);
    for part in said.split_inclusive(CLAUSE) {
        let end=start+part.trim_end_matches(CLAUSE).len();
        let off=if seen.get(n).is_some_and(|v|v.0<end) { kept_off(&said[start..end]) } else { 0 };
        while let Some(&(at,from,who))=seen.get(n).filter(|v|v.0<end) {
            n+=1;
            all.push((at,who,off & who==0 && edits(&said[from..seen.get(n).map_or(end,|v|v.0.min(end))])));
        }
        start+=part.len();
    }
    all
}

const CLAUSE:&[char]=&['\n','。','，','；',';','！','!','？','?'];
/// 说的是所有人。
const ALL:&[&str]=&["都","你们","大家","两位","两家","他们","它们","谁","所有","全部","全员","一起","其他","其它"];
/// 说的是整件事。
const ROUND:&[&str]=&["这次","本次","本轮","这轮","整个","任务"];
const ROUND_EN:&[&str]=&["thisround","thistime","thisturn","everyone","everybody","nobody","noone","bothofyou","bothofthem","allofyou","allofthem"];

/// `called` 是用户在这段话里叫了人做事，「你别改，让 Codex 改」不让改的就只是队长自己。
fn limits(mut compact:String,called:bool)->u8 {
    // 英文的逗号、句号后面带空格，和中文标点一样断句，「a.rs」里的点不算。引号和撇号去掉，don't 和 dont 一样认。
    for end in [", ",". ","; "] { compact=compact.replace(end,"\n"); }
    compact.retain(|c|c=='\n' || !c.is_whitespace() && !"'’「」『』“”\"`".contains(c));
    let names=["claude","codex","gemini","反重力"];
    let mut mask=0;
    let named=names.iter().filter(|s|compact.contains(**s)).fold(0,|v,name|v|agent_bit(name));
    let cast=cast(&compact);
    let doing=cast.iter().filter(|c|c.2).fold(0,|v,c|v|c.1);
    let idle=doing==0 && !compact.split(CLAUSE).any(edits);
    // 「先只看一下，再修好 a.rs」后面还安排它改，就不是只看。「等我确认再改」是以后的事，「你来改」说的是队长。
    let goes_on=|at:usize|cast.get(cast.partition_point(|c|c.0<=at)).map_or(&compact[at..],|c|compact[at..c.0].rsplit_once(CLAUSE).map_or("",|v|v.0)).split(CLAUSE).any(|s|{
        let mut s=s;
        while let Some(rest)=["然后","最后","接着","再","就","then","and"].iter().find_map(|w|s.strip_prefix(w)) { s=rest; }
        !["你","我","you","iwill","ill","letme"].iter().any(|w|s.starts_with(w)) && !["等我","我确认","我同意","我说","我看过","afteri","untili","oncei","wheni"].iter().any(|w|s.contains(w)) && edits(s)
    });
    let (mut last,mut start)=("",0);
    for part in compact.split_inclusive(CLAUSE) {
        let from=start;
        start+=part.len();
        let clause=part.trim_end_matches(CLAUSE);
        if clause.is_empty() { continue }
        // 「除了甲，不要修改任何文件」划的也是范围。甲要是一位队友，说的就是除他以外的人都不能改。
        let before=std::mem::replace(&mut last,clause);
        let free=if before.starts_with('除') { spared(before) } else { 0 };
        let except=free==0 && ["除","except","apartfrom","otherthan"].iter().any(|s|before.starts_with(s));
        let asking=|i:usize|["为什么","为何","为啥","怎么"].iter().any(|s|clause[..i].contains(s)) || clause.starts_with("why");
        // 「让 Gemini 改文档，代码别让 Gemini 动」安排了它改别的，不是只看。
        let off=kept_off(clause);
        if off!=0 { mask|=off & !doing; continue }
        let first=|words:&[&str],asks:&dyn Fn(&str,&str)->bool|words.iter().flat_map(|w|clause.match_indices(w).map(|(i,_)|(i,i+w.len())))
            .filter(|&(i,end)|!asking(i) && asks(&clause[..i],&clause[end..])).map(|m|m.0).min();
        let Some(at)=[
            first(&["只读","read-only","readonly"],&|a,b|!topic(a,b)),
            first(&["仅限读取","仅做调查","只做调查","只查看"],&|a,_|!goes_on(from+a.len())),
            first(&["analysisonly","investigationonly","lookonly","planonly","reviewonly","reportonly","researchonly","onlylook","onlyread","onlyreview","onlyanalyze","onlyinvestigate","justlook","justread","justreview","justanalyze","justinvestigate"],
                &|a,b|{
                    let what=["at","into","through","over"].iter().find_map(|s|b.strip_prefix(s)).unwrap_or(b);
                    (b.trim_end_matches('.').is_empty() || ["please","first","fornow","thistime","atit","atthis","intoit","intothis"].iter().any(|s|b.starts_with(s)) || idle && file_first(what))
                        && !["dont","donot","not"].iter().any(|s|a.ends_with(s)) && !goes_on(from+a.len())
                }),
            first(&["nochanges","nocodechanges","nofilechanges","noedits","nocode","nofixes"],&opening),
            // 「改完只报告」是改过以后的事，「评审时只给意见」是有条件的。「让 Codex 复核只给意见」才是要求。
            only_look(clause,idle).filter(|&i|{
                let before=plain(&clause[..i]);
                !asking(i) && !goes_on(from+i) && (before.is_empty() || names.iter().any(|s|before.contains(s)) && plain(back(before,&["查","看","审","检查","复核","审查","分析","调查"])).is_empty())
            }),
            forbids(clause,before,idle).filter(|&i|!except && !asking(i) && !(called && ["你","you"].iter().any(|s|clause[..i].trim_end_matches(['先','就','也','再']).ends_with(s)))),
        ].into_iter().flatten().min() else { continue };
        // 仅将「让甲修改，让乙只读」这类分工拆开。共用要求、主语不清时按全员只读。
        let prefix=&clause[..at];
        let free=free|spared(prefix);
        if free!=0 { mask|=7&!free; continue }
        let members=names.iter().filter(|s|prefix.contains(**s)).fold(0,|v,name|v|agent_bit(name));
        let everyone=ALL.iter().chain(ROUND).any(|s|prefix.contains(s)) || ROUND_EN.iter().any(|s|clause.contains(s));
        if members==0 && !everyone {
            // 「让 Codex 改，你来复核，不要改」说的是队长。
            if called && before.starts_with('你') && !before.starts_with("你们") { continue }
            // 「让 Codex 写测试，不要改代码」要写的是别的文件，不让动的是现有的代码。
            if ["代码","源码","code"].iter().any(|s|clause[at..].contains(s)) && cast[..cast.partition_point(|c|c.0<from+at)].last().is_some_and(|c|c.2 && ["测试","用例","文档","注释","说明","readme","test","docs","document","comment"].iter().any(|s|compact[c.0..from].contains(s))) { continue }
            // 「先别动手」是叫大家都等一等，「看完先别改」说的还是看的那位。
            let looking=["看","查","审","核"].iter().any(|s|prefix.contains(s));
            let waiting=["先","暂","yet","fornow","untili","beforei"].iter().any(|s|clause.contains(s));
            // 安排了一位动手、一位看，没说是谁的「只看不改」，说的就是刚提到的那位。隔得远的是对大家说的。
            if (looking || !waiting) && doing!=0 && let Some(who)=cast[..cast.partition_point(|c|c.0<from+at)].last().filter(|c|from+at-c.0<160).map(|c|c.1).filter(|who|who & doing==0) { mask|=who; continue }
        }
        // 要紧跟着名字：「Gemini 只读复核」「Gemini 负责只读复核」「Gemini reviews it read-only」。
        let near=names.iter().filter_map(|s|prefix.rsplit_once(s)).any(|(_,tail)|if tail.is_ascii() { tail.len()<=24 && tail.bytes().all(|b|b.is_ascii_lowercase()) } else { tail.chars().count()<=8 && !ALL.iter().any(|s|tail.contains(s)) });
        if named==members || members.count_ones()!=1 || !near { return 7 }
        mask|=members;
    }
    mask
}

/// 这张单里谁只能看。`marked` 是队长写明的：写了只调查就全员只看；写了要改文件，任务书里单独点名只看的那一位照样只看。
/// 任务书把派出去的人全说成只看时，和写明的对不上，以写明的为准。用户原话里的限制另外算，不受它影响。
pub(crate) fn watchers(p:&Proposal,marked:Option<bool>)->u8 {
    let everyone=agent_bit(p.first)|p.second.map_or(0,agent_bit);
    // 队长常把用户的限制放在引号里转述，任务书按原文看，不去掉引号里的话。
    let said=||limits(instruction(&p.body),false);
    match marked {
        Some(true)=>7,
        None=>said(),
        Some(false)=>Some(said()).filter(|mask|everyone&!mask!=0).unwrap_or(0),
    }
}

pub fn independent(text:&str)->bool {
    let text=text.to_ascii_lowercase();
    ["评审","复核","盲验","review","独立"].iter().any(|s|text.contains(s))
}

/// 去掉「别派给 Codex」这类只针对某一位的话，剩下的再看是不是整轮都不派。
fn apart(said:&str)->String {
    let mut gone=calls(said,CALL).iter().filter(|c|c.no.is_some() && c.who!=0).map(|c|(c.from,c.to)).collect::<Vec<_>>();
    gone.sort();
    let (mut rest,mut at)=(String::new(),0);
    for (from,to) in gone {
        if from>at { rest.push_str(&said[at..from]); }
        at=at.max(to);
    }
    rest.push_str(&said[at..]);
    flat(&rest)
}

/// 这一轮整个不派。只说不要某一位、又叫了别人的，照样派给别人。`said` 是去掉引文后的原话。
fn withdrawn(said:&str)->bool {
    const GROUP:&[&str]=&["队友","其他ai","另一个ai","两个ai","其他模型","另外两位","另两位","其他两位","另两家","他们","它们","theother","others","anyone","anybody","otherai","theteam","teammates"];
    let calls=calls(said,CALL);
    let down=turned_down(said,&calls);
    let stop=down.iter().filter(|c|matches!(c.1,No::Stop|No::Edit)).fold(0,|v,c|v|c.2);
    let out=down.iter().fold(0,|v,c|v|c.2);
    let yes=people(&calls) & !out;
    // 「别让另外两位」「don't ask the others」没点名字，说的是都不要。
    let group=calls.iter().any(|c|c.no.is_some() && { let rest=said[c.to..].chars().filter(|c|!c.is_whitespace()).take(12).collect::<String>(); GROUP.iter().any(|s|rest.starts_with(s)) });
    // 「不要用 Codex，我自己来」「Codex 和 Gemini 都不用」也没剩下能派的。
    let alone=yes==0 && out!=0 && (out.count_ones()>1 || ["自己","myself","yourself"].iter().any(|s|said.contains(s)));
    if group || alone || stop!=0 && (yes | doers(said)) & !out==0 { return true }
    let q=apart(said);
    ["别派","不派","无需派","不需要派","不许派","不要派","暂不派","禁止派","不用派","先别发","先给我确认","先给我看","不要发给","不要调用其他",
        "取消派单","撤回派单","停止派单","先别叫","先问我","先不要发","不必派","请勿派","不允许派","不能派","不要再派","不准派","不要委派","禁止委派","禁止转交","不要转交",
        "无需协作","不要协作","禁止再派","不用队友","不要队友","别用队友","noteammates","withoutteammates","don'tuseteammates","don’tuseteammates","donotdispatch","don'tdispatch","don’tdispatch","donotdelegate","don'tdelegate","don’tdelegate"].iter().any(|s|q.contains(s))
}

// 追加只能缩小尚未执行的派单范围。没有点名限制则保留原分工，零表示撤回。
pub(crate) fn adjusted_targets(text:&str)->Option<u8> {
    let said=unquoted(&instruction(text));
    if withdrawn(&said) { return Some(0) }
    // 「别让 Codex 动后端」只是补一句范围，活还是它的。
    let no=turned_down(&said,&calls(&said,CALL)).iter().filter(|c|c.1!=No::Scope).fold(0,|v,c|v|c.2);
    limited(&said).or_else(||(no!=0).then_some(7 & !no))
}

fn requested(text:&str)->bool {
    let said=unquoted(&instruction(text));
    if flat(&said).is_empty() || withdrawn(&said) { return false }
    let q=apart(&said);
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
            Self::Target=>tr("没派出去，队长选了你没点名的人。把要参加的都点上名再说一次","Not sent. The lead picked someone you did not name. Name everyone who should take part and ask again"),
            Self::Invalid=>tr("派单失败，格式或 AI 名称有误","Dispatch failed. Invalid format or agent"),
        }
    }
}

#[derive(Debug,PartialEq,Eq)]
pub enum Reply { None, Accepted(Proposal), Rejected(Failure,Option<Proposal>) }

/// 聊天里怎么派单。`nonce` 是本轮的一次性令牌。
pub(crate) fn how(nonce:&str)->String {
    if crate::language::is_en() {
        return format!("\nWhen the user names people, dispatch only to them. A question, an example, a retelling or quoted text is not a request to dispatch. When you need to dispatch, start your final reply with the line below, not in a code block:\nDECKLINE_DISPATCH {nonce} parallel Codex,Claude\nFrom the second line on, write the complete brief and keep the user's limits. Replace the mode and the names to fit: one takes one name, and parallel, chain or debate take two different names in order, out of Codex, Claude and Gemini. After the names, add a space and write when they should change files, or read when they should only look into it. parallel means they work side by side, chain means one after the other, debate means the two argue it out with evidence while the workbench controls the rounds and you decide at the end. To follow up on the same task, add follow after that, and the eight-character task number if you have it. Reviews and independent tasks always open a new chat. Dispatch only once per turn. The workbench brings the results back. Do not use other collaboration tools.")
    }
    format!("\n用户点名时只派给点名对象，提问、举例、转述和引用内容不算派单。需要派单时，最后的回复以下面这一行开头，不用代码块：\nDECKLINE_DISPATCH {nonce} parallel Codex,Claude\n第二行起写完整任务书，保留用户的限制。按实际对象替换模式和名字：one 后写一个名字，parallel、chain 或 debate 后按顺序写两个不同名字，可选 Codex、Claude、Gemini。名字后面空一格写 write 表示要他们改文件，写 read 表示只调查。parallel 是分头做，chain 是接着做，debate 是让两位拿证据当面争，工作台控制轮数，最后由你裁决。同一任务续问可在后面再加 follow 和可选的八位任务号，审查和独立任务总是新开会话。每轮只派一次，结果由工作台送回，不使用其他协作工具。")
}
fn command(nonce:&str)->String {
    if crate::language::is_en() { return format!("\nYou can also run the program that the environment variable DECKLINE_EXE points to, from the project root. Its arguments, in order, are --dispatch {nonce} parallel Codex,Claude and one argument with the text. Replace the mode and the names as needed. Once the command is accepted, end the turn. Do not propose it again and do not print the environment variable.") }
    format!("\n也可在项目根目录运行环境变量 DECKLINE_EXE 指向的程序，参数依次为 --dispatch {nonce} parallel Codex,Claude 和一个正文参数，按需替换模式和名字。命令受理后结束本轮，不重复提议，不输出环境变量。")
}

impl Turn {
    /// 团队会话每轮开始时附上分工说明和本轮令牌。用户说了不派就不附。
    pub fn begin(text:&mut String,dir:&Path,endpoint:Option<&Endpoint>,guide:&str)->Option<Self> {
        if !requested(text) { return None }
        let targets=allowed(text);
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
        // 有人跟在「让」后面，有人只说了要干什么，两位都算点了名，一起派出去不会被退回。
        for (text,mask) in [("Codex 来写，写完让 Gemini 复核",5),("让 Codex 写，Gemini 复核",5),("让 Codex 写完给 Gemini 看",5),("让 Codex 实现，再由 Gemini 验收",5),("先让 Codex 改，Gemini 负责测试",5),
            ("让 Codex 写一版，Gemini 也写一版",5),("让 Codex 或 Gemini 看看",5),("Codex 和 Claude 分头查，汇总交给 Gemini",7),
            ("Have Codex write it, then Gemini reviews it",5),("ask Codex and Gemini to look into it",5),("Codex writes it, then hand it to Gemini",5),("have Codex fix it, with Gemini as the reviewer",5)] {
            assert_eq!(named(text),mask,"{text}");
        }
        // 只是提到另一位，或者说了不要它，还是只派给点名的那位。
        for text in ["让 Codex 复核 Gemini 写的代码","让 Codex 看看 Gemini 改坏了什么","让 Codex 再看一下，Gemini 查过没结果","让 Codex 对照 Gemini 的方案改","让 Codex 写，不要 Gemini","让 Codex 看看 Gemini 为什么登录不了","让 Codex 写，Gemini 先不看",
            "ask Codex to check Gemini's answer","have Codex fix what Gemini found","have Codex do it without Gemini","only ask Codex. Gemini reviews later"] {
            assert_eq!(named(text),1,"{text}");
        }
        for text in ["Codex 来写，Gemini 复核","Why does Codex fail here?","let the other two look, then ask Codex","outlet Codex 是什么"] { assert_eq!(named(text),0,"{text}"); }
        let p=Proposal::parse("chain Codex,Gemini\n先写再复核").unwrap();
        assert!(matches_targets(named("Codex 来写，写完让 Gemini 复核"),&p));
        let p=Proposal::parse("chain Claude,Codex\n复核").unwrap();
        assert!(matches_targets(named("把 Codex 查出的问题修复并复审"),&p));
        assert!(!matches_targets(named("只给 Claude"),&p));
    }

    // 「不」只挡它说的那几位。「分别让」「要不让」里的「别」「不」不是在说不要。
    #[test]
    fn saying_no_to_one_person_never_turns_into_an_order_for_them() {
        for (text,mask) in [("让 Gemini 查，别让 Codex 改",4),("别叫 Codex，让 Claude 和 Gemini 看",6),("只让 Codex 做，不要让 Gemini 碰",1),("不要再让 Codex 改了，交给 Gemini",4),
            ("Don't ask Codex, ask Gemini to check it",4),("Have Gemini fix it. Don’t let Codex touch it",4),
            ("分别让 Codex 和 Gemini 查一下",5),("分别交给 Codex 和 Claude",3),("分别派给 Codex 和 Gemini",5),("要不让 Codex 看看",1),("能不能让 Codex 再查一遍",1),("Why not ask Codex to look at it",1),
            ("不要只让 Codex 看，让 Gemini 也看",5)] {
            assert_eq!((named(text),requested(text)),(mask,true),"{text}");
        }
        for text in ["别叫 Codex 改","别让 Codex 改","先别找 Gemini 看","让 Codex 查，先别让 Codex 查了","Don't ask Codex to change anything.","do not let Gemini edit this","please don’t ask the others","别让另外两位动"] {
            assert_eq!((requested(text),adjusted_targets(text)),(false,Some(0)),"{text}");
        }
        assert_eq!(named("别让 Codex 改"),0,"单人会话里不提示切到团队");
        assert_eq!(adjusted_targets("让 Gemini 来，别让 Codex 改"),Some(6),"中途这样说，后面只剩没被点到的几位");
        assert_eq!(adjusted_targets("分别让 Codex 和 Gemini 查一下"),None);
    }

    // 引号里是界面文字、报错或例子，不是在点名。引号里只有名字的照样算。
    #[test]
    fn quoted_words_are_not_orders() {
        for (text,mask) in [("让 Codex 查日志。下面是错误提示的例子：『只让 Gemini 改』",1),("Ask Codex to investigate. The example says \"only ask Gemini\".",1),("让 Codex 看看「让 Gemini 修」这个按钮",1),("have Codex explain `only ask Claude`",1),
            ("让「Codex」看看",1),("让 `Codex` 和「Gemini」看看",5),("“让 Codex 查一下”",1),("让 Codex 查 5\" 屏幕的问题",1)] {
            assert_eq!(named(text),mask,"{text}");
        }
        assert_eq!(adjusted_targets("报错写着「只给 Claude」，先别管"),None);
    }

    // 说了不要谁，就一定不派给它：中间隔了别的词、后面又说了「按分工」、换了一种不带「让」的说法，都一样。
    #[test]
    fn someone_ruled_out_stays_ruled_out() {
        for text in ["Please don't ever ask Codex to change this.","Don't even ask Gemini to do this.","You don't need to ask Codex about it","不要直接让 Codex 改","不要再转交给 Codex 了","不用 Codex 改，我自己来","别让 Codex 和 Gemini 去改"] {
            assert_eq!((requested(text),adjusted_targets(text)),(false,Some(0)),"{text}");
        }
        for (text,mask) in [("别让 Codex 改，让 Gemini 按分工检查",6),("别让 Codex 改，Gemini 来查",6),("别让 Codex，Gemini 来查",6),("Don't ask Codex, Gemini will handle it.",6),("不用 Codex，用 Gemini 查",6),
            ("别派给 Codex，派给 Gemini 查",4),("不要发给 Codex，交给 Gemini",4),("先别叫 Codex，叫 Gemini 来",4),("不要派单给 Codex，让 Gemini 来",4),("不要转交给 Codex，交给 Gemini",4),("Never ever ask Codex. Ask Gemini instead",4)] {
            assert_eq!((allowed(text),requested(text)),(mask,true),"{text}");
        }
        for (text,mask) in [("Don't forget to ask Codex",1),("Don't only ask Codex, ask Gemini too",5),("If not, ask Codex",1),("要不现在让 Codex 看看",1),("能不能再让 Codex 查一遍",1),("Don't ask Codex, Gemini or Claude",0)] {
            assert_eq!(named(text),mask,"{text}");
        }
        assert_eq!((allowed("请分析 main.rs"),allowed("请另外两位核对")),(0,0),"没说不要谁就没有限制");
        for text in ["先别派单，让 Codex 看只是个例子","别派了，让 Codex 歇着","不要派，先给我看方案"] { assert!(!requested(text),"{text}"); }
    }

    // 引号里的示例不下命令，也不撤回、不限制。自成一句的是用户在强调，照样算。
    #[test]
    fn examples_in_quotes_neither_cancel_nor_restrict() {
        for (text,mask) in [("让 Gemini 查一下『不要派单』这句提示为什么出现",4),("Ask Gemini to explain 'only ask Codex' in the help text.",4),("Ask Gemini to explain ‘only ask Codex’s opinion’ in the help text.",4),
            ("让 Gemini 看看这段提示“第一行\n只让 Codex 改”是哪来的",4),("让 Codex 查「少了半个引号的地方",1),("Ask Codex why it doesn't start, and don't change Codex's settings",1)] {
            assert_eq!((named(text),requested(text),adjusted_targets(text)),(mask,true,None),"{text}");
        }
        assert_eq!(read_only("让 Gemini 修复『只读』提示显示错误"),0);
        assert_eq!(read_only("让 Gemini 把「不要修改任何文件」这句提示改短一点"),0);
        for text in ["让 Codex 改标题栏，不要动 `Cargo.toml` 和别的文件","不要改「设置」或者菜单，让 Codex 改别的","Have Codex fix it. Don't touch `main.rs` or anything else"] { assert_eq!(read_only(text),0,"{text}"); }
        assert_eq!(read_only("让 Codex 查一下，“不要改任何文件”"),7,"自成一句的照样算");
        let p=Proposal::parse("one Codex\n查清原因。用户的限制是「不要改任何文件」").unwrap();
        assert_eq!(watchers(&p,None),7,"任务书里转述的限制照样算");
    }

    // 「先别改」有很多说法，后面还常跟着说到什么时候、在哪个项目里。
    #[test]
    fn everyday_ways_of_saying_look_only() {
        for text in ["让 Codex 查，先不要改任何文件","让 Codex 看看，别改代码","先别改，告诉我原因","别动代码","先不要动文件，说说思路","代码先别动","看完不要改","不许改代码","先不改代码","不要直接改代码，先给方案","不要写代码，先出方案","先别动手","让 Codex 查。你们都别动任何东西","只分析不改","不要改文件，等我确认","让 Codex 看看不要改","让 Codex 和 Gemini 各出一个方案，先别写","仓库里的文件不要动",
            "Ask Codex to investigate. Don't edit any files for now.","Do not change any files in this repo.","Don't ever touch the code","Don't make any changes yet","Do not make changes to any files","Please don't actually modify anything until I say so","never write to any files","Look into it without making any changes",
            "Don't edit files at this point, just explain"] {
            assert_eq!(read_only(text),7,"{text}");
        }
        for text in ["标题栏别改，改底栏","核心模块不要动","说明文档不要改，改代码","项目里的测试文件不要动","让 Codex 改，改完先别动，等我看","你别改，让 Codex 改","你先不要动代码，让 Codex 来改","不要改回去","别改坏了","不要改动画时长","不要改名字","不要动数据库","不要改代码逻辑","特别改了三处文件","分别改文件里的标题","点保存不写文件，修一下","Gemini 不能改文件，修一下","现在不能改文件，帮我修","不改代码也能换肤吗","这个不用改代码，改一下配置就行","不要改现有代码，新建一个文件",
            "The app doesn't write to disk, fix it","Don't change files outside src","Don't edit any files in the src folder","Do not modify files except a.rs","Except a.rs, don't change any files","Don't make changes to the API","Don't make the button bigger","I can't make any changes in the settings, fix it"] {
            assert_eq!(read_only(text),0,"{text}");
        }
        assert_eq!(read_only("让 Codex 修，让 Gemini 复核，Gemini 不能改任何文件"),4);
        assert_eq!(read_only("让 Codex 写，Gemini 不要改文件"),4);
        assert_eq!(read_only("Codex 别改，Gemini 来改"),1);
        let p=Proposal::parse("one Codex\n你不要改文件，让我来改").unwrap();
        assert_eq!(watchers(&p,None),7,"任务书里的「你」是接单的队友");
    }

    // 「什么都不要改」「别做任何修改」「只看，不改」「只出方案」「别改它」，换着说都是只看。
    #[test]
    fn look_only_can_be_said_in_many_ways() {
        for text in ["让 Codex 查一下，什么都不要改","让 Codex 看看，别做任何修改","让 Codex 看看，不要对代码做任何修改","让 Codex 查一下，不做修改","让 Codex 只看，不改","让 Codex 只分析原因，不修改","让 Codex 只出方案，不写代码","让 Codex 查一下，一个字都不要改","让 Codex 查一下，别让它改代码",
            "让 Codex 复核，发现问题别自己改，告诉我","让 Codex 看看，先别修，告诉我原因","让 Codex 出个方案，先别实现","让 Codex 看看，别碰我的文件","让 Codex 查一下，不要新建或修改文件","让 Codex 只看","让 Codex 只查原因","让 Codex 复核只给意见","让 Codex 看看 a.rs，不要改它","仅查看，不修改","让 Codex 和 Gemini 各查一半，都不要改",
            "Have Codex look but not touch anything","Have Codex look into the bug, don't fix it yet","Have Codex review it. Don't commit or change anything.","Have Codex look into it, analysis only.","Have Codex propose a plan. Do not implement anything.","Have Codex look into it and report back, no code.","Have Codex look at config.toml but don't change it","Have Codex review my plan. Don't code yet"] {
            assert_eq!(read_only(text),7,"{text}");
        }
        for text in ["让 Codex 改底栏，标题栏不要做任何修改","让 Codex 修，不要对 API 做任何修改","让 Codex 修一下，保存后不做修改也会提示","让 Codex 修，config.json 是生成的，别改它","帮我把登录页改成暗色，config.json 别改它","让 Codex 不只看代码，还要跑测试","让 Codex 只看 split.py 这个文件，修好它","我只看，不改，让 Codex 改","别改了，让 Codex 重写一遍",
            "让 Codex 给配置加一个只读开关","让 Codex 做一个只看不改的预览模式","让 Codex 看看为什么保存以后文件不改","没有问题就不要改，让 Codex 看着办","按任务要求执行；评审时只给意见",
            "Have Codex fix it. b.rs is generated, don't touch it","Have Codex just review and fix it","Have Codex fix it. There is no code for this yet","Have Codex rename the file, don't code-sign it"] {
            assert_eq!(read_only(text),0,"{text}");
        }
    }

    // 一位动手、一位看，「只看不改」只管看的那位。对大家说的、叫大家等一等的，还是都不能改。
    #[test]
    fn one_edits_while_the_other_only_looks() {
        for text in ["让 Codex 改代码，让 Gemini 做只读复核。","让 Codex 实现，Gemini 负责只读复核","让 Codex 改，Gemini 以只读方式复核","让 Codex 改，Gemini 只看","让 Codex 修，让 Gemini 复核，只看不改","让 Codex 把登录修好，让 Gemini 复核，不要改代码","让 Codex 写完给 Gemini 看，看的时候不要改","让 Gemini 先看，只看不改，然后让 Codex 修","1. 让 Codex 修登录\n2. 让 Gemini 复核，只读",
            "Have Codex fix it, then have Gemini review it. Read-only.","Have Codex write it, then Gemini reviews. No edits.","Have Gemini review only, have Codex write it"] {
            assert_eq!((read_only(text),allowed(text)),(4,5),"{text}");
        }
        for text in ["让 Codex 查，让 Gemini 复核，只看不改","让 Codex 写方案，让 Gemini 审，不要改代码","让 Codex 修登录，让 Gemini 看底栏。先别动手，等我确认","让 Codex 修登录，让 Gemini 复核，谁都不许改文件","让 Codex 修登录，让 Gemini 看底栏。\n\n## 边界\n本轮只读调查","Have Codex fix it and Gemini review it. Don't change anything yet, wait for me"] {
            assert_eq!(read_only(text),7,"{text}");
        }
        assert_eq!(read_only("让 Codex 改，你来复核，不要改"),0,"说的是队长");
    }

    // 「不要用 Codex」只是不要它，活还能派给别人；说了自己来，才整个不派。
    #[test]
    fn leaving_one_person_out_keeps_the_others() {
        for (text,mask) in [("不要用 Codex，让 Gemini 查一下",4),("别把任务派给 Codex，交给 Gemini 处理",4),("别把 a.rs 交给 Codex，让 Gemini 来",4),("Codex 就不用了，让 Gemini 看",4),("让 Gemini 代替 Codex 来写",4),("只用 Gemini 查一下",4),("Don't use Codex, ask Gemini to fix it.",4),("Don't give this task to Codex, have Gemini do it",4),("Have Codex fix it, no need for Gemini to review",1),
            ("修一下登录，不要用 Codex",6),("修一下登录，任务别给 Codex",6),("修一下登录，这次 Codex 不参与",6),("Fix the login without Codex",6),("Fix the login. Leave Codex out of it",6),("Use Gemini, not Codex",6),
            ("Have Codex check why it crashes without Codex",1),("要不用 Codex 查一下",0),("把 Codex 图标换掉，不要用 Codex 图标",0),("跳过 Codex 的检查，直接打包",0),("只用 Codex 的方案改一下",0),("It's not Codex, it's the relay that fails. Look into it",0),("The app crashes without Codex. Look into it",0),("Skip Codex tests and run the rest",0)] {
            assert_eq!((allowed(text),requested(text)),(mask,true),"{text}");
        }
        for text in ["不要用 Codex，我自己来","不要 Codex 也不要 Gemini","不用队友，你自己做","不要让队友改，你来改","No teammates this time, do it yourself"] { assert!(!requested(text),"{text}"); }
        assert_eq!(adjusted_targets("先别用 Codex"),Some(6),"中途追加也只去掉它");
    }

    // 对照表里的每一句都按人的意思认。
    #[test]
    fn everyday_sayings_are_read_the_way_people_mean_them() {
        let wrong=include_str!("dispatch/sayings.txt").lines().filter(|l|!l.is_empty() && !l.starts_with('#')).filter_map(|l|{
            let mut cells=l.splitn(4,'|');
            let want=[(); 3].map(|_|cells.next().unwrap());
            let said=cells.next().unwrap().replace('⏎',"\n");
            let got=[read_only(&said).to_string(),allowed(&said).to_string(),if requested(&said) { "yes" } else { "no" }.to_owned()];
            want.iter().zip(&got).any(|(w,g)|*w!="-" && w!=g).then(||format!("应 {} 得 {}  {said}",want.join("|"),got.join("|")))
        }).collect::<Vec<_>>();
        assert!(wrong.is_empty(),"{} 句认错了：\n{}",wrong.len(),wrong.join("\n"));
    }

    #[test]
    fn english_limits_on_editing_are_kept() {
        for text in ["Ask Codex to investigate. Don't edit any files.","Ask Gemini to check this. Do not change any files.","Don’t touch the code, just tell me why","Look into it without changing any files","No code changes, just a report",
            "Don't change anything yet","Have Codex look. It should not modify files","Ask Codex and Gemini to look into it, read-only."] {
            assert_eq!(read_only(text),7,"{text}");
        }
        for (text,mask) in [("Have Codex write it, then have Gemini do a read-only review",4),("Ask Codex to fix it, then Gemini reviews without changing files",4),("have Codex fix it. Gemini should not edit anything.",4),("Have Codex write it, then have Gemini review it read-only",4)] {
            assert_eq!(read_only(text),mask,"{text}");
        }
        for text in ["Don't change other files","Do not change the API","do not change code style","The colors don't change, have Codex fix it","The colors do not change when I switch themes","I saved but there are no changes, have Codex look","Why can't Gemini edit files? Fix it",
            "I don't write code myself, have Codex do it","No changes are saved when I quit, fix it"] {
            assert_eq!(read_only(text),0,"{text}");
        }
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
