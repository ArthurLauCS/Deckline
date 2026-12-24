//! 运行中的工作提示。文案只来自真实事件：本轮开始、最近一次后端事件、正在运行的工具、待审批和协作状态。
//! 不估算进度，不推进百分比。时间统一由调用方传入，测试可注入任意时刻。
use std::time::{Duration,Instant};
use crate::language::tr;
use crate::operation::Activity;

/// 超过这个时长没有新文本、工具或其他后端事件，就如实提示仍在等待。
pub(super) const SILENT:Duration=Duration::from_secs(15);
/// 正文末尾工作行的高度。
pub(super) const ROW:f32=26.;
/// 工作行至少露出这么宽（点环加一条简写）才算可见；否则状态条接管，避免两处都看不全或都不显示。
pub(super) const MIN_VISIBLE:f32=160.;

/// 工作行未被覆盖式抽屉压住的宽度。停靠抽屉已让出正文宽度，不算遮挡。
pub(super) fn visible_width(x:f32,y:f32,width:f32,drawer:Option<super::drawer::Frame>)->f32 {
    match drawer {
        Some(f) if !f.docked && f.top<y+ROW && f.bottom>y && f.x<x+width=>(f.x-x).max(0.),
        _=>width,
    }
}

/// 每个会话自己的时钟：本轮开始、最近一次真实事件、当前运行工具及其开始时间。
#[derive(Default,Clone,Copy)]
pub(super) struct Clock {
    last:Option<Instant>,
    tool:Option<(usize,Instant)>,
}

impl Clock {
    pub(super) fn begin(&mut self,now:Instant) { *self=Self { last:Some(now),tool:None }; }
    /// 收到会推进本轮的后端事件时调用。
    pub(super) fn touch(&mut self,now:Instant) { self.last=Some(now); }
    /// 正在运行的工具换了一行才重新计时，同一工具的输出增量不重置用时。
    pub(super) fn track(&mut self,tool:Option<usize>,now:Instant) {
        match (tool,self.tool) {
            (None,_)=>self.tool=None,
            (Some(row),Some((old,_))) if row==old=>{}
            (Some(row),_)=>self.tool=Some((row,now)),
        }
    }
    pub(super) fn quiet(&self,now:Instant)->Option<u64> {
        let gap=now.saturating_duration_since(self.last?);
        (gap>=SILENT).then_some(gap.as_secs())
    }
    fn tool_seconds(&self,now:Instant)->u64 { self.tool.map_or(0,|(_,t)|now.saturating_duration_since(t).as_secs()) }
}

/// 会推进本轮的事件。额度、用量、模型列表和设置回执只是附带信息，不算进度。
pub(super) fn progress(event:&crate::codex::Event)->bool { event.progress() }

/// 当前要显示的工作语义。
#[derive(Debug,Clone,PartialEq)]
pub(super) enum Work {
    Waiting(u64),
    Replying(u64),
    /// 正在运行的工具：真实类别、对象（文件名、查询词；命令为空）、工具用时。
    Tool(Activity,String,u64),
    Approval(String),
    /// 协作状态，以及第一位已静默的运行中成员（席位、静默秒数）。
    Relay(String,Option<(String,u64)>),
    Silent(u64),
    /// 工具还在运行但已经静默：保留工具类别和用时，再写明多久没有新进度。
    Quiet(Activity,String,u64,u64),
}

/// 一轮的真实状态。tool 是正在运行的工具的真实类别与对象，来自工具事件本身，不从显示标题猜。
pub(super) struct Input<'a> {
    pub busy:bool,
    pub elapsed:u64,
    pub replied:bool,
    pub tool:Option<(Activity,&'a str)>,
    pub approval:Option<&'a str>,
    pub relay:Option<(String,Option<(String,u64)>)>,
}

