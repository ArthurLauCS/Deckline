//! 切到别的项目再回来，眼前还是原来那条会话；没有用户点头，不会多出新会话。
use super::*;
use columns::follow;
use crate::profile::Flow;

fn start()->(TestWindow,[Pane;2]) {
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    unsafe { SetWindowPos(frame,None,0,0,1500,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    screens::set_single(true);
    follow();
    (window,panes)
}

fn on(pane:Pane)->bool { unsafe { GetWindowLongW(pane.hwnd,GWL_STYLE) as u32 & WS_VISIBLE.0!=0 } }

/// 眼前的主对话、用户聊过的会话，和标签行上空白标签的个数。编号重启后不变，拿它认人。
#[derive(Clone,Debug,PartialEq)]
struct Picture { front:Option<u32>,filled:bool,mine:Vec<u32>,blanks:usize,layout:(bool,bool) }

fn picture()->Picture {
    let pair=current().unwrap().panes;
    let side=columns::lead().unwrap_or(panes::side());
    let mut mine=Vec::new();
    let mut blanks=0;
    for (i,p) in pair.into_iter().enumerate() {
        // 窄窗口里正看着队友栏时，主对话那一栏收在后面，它的标签照样算。
        let seen=i==side || on(p) && !p.inspect(|a|a.board());
        p.inspect(|a|for i in 0..=a.sessions.others.len() {
            let c=a.slot(i);
            if c.relay.background() { continue }
            if a.filled(c) { mine.push(c.number) } else if seen && a.on_strip(i) { blanks+=1 }
        });
    }
    mine.sort_unstable();
    let (front,filled)=pair[side].inspect(|a|((!a.chat.relay.background()).then_some(a.chat.number),a.filled(&a.chat)));
    Picture { front,filled,mine,blanks,layout:(screens::prefers_single(),screens::mode()==screens::Mode::Chats) }
}

/// 两栏一共有几个空白标签，被队友栏的说明盖住的也算。只开一栏时，垫着的那条露出来也算。
fn blanks()->usize {
    let one=screens::prefers_single() && screens::mode()!=screens::Mode::Chats;
    current().unwrap().panes.into_iter().map(|p|{
        let shown=one && on(p);
        p.inspect(|a|(0..=a.sessions.others.len()).filter(|&i|!a.filled(a.slot(i)) && (a.slot(i).explicit || shown && i==a.sessions.active && !a.board())).count())
    }).sum()
}

/// 那条会话真的露在眼前，没被队友栏的说明盖住，也没收在后面。
fn in_sight(number:u32)->bool {
    current().unwrap().panes.into_iter().filter(|p|on(*p)).any(|p|p.inspect(|a|a.chat.number==number && !a.board()))
}

struct Dice(u64);
impl Dice { fn roll(&mut self,n:usize)->usize { self.0=self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (self.0>>33) as usize%n } }

/// 派出一位队友，做完的任务放在对面那一栏。
fn hire(pair:[Pane;2],lead:usize,n:usize)->bool {
    let id=format!("AB{n:06}");
    if !pair[lead].inspect(|a|a.chat.turn!=0 && a.chat.flow.is_some() && !a.chat.relay.background() && !a.chat.relay.live()) { return false }
    let number=pair[1-lead].inspect(|b|{
        let mut c=b.new_slot();
        let number=c.number;
        c.relay=relay::Ticket::load(&crate::json::Json::parse(&format!(r#"{{"dedicated":true,"latest":"{id}","title":"核对目录"}}"#)).unwrap());
        b.sessions.previews.insert(c.key);
        b.sessions.others.push(c);
        number
    });
    pair[lead].inspect(|a|{
        let mut all=a.chat.relay.recorded_peers();
        all.insert(0,(1-lead,number,"Codex".into(),id));
        let all=all.iter().rev().map(|(side,n,agent,id)|format!(r#"{{"id":"{id}","task":"核对","answers":[[{side},{n},"{agent}","完成"]],"delivered":true}}"#)).collect::<Vec<_>>();
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(&format!(r#"{{"history":[{}]}}"#,all.join(","))).unwrap());
    });
    true
}

/// 两位队友正在干活，主对话这时搬不走。
fn busy(pair:[Pane;2],lead:usize)->bool {
    if !pair[lead].inspect(|a|a.chat.turn>0 && a.chat.flow.is_some() && !a.chat.relay.background() && !a.chat.relay.live()) { return false }
    let free=pair[1-lead].inspect(|b|{
        while b.sessions.others.is_empty() { let c=b.new_slot(); b.sessions.others.push(c); }
        (0..2).all(|i|{ let c=b.slot(i); !b.filled(c) || c.relay.background() && !c.relay.live() })
    });
    if !free { return false }
    relay::sample_progress(pair[1-lead],pair[lead]);
    pair[1-lead].inspect(|b|for i in 0..2 { let k=b.slot(i).key; b.sessions.previews.insert(k); });
    true
}

struct Trip { window:Option<TestWindow>,home:PathBuf,single:bool,wide:i32,clis:Vec<crate::window::terminal::tests::Fake>,late:Duration,made:usize,hired:usize,log:Vec<String> }
impl Trip {
    fn new(single:bool)->Self {
        let (window,_)=start();
        crate::window::terminal::tests::stage_clis();
        let mut t=Self { window:Some(window),home:current().unwrap().dir.clone(),single,wide:1500,clis:Vec::new(),late:Duration::ZERO,made:0,hired:0,log:Vec::new() };
        t.columns(single);
        for p in current().unwrap().panes { p.inspect(|a|a.chat.flow=Some(Flow::Auto)); }
        follow();
        t
    }
    fn go(&mut self,n:usize) { activate(&self.dir(n)).unwrap(); follow(); self.clis(); }
    fn dir(&self,n:usize)->PathBuf { if n==0 { self.home.clone() } else { self.home.join(["","src","docs"][n]) } }
    fn columns(&mut self,single:bool) { self.single=single; screens::set_single(single); }
    fn note(&mut self,s:impl Into<String>) { self.log.push(s.into()); }
    /// 存下现场，关掉，再开。先后和 `run` 里一样。
    fn restart(&mut self) { self.reopen(&restore::snapshot().unwrap()); }
    fn reopen(&mut self,saved:&str) {
        let saved=crate::json::Json::parse(saved).unwrap();
        self.clis.clear();
        self.window=None;
        restore::reset();
        let (frame,_)=build().unwrap();
        self.window=Some(TestWindow(frame));
        sidebar::install(frame).unwrap();
        unsafe { SetWindowPos(frame,None,0,0,self.wide,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
        screens::set_single(self.single);
        crate::window::terminal::tests::stage_clis();
        screens::placement::remember(saved.get("windows"));
        let side=restore::restore(&saved).unwrap();
        panes::show(side,false);
        columns::settle();
        screens::resize().unwrap();
        screens::placement::reopen().unwrap();
        let pair=current().unwrap().panes;
        unsafe { let _=SetFocus(Some(pair[side].draft)); }
        for p in pair { with_app(p.hwnd,App::cli_pending); }
        follow();
    }
    /// 假 CLI 照工作台的要求退出。
    fn clis(&mut self) {
        self.clis.extend(crate::window::terminal::tests::staged());
        let mut keep=Vec::new();
        for f in std::mem::take(&mut self.clis) {
            if !f.got().contains(&"关闭".to_owned()) { keep.push(f); continue }
            let all=DESKS.with_borrow(|ds|ds.iter().flat_map(|d|d.panes).collect::<Vec<_>>());
            for p in all { p.inspect(|a|if a.find_key(f.key()).is_some() { f.closes(a); }); }
        }
        self.clis=keep;
    }
}

fn walk(seed:u64,steps:usize,single:bool)->Option<Vec<String>> {
    let mut t=Trip::new(single);
    let mut dice=Dice(seed.wrapping_mul(0x9e3779b97f4a7c15)|1);
    let mut left=std::collections::HashMap::<usize,Picture>::new();
    let mut at=0;
    macro_rules! check { ($n:expr,$was:expr,$how:expr) => {{
        let (was,now):(Picture,Picture)=($was,picture());
        // 什么都没聊过的：重启后不一定存着，选了两栏的两边都看得到，不比是哪一条。
        let one=(true,false);
        let loose=!was.filled && ($how=="重启" || was.layout!=one || now.layout!=one);
        let same=was.front.is_none_or(|n|in_sight(n)) || loose;
        // 空白标签只会少不会多。一条都没存下来的项目，重启后得有一条。
        let spare=if $how=="重启" && was.mine.is_empty() { 1 } else { was.blanks };
        if !same || now.mine!=was.mine || was.layout==now.layout && now.blanks>spare { t.note(format!("{} 项目 {}：离开时 {was:?}，回来 {now:?}",$how,$n)); return Some(t.log) }
    }} }
    for _ in 0..steps {
        let pair=current().unwrap().panes;
        for p in pair { if on(p) { p.draw(); } }
        let main=columns::lead().unwrap_or(panes::side());
        match dice.roll(23) {
            0=>{
                let to=columns::home(pair[main].hwnd);
                let agent=["Claude","Codex","Gemini"][dice.roll(3)];
                let ok=with_app(to,|a|a.add_agent(agent,crate::window::sessions::Mode::Full) && { a.chat.flow=Some(Flow::Auto); talked(a); true });
                if ok!=Some(true) { continue }
                t.made+=1;
                t.note(format!("新建并聊 {agent}"));
            }
            1 | 2=>{
                let i=dice.roll(2);
                let p=pair[i];
                if !on(p) { continue }
                let (x,y)=p.inspect(|a|((a.size.0/2) as i32,(a.size.1-60) as i32));
                p.click(x,y);
                t.note(format!("点第 {i} 栏"));
            }
            3 | 4=>{ if !hire(pair,main,t.hired+1) { continue } t.hired+=1; t.note("派队友，做完了"); }
            5=>{
                let done=pair[1-main].inspect(|b|{ let keys=b.sessions.previews.iter().copied().filter(|&k|b.find_key(k).is_some_and(|i|!b.slot(i).relay.live())).collect::<Vec<_>>(); for k in &keys { b.sessions.previews.remove(k); } keys.len() });
                if done==0 { continue }
                t.note(format!("收起 {done} 位队友"));
            }
            6=>{
                let closed=pair[1-main].inspect(|b|{ let Some(i)=(0..=b.sessions.others.len()).find(|&i|b.slot(i).relay.background() && !b.slot(i).relay.live() && b.on_strip(i)) else { return false }; b.close_slot(i); true });
                if !closed { continue }
                t.note("关一位队友的标签");
            }
            7 | 8=>{ t.late+=Duration::from_secs(1200); sleep_background(Instant::now()+t.late); t.clis(); t.note("过 20 分钟"); }
            9=>{ if columns::split()!=Some(true) { continue } columns::fold(); t.note("收起队友栏"); }
            10=>{ if columns::lead().is_none() { continue } columns::open_team(); t.note("点「队友」"); }
            11=>{
                let moved=pair[main].inspect(|a|{ let n=(0..=a.sessions.others.len()).filter(|&i|a.on_strip(i)).collect::<Vec<_>>(); let i=n[dice.roll(n.len())]; let was=a.chat.key; a.select_slot(i); a.chat.key!=was });
                if !moved { continue }
                t.note("换标签");
            }
            12=>{ let f=[None,Some(Flow::Auto)][dice.roll(2)]; pair[main].inspect(|a|if !a.chat.relay.background() { a.chat.flow=f }); t.note(if f.is_some() { "点「团队」" } else { "点「单人」" }); }
            13=>{ t.wide=[1500,820][dice.roll(2)]; unsafe { SetWindowPos(t.window.as_ref().unwrap().0,None,0,0,t.wide,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); } let _=screens::resize(); let w=t.wide; t.note(format!("窗口宽 {w}")); }
            14=>{ if !busy(pair,main) { continue } t.note("派两位队友，正在干活"); }
            15=>{
                let ok=pair[main].inspect(|a|a.chat.agent()=="Codex" && a.filled(&a.chat) && a.chat.terminal.is_none() && !a.chat.relay.background() && !a.chat.relay.live() && { a.open_cli(None); a.chat.terminal.is_some() });
                if !ok { continue }
                t.clis();
                let key=pair[main].inspect(|a|a.chat.key);
                for f in &t.clis { if f.key()==key { pair[main].inspect(|a|{ f.ready(a); f.answers(a,"查一下","查好了"); }); } }
                t.note("切到 CLI 问了一句");
            }
            16=>{
                let closed=pair[main].inspect(|a|{ if a.chat.relay.background() || a.chat.relay.live() || a.chat.terminal.is_some() { return false } let i=a.sessions.active; a.close_slot(i); true });
                if !closed { continue }
                t.note("关掉眼前的标签");
            }
            17=>{ let one=!t.single; t.columns(one); t.note(if one { "改成一栏" } else { "改成两栏" }); }
            20=>{
                let two=screens::mode()!=screens::Mode::Chats;
                screens::switch(if two { screens::Mode::Chats } else { screens::Mode::Joined }).unwrap();
                t.note(if two { "会话分到两个窗口" } else { "合回一个窗口" });
            }
            18=>{
                follow();
                left.insert(at,picture());
                t.restart();
                t.note("重启工作台");
                left.retain(|_,p|p.filled);
                if let Some(was)=left.get(&at).cloned() { check!(at,was,"重启"); }
                left.remove(&at);
                continue
            }
            19=>{
                let all=DESKS.with_borrow(|ds|ds.iter().enumerate().flat_map(|(n,d)|d.panes.map(|p|(n,p))).collect::<Vec<_>>());
                let all=all.into_iter().flat_map(|(n,p)|p.inspect(|a|(0..=a.sessions.others.len()).map(|i|a.slot(i)).filter(|c|a.filled(c)).map(|c|(n,p,c.key,c.turn,c.number,c.relay.background())).collect::<Vec<_>>())).collect::<Vec<_>>();
                if all.is_empty() { continue }
                let (n,p,key,turn,number,mate)=all[dice.roll(all.len())];
                follow();
                left.insert(at,picture());
                let dir=DESKS.with_borrow(|ds|ds[n].dir.clone());
                let was=(n==DESKS.with_borrow(|ds|ds.iter().position(|d|key_of(&d.dir)==key_of(&t.dir(at)))).unwrap()).then(||(picture(),blanks()));
                if let Err(e)=sidebar::visit_step(p.hwnd,key,turn) { t.note(format!("从提醒去 #{number} 没去成：{e}")); return Some(t.log) }
                follow();
                // 就在这个项目里看一眼队友，自己的会话一条不多、一条不少。
                if let Some(was)=was { let now=(picture(),blanks()); if now.0.mine!=was.0.mine || now.1>was.1 { t.note(format!("从提醒去 #{number}：原来 {was:?}，现在 {now:?}")); return Some(t.log) } }
                at=(0..3).find(|&i|key_of(&t.dir(i))==key_of(&dir)).unwrap();
                t.note(format!("从提醒去项目 {at} 的 #{number}{}",if mate { "（队友）" } else { "" }));
                if !in_sight(number) { t.note("到了却看不到它"); return Some(t.log) }
                continue
            }
            _=>{
                follow();
                left.insert(at,picture());
                let next=(at+1+dice.roll(2))%3;
                activate(&t.dir(next)).unwrap();
                follow();
                t.clis();
                at=next;
                t.note(format!("去项目 {next}"));
                if let Some(was)=left.get(&next).cloned() { check!(next,was,"切换"); }
                continue
            }
        }
        follow();
    }
    None
}

fn key_of(p:&Path)->String { key(p) }

/// 这条会话聊过一轮，记录也存下了，重启后接得上。
fn talked(a:&mut App) {
    a.chat.turn=1;
    if let Some(g)=&mut a.chat.gemini { g.load_turns(&crate::json::Json::parse(r#"{"turns":[["查一下","查好了"]]}"#).unwrap()).unwrap(); }
    else if let Some(p)=a.chat.claude.as_mut().and_then(|s|s.project.as_mut()) { p.save("查一下","查好了",&[],None).unwrap(); p.resume=true; }
    else { a.chat.id=format!("0198-{}",a.chat.number); }
}

/// 眼前那条会话的编号，两栏都露着时算主对话那一栏的。
fn front()->u32 { let p=picture(); assert!(in_sight(p.front.unwrap())); p.front.unwrap() }

/// 用户在当前项目这一栏里聊过一轮，返回那条会话的编号。
fn chat_in(side:usize)->u32 {
    let n=current().unwrap().panes[side].inspect(|a|{ talked(a); a.chat.number });
    follow();
    n
}

#[test]
fn clicking_the_empty_team_column_before_leaving_does_not_hide_the_chat() {
    let mut t=Trip::new(true);
    // 聊过的和刚打开还没聊的都一样。
    for (project,talk) in [(1,true),(2,false)] {
        t.go(project);
        let number=if talk { chat_in(0) } else { front() };
        // 右边是队友栏的分工说明，点一下空白处再走。
        let right=current().unwrap().panes[1];
        right.draw();
        assert!(on(right) && right.inspect(|a|a.board()));
        let (x,y)=right.inspect(|a|((a.size.0/2) as i32,(a.size.1-60) as i32));
        right.click(x,y);
        assert_eq!((panes::side(),columns::lead()),(1,Some(0)));
        t.go(0);
        t.go(project);
        assert_eq!((front(),columns::lead()),(number,Some(0)));
    }
}

#[test]
fn a_restart_keeps_every_project_on_its_own_chat() {
    let mut t=Trip::new(true);
    // 另一个项目打开了还没聊，项目 1 聊在左栏，项目 2 的会话都在右栏，人停在项目 2。
    let idle=t.home.join("assets");
    activate(&idle).unwrap();
    follow();
    let zero=front();
    t.go(1);
    let one=chat_in(0);
    t.go(2);
    let [left,right]=current().unwrap().panes;
    for p in [left,right] { p.inspect(|a|a.chat.flow=None); }
    panes::locate(1);
    let two=chat_in(1);
    assert_eq!(front(),two);
    t.restart();
    assert_eq!((front(),panes::side()),(two,1),"人停在的项目");
    t.go(1);
    assert_eq!(front(),one,"重启后第一次回到的项目");
    let [left,_]=current().unwrap().panes;
    left.inspect(|a|assert!((0..=a.sessions.others.len()).all(|i|a.slot(i).explicit),"没有凭空多出来的"));
    activate(&idle).unwrap();
    follow();
    assert_eq!((front(),panes::side()),(zero,0),"还没聊过的也是原来那条");
    t.go(2);
    assert_eq!(front(),two);
}

/// 0.6 存下的现场没写主对话在哪一栏，光标又停在空着的队友栏：升级后第一眼也得是聊着的那条。
#[test]
fn a_save_from_the_last_version_opens_on_the_chat_and_not_the_empty_column() {
    let mut t=Trip::new(true);
    let number=chat_in(0);
    let saved=restore::snapshot().unwrap();
    let old=saved.replacen(r#""focus":0"#,r#""focus":1"#,1).replacen(r#""side":0,"#,"",1);
    assert_eq!(old.len()+r#""side":0,"#.len(),saved.len());
    t.reopen(&old);
    assert_eq!((front(),panes::side(),columns::lead()),(number,0,Some(0)));
}

/// 上次停在的项目文件夹没了，先看到的是第一个项目最前面那条，不是右栏垫着的。
#[test]
fn a_missing_folder_does_not_leave_the_right_column_in_front() {
    let mut t=Trip::new(true);
    chat_in(0);
    let saved=restore::snapshot().unwrap();
    let dir=crate::json::quote(&t.home.to_string_lossy());
    let gone=saved.replacen(&format!(r#""selected":{dir}"#),r#""selected":"C:\\没有这个目录""#,1).replacen(r#""focus":0"#,r#""focus":1"#,1);
    assert!(gone.contains("没有这个目录") && gone.contains(r#""focus":1"#));
    t.reopen(&gone);
    assert_eq!(panes::side(),0);
}

/// 只有眼前那条会话替用户打开 CLI。别的项目里停在 CLI 的，等去到那里再开。
#[test]
fn a_restart_opens_no_cli_in_projects_out_of_sight() {
    let mut t=Trip::new(true);
    choose(&["Claude","Codex"]);
    sidebar::remember_face(true);
    for n in [1,2] {
        t.go(n);
        assert_eq!(current().unwrap().panes[0].inspect(|a|(a.chat.terminal.is_some(),a.slot(1).terminal.is_some())),(true,false));
    }
    t.go(0);
    t.restart();
    assert_eq!(crate::window::terminal::tests::staged().len(),0,"还没去的项目不开");
    t.go(1);
    assert_eq!(current().unwrap().panes[0].inspect(|a|(a.chat.terminal.is_some(),a.slot(1).terminal.is_some())),(true,false));
}

/// 会话分到两个窗口的，重开后两边还是各自那条，没有被收到一边去。
#[test]
fn two_windows_keep_their_own_chats_after_a_restart() {
    let mut t=Trip::new(true);
    screens::switch(screens::Mode::Chats).unwrap();
    let pair=current().unwrap().panes;
    for p in pair { p.inspect(|a|a.chat.flow=None); }
    let was=[chat_in(0),chat_in(1)];
    t.restart();
    assert!(screens::mode()==screens::Mode::Chats);
    assert_eq!(current().unwrap().panes.map(|p|p.inspect(|a|(a.chat.number,a.sessions.others.len()))),was.map(|n|(n,0)));
    // 新项目选的两家各占一个窗口，没有哪一家被分工说明盖住。
    choose(&["Claude","Codex"]);
    sidebar::remember_flow(Some(Flow::Auto));
    t.go(1);
    assert_eq!(current().unwrap().panes.map(|p|p.inspect(|a|(a.chat.agent(),a.board()))),[("Claude",false),("Codex",false)]);
}

/// 窗口窄到只放得下一栏时，看着队友栏离开，回来先看到主对话。
#[test]
fn a_narrow_window_comes_back_to_the_main_chat() {
    let mut t=Trip::new(true);
    t.go(1);
    let number=chat_in(0);
    let resize=|t:&Trip,w:i32|{ unsafe { SetWindowPos(t.window.as_ref().unwrap().0,None,0,0,w,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); } let _=screens::resize(); follow(); };
    for hired in [false,true] {
        resize(&t,1500);
        if hired { assert!(hire(current().unwrap().panes,0,1)); follow(); }
        resize(&t,820);
        columns::open_team();
        assert_eq!((panes::side(),in_sight(number)),(1,false));
        t.go(0);
        t.go(1);
        assert_eq!(front(),number,"{hired}");
    }
}

/// 换到一条还没派过活的主对话，点一下队友栏的说明，眼前还是它，不会翻回派过活的那条。
#[test]
fn clicking_the_board_keeps_the_main_chat_in_front() {
    let mut t=Trip::new(true);
    let pair=current().unwrap().panes;
    let first=chat_in(0);
    assert!(hire(pair,0,1));
    follow();
    pair[0].inspect(|a|{ assert!(a.add_agent("Claude",crate::window::sessions::Mode::Full)); a.chat.flow=Some(Flow::Auto); talked(a); });
    follow();
    let second=front();
    assert_ne!(first,second);
    pair[1].draw();
    assert!(on(pair[1]) && pair[1].inspect(|a|a.board()));
    let (x,y)=pair[1].inspect(|a|((a.size.0/2) as i32,(a.size.1-60) as i32));
    pair[1].click(x,y);
    follow();
    assert_eq!(front(),second);
    t.go(1);
    t.go(0);
    assert_eq!(front(),second);
}

/// 团队用完切回单人，再点以前的回执：会话跟着换栏，队友照样打得开，之后再用团队也照常分栏。
#[test]
fn an_old_receipt_opens_its_teammate_after_going_back_to_solo() {
    let _t=Trip::new(true);
    let pair=current().unwrap().panes;
    let lead=chat_in(0);
    assert!(hire(pair,0,1));
    let key=pair[0].inspect(|a|{ a.chat.flow=None; a.chat.key });
    follow();
    assert_eq!((front(),columns::lead()),(lead,None));
    // 以前收起过队友栏也一样，点了回执就两条并排。
    columns::keep_folded(key);
    relay::visit_history(pair[0].hwnd,key,0,0);
    assert!(columns::split()==Some(true) && in_sight(lead),"主对话也看得到");
    let seen=current().unwrap().panes.into_iter().find_map(|p|p.inspect(|a|(on(p) && !a.board() && a.chat.relay.background()).then_some(a.chat.agent())));
    assert_eq!(seen,Some("Codex"),"队友打开了");
    // 回到原来那条，再切到团队，主对话和队友栏照常分开。
    let home=current().unwrap().panes.into_iter().find(|p|p.inspect(|a|a.find_key(key).is_some())).unwrap();
    home.inspect(|a|{ let i=a.find_key(key).unwrap(); a.select_slot(i); a.chat.flow=Some(Flow::Auto); });
    panes::locate(home.inspect(|a|a.side));
    follow();
    assert!(columns::lead().is_some(),"分栏没有卡住");
}

/// 选好要开的几家，拖标签的时候都留着，让开的只有垫着的那条。
#[test]
fn dragging_a_tab_keeps_the_chosen_blank_ones() {
    let mut t=Trip::new(false);
    sidebar::remember_flow(None);
    t.go(1);
    assert_eq!((tabs(0),tabs(1)),(vec!["Claude","Codex"],vec!["Gemini"]));
    let [left,right]=current().unwrap().panes;
    for p in [left,right] { p.inspect(|a|for i in 0..=a.sessions.others.len() { a.slot_mut(i).flow=None; }); }
    chat_in(0);
    let key=right.inspect(|a|a.chat.key);
    columns::drop_tab(right.hwnd,key,false);
    assert_eq!(tabs(0),["Claude","Codex","Gemini"]);
    // 分出去的那条搬到垫着的那条上，垫着的让开。
    let key=left.inspect(|a|a.slot(0).key);
    columns::drop_tab(left.hwnd,key,true);
    assert_eq!((tabs(0),tabs(1)),(vec!["Codex","Gemini"],vec!["Claude"]));
}

/// 空着的那一栏垫的也是选好的第一家，权限跟着设置走，不冒出只读的 Codex。
#[test]
fn an_empty_column_is_backed_by_the_first_chosen_client() {
    let mut t=Trip::new(true);
    choose(&["Claude"]);
    sidebar::remember_permission(Permission::Full);
    let back=|side:usize|current().unwrap().panes[side].inspect(|a|(a.chat.agent(),a.chat.access,a.chat.explicit,a.sessions.others.len()));
    let want=("Claude",Permission::Full,false,0);
    t.go(1);
    chat_in(0);
    assert_eq!(back(1),want,"刚打开");
    t.restart();
    assert_eq!(back(1),want,"重启后");
    // 右栏聊着的收回左栏，空出来的那一栏也一样。
    t.columns(false);
    let [_,right]=current().unwrap().panes;
    right.inspect(|a|{ assert!(a.add_agent("Gemini",crate::window::sessions::Mode::Full)); a.chat.flow=None; talked(a); });
    panes::locate(0);
    t.columns(true);
    follow();
    assert_eq!(back(1),want,"收回一栏后");
}

/// 后台项目里关掉了最后一个标签，不影响眼前这个项目怎么分栏。
#[test]
fn a_tab_closing_in_another_project_does_not_merge_this_one() {
    let mut t=Trip::new(false);
    sidebar::remember_flow(None);
    choose(&["Claude","Codex"]);
    t.go(1);
    let right=current().unwrap().panes[1];
    choose(&["Claude"]);
    t.go(2);
    chat_in(0);
    right.inspect(|a|{ let i=a.sessions.active; a.remove_slot(i,false); });
    follow();
    assert!(!screens::prefers_single());
}

/// 两栏时回到项目，光标回到上次用的那一栏，不会落到旁边空着的标签里。
#[test]
fn two_columns_come_back_to_the_column_last_used() {
    let mut t=Trip::new(false);
    sidebar::remember_flow(None);
    for (project,side) in [(1,1),(2,0)] {
        t.go(project);
        panes::locate(side);
        chat_in(side);
    }
    t.go(1);
    assert_eq!(panes::side(),1);
    t.go(2);
    assert_eq!(panes::side(),0);
}

#[test]
fn a_front_chat_that_was_not_saved_gives_way_to_an_earlier_one() {
    let mut t=Trip::new(true);
    t.go(1);
    let number=chat_in(0);
    let left=current().unwrap().panes[0];
    // 临时会话在前面，退出时不存。
    left.inspect(|a|{ assert!(a.add_agent("Codex",crate::window::sessions::Mode::Temporary)); a.chat.turn=1; });
    follow();
    let tabs=left.inspect(|a|a.sessions.others.len());
    t.restart();
    assert_eq!(front(),number);
    current().unwrap().panes[0].inspect(|a|assert_eq!(a.sessions.others.len()+1,tabs,"少了那条临时的，没有补新的"));
}

/// 当前项目这一栏的标签，按顺序。
fn tabs(side:usize)->Vec<&'static str> { current().unwrap().panes[side].inspect(|a|(0..=a.sessions.others.len()).map(|i|a.slot(i).agent()).collect()) }

fn choose(list:&[&'static str]) {
    use sidebar::settings::{set,Setting::Starter};
    let now=sidebar::starters();
    for a in list.iter().filter(|a|!now.contains(a)) { set(Starter(a)); }
    for a in now { if !list.contains(&a) { set(Starter(a)); } }
    // 重新点一遍，先后就按点的顺序来。
    for a in &list[1..] { set(Starter(a)); set(Starter(a)); }
    assert_eq!(sidebar::starters(),list);
}

#[test]
fn a_new_project_opens_the_chosen_clients_with_the_first_in_front() {
    let mut t=Trip::new(true);
    t.go(1);
    assert_eq!(tabs(0),["Claude","Codex","Gemini"],"没选过的三家都开");
    assert_eq!(current().unwrap().panes[0].inspect(|a|(0..3).map(|i|a.slot(i).number).collect::<Vec<_>>()),[1,2,3],"编号按先后排");
    choose(&["Codex"]);
    t.go(2);
    assert_eq!((tabs(0),front()),(vec!["Codex"],current().unwrap().panes[0].inspect(|a|a.chat.number)));
    current().unwrap().panes[0].inspect(|a|assert!(a.chat.access==Permission::Full && a.chat.explicit && a.chat.terminal.is_none()));
    // 早就开过的项目不跟着变。
    t.go(1);
    assert_eq!(tabs(0),["Claude","Codex","Gemini"]);
    // 按点的先后排，平时用 CLI 的直接开在 CLI 那一面，后面的等点到再开。
    choose(&["Gemini","Claude"]);
    sidebar::remember_face(true);
    sidebar::remember_permission(Permission::Review);
    activate(&t.home.join("assets")).unwrap();
    follow();
    assert_eq!(tabs(0),["Gemini","Claude"]);
    current().unwrap().panes[0].inspect(|a|{
        assert_eq!((a.sessions.active,a.chat.access),(0,Permission::Review));
        assert!(a.cli_visible() && a.chat.terminal.is_some() && a.slot(1).terminal.is_none());
        a.select_slot(1);
        assert!(a.cli_visible() && a.chat.terminal.is_some());
    });
    // 两栏并排时最后一家放右栏。只选一家时右栏垫的也是它，不冒出没选的。
    t.columns(false);
    sidebar::remember_face(false);
    activate(&t.home.join("scripts")).unwrap();
    assert_eq!((tabs(0),tabs(1)),(vec!["Gemini"],vec!["Claude"]));
    choose(&["Claude"]);
    activate(&t.home.join("target")).unwrap();
    assert_eq!((tabs(0),tabs(1)),(vec!["Claude"],vec!["Claude"]));
    // 垫着的那条没用过，新开一条就换掉它。
    current().unwrap().panes[1].inspect(|a|assert!(a.add_agent("Codex",crate::window::sessions::Mode::Full)));
    assert_eq!(tabs(1),["Codex"]);
}

#[test]
fn a_project_whose_chats_were_all_closed_does_not_get_a_new_set() {
    let mut t=Trip::new(true);
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir.0).unwrap();
    restore::catalog::set_folder(Some(dir.0.clone()));
    sidebar::remember_face(true);
    restore::catalog::insert_for_test(&t.dir(1),0,"Codex","0198-old","以前聊过的",1,"{}");
    t.go(1);
    assert_eq!(tabs(0),["Claude"]);
    current().unwrap().panes[0].inspect(|a|{
        assert!(a.chat.terminal.is_none() && !a.cli_visible(),"不替用户打开 CLI");
        assert!(a.info.contains("会话"),"{}",a.info);
    });
    t.restart();
    assert_eq!(tabs(0),["Claude"]);
    current().unwrap().panes[0].inspect(|a|assert!(a.info.contains("会话"),"重开后也写明：{}",a.info));
    sidebar::remember_face(false);
    // 标签全关掉以后补上的空白会话，也是选的第一家。旧会话重新打开，补的那条就让开。
    choose(&["Gemini"]);
    current().unwrap().panes[0].inspect(|a|{
        a.close_slot(0);
        assert_eq!((a.sessions.others.len(),a.chat.agent()),(0,"Gemini"));
        assert!(a.add_agent("Codex",crate::window::sessions::Mode::Full));
        talked(a);
        a.close_slot(0);
        assert_eq!(a.chat.agent(),"Codex","再点一次才关");
        a.close_slot(0);
        assert_eq!((a.sessions.others.len(),a.chat.agent()),(0,"Gemini"));
        a.reopen_tab();
        assert_eq!((a.sessions.others.len(),a.chat.agent()),(0,"Codex"));
    });
}

#[test]
fn whatever_happened_before_leaving_the_same_chat_comes_back() {
    let (from,to)=std::env::var("DECKLINE_WALK").ok().and_then(|s|{ let (a,b)=s.split_once('-')?; Some((a.parse().ok()?,b.parse().ok()?)) }).unwrap_or((0,8));
    let bad=(from..to).filter_map(|seed|Some(format!("第 {seed} 次：{}",walk(seed,40,seed%4!=3)?.join(" > ")))).collect::<Vec<_>>();
    assert!(bad.is_empty(),"{}",bad.join("\n"));
}
