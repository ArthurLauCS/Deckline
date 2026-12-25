//! 三家现在能不能接活。装没装看本机程序，额度看最近一次查询，登录看最近一轮的结果，用户也可以手动暂停一家。
//! 队长的分工说明、派单和「团队」页都照这一份来，某一家用不了时说清原因和还能派谁。
use crate::{dispatch::Proposal,language::tr,roles::AGENTS};
use crate::clock::{moment,now};
use std::sync::Mutex;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Trouble {
    /// 用户自己暂停的。
    Paused,
    Missing,
    Login,
    /// 额度用完，带恢复时间（Unix 秒）。
    Spent(Option<i64>),
}

impl Trouble {
    pub fn label(self)->String {
        match self {
            Self::Paused=>tr("已暂停","Paused").into(),
            Self::Missing=>tr("没安装","Not installed").into(),
            Self::Login=>tr("需要登录","Sign in needed").into(),
            Self::Spent(None)=>tr("额度用完","Out of quota").into(),
            Self::Spent(Some(at))=>tr("额度用完，{} 恢复","Out of quota until {}").replace("{}",&moment(at)),
        }
    }
}

/// 原因不带恢复时间时，过这么久再试一次。登录可能已经在别处补上了，限流多半也过去了。
const RETRY:i64=15*60;

#[derive(Clone,Copy,Default)]
struct Live {
    /// 这个时刻以前算没登录。
    login:i64,
    /// 有一轮因为额度停下了：这个时刻以前不再派，后面是查到的恢复时间。
    hit:(i64,Option<i64>),
    /// 查到用满了：到这个时刻为止，后面是查到的恢复时间。
    full:(i64,Option<i64>),
    /// 用得最多的那个周期用了百分之几、什么时候重置。
    reading:Option<(f64,Option<i64>)>,
    /// 最近一次做成是什么时候。
    worked:i64,
}

#[cfg(not(test))]
static LIVE:Mutex<[Live;3]>=Mutex::new([Live { login:0,hit:(0,None),full:(0,None),reading:None,worked:0 };3]);