pub(super) fn describe(input:&Input,clock:&Clock,now:Instant)->Option<Work> {
    if let Some(label)=input.approval { return Some(Work::Approval(label.into())) }
    if !input.busy { return input.relay.clone().map(|(status,quiet)|Work::Relay(status,quiet)) }
    let tool=input.tool.map(|(kind,target)|(kind,target.to_owned(),clock.tool_seconds(now)));
    if let Some(gap)=clock.quiet(now) {
        return Some(match tool { Some((kind,target,t))=>Work::Quiet(kind,target,t,gap), None=>Work::Silent(gap) })
    }
    Some(match tool {
        Some((kind,target,t))=>Work::Tool(kind,target,t),
        None if input.replied=>Work::Replying(input.elapsed),
        None=>Work::Waiting(input.elapsed),
    })
}

/// 工具类别的完整动词、简写和最窄写法。
fn verbs(kind:Activity)->(&'static str,&'static str,&'static str) {
    use Activity::*;
    match kind {
        Command=>(tr("正在执行命令","Running command"),tr("执行命令","Command"),tr("命令","Cmd")),
        Test=>(tr("正在运行测试","Running tests"),tr("运行测试","Testing"),tr("测试","Test")),
        Read=>(tr("正在阅读","Reading"),tr("阅读","Reading"),tr("阅读","Read")),
        Edit=>(tr("正在修改","Editing"),tr("修改","Editing"),tr("修改","Edit")),
        Search=>(tr("正在搜索","Searching"),tr("搜索","Searching"),tr("搜索","Find")),
        List=>(tr("正在查看目录","Listing files"),tr("查看目录","Listing"),tr("目录","List")),
        Web=>(tr("正在联网查询","Searching the web"),tr("联网","Web"),tr("联网","Web")),
        Agent=>(tr("正在调用子代理","Running agent"),tr("子代理","Agent"),tr("代理","Agent")),
        Tool=>(tr("正在调用工具","Using tool"),tr("工具","Tool"),tr("工具","Tool")),
    }
}

fn subject(verb:&str,target:&str)->String { if target.is_empty() { verb.into() } else { format!("{verb} {target}") } }

pub(super) fn seconds(n:u64)->String {
    if n<60 { format!("{n}{}",tr(" 秒","s")) } else { format!("{}{}{:02}{}",n/60,tr(" 分 ","m "),n%60,tr(" 秒","s")) }
}

impl Work {
    pub(super) fn text(&self)->String {
        match self {
            Self::Waiting(t)=>format!("{} · {}",tr("等待回复","Waiting for reply"),seconds(*t)),
            Self::Replying(t)=>format!("{} · {} {}",tr("正在回复","Replying"),tr("已用时","took"),seconds(*t)),
            Self::Tool(kind,target,t)=>format!("{} · {} {}",subject(verbs(*kind).0,target),tr("已用时","took"),seconds(*t)),
            Self::Approval(label)=>format!("{} · {label}",tr("等待审批","Waiting for approval")),
            Self::Relay(status,None)=>format!("{} · {status}",tr("多 AI 接力","Multi-AI relay")),
            Self::Relay(status,Some((seat,gap)))=>format!("{} · {status} · {seat} {}",tr("多 AI 接力","Multi-AI relay"),quiet_member(*gap)),
            Self::Silent(gap)=>silent(*gap),
            Self::Quiet(kind,target,t,gap)=>format!("{} · {} · {}",subject(verbs(*kind).0,target),seconds(*t),silent(*gap)),
        }
    }
    /// 等用户处理或静默时用提醒色，其余用运行色。
    pub(super) fn attention(&self)->bool { matches!(self,Self::Approval(_)|Self::Silent(_)|Self::Quiet(..)|Self::Relay(_,Some(_))) }
    /// 等待审批是在等用户，只画静止标记；其余（含成员仍在运行的接力）都在转动。
    pub(super) fn moving(&self)->bool { !matches!(self,Self::Approval(_)) }
}

fn quiet_member(gap:u64)->String {
    if crate::language::is_en() { format!("no progress for {gap}s") } else { format!("{gap} 秒没有新进度") }
}

fn silent(gap:u64)->String {
    if crate::language::is_en() { format!("Still waiting · no progress for {gap}s") } else { format!("仍在等待响应 · {gap} 秒没有新进度") }
}

