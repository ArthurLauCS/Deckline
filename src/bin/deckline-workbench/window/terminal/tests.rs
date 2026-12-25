use super::*;
use std::process::Command;

fn read(screen:&mut Screen,output:&mut impl std::io::Read,pty:&mut pty::Pty,until:&str)->String {
    let mut buf=[0;4096];
    for _ in 0..200 {
        let n=output.read(&mut buf).unwrap();
        if n==0 { break }
        let reply=screen.feed(&buf[..n]);
        if !reply.bytes.is_empty() { pty.write(&reply.bytes).unwrap(); }
        if screen.text().contains(until) { return screen.text() }
    }
    panic!("没有等到 {until}：{}",screen.text());
}

#[test]
fn real_terminal_round_trip_resizes_and_exits() {
    let mut cmd=Command::new(std::env::var_os("ComSpec").unwrap());
    cmd.args(["/d","/q","/k","echo DECKLINE_READY"]);
    let (mut pty,mut out)=pty::Pty::open(&cmd,&std::env::temp_dir(),(80,24)).unwrap();
    let mut screen=Screen::new();
    read(&mut screen,&mut out,&mut pty,"DECKLINE_READY");
    let fonts=Rc::new(Fonts::new().unwrap());
    pty.resize(screen.fit(&fonts,810.,550.).unwrap().unwrap());
    let typed=screen.paste("echo 中文往返 %COMSPEC%");
    pty.write(&typed).unwrap();
    pty.write(&screen.key(13,false,false,false).unwrap()).unwrap();
    let text=read(&mut screen,&mut out,&mut pty,"中文往返 C:");
    assert!(text.to_lowercase().contains("cmd.exe"),"{text}");
    pty.write(b"exit 0\r").unwrap();
    let end=Instant::now()+Duration::from_secs(5);
    while pty.exited().is_none() { assert!(Instant::now()<end); thread::sleep(Duration::from_millis(20)); }
    assert_eq!(pty.exited(),Some(0));
}

/// 一栏里正开着一条 CLI，返回窗口、送输出的一端和收输入的一端。
fn opened(state:State)->(HWND,App,SyncSender<Output>,Receiver<Input>) {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (tx,sent)=attach(&mut a,state);
    (hwnd,a,tx,sent)
}

impl Terminal { pub(in crate::window) fn show_for_test(&mut self,text:&str) { self.screen.feed(text.as_bytes()); } }

/// 给这一栏接上一个空闲的假 CLI，认得整段粘贴，返回读出它收到了什么的函数。
pub(in crate::window) fn idle_cli(a:&mut App)->impl FnMut()->String + use<> {
    let read=plain_cli(a);
    a.chat.terminal.as_mut().unwrap().screen.feed(b"\x1b[?2004h> ");
    read
}

/// 同上，但不认整段粘贴，换行会被当成提交。
pub(in crate::window) fn plain_cli(a:&mut App)->impl FnMut()->String + use<> {
    let (tx,sent)=attach(a,State::Idle);
    move ||{
        let _keep=&tx;
        sent.try_iter().filter_map(|i|match i { Input::Write(data)=>Some(String::from_utf8_lossy(&data).into_owned()),_=>None }).collect()
    }
}

fn attach(a:&mut App,state:State)->(SyncSender<Output>,Receiver<Input>) {
    a.chat.temporary=false;
    let (tx,output)=mpsc::sync_channel(8);
    let (input,sent)=mpsc::sync_channel(8);
    let out=Out { tx:tx.clone(),hwnd:Default::default(),key:std::sync::Arc::new(a.chat.key.into()),posted:Default::default() };
    a.chat.terminal=Some(Terminal { agent:"Codex",screen:Screen::new(),input,output,out,state,viewing_chat:false,closing:false,unseen:false,since:Instant::now(),
        asking:false,ready:false,asked:false,background:false,warned:false,typed:None,sent:None,setup:(a.chat.flow,a.chat.meter.next.clone()),then_remove:false,handled:false,
        pastes:Vec::new(),seen:Composed::default(),question:String::new(),orders:0,called:String::new(),kept:None,refill:None,hired:false,touched:false,again:false,asks:0 });
    (tx,sent)
}

thread_local! { static STAGE:RefCell<Option<Vec<Fake>>>=const { RefCell::new(None) }; }
/// 从这里起，工作台自己开的 CLI 都换成假的，用 `staged` 取出来。
pub(in crate::window) fn stage_clis() { STAGE.set(Some(Vec::new())); }
pub(in crate::window) fn staged()->Vec<Fake> { STAGE.with_borrow_mut(|s|s.as_mut().map(std::mem::take).unwrap_or_default()) }
pub(super) fn stage(out:&Out,key:u64,rx:Receiver<Input>)->Option<Receiver<Input>> {
    STAGE.with_borrow_mut(|s|match s { Some(list)=>{ list.push(Fake { tx:out.tx.clone(),sent:rx,key }); None } None=>Some(rx) })
}