fn live()->std::sync::MutexGuard<'static,[Live;3]> {
    // 测试并行跑，各用各的。
    #[cfg(test)]
    { thread_local! { static MINE:&'static Mutex<[Live;3]>=Box::leak(Box::default()); } MINE.with(|m|m.lock().unwrap_or_else(|e|e.into_inner())) }
    #[cfg(not(test))]
    { LIVE.lock().unwrap_or_else(|e|e.into_inner()) }
}
fn index(agent:&str)->Option<usize> { AGENTS.iter().position(|a|a.eq_ignore_ascii_case(agent)) }

pub fn installed(i:usize)->bool {
    if cfg!(test) { return true }
    static SEEN:Mutex<Option<(i64,[bool;3])>>=Mutex::new(None);
    let mut seen=SEEN.lock().unwrap_or_else(|e|e.into_inner());
    if let Some((at,list))=*seen && now()-at<10 { return list[i] }
    let list=[crate::codex::executable().is_some(),crate::claude_exe::find().is_some(),crate::gemini::acp::executable().is_some()];
    *seen=Some((now(),list));
    list[i]
}

/// 这一家现在为什么用不了，能用就是空的。
pub fn trouble(i:usize)->Option<Trouble> { trouble_of(i,crate::roles::load()[i].paused) }

fn trouble_of(i:usize,paused:bool)->Option<Trouble> {
    if paused { return Some(Trouble::Paused) }
    if !installed(i) { return Some(Trouble::Missing) }
    let (l,now)=(live()[i],now());
    if l.login>now { return Some(Trouble::Login) }
    [l.full,l.hit].into_iter().find(|s|s.0>now).map(|s|Trouble::Spent(s.1))
}

pub fn troubles()->[Option<Trouble>;3] { let roles=crate::roles::load(); std::array::from_fn(|i|trouble_of(i,roles[i].paused)) }

/// 一轮没做成。只认登录和额度两种原因，网络这类一会儿就好的不算。
pub fn failed(agent:&str,why:&str) {
    let Some(i)=index(agent) else { return };
    let why=why.to_lowercase();
    let has=|words:&[&str]|words.iter().any(|w|why.contains(w));
    // Codex 送来的是服务端原话。状态码前面要写着是状态码，端口号、毫秒数里碰巧带着的不算。
    let code=|n:&str|why.match_indices(n).any(|(i,_)|!why[i+n.len()..].starts_with(|c:char|c.is_ascii_alphanumeric())
        && ["status","code","http","error"].iter().any(|w|why[..i].trim_end_matches([' ',':','=','(']).ends_with(w)));
    let now=now();
    let l=&mut live()[i];
    if has(&["用量受限","请求受限","usage limit","hit your limit","quota exceeded","exceeded your current quota","insufficient_quota","resource_exhausted","rate limit","rate_limit","too many requests"]) && !why.contains("disk quota") || code("429") {
        // 可能只是一时发得太密，过一刻钟就能再试。真用满了的，查额度时另外会记到恢复那一刻。
        let reset=l.reading.filter(|r|r.0>=99.).and_then(|r|r.1).filter(|t|*t>now);
        l.hit=(reset.map_or(now+RETRY,|t|t.min(now+RETRY)),reset);
    } else if has(&["请先在本机登录","not logged in","not signed in","login required","please log in","please sign in","sign in again","log in again","authentication required","invalid_grant"]) || code("401") { l.login=now+RETRY; }
}

/// 一轮做成了，之前记的问题都不算了。
pub fn worked(agent:&str) { if let Some(i)=index(agent) { let l=&mut live()[i]; (l.login,l.hit,l.full,l.worked)=(0,(0,None),(0,None),now()); } }

/// 查到了新的额度：每个周期用了百分之几、什么时候重置。
pub fn reading(i:usize,windows:&[(f64,Option<i64>)]) {
    let now=now();
    let l=&mut live()[i];
    // 已经过了重置时间的读数是旧的，不作数。
    let top=windows.iter().filter(|w|w.1.is_none_or(|t|t>now)).max_by(|a,b|a.0.total_cmp(&b.0)).copied();
    // 用量掉下来说明换了新周期，之前撞上的限制也过去了。
    if let (Some(old),Some(new))=(l.reading,top) && new.0+5.<old.0 { l.hit=(0,None); }
    l.reading=top;
    // 刚做成过一轮，说明额外额度还能用，不按百分比拦。
    l.full=match top { Some((pct,at)) if pct>=100. && now-l.worked>600=>(at.unwrap_or(now+RETRY),at),_=>(0,None) };
}

/// 用户点了刷新：三家撞上过的登录和额度问题都重新试。查到用满的等新的读数。
pub fn recheck() { for l in live().iter_mut() { (l.login,l.hit)=(0,(0,None)); } }

/// 用户点了某一家的「参加」：只有这一家重新算能用。
pub fn retry(i:usize) { let l=&mut live()[i]; (l.login,l.hit,l.full)=(0,(0,None),(0,None)); }

/// 除了队长，现在还能派谁。
fn ready(lead:&str,troubles:&[Option<Trouble>;3])->Vec<&'static str> { (0..3).filter(|&i|AGENTS[i]!=lead && troubles[i].is_none()).map(|i|AGENTS[i]).collect() }

/// 队长的分工说明里关于人手的一段。另外两家都在就不用说。
pub fn roster(lead:&str)->String { roster_of(lead,&troubles()) }

fn roster_of(lead:&str,troubles:&[Option<Trouble>;3])->String {
    let ready=ready(lead,troubles);
    if ready.len()==2 { return String::new() }
    let out=(0..3).filter(|&i|AGENTS[i]!=lead).filter_map(|i|Some(format!("{}{}{}{}",AGENTS[i],tr("（"," ("),troubles[i]?.label(),tr("）",")")))).collect::<Vec<_>>().join(tr("、"," and "));
    if crate::language::is_en() { return english_roster(lead,&out,&ready,index(lead).is_some_and(|i|troubles[i].is_some())) }
    let spare=format!("工作台会另开一条 {lead} 会话来做，它看不到这条会话的内容，任务书照样写全");
    // 队长自己这一家也停了，就不能再另开一条，派给它会被退回。
    if index(lead).is_some_and(|i|troubles[i].is_some()) {
        return match ready.as_slice() {
            [one]=>format!("\n现在的人手以这里为准：{out}用不了，{lead} 也不能另开会话。能派的只有 {one}，用 one 派给它；流程里另一位队友的那份由你自己做。"),
            _=>format!("\n现在的人手以这里为准：{out}都用不了，{lead} 也不能另开会话。这次不要派单，全部由你自己做完。"),
        }
    }
    match ready.as_slice() {
        [one]=>format!("\n现在的人手以这里为准：{out}用不了，不要派给它。能派的是 {one}，还有 {lead} 自己：流程里要两位队友时，第二位写 {lead}，{spare}。"),
        _=>format!("\n现在的人手以这里为准：{out}都用不了，不要派给它们。需要帮手时用 one 派给 {lead}，{spare}。流程里要两位队友的步骤，由这一位和你自己分着做。"),
    }
}

fn english_roster(lead:&str,out:&str,ready:&[&str],alone:bool)->String {
    let spare=format!("the workbench opens another {lead} chat for it. That chat can't see this one, so write the brief in full all the same");
    let rest=match (alone,ready) {
        (true,[one])=>format!("Another {lead} chat can't be opened either. Only {one} can take work: use one for it, and do the other teammate's part of the flow yourself."),
        (true,_)=>format!("Another {lead} chat can't be opened either. Don't dispatch this time. Do all of it yourself."),
        (false,[one])=>format!("Don't dispatch to it. {one} can take work, and so can {lead} itself: when the flow needs two teammates, name {lead} as the second, and {spare}."),
        _=>format!("Don't dispatch to them. When you need help, use one with {lead}, and {spare}. Split any step for two teammates between that chat and yourself."),
    };
    format!("\nWho can take work right now: {out} can't be used. {rest}")
}

/// 给用户看的一句话：现在谁能用，人手不齐时怎么协作。
pub fn lineup()->String {
    let troubles=troubles();
    let ready=(0..3).filter(|&i|troubles[i].is_none()).map(|i|AGENTS[i]).collect::<Vec<_>>();
    match ready.as_slice() {
        [_,_,_]=>tr("三家都能用","All three are available").into(),
        [a,b]=>tr("能用 {}。要两位队友时，第二位由队长那家另开一条会话来做","{} are available. When two teammates are needed, the lead's own client opens a second chat").replace("{}",&format!("{a}{}{b}",tr("、"," and "))),
        [one]=>tr("只有 {} 能用。派活时另开一条 {} 会话来做","Only {} is available. Work is delegated to another {} chat").replace("{}",one),
        _=>tr("三家都用不了","None is available").into(),
    }
}

/// 派给了用不了的人时，说明原因和还能派谁。没问题就是空的。
pub fn refuse(p:&Proposal)->Option<String> {
    let troubles=troubles();
    let out=[Some(p.first),p.second].into_iter().flatten().filter_map(|a|Some(format!("{a} {}{}",tr("现在用不了：","can't be used right now: "),troubles[index(a)?]?.label()))).collect::<Vec<_>>();
    if out.is_empty() { return None }
    let rest=(0..3).filter(|&i|troubles[i].is_none()).map(|i|AGENTS[i]).collect::<Vec<_>>();
    Some(format!("{}{}{}",out.join(tr("；","; ")),tr("。",". "),if rest.is_empty() { tr("三家都用不了，先自己做","None of the three can be used. Do it yourself for now").to_owned() }
        else { tr("能派的有 {}，和你同一家的会另开一条会话。换人再派，或者自己做完；用户点名要它做的，先告诉用户","You can dispatch to {}. Your own client opens another chat. Pick someone else or finish it yourself. If the user asked for this one by name, tell them first").replace("{}",&rest.join(tr("、",", "))) }))
}

/// 队友中途因为额度或登录停下时，告诉队长怎么接着做。
pub fn advice(agent:&str)->Option<String> {
    let why=index(agent).and_then(trouble)?;
    let troubles=troubles();
    let rest=(0..3).filter(|&i|troubles[i].is_none()).map(|i|AGENTS[i]).collect::<Vec<_>>().join(tr("、"," or "));
    if crate::language::is_en() {
        return Some(format!("{agent} is marked as unavailable for now ({}). For the unfinished part, first check what it already changed, then {}.",why.label(),if rest.is_empty() { "finish it yourself".to_owned() } else { format!("hand it to {rest}, or finish it yourself") }))
    }
    Some(format!("{agent} 已标成暂时用不了（{}）。没做完的部分先核对它已经改了什么，再{}。",why.label(),if rest.is_empty() { "由你自己做完".to_owned() } else { format!("改派 {rest}，或自己做完") }))
}

#[test]
fn the_lead_hears_who_is_out_and_who_can_stand_in() {
    let none=[None;3];
    assert!(roster_of("Claude",&none).is_empty(),"人都在就和以前一样");
    let one=roster_of("Claude",&[None,None,Some(Trouble::Spent(None))]);
    assert!(one.contains("Gemini（额度用完）用不了") && one.contains("能派的是 Codex") && one.contains("第二位写 Claude") && !one.contains("\n\n"),"{one}");
    let two=roster_of("Codex",&[None,Some(Trouble::Paused),Some(Trouble::Missing)]);
    assert!(two.contains("Claude（已暂停）、Gemini（没安装）都用不了") && two.contains("one 派给 Codex"),"{two}");
    assert!(roster_of("Claude",&[None,Some(Trouble::Login),None]).is_empty(),"队长自己的毛病不写进人手");
    // 队长这一家也停了：说明里不能再让它派给自己，不然派出去也会被退回。
    let alone=roster_of("Claude",&[None,Some(Trouble::Paused),Some(Trouble::Paused)]);
    assert!(alone.contains("能派的只有 Codex") && !alone.contains("第二位写 Claude"),"{alone}");
    let none=roster_of("Claude",&[Some(Trouble::Missing),Some(Trouble::Paused),Some(Trouble::Paused)]);
    assert!(none.contains("不要派单") && !none.contains("派给 Claude"),"{none}");
}

#[test]
fn quota_and_login_failures_are_remembered_until_something_works() {
    let p=|s:&str|Proposal::parse(s).unwrap();
    assert_eq!(trouble(2),None);
    failed("Gemini","Gemini 网络连接异常，请检查网络后再试");
    assert_eq!(trouble(2),None,"网络问题不算用不了");
    failed("Gemini","Gemini 请求受限，请检查可用额度，稍后再试或切换模型");
    assert_eq!(trouble(2),Some(Trouble::Spent(None)));
    let said=refuse(&p("parallel Codex,Gemini\n查")).unwrap();
    assert!(said.contains("Gemini 现在用不了：额度用完") && said.contains("Codex、Claude") && refuse(&p("one Codex\n查")).is_none(),"{said}");
    assert!(advice("Gemini").unwrap().contains("改派 Codex、Claude") && advice("Codex").is_none());
    worked("Gemini");
    assert_eq!(trouble(2),None);
    let later=now()+7200;
    reading(1,&[(100.,Some(later)),(40.,None)]);
    assert_eq!(trouble(1),Some(Trouble::Spent(Some(later))),"查到用满了，不用等它失败");
    reading(1,&[(3.,Some(later))]);
    assert_eq!(trouble(1),None);
    reading(1,&[(99.,Some(later))]);
    failed("Claude","Claude 用量受限，请稍后再试");
    assert_eq!(trouble(1),Some(Trouble::Spent(Some(later))),"恢复时间用查到的那个");
    reading(1,&[(99.,Some(later))]);
    assert_eq!(trouble(1),Some(Trouble::Spent(Some(later))),"刚撞上限制，查到还剩一点也先不派");
    reading(1,&[(2.,Some(later))]);
    assert_eq!(trouble(1),None,"换了新周期");
    reading(1,&[(100.,Some(now()-60)),(40.,None)]);
    assert_eq!(trouble(1),None,"过了重置时间的读数不作数");
    // 离用完还远时撞上限流，只停一刻钟，不拿周额度的重置时间说事。
    reading(1,&[(60.,Some(later))]);
    failed("Claude","Claude 用量受限，请稍后再试");
    assert_eq!(trouble(1),Some(Trouble::Spent(None)));
    // 服务端原话里碰巧带着的数字和单词不算。
    for why in ["Failed to open quota.json","Connection failed on port 4010","Request failed after 4290 ms","Disk quota exceeded","error in dialog input"] { failed("Codex",why); assert_eq!(trouble(0),None,"{why}"); }
    for (why,want) in [("exceeded retry limit, last status: 429 Too Many Requests",Trouble::Spent(None)),("unexpected status 401 Unauthorized: missing token",Trouble::Login),("You've hit your usage limit. Try again later.",Trouble::Spent(None))] {
        failed("Codex",why);
        assert_eq!(trouble(0),Some(want),"{why}");
        retry(0);
        assert_eq!((trouble(0),trouble(1)),(None,Some(Trouble::Spent(None))),"只放开点的那一家");
    }
    failed("Codex","请先在本机登录 Codex");
    assert_eq!(trouble(0),Some(Trouble::Login));
    recheck();
    assert_eq!(troubles(),[None;3]);
    worked("Claude");
    reading(1,&[(100.,Some(later))]);
    assert_eq!(trouble(1),None,"刚做成过，说明还有额外额度");
}