/// 旋转点环：8 个点按相位渐亮。动效关闭时相位固定，只画静止的环。
pub(super) fn spinner(p:&crate::style::Paint,x:f32,y:f32,radius:f32,phase:Option<f32>,tone:u32) {
    use crate::style::{PAL,blend};
    for n in 0..8 {
        let a=n as f32*std::f32::consts::TAU/8.;
        let lit=phase.map_or(0.55,|t|{
            let d=((t*8.-n as f32).rem_euclid(8.))/8.;
            1.-d*0.8
        });
        let (s,c)=a.sin_cos();
        p.round(x+radius*s-1.5,y-radius*c-1.5,3.,3.,1.5,blend(PAL.track,tone,lit));
    }
}

/// 旋转相位只随动效计时推进，动效关闭时恒为 None。
pub(super) fn phase(tick:u128,animated:bool)->Option<f32> { animated.then(||(tick%10) as f32/10.) }

/// 全局动效时钟（每 100 毫秒一格）。各会话的旋转点环和标签圆点都按它取相位，
/// 发起会话空闲、只等成员时接力环也会转动。
pub(super) fn clock()->u64 {
    static START:std::sync::OnceLock<Instant>=std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64/100
}

fn compact(n:u64)->String {
    if n<60 { format!("{n}{}",tr(" 秒","s")) } else { format!("{}:{:02}",n/60,n%60) }
}

impl Work {
    /// 状态条放不下完整文案时的简写，保留状态和秒数。
    pub(super) fn short(&self)->String {
        match self {
            Self::Waiting(t)=>format!("{} · {}",tr("等待回复","Waiting"),seconds(*t)),
            Self::Replying(t)=>format!("{} · {}",tr("回复中","Replying"),seconds(*t)),
            Self::Tool(kind,target,t)=>if target.is_empty() { format!("{} · {}",verbs(*kind).1,seconds(*t)) } else { format!("{} · {} · {target}",verbs(*kind).1,seconds(*t)) },
            Self::Approval(_)=>tr("等待审批","Approval needed").into(),
            Self::Relay(status,None)=>format!("{} · {status}",tr("接力","Relay")),
            Self::Relay(_,Some((seat,gap)))=>format!("{} · {seat} {}{}",tr("接力","Relay"),compact(*gap),tr("无新进度"," no progress")),
            Self::Silent(gap)=>format!("{}{}",compact(*gap),tr("无新进度"," no progress")),
            Self::Quiet(kind,_,t,gap)=>format!("{} {} · {}{}",verbs(*kind).2,compact(*t),compact(*gap),tr("无新进度"," no progress")),
        }
    }
    /// 最窄时的写法：一个动词加秒数。
    pub(super) fn tiny(&self)->String {
        let (verb,n)=match self {
            Self::Waiting(t)=>(tr("等待","Wait"),*t),
            Self::Replying(t)=>(tr("回复","Reply"),*t),
            Self::Tool(kind,_,t)=>(verbs(*kind).2,*t),
            Self::Approval(_)=>return tr("待审批","Approve").into(),
            Self::Relay(_,None)=>return tr("接力中","Relay").into(),
            // 规则 20：再窄也留下是谁在静默，成员名缩成「左#3」。
            Self::Relay(_,Some((seat,gap)))=>return format!("{} {}",brief(seat),if *gap<60 { format!("{gap}{}",tr("秒","s")) } else { compact(*gap) }),
            Self::Silent(gap)|Self::Quiet(_,_,_,gap)=>(tr("静默","Idle"),*gap),
        };
        format!("{verb} {}",compact(n))
    }
}

/// 成员名的最短写法：只留 AI 名的首字母和编号（「Codex #3」→「C#3」）。认不出编号时原样保留。
fn brief(seat:&str)->String {
    match (seat.chars().next(),seat.rfind('#')) { (Some(c),Some(at))=>format!("{c}{}",&seat[at..]),_=>seat.into() }
}