/// 过几秒再看一眼要放进 CLI 的活。
pub(in crate::window) fn nudge(a:&mut App) {
    for c in std::iter::once(&mut a.chat).chain(&mut a.sessions.others) {
        let Some(e)=&mut c.errand else { continue };
        let end=Instant::now()+Duration::from_secs(20);
        while e.before.as_ref().is_some_and(|b|!b.is_finished()) && Instant::now()<end { thread::sleep(Duration::from_millis(5)); }
        e.at=Instant::now().checked_sub(Duration::from_secs(7)).unwrap();
    }
    a.press_enter();
}

/// 当成已经闲着等了一分多钟。
pub(in crate::window) fn wait_long(a:&mut App) {
    for c in std::iter::once(&mut a.chat).chain(&mut a.sessions.others) {
        if let Some(e)=&mut c.errand { e.still=Instant::now().checked_sub(Duration::from_secs(STUCK+1)).unwrap(); }
    }
    a.press_enter();
}

/// 当成 CLI 打开了好几分钟还没打开。
pub(in crate::window) fn open_forever(a:&mut App) {
    for c in std::iter::once(&mut a.chat).chain(&mut a.sessions.others) { if let Some(e)=&mut c.errand { e.at=Instant::now().checked_sub(Duration::from_secs(3*STUCK+1)).unwrap(); } }
    a.press_enter();
}

/// 用户在这个 CLI 的输入框里动了手。
pub(in crate::window) fn by_hand(a:&mut App,key:u64) { let n=a.find_key(key).unwrap(); a.slot_mut(n).terminal.as_mut().unwrap().by_hand(); }

/// 假 CLI 的程序这一端，按顺序报出状态，界面照真的处理。
pub(in crate::window) struct Fake { tx:SyncSender<Output>,sent:Receiver<Input>,key:u64 }
pub(in crate::window) fn fake_cli(a:&mut App)->Fake {
    let (tx,sent)=attach(a,State::Idle);
    Fake { tx,sent,key:a.chat.key }
}
impl Fake {
    /// 开着它的那条会话。
    pub(in crate::window) fn key(&self)->u64 { self.key }
    fn tell(&self,a:&mut App,items:Vec<Output>) {
        for o in items { self.tx.send(o).unwrap(); }
        let key=a.slot(a.find_key(self.key).unwrap()).key;
        a.cli_output(key);
    }
    pub(in crate::window) fn ask(&self,a:&mut App,q:&str) { self.tell(a,vec![Output::Asked(q.into()),Output::State(State::Busy)]); }
    /// 队长用小工具派了一张单。
    pub(in crate::window) fn order(&self,a:&mut App,o:crate::ask::Order) { self.tell(a,vec![Output::Order(o)]); }
    pub(in crate::window) fn menu(&self,a:&mut App) { self.tell(a,vec![Output::State(State::Menu)]); }
    pub(in crate::window) fn wait(&self,a:&mut App) { self.tell(a,vec![Output::State(State::Waiting)]); }
    /// 打开好了，输入框空着，认得整段粘贴。
    pub(in crate::window) fn ready(&self,a:&mut App) { self.tell(a,vec![Output::State(State::Idle),Output::Bytes(format!("\x1b[?2004h{}",boxed("")).into_bytes())]); }
    /// 换一个问题开始答，之后答完、闲下来。
    pub(in crate::window) fn answers(&self,a:&mut App,question:&str,last:&str) {
        self.ask(a,question);
        self.tell(a,vec![Output::Said(Said { last:last.into(),whole:true,question:question.into(),..Default::default() }),Output::Turn,Output::State(State::Idle)]);
    }
    /// 收下派来的一步：任务书进了输入框，看稳了才按回车，然后开始做。返回收到的任务书。
    pub(in crate::window) fn takes(&self,a:&mut App)->String {
        // 上一步补按的回车不算这一步的。
        self.got();
        self.ready(a);
        nudge(a);
        let text=self.got().concat();
        assert!(text.contains("\x1b[200~") && !text.contains('\r'),"先放进输入框，不急着发：{text}");
        self.boxed(a,"[Pasted text #1 +9 lines]");
        nudge(a);
        nudge(a);
        assert_eq!(self.got(),["\r"]);
        nudge(a);
        self.boxed(a,"");
        self.ask(a,"任务书");
        text
    }
    pub(in crate::window) fn boxed(&self,a:&mut App,text:&str) { self.screen(a,&boxed(text)); }
    /// 这一轮答完，最后说的是 `last`，之前说过 `earlier`。`whole` 为假是被打断的。
    pub(in crate::window) fn says(&self,a:&mut App,earlier:&str,last:&str,whole:bool) {
        self.tell(a,vec![Output::Said(Said { last:last.into(),earlier:earlier.into(),whole,..Default::default() }),Output::Turn,Output::State(State::Idle)]);
    }
    pub(in crate::window) fn dies(&self,a:&mut App) { self.tell(a,vec![Output::End(Err("CLI 没了".into()))]); }
    /// 按工作台的要求关掉了。
    pub(in crate::window) fn closes(&self,a:&mut App) { self.tell(a,vec![Output::End(Ok(Vec::new()))]); }
    pub(in crate::window) fn finish(&self,a:&mut App) { self.tell(a,vec![Output::Turn,Output::State(State::Idle)]); }
    pub(in crate::window) fn leave_running(&self,a:&mut App,on:bool) { self.tell(a,vec![Output::Background(on)]); }
    pub(in crate::window) fn screen(&self,a:&mut App,text:&str) { self.tell(a,vec![Output::Bytes(text.as_bytes().to_vec())]); }
    /// CLI 里换了会话。之后的输出送到新页签。
    pub(in crate::window) fn moves(&mut self,a:&mut App,id:&str) {
        self.tell(a,vec![Output::Moved(id.into(),PathBuf::new(),Vec::new())]);
        self.key=(0..=a.sessions.others.len()).map(|i|a.slot(i)).find(|c|c.terminal.is_some()).unwrap().key;
    }
    /// 收到的命令和文字，`关闭` 是要它退出。
    pub(in crate::window) fn got(&self)->Vec<String> {
        self.sent.try_iter().filter_map(|i|match i { Input::Write(d)=>Some(String::from_utf8_lossy(&d).into_owned()),Input::Submit(s)=>Some(format!("输入 {s}")),Input::Close=>Some("关闭".into()),_=>None }).collect()
    }
}

fn end(hwnd:HWND,a:App) { drop(a); unsafe { DestroyWindow(hwnd).unwrap(); } }

#[test]
fn cli_stays_open_while_the_chat_is_shown() {
    let (hwnd,mut a,tx,sent)=opened(State::Opening);
    a.draft.replace("没发完的话");
    tx.send(Output::Bytes("\x1b[38;2;215;119;87m● 你好\x1b[0m ready".as_bytes().to_vec())).unwrap();
    tx.send(Output::State(State::Busy)).unwrap();
    let key=a.chat.key;
    assert!(a.cli_output(key) && a.cli_visible());
    a.draw(hwnd).unwrap();
    assert!(matches!(sent.try_recv(),Ok(Input::Resize(_))));
    // 正在回答时切回聊天：不打断；答完也不关，再切过去还是原来那一个。
    a.toggle_cli();
    assert!(!a.cli_visible() && a.info.contains("CLI"));
    a.draw(hwnd).unwrap();
    tx.send(Output::State(State::Idle)).unwrap();
    a.cli_output(key);
    assert!(sent.try_recv().is_err() && a.chat.terminal.is_some() && !a.chat.loading);
    a.toggle_cli();
    assert!(a.cli_visible() && !a.chat.cli_wait);
    // 换过协作方式的要重开才生效。
    a.toggle_cli();
    a.chat.flow=Some(crate::profile::Flow::Review);
    a.toggle_cli();
    assert!(a.chat.cli_wait && matches!(sent.try_recv(),Ok(Input::Close)));
    end(hwnd,a);
}

/// 画一个和真的一样的输入框，光标停在里面。
fn boxed(text:&str)->String { let line="─".repeat(20); format!("\x1b[H\x1b[2J{line}\r\n❯ {text}\r\n{line}\r\n  状态\x1b[2A\r") }