/// 依次取完整、简写、最窄写法中第一个放得下的；都放不下时取最窄写法。
/// 静默成员在简写与最窄之间还有一档「成员全名 + 秒数」，任何一档都不丢成员名。
pub(super) fn fit(work:&Work,fits:impl Fn(&str)->bool)->String {
    let full=work.text();
    if fits(&full) { return full }
    let short=work.short();
    if fits(&short) { return short }
    if let Work::Relay(_,Some((seat,gap)))=work {
        let named=format!("{seat} {}",compact(*gap));
        if fits(&named) { return named }
    }
    work.tiny()
}

impl super::App {
    /// 当前会话的真实工作状态。停止中不显示，等审批优先。
    pub(super) fn work_now(&self,now:Instant)->Option<Work> {
        let c=&self.chat;
        if c.stopping || !c.active { return None }
        let approval=c.tasks.pending().or_else(||c.git_request().map(|(_,label)|label));
        let relay=(!c.busy && c.relay.live()).then(||c.relay.status()).flatten().filter(|s|!s.is_empty())
            .map(|status|(status,super::workspace::relay::quiet_member(self,now)));
        let input=Input {
            busy:c.busy && c.started.is_some(),
            elapsed:c.started.map_or(0,|t|now.saturating_duration_since(t).as_secs()),
            replied:c.last_reply.as_ref().is_some_and(|r|!r.is_empty()),
            tool:self.reader.history.running_tool().map(|(_,kind,target)|(kind,target)),
            approval:approval.filter(|_|c.busy),
            relay,
        };
        describe(&input,&c.work,now)
    }

    /// 本轮计时的整秒数。动效关闭时据此按秒刷新文案，不按帧重绘。
    pub(super) fn work_second(&self,now:Instant)->Option<u64> {
        let c=&self.chat;
        (c.busy && !c.stopping).then(||c.started.map(|t|now.saturating_duration_since(t).as_secs())).flatten()
    }