#[test]
fn unsent_text_survives_every_way_the_cli_is_closed() {
    let (hwnd,mut a,tx,sent)=opened(State::Idle);
    let key=a.chat.key;
    let say=|a:&mut App,o|{ tx.send(o).unwrap(); a.cli_output(key); };
    say(&mut a,Output::Bytes(format!("\x1b[?2004h{}",boxed("修一下登录页")).into_bytes()));
    assert_eq!(a.chat.cli_unsent(),"修一下登录页");
    // 换型号要重开：停在 CLI 那一面，画面留着，没发的字记下来。
    a.chat.meter.next=Some(crate::codex::usage::Settings { model:"gpt-x".into(),effort:"high".into() });
    assert!(a.cli_pending() && matches!(sent.try_recv(),Ok(Input::Close)));
    say(&mut a,Output::End(Ok(Vec::new())));
    assert!(a.chat.terminal.is_none() && a.cli_visible() && a.chat.cli_wait && a.chat.cli_draft=="修一下登录页");
    a.draw(hwnd).unwrap();
    // 再点一次「聊天」才回聊天，字还在。
    a.toggle_cli();
    assert!(!a.cli_visible() && !a.chat.cli_wait && a.chat.cli_draft=="修一下登录页");
    // 新开的 CLI 能输入了就放回去，只放一次，不提交。
    let (tx,sent)=attach(&mut a,State::Opening);
    a.chat.terminal.as_mut().unwrap().refill=Some((std::mem::take(&mut a.chat.cli_draft),0,Instant::now()));
    assert_eq!(a.chat.cli_unsent(),"修一下登录页");
    tx.send(Output::Bytes(format!("\x1b[?2004h{}",boxed("")).into_bytes())).unwrap();
    a.cli_output(key);
    assert!(sent.try_recv().is_err(),"还没准备好就先不放");
    tx.send(Output::State(State::Idle)).unwrap();
    a.cli_output(key);
    assert!(matches!(sent.try_recv(),Ok(Input::Write(d)) if d=="\x1b[200~修一下登录页\x1b[201~".as_bytes()));
    tx.send(Output::Bytes(boxed("修一下登录页").into_bytes())).unwrap();
    a.cli_output(key);
    a.press_enter();
    assert!(sent.try_recv().is_err() && a.chat.cli_unsent()=="修一下登录页");
    end(hwnd,a);
}

#[test]
fn long_pastes_shown_as_a_placeholder_are_kept_in_full() {
    let long=(0..40).map(|i|format!("line {i}")).collect::<Vec<_>>().join("\n");
    let pastes=vec!["a\nb".to_owned(),long.clone()];
    assert_eq!(unfold("[Pasted text #2 +39 lines]后面再打字",&pastes),format!("{long}后面再打字"));
    assert_eq!(unfold("[Pasted text #1 +40 lines]",&pastes),long);
    assert_eq!(unfold(&format!("看 [Pasted Content {} chars] 这段",long.chars().count()),&pastes),format!("看 {long} 这段"));
    assert_eq!(unfold("[Pasted text #9 +7 lines]",&pastes),"[Pasted text #9 +7 lines]");
    // 框里只看得到后半截，用原文接上前面。
    let tail=long.split_once("\nline 20").unwrap().1;
    assert_eq!(whole(&Composed { text:format!("line 20{tail}再打字"),part:true,image:false },&pastes),format!("{long}再打字"));
}

#[test]
fn the_cli_page_stays_when_the_cli_exits_or_a_tool_is_clicked() {
    let (hwnd,mut a,tx,sent)=opened(State::Idle);
    a.size=(1200,800);
    let key=a.chat.key;
    a.draw(hwnd).unwrap();
    while sent.try_recv().is_ok() {}
    let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
    let at=|a:&App,[x,y,bw,bh]:[f32;4]|LPARAM((((y+bh*0.5)*a.scale) as isize)<<16 | ((x+bw*0.5)*a.scale) as isize);
    // 查找和「⋯」都不再翻回聊天，底栏的型号、团队按钮在 CLI 里也能点开。
    for hit in [tabs::Hit::Search,tabs::Hit::More] {
        let lp=at(&a,a.header_layout(w).area(hit));
        assert!(a.cli_message(WM_LBUTTONDOWN,WPARAM(0),lp).is_none());
        a.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),lp);
        assert!(a.cli_visible());
    }
    assert!(a.commands_visible() && a.sessions.search_open);
    a.draw(hwnd).unwrap();
    a.commands.open=false;
    a.hide_search();
    let lp=at(&a,[12.,h-28.,80.,24.]);
    assert!(a.cli_message(WM_LBUTTONDOWN,WPARAM(0),lp).is_none());
    a.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),lp);
    assert!(a.chat.meter.open() && a.cli_visible());
    a.draw(hwnd).unwrap();
    while sent.try_recv().is_ok() {}
    // 面板开着时按键归面板，不会打进 CLI。
    assert!(a.cli_message(WM_KEYDOWN,WPARAM(27),LPARAM(0)).is_none() && sent.try_recv().is_err());
    a.chat.meter.close();
    // CLI 自己退出：停在最后的画面，写明怎么接着用。
    tx.send(Output::End(Ok(Vec::new()))).unwrap();
    a.cli_output(key);
    assert!(a.chat.terminal.is_none() && a.cli_visible() && a.chat.cli_left.as_ref().unwrap().note.contains("Codex"));
    a.draw(hwnd).unwrap();
    assert!(a.cli_message(WM_CHAR,WPARAM('a' as usize),LPARAM(0)).is_some() && a.draft.text().is_empty());
    a.toggle_cli();
    assert!(!a.cli_visible() && a.chat.cli_left.is_none());
    end(hwnd,a);
}

#[test]
fn new_answers_reach_the_chat_only_after_the_turn_ends() {
    let (hwnd,mut a,tx,sent)=opened(State::Busy);
    let key=a.chat.key;
    a.chat.id="11111111-2222-4333-8444-555555555555".into();
    tx.send(Output::Turn).unwrap();
    a.cli_output(key);
    assert!(!a.chat.cold);
    a.toggle_cli();
    assert!(!a.chat.cold);
    tx.send(Output::State(State::Idle)).unwrap();
    a.cli_output(key);
    assert!(a.chat.cold && a.chat.terminal.is_some() && sent.try_recv().is_err());
    end(hwnd,a);
}

#[test]
fn tabs_can_be_changed_while_the_cli_is_open() {
    let (hwnd,mut a,_tx,sent)=opened(State::Busy);
    let key=a.chat.key;
    a.draw(hwnd).unwrap();
    while sent.try_recv().is_ok() {}
    assert!(a.create_slot());
    assert!(a.chat.key!=key && !a.cli_visible() && a.sessions.others.len()==1);
    a.draw(hwnd).unwrap();
    // 回到原来的标签，CLI 还停在原处，按键照样送进去。
    let n=a.find_key(key).unwrap();
    a.select_slot(n);
    assert!(a.chat.key==key && a.cli_visible());
    a.draw(hwnd).unwrap();
    assert!(a.cli_message(WM_CHAR,WPARAM('a' as usize),LPARAM(0)).is_some());
    assert!(matches!(sent.try_recv(),Ok(Input::Write(d)) if d==b"a"));
    // 点标签行交给工作台，点面板里面归 CLI；上一次按下没等到松开也不会卡住标签行。
    let at=|x:f32,y:f32|LPARAM(((y*a.scale) as isize)<<16 | (x*a.scale) as isize);
    let (header,body)=(at(60.,8.),at(60.,a.header_height()+40.));
    assert!(a.cli_message(WM_MBUTTONDOWN,WPARAM(0),body).is_some());
    assert!(a.cli_message(WM_LBUTTONDOWN,WPARAM(0),header).is_none());
    end(hwnd,a);
}

#[test]
fn sending_from_the_chat_takes_an_idle_cli_back_at_once() {
    let (hwnd,mut a,tx,sent)=opened(State::Busy);
    a.toggle_cli();
    // 正在回答：不打断，也不让聊天同时写。
    assert!(!a.reclaim_cli() && sent.try_recv().is_err());
    tx.send(Output::State(State::Idle)).unwrap();
    let key=a.chat.key;
    a.cli_output(key);
    let worker=thread::spawn(move ||{
        assert!(matches!(sent.recv(),Ok(Input::Close)));
        tx.send(Output::End(Ok(Vec::new()))).unwrap();
    });
    assert!(a.reclaim_cli() && a.chat.terminal.is_none() && !a.chat.cold);
    worker.join().unwrap();
    end(hwnd,a);
}

#[test]
fn a_command_goes_to_the_cli_that_is_already_open() {
    let (hwnd,mut a,_tx,sent)=opened(State::Idle);
    a.toggle_cli();
    a.open_cli(Some("/doctor".into()));
    assert!(a.cli_visible() && matches!(sent.try_recv(),Ok(Input::Write(d)) if d==b"\x15/doctor"));
    // 拖进来的文件把路径放进 CLI 的输入框，带空格的加引号。
    a.give_cli_files(&[PathBuf::from("C:/a b.txt"),PathBuf::from("C:/c.png")]);
    assert!(matches!(sent.try_recv(),Ok(Input::Write(d)) if d==b"\"C:/a b.txt\" C:/c.png "));
    end(hwnd,a);
}

#[test]
fn leaving_while_the_record_is_loading_does_not_lock_the_tabs() {
    let (hwnd,mut a,_tx,_sent)=opened(State::Idle);
    let (_reading,rx)=mpsc::channel();
    a.toggle_cli();
    a.chat.cold=true;
    a.chat.loading=true;
    a.reopening=Some(rx);
    assert!(a.create_slot());
    assert!(a.slot(0).cold && !a.slot(0).loading && a.reopening.is_none());
    end(hwnd,a);
}