    pub(super) fn draw_work(&self,p:&crate::style::Paint,work:&Work,x:f32,y:f32,width:f32) {
        use crate::style::PAL;
        let tone=if work.attention() { PAL.gold } else { PAL.link };
        let animated=super::motion::enabled() && work.moving();
        spinner(p,x+14.,y+ROW/2.,5.,phase(clock() as u128,animated),tone);
        let text=fit(work,|s|crate::style::mono_width(s,p.fonts.metrics.small)<=width-40.);
        p.line(x+28.,y+(ROW-23.)/2.,(width-36.).max(0.),&text,&p.fonts.single,if work.attention() { PAL.text } else { PAL.muted });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(busy:bool)->Input<'static> { Input { busy,elapsed:3,replied:false,tool:None,approval:None,relay:None } }

    #[test]
    fn silence_is_reported_from_fifteen_seconds_and_cleared_by_a_new_event() {
        let t0=Instant::now();
        let mut c=Clock::default();
        c.begin(t0);
        let at=|s:u64|t0+Duration::from_secs(s);
        assert_eq!(describe(&input(true),&c,at(14)),Some(Work::Waiting(3)));
        assert_eq!(c.quiet(at(14)),None);
        assert_eq!(describe(&input(true),&c,at(15)),Some(Work::Silent(15)));
        assert_eq!(describe(&input(true),&c,at(42)),Some(Work::Silent(42)));
        c.touch(at(42));
        assert_eq!(describe(&input(true),&c,at(43)),Some(Work::Waiting(3)));
        // 等待审批是在等用户，不算后端静默。
        let mut ask=input(true);
        ask.approval=Some("Bash");
        assert_eq!(describe(&ask,&c,at(90)),Some(Work::Approval("Bash".into())));
        // 不在运行、没有协作就不显示。
        assert_eq!(describe(&input(false),&c,at(90)),None);
    }

    #[test]
    fn tools_keep_their_own_elapsed_time_until_another_row_starts() {
        let t0=Instant::now();
        let at=|s:u64|t0+Duration::from_secs(s);
        let mut c=Clock::default();
        c.begin(t0);
        c.track(Some(7),at(2));
        c.touch(at(2));
        let mut i=input(true);
        i.tool=Some((Activity::Command,""));
        assert_eq!(describe(&i,&c,at(10)),Some(Work::Tool(Activity::Command,String::new(),8)));
        c.track(Some(7),at(11));
        assert_eq!(describe(&i,&c,at(12)),Some(Work::Tool(Activity::Command,String::new(),10)));
        assert_eq!(describe(&i,&c,at(40)),Some(Work::Quiet(Activity::Command,String::new(),38,38)));
        c.track(Some(9),at(40));
        c.touch(at(40));
        i.tool=Some((Activity::Read,"reader.rs 等"));
        assert_eq!(describe(&i,&c,at(41)),Some(Work::Tool(Activity::Read,"reader.rs 等".into(),1)));
        c.track(None,at(41));
        i.tool=None;
        i.replied=true;
        assert_eq!(describe(&i,&c,at(42)),Some(Work::Replying(3)));
        i.busy=false;
        i.relay=Some(("第 2/3 步 · Codex #64 处理中".into(),None));
        assert_eq!(describe(&i,&c,at(43)),Some(Work::Relay("第 2/3 步 · Codex #64 处理中".into(),None)));
        i.relay=Some(("第 2/3 步".into(),Some(("Codex #64".into(),16))));
        let quiet=describe(&i,&c,at(43)).unwrap();
        assert!(quiet.attention() && quiet.moving() && quiet.text().contains("Codex #64 16 秒没有新进度"),"{}",quiet.text());
    }

    #[test]
    fn every_state_reads_in_both_languages_without_progress_numbers() {
        use Activity::*;
        let mut all=vec![Work::Waiting(5),Work::Replying(65),Work::Approval("Git".into()),
            Work::Relay("Codex".into(),None),Work::Relay("Codex".into(),Some(("Codex #2".into(),16))),Work::Silent(16)];
        for kind in [Command,Test,Read,Edit,Search,List,Web,Agent,Tool] {
            all.push(Work::Tool(kind,"a.rs".into(),3));
            all.push(Work::Quiet(kind,String::new(),20,16));
        }
        for en in [false,true] {
            crate::language::set(en);
            for w in &all {
                let s=w.text();
                assert!(!s.contains('%'),"{s}");
                assert_eq!(s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c)),!en,"{s}");
            }
            assert_eq!(Work::Silent(16).text(),if en { "Still waiting · no progress for 16s" } else { "仍在等待响应 · 16 秒没有新进度" });
            assert_eq!(Work::Tool(Command,String::new(),38).text(),if en { "Running command · took 38s" } else { "正在执行命令 · 已用时 38 秒" });
            assert_eq!(Work::Tool(Read,"a.rs".into(),3).text(),if en { "Reading a.rs · took 3s" } else { "正在阅读 a.rs · 已用时 3 秒" });
            assert_eq!(Work::Replying(65).text(),if en { "Replying · took 1m 05s" } else { "正在回复 · 已用时 1 分 05 秒" });
        }
        crate::language::set(false);
        assert!(Work::Silent(1).attention() && Work::Approval(String::new()).attention() && !Work::Tool(Command,String::new(),1).attention());
        assert!(!Work::Approval(String::new()).moving() && Work::Waiting(0).moving());
        assert!(Work::Relay("x".into(),None).moving() && !Work::Relay("x".into(),None).attention(),"接力进行中也转动");
    }

    // 规则 18：类别取自工具事件本身。Codex 读文件、改文件、联网、搜索、跑测试各自显示，不再一律写成执行命令；
    // 标题里没有「读取」字样的读文件（Get-Content）也认得出。
    #[test]
    fn running_tools_are_named_by_their_real_kind() {
        use crate::{history::History,json::Json,operation::Operation};
        let cases=[
            (r#"{"type":"commandExecution","id":"a","command":"Get-Content -Raw src/reader.rs","status":"inProgress"}"#,Activity::Read,"正在阅读 reader.rs"),
            (r#"{"type":"commandExecution","id":"b","command":"cat a.rs","commandActions":[{"type":"read","path":"src/a.rs","name":"a.rs"}],"status":"inProgress"}"#,Activity::Read,"正在阅读 a.rs"),
            (r#"{"type":"commandExecution","id":"c","command":"rg needle src","status":"inProgress"}"#,Activity::Search,"正在搜索 needle src"),
            (r#"{"type":"commandExecution","id":"d","command":"cargo test --locked","status":"inProgress"}"#,Activity::Test,"正在运行测试 ·"),
            (r#"{"type":"commandExecution","id":"e","command":"echo hi","status":"inProgress"}"#,Activity::Command,"正在执行命令 ·"),
            (r#"{"type":"webSearch","id":"f","query":"deckline","status":"inProgress"}"#,Activity::Web,"正在联网查询 deckline"),
        ];
        crate::language::set(false);
        for (item,kind,text) in cases {
            let mut h=History::default();
            h.operation(Operation::new(Json::parse(item).unwrap(),false).unwrap());
            let (_,got,target)=h.running_tool().unwrap();
            assert_eq!(got,kind,"{item}");
            let mut i=input(true);
            i.tool=Some((got,target));
            let mut c=Clock::default();
            let t0=Instant::now();
            c.begin(t0);
            let work=describe(&i,&c,t0).unwrap();
            assert!(work.text().starts_with(text),"{item} → {}",work.text());
        }
        // Claude 等的工具名同样按类别归类。
        let mut h=History::default();
        h.operation(Operation::local("x","Edit","修改 a.rs".into(),crate::operation::State::Running,"C:/p/a.rs",""));
        assert_eq!(h.running_tool().map(|(_,k,t)|(k,t.to_owned())),Some((Activity::Edit,"a.rs".into())));
    }

    // 覆盖式抽屉压住工作行：露出不足一条简写时不算可见，状态条接管；停靠抽屉或未重叠时照常可见。
    #[test]
    fn an_overlay_drawer_hides_the_work_line_so_the_status_bar_takes_over() {
        use super::super::drawer::Frame;
        let over=|x:f32,top:f32,bottom:f32,docked:bool|Some(Frame { full:false,docked,x,top,width:440.,bottom });
        assert_eq!(visible_width(40.,500.,600.,None),600.);
        assert!(visible_width(40.,500.,600.,over(64.,80.,560.,false))<MIN_VISIBLE,"窄窗抽屉几乎盖满");
        assert_eq!(visible_width(40.,500.,600.,over(300.,80.,560.,false)),260.,"只露出左侧一段");
        assert_eq!(visible_width(40.,500.,600.,over(64.,80.,560.,true)),600.,"停靠不算遮挡");
        assert_eq!(visible_width(40.,600.,600.,over(64.,80.,560.,false)),600.,"纵向不重叠");
    }

    // 规则 20：空间再紧也留下静默成员是谁，不退成只有秒数。
    #[test]
    fn a_narrow_status_still_names_the_quiet_member() {
        let work=Work::Relay("等待成员".into(),Some(("Codex #3".into(),42)));
        for room in [80usize,40,24,16,12,0] {
            let text=fit(&work,|s|s.chars().count()<=room);
            assert!(text.contains("#3") && text.contains("42"),"{room}: {text}");
        }
        assert_eq!(fit(&work,|_|false),"C#3 42秒");
    }

    #[test]
    fn motion_off_freezes_the_phase() {
        assert_eq!(phase(37,false),None);
        assert_eq!(phase(38,false),None);
        assert_ne!(phase(37,true),phase(38,true));
    }

    #[test]
    fn only_progress_events_reset_the_silence() {
        use crate::codex::Event;
        assert!(progress(&Event::Text("a".into())) && progress(&Event::Running) && progress(&Event::Done) && progress(&Event::Activity("x".into())));
        assert!(!progress(&Event::Inspected) && !progress(&Event::ClaudeContext(1,2)) && !progress(&Event::Rerouted("m".into())));
    }

    // 正文末尾的工作行完整可见时状态条不重复；向上滚离后由状态条接管；停下后时钟与秒级刷新都停。
    #[test]
    fn body_line_and_status_bar_never_show_the_same_progress_twice() {
        use super::super::{App,create};
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        for en in [false,true] {
            crate::language::set(en);
            let hwnd=create().unwrap();
            let mut a=App::new(hwnd).unwrap();
            a.size=(1280,800);
            a.switch(true);
            let start=Instant::now()-Duration::from_secs(20);
            a.reader.begin("提问","Codex");
            for n in 0..120 { a.reader.append(&format!("第 {n} 段回复正文\n"),true); }
            a.chat.busy=true;
            a.chat.started=Some(start);
            a.chat.work.begin(start);
            a.chat.work.touch(Instant::now());
            a.chat.last_reply=Some("正文".into());
            let work=a.work_now(Instant::now()).unwrap();
            assert!(matches!(work,Work::Replying(19..=21)),"{work:?}");
            a.reader.tail();
            a.draw(hwnd).unwrap();
            assert!(a.work_shown.get(),"跟随到底时正文画出工作行");
            let (_,top,_)=a.reader.work_line().unwrap();
            assert!(a.reader.following(),"留出工作行后仍判定为跟随");
            assert!(top>0.);
            a.reader.scroll(-3000.);
            a.draw(hwnd).unwrap();
            assert!(!a.work_shown.get() && a.reader.work_line().is_none(),"滚离底部后由状态条接管");
            a.reader.tail();
            a.draw(hwnd).unwrap();
            assert!(a.work_shown.get());
            // 静默超过 15 秒：正文与状态条使用同一份真实描述。
            a.chat.work.begin(start);
            assert_eq!(a.work_now(Instant::now()).map(|w|w.attention()),Some(true));
            // 结束：不再有工作行、秒级刷新与动效计时。
            a.chat.busy=false;
            a.chat.started=None;
            assert!(a.work_now(Instant::now()).is_none() && a.work_second(Instant::now()).is_none());
            a.draw(hwnd).unwrap();
            assert!(!a.work_shown.get() && a.reader.work_line().is_none());
            assert!(!a.chat.polling(),"空闲会话不再轮询，计时器随之停止");
            drop(a);
            unsafe { DestroyWindow(hwnd).unwrap(); }
        }
        crate::language::set(false);
    }

    // 300 / 420 DIP、两档字号、最宽的发送按钮占位时，状态条选中的写法完整放下状态与秒数。
    #[test]
    fn narrow_status_bars_keep_the_state_and_seconds_in_both_sizes() {
        use crate::style::{Fonts,Metrics,mono_width};
        use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS;
        use Activity::*;
        let mut all=vec![Work::Waiting(5),Work::Replying(65),Work::Approval("Git".into()),
            Work::Relay("第 2/3 步".into(),None),Work::Relay("第 2/3 步".into(),Some(("Codex #64".into(),16))),Work::Silent(16)];
        for kind in [Command,Test,Read,Edit,Search,List,Web,Agent,Tool] {
            all.push(Work::Tool(kind,"reader.rs".into(),3));
            all.push(Work::Quiet(kind,String::new(),120,16));
        }
        for en in [false,true] {
            crate::language::set(en);
            for large in [false,true] {
                let f=Fonts::from_metrics(Metrics::for_size(large)).unwrap();
                for w in [300.,420.] {
                    let room=w-146.-12.-6.-32.;
                    for work in &all {
                        let text=fit(work,|s|mono_width(s,f.metrics.project)<=room);
                        let mut m=DWRITE_TEXT_METRICS::default();
                        unsafe {
                            f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&f.project,10000.,40.).unwrap().GetMetrics(&mut m).unwrap();
                        }
                        assert!(m.widthIncludingTrailingWhitespace<=room+0.5,"{en} {large} {w} {text} {}",m.widthIncludingTrailingWhitespace);
                        if matches!(work,Work::Silent(_)|Work::Quiet(..)|Work::Relay(_,Some(_))) { assert!(text.contains("16"),"{text}"); }
                    }
                }
            }
        }
        crate::language::set(false);
    }
}