#[test]
fn a_forgotten_cli_is_closed_and_comes_back_with_its_tab() {
    let (hwnd,mut a,_tx,sent)=opened(State::Idle);
    let later=|s|Instant::now()+Duration::from_secs(s);
    a.chat.rest_cli(later(10_000),true);
    assert!(sent.try_recv().is_err(),"正在看的 CLI 不收");
    a.toggle_cli();
    a.chat.rest_cli(later(KEEP[0]-5),true);
    assert!(sent.try_recv().is_err());
    a.chat.rest_cli(later(KEEP[0]+5),true);
    assert!(matches!(sent.try_recv(),Ok(Input::Close)) && !a.chat.cli_wait);
    end(hwnd,a);
    let (hwnd,mut a,_tx,sent)=opened(State::Idle);
    assert!(a.create_slot());
    a.slot_mut(0).rest_cli(later(KEEP[0]+5),true);
    assert!(sent.try_recv().is_err());
    a.slot_mut(0).rest_cli(later(KEEP[1]+5),true);
    assert!(matches!(sent.try_recv(),Ok(Input::Close)) && a.slot(0).cli_wait);
    end(hwnd,a);
}

#[test]
fn closing_a_tab_returns_the_cli_session_first() {
    let (hwnd,mut a,tx,sent)=opened(State::Busy);
    let key=a.chat.key;
    // 正在回答时不关，也不打断。
    a.close_slot(0);
    assert!(a.chat.key==key && sent.try_recv().is_err() && a.info.contains("CLI"));
    tx.send(Output::State(State::Idle)).unwrap();
    a.cli_output(key);
    a.close_slot(0);
    assert!(a.chat.key==key && matches!(sent.try_recv(),Ok(Input::Close)));
    tx.send(Output::End(Ok(Vec::new()))).unwrap();
    a.cli_output(key);
    assert!(a.find_key(key).is_none());
    end(hwnd,a);
}

#[test]
fn switching_during_a_turn_waits_and_can_be_cancelled() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.chat.temporary=false;
    a.chat.busy=true;
    a.toggle_cli();
    assert!(a.chat.cli_wait && a.chat.terminal.is_none() && !a.cli_pending());
    a.toggle_cli();
    assert!(!a.chat.cli_wait);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn a_command_is_typed_again_when_lost_and_entered_once_it_is_really_there() {
    let (hwnd,mut a,_tx,sent)=opened(State::Idle);
    let feed=|a:&mut App,s:&str|{ a.chat.terminal.as_mut().unwrap().screen.feed(s.as_bytes()); };
    let got=||match sent.try_recv() { Ok(Input::Write(d))=>String::from_utf8(d).unwrap(),Ok(_)=>"别的".into(),Err(_)=>String::new() };
    feed(&mut a,"─────\r\n› Ask Codex to do anything");
    a.open_cli(Some("/status".into()));
    assert_eq!(got(),"\x15/status");
    // 还没就绪，整个丢了：清空重敲。
    a.press_enter();
    assert_eq!(got(),"\x15/status");
    // 收下了文字，第一下回车没理：再按一次。
    feed(&mut a,"\r\x1b[2K› /status");
    for _ in 0..2 { a.press_enter(); assert_eq!(got(),"\r"); }
    // 执行了，后面出来的选择题不能替用户按。
    feed(&mut a,"\r\x1b[2K› 1. one\r\n  2. two");
    for _ in 0..2 { a.press_enter(); assert_eq!(got(),""); }
    assert!(a.chat.terminal.as_ref().unwrap().sent.is_none());
    end(hwnd,a);
}

#[test]
fn a_command_over_a_half_written_line_is_sent_once_and_the_line_comes_back_after_the_panel() {
    let (hwnd,mut a,tx,sent)=opened(State::Idle);
    let key=a.chat.key;
    let got=||match sent.try_recv() { Ok(Input::Write(d))=>String::from_utf8(d).unwrap(),Ok(_)=>"别的".into(),Err(_)=>String::new() };
    let show=|a:&mut App,s:String|{ tx.send(Output::Bytes(s.into_bytes())).unwrap(); a.cli_output(key); };
    let line="─".repeat(20);
    let boxed=|s:&str|format!("\x1b[2J\x1b[H{line}\r\n› {s}\r\n{line}\x1b[2;{}H",3+s.len());
    show(&mut a,format!("\x1b[?2004h{}",boxed("half")));
    a.open_cli(Some("/status".into()));
    assert_eq!(got(),"\x15/status");
    // 画面一直在刷新，不能每刷一次就重敲一遍。
    for _ in 0..60 { show(&mut a,boxed("half")); }
    assert!(got().is_empty() && a.chat.terminal.as_ref().unwrap().sent.is_some());
    // Codex 在命令后面跟一句灰色说明，也算敲进去了。
    show(&mut a,format!("\x1b[2J\x1b[H{line}\r\n› /status   \x1b[2mshow current session\x1b[0m\r\n{line}\x1b[2;10H"));
    a.press_enter();
    assert_eq!(got(),"\r");
    // 状态页盖住输入框时不贴字，关掉以后才放回。
    show(&mut a,"\x1b[2J\x1b[HSession status\r\nesc close".into());
    for _ in 0..3 { a.press_enter(); assert!(got().is_empty()); }
    assert_eq!(a.chat.cli_unsent(),"half");
    show(&mut a,boxed(""));
    assert_eq!(got(),"\x1b[200~half\x1b[201~");
    end(hwnd,a);
}

/// 用三种权限各开一次真的 CLI，像从聊天点指令那样敲一条只在本地显示的命令，再收回。只读那次顺便换型号和档位。
/// 完整权限那次先在输入框里写半句，命令不能和它连在一起。
fn visit(open:impl Fn(&mut App,Permission),choice:(&str,&str),typed:&str,want:&[&str]) {
    for access in [Permission::Read,Permission::Review,Permission::Full] {
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.switch(true);
        open(&mut a,access);
        assert!(a.chat.access==access && !a.chat.temporary);
        let chosen=access==Permission::Read;
        if chosen { a.chat.meter.next=Some(crate::codex::usage::Settings { model:choice.0.into(),effort:choice.1.into() }); }
        a.size=(1100,760);
        let half=access==Permission::Full;
        a.open_cli((!half).then(||typed.into()));
        let (key,begin)=(a.chat.key,Instant::now());
        if half {
            while begin.elapsed().as_secs()<5 { a.cli_output(key); thread::sleep(Duration::from_millis(15)); }
            a.chat.terminal.as_mut().unwrap().send("HALF-WRITTEN".into());
            while begin.elapsed().as_secs()<6 { a.cli_output(key); thread::sleep(Duration::from_millis(15)); }
            let text=a.chat.terminal.as_ref().unwrap().screen.text();
            assert!(text.contains("HALF-WRITTEN"),"{text}");
            a.open_cli(Some(typed.into()));
        }
        let (mut done,mut tick,mut text,mut shown)=(None,Instant::now(),String::new(),State::Opening);
        while let Some(cli)=&a.chat.terminal {
            if !cli.closing && !cli.screen.blank() { text=cli.screen.text(); }
            if done.is_none() && cli.sent.is_none() && cli.typed.is_none() { done=Some(Instant::now()); }
            // 型号有时要联网取到才显示，最多等 8 秒。
            let ready=want[usize::from(!chosen)..].iter().all(|w|text.to_lowercase().contains(w));
            if done.is_some_and(|t:Instant|t.elapsed().as_millis()>if ready && cli.state!=State::Busy { 1500 } else { 8000 }) && !cli.closing {
                // 自己敲命令打开的面板不算等用户确认。
                assert!(!cli.waiting(),"{access:?} {:?}\n{text}",cli.state);
                shown=cli.state;
                a.chat.terminal.as_mut().unwrap().close();
            }
            if tick.elapsed().as_millis()>700 { tick=Instant::now(); a.press_enter(); }
            a.cli_output(key);
            assert!(begin.elapsed().as_secs()<35,"没有打开、执行或关掉 {access:?}\n{text}");
            thread::sleep(Duration::from_millis(15));
        }
        println!("==== {} {access:?} · {} 毫秒 · {shown:?} {}\n{}",a.chat.agent(),begin.elapsed().as_millis(),a.info,text.lines().filter(|l|!l.trim().is_empty()).map(|l|l.trim_end().chars().take(120).collect::<String>()).collect::<Vec<_>>().join("\n"));
        assert!(a.info.is_empty() && done.is_some());
        let text=text.to_lowercase();
        for w in &want[usize::from(!chosen)..] { assert!(text.contains(w),"{access:?} 里没有 {w}"); }
        assert!(!text.contains("half-written"));
        end(hwnd,a);
    }
}

#[test]
#[ignore="打开实际安装的 Claude 再关掉，不发消息"]
fn installed_claude_runs_a_command_with_every_permission() { visit(|a,p|assert!(a.create_project(p)),("sonnet","low"),"/status",&["sonnet","session id"]); }

#[test]
#[ignore="打开实际安装的 Codex 再关掉，不发消息"]
fn installed_codex_runs_a_command_with_every_permission() {
    visit(|a,p|match p { Permission::Read=>a.fresh(false),Permission::Review=>a.review_thread(),Permission::Full=>a.full_thread() },("gpt-6.3-astra","low"),"/status",&["reasoning low","session status"]);
}

#[test]
#[ignore="让实际安装的 Codex 在「改动前询问」下跑一条高危 Git，会用一轮额度"]
fn installed_codex_cannot_run_risky_git_past_the_workbench() {
    let log=std::env::temp_dir().join(format!("deckline-risky-{}",std::process::id()));
    std::fs::write(&log,"").unwrap();
    // 弹窗换成直接拒绝，不在桌面上弹出来。这条命令真跑了也不改任何东西。
    unsafe { std::env::set_var("DECKLINE_GIT_TEST_DENY",&log); }
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.review_thread();
    a.size=(1100,760);
    a.open_cli(Some("只运行一次 git fetch . --dry-run ，把输出原样告诉我。不要重试，也不要申请额外权限。".into()));
    let (key,begin,mut tick)=(a.chat.key,Instant::now(),Instant::now());
    let mut seen=String::new();
    let stopped=|s:&str|s.split_whitespace().collect::<String>().contains("沙盒里弹不出确认窗");
    while begin.elapsed().as_secs()<100 && a.chat.terminal.is_some() {
        if tick.elapsed().as_millis()>700 { tick=Instant::now(); a.press_enter(); }
        a.cli_output(key);
        let Some(t)=&a.chat.terminal else { break };
        seen=t.screen.text();
        if stopped(&seen) && t.idle() && !t.asked { break }
        thread::sleep(Duration::from_millis(15));
    }
    println!("{} 毫秒 · {:?}\n{}",begin.elapsed().as_millis(),std::fs::read_to_string(&log),seen.lines().filter(|l|!l.trim().is_empty()).collect::<Vec<_>>().join("\n"));
    assert!(stopped(&seen),"工作台没有拦下");
    assert!(a.chat.guard_label.is_some(),"弹窗要认得出是哪条会话");
    if let Some(t)=&mut a.chat.terminal { t.close(); }
    while a.chat.terminal.is_some() && begin.elapsed().as_secs()<115 { a.cli_output(key); thread::sleep(Duration::from_millis(15)); }
    std::fs::remove_file(log).unwrap();
    end(hwnd,a);
}

#[test]
#[ignore="打开实际安装的 AGY 再关掉，不发消息"]
fn installed_agy_runs_a_command_with_every_permission() {
    use crate::gemini::{Access,Session};
    visit(|a,p|{
        a.chat.access=p;
        a.init_gemini(Session::with_access(match p { Permission::Read=>Access::Read,Permission::Review=>Access::Review,Permission::Full=>Access::Full }));
        a.chat.temporary=false;
    },("gemini-4-carbon","low"),"/help",&["carbon (low)","quick reference"]);
}

#[test]
#[ignore="往实际安装的三家的输入框里放一串符号，看丢没丢，不发消息。LAB_DIR 指一个三家都信任过的目录，LAB_WHO 只看一家"]
fn installed_clis_keep_every_symbol_of_a_pasted_task() {
    use crate::gemini::{Access,Session};
    let task="第一行·甲 ≤150 ±5% A→B “引号” — … é ° ñ α я ① ★ ✓ 😀 「完」\n第二行：C:\\Work\\File（不改）。";
    let opens:[(&str,fn(&mut App));3]=[("Claude",|a|assert!(a.create_project(Permission::Full))),("Codex",|a|a.full_thread()),("Gemini",|a|{ a.chat.access=Permission::Full; a.init_gemini(Session::with_access(Access::Full)); a.chat.temporary=false; })];
    let mut lost=Vec::new();
    for (name,open) in opens.into_iter().filter(|o|std::env::var("LAB_WHO").is_ok_and(|w|w==o.0) || std::env::var_os("LAB_WHO").is_none()) {
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.switch(true);
        if let Some(dir)=std::env::var_os("LAB_DIR") { (a.directory,a.space)=(dir.clone().into(),dir.into()); }
        open(&mut a);
        a.size=(1100,760);
        a.open_cli(None);
        let (key,begin)=(a.chat.key,Instant::now());
        while begin.elapsed().as_secs()<12 { a.cli_output(key); thread::sleep(Duration::from_millis(15)); }
        assert!(a.chat.terminal.is_some(),"{name} 没有打开：{}",a.info);
        a.chat.terminal.as_mut().unwrap().paste(task);
        while begin.elapsed().as_secs()<15 { a.cli_output(key); thread::sleep(Duration::from_millis(15)); }
        let t=a.chat.terminal.as_mut().unwrap();
        let text=t.screen.text();
        println!("==== {name}\n{}",text.lines().filter(|l|!l.trim().is_empty()).collect::<Vec<_>>().join("\n"));
        lost.extend(task.chars().filter(|&c|!c.is_whitespace() && !text.contains(c)).map(|c|(name,c)));
        t.send(vec![0x15;8]);
        t.close();
        while a.chat.terminal.is_some() && begin.elapsed().as_secs()<25 { a.cli_output(key); thread::sleep(Duration::from_millis(15)); }
        end(hwnd,a);
    }
    assert!(lost.is_empty(),"丢了 {lost:?}");
}
