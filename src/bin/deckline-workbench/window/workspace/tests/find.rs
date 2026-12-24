//! 找得到会话：开着的会话总能从侧栏、提醒和标签行走到眼前。
use super::*;
use columns::{Role,follow};
use crate::profile::Flow;
use crate::window::terminal::tests::fake_cli;
use sidebar::finder::{self,probe};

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

/// 那条会话真的在眼前：所在的栏露着，它在前面，CLI 画面没被队友栏的说明盖住，标签行上也有它。
fn in_front(pane:Pane,key:u64) {
    assert!(on(pane),"所在的栏没露出来");
    pane.inspect(|a|{
        assert_eq!(a.chat.key,key,"前面的是另一条会话");
        assert!(!a.board() && a.cli_visible(),"被盖住了");
        assert!(a.on_strip(a.sessions.active),"标签行上没有它");
    });
}

/// 新开的 Claude 会话直接在 CLI 里提了第一个问题，还没答完，正停在选择题上。
fn first_turn(a:&mut App)->(u64,crate::window::terminal::tests::Fake) {
    assert!(a.create_project(Permission::Full));
    a.chat.explicit=true;
    a.chat.flow=Some(Flow::Auto);
    let cli=fake_cli(a);
    cli.ask(a,"改一下新手引导");
    cli.wait(a);
    (a.chat.key,cli)
}

#[test]
fn a_cli_waiting_in_its_first_turn_can_be_reached_from_another_project() {
    for column in [0,1] {
        let (_window,home)=start();
        let path=current().unwrap().dir.clone();
        activate(&path.join("src")).unwrap();
        let there=current().unwrap().panes;
        for p in there { p.inspect(|a|{ a.chat.explicit=true; a.chat.flow=Some(Flow::Auto); }); }
        let (key,_cli)=there[column].inspect(first_turn);
        // 用户在另一个项目里，用的是另一边那一栏。
        activate(&path).unwrap();
        panes::locate(1-column);
        follow();
        assert!(!on(there[column]) && home.iter().any(|&p|on(p)));
        let target=there[column].inspect(|a|sidebar::Target::display(a.hwnd,&a.chat,Change::Asking));
        sidebar::visit_step(target.pane,target.session,target.turn).unwrap();
        follow();
        let pane=there.into_iter().find(|p|p.inspect(|a|a.find_key(key).is_some())).unwrap();
        in_front(pane,key);
        assert_ne!(pane.inspect(|a|a.sessions.role),Role::Member);
    }
}

/// 另一个项目里的两条会话，回到原来的项目，返回那边的栏和后面那条会话。
fn away()->(TestWindow,Pane,u64) {
    let (window,_)=start();
    let path=current().unwrap().dir.clone();
    activate(&path.join("src")).unwrap();
    let there=current().unwrap().panes[0];
    let key=there.inspect(|a|{
        assert!(a.create_project(Permission::Full));
        a.chat.explicit=true;
        a.chat.turn=1;
        let key=a.chat.key;
        assert!(a.create_slot());
        a.chat.explicit=true;
        a.chat.turn=1;
        key
    });
    activate(&path).unwrap();
    (window,there,key)
}

#[test]
fn a_column_stuck_on_loading_never_blocks_the_way_to_another_chat() {
    let (_window,there,key)=away();
    // 那一栏前面的会话正从历史读记录，服务一直没回应；另有一份原文还没展开完。
    let (_tx,rx)=mpsc::channel();
    there.inspect(|a|{ a.chat.loading=true; a.chat.status="正在读取对话记录…".into(); a.details=Some(rx); });
    sidebar::visit_step(there.hwnd,key,1).unwrap();
    follow();
    assert!(on(there));
    there.inspect(|a|{
        assert!(a.chat.key==key && a.details.is_none());
        let other=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key!=key && a.slot(i).explicit).unwrap();
        assert!(!a.slot(other).loading,"没读完的那条不再卡着");
        // 在标签行上点也一样换得动，新建也一样。
        a.chat.loading=true;
        a.select_slot(other);
        assert_ne!(a.chat.key,key);
        a.chat.loading=true;
        assert!(a.create_slot());
    });
}

#[test]
fn a_request_that_is_already_gone_still_leads_to_its_chat() {
    let (_window,there,key)=away();
    // 提醒里的那个请求已经答过了，会话里没有它。
    sidebar::visit_request(there.hwnd,key,1,999).unwrap();
    follow();
    assert!(on(there));
    there.inspect(|a|{ assert_eq!(a.chat.key,key); assert!(!a.info.is_empty()); });
}

#[test]
fn a_jump_that_fails_says_why_on_the_column_in_view() {
    let (_window,home)=start();
    sidebar::visit_step(home[0].hwnd,u64::MAX,1).unwrap_err();
    let seen=home.into_iter().find(|&p|on(p)).unwrap();
    assert!(seen.inspect(|a|!a.info.is_empty()));
}

#[test]
fn the_way_to_the_other_column_survives_any_number_of_tabs() {
    let (_window,home)=start();
    home[0].inspect(|a|{
        a.sessions.peer=Some((2,Change::Asking));
        for n in 1..9 {
            for w in [260.,340.,500.,700.,1200.] {
                let l=a.header_layout(w);
                assert!(l.peer,"{n} 个标签、宽 {w}");
                let [x,y,width,h]=l.area(tabs::Hit::Peer);
                assert!(x+width<=w,"{n} 个标签、宽 {w} 时画到了外面");
                assert_eq!(a.header_hit(w,x+width/2.,y+h/2.),Some(tabs::Hit::Peer));
                for i in l.visible() { let [t,_,tw,_]=l.tab(i); assert!(t+tw<=x,"标签压住了它"); }
            }
            assert!(a.create_slot());
        }
    });
}

#[test]
fn a_chat_that_could_not_move_keeps_its_tab_in_the_teammate_column() {
    let (_window,home)=start();
    let kept=home[1].inspect(|a|{
        a.chat.turn=1;
        let kept=a.chat.key;
        assert!(a.create_slot());
        kept
    });
    home[1].inspect(|a|{
        a.sessions.role=Role::Member;
        let l=a.header_layout(700.);
        assert_eq!(l.slots.iter().map(|&i|a.slot(i).key).collect::<Vec<_>>(),[kept]);
    });
}

#[test]
fn a_cli_with_nothing_said_yet_is_not_swept_away_as_a_blank_tab() {
    let (_window,home)=start();
    let (cli_key,_cli)=home[1].inspect(|a|{ assert!(a.create_project(Permission::Full)); let c=fake_cli(a); (a.chat.key,c) });
    let moved=home[0].inspect(|a|{ a.chat.turn=1; let k=a.chat.key; assert!(a.create_slot()); a.chat.turn=1; k });
    screens::set_single(false);
    assert!(columns::shift(&current().unwrap(),0,moved,true));
    home[1].inspect(|a|assert!(a.chat.key==moved && a.find_key(cli_key).is_some()));
}

#[test]
fn a_jump_brings_the_chat_out_from_behind_the_full_screen_changes() {
    let (_window,home)=start();
    let key=home[0].inspect(|a|{ a.chat.turn=1; a.chat.key });
    if changes::from_layout().is_err() || !changes::zen() { return }
    assert!(screens::covered(home[0].hwnd));
    sidebar::visit_step(home[0].hwnd,key,1).unwrap();
    assert!(!screens::covered(home[0].hwnd));
}

#[test]
fn a_cli_that_closed_itself_reopens_as_soon_as_its_column_shows_again() {
    let (_window,there,_)=away();
    there.inspect(|a|{
        // 放久了自己关掉的，留着最后的画面，等人回来再开。
        a.directory="C:/没有这个文件夹".into();
        a.chat.cli_wait=true;
    });
    panes::display(DESKS.with_borrow(|ds|ds.iter().position(|d|d.panes[0].hwnd==there.hwnd)).unwrap(),[false;2]).unwrap();
    // 文件夹不在，开不成，但说明它当场就去开了。
    there.inspect(|a|assert!(!a.chat.cli_wait && a.info.contains("项目目录"),"没有动手去开 · {}",a.info));
}

#[test]
fn asking_in_the_cli_takes_the_chat_out_of_the_archive() {
    let (_window,home)=start();
    home[0].inspect(|a|{
        assert!(a.create_project(Permission::Full));
        a.chat.marks.archived=true;
        let cli=fake_cli(a);
        cli.ask(a,"接着上次的做");
        assert!(!a.chat.marks.archived);
    });
}

#[test]
fn switching_chats_inside_a_background_cli_never_loses_the_old_one() {
    let (_window,home)=start();
    restore::catalog::reset();
    home[0].inspect(|a|{
        assert!(a.create_project(Permission::Full));
        let p=a.chat.claude.as_mut().unwrap().project.as_mut().unwrap();
        p.save("第一件事","回答",&[],None).unwrap();
        p.resume=true;
        let (old,number)=(p.id.clone(),a.chat.number);
        a.reader.begin("第一件事","Claude");
        let mut cli=fake_cli(a);
        // 用户去了别的标签，那条正在读记录；原来那条的 CLI 这时换了会话。
        assert!(a.create_slot());
        let front=a.chat.key;
        a.chat.loading=true;
        cli.moves(a,"11111111-2222-4333-8444-777777777777");
        assert_eq!(a.chat.key,front,"前面的会话不该被换走");
        assert!(restore::catalog::entries().iter().any(|e|e.id==old),"原来那条要能从列表打开");
        let now=(0..=a.sessions.others.len()).map(|i|a.slot(i)).find(|c|c.terminal.is_some()).unwrap();
        assert_eq!((now.number,now.project().unwrap().id.as_str()),(number,"11111111-2222-4333-8444-777777777777"));
    });
}

#[test]
fn a_first_turn_that_never_finished_is_still_usable_after_a_restart() {
    let (window,home)=start();
    home[0].inspect(|a|{
        assert!(a.create_project(Permission::Full));
        let cli=fake_cli(a);
        cli.ask(a,"改一下新手引导");
        a.chat.terminal.as_mut().unwrap().viewing_chat=false;
    });
    let id=home[0].inspect(|a|a.chat.project().unwrap().id.clone());
    let data=restore::snapshot().unwrap();
    home[0].inspect(|a|a.chat.terminal=None);
    drop(window);
    let (_next,home)=start();
    restore::restore(&crate::json::Json::parse(&data).unwrap()).unwrap();
    home[0].inspect(|a|{
        let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).project().is_some_and(|p|p.id==id)).expect("编号要留着");
        a.select_slot(n);
        a.chat.cold=true;
        a.chat.loading=true;
        a.reopening=Some(restore::local_history(&a.chat,&a.directory,None));
        let end=Instant::now()+std::time::Duration::from_secs(5);
        while a.reopening.is_some() && Instant::now()<end { a.reopened(); std::thread::sleep(std::time::Duration::from_millis(5)); }
        assert!(!a.chat.disconnected && !a.chat.cold,"{}",a.chat.status);
    });
}

#[test]
fn every_chat_can_be_found_from_one_place_whatever_hides_it() {
    let (window,_)=start();
    restore::catalog::reset();
    let frame=window.0;
    let path=current().unwrap().dir.clone();
    restore::catalog::insert_for_test(&path,0,"Codex","closed-1","关掉的那条",50,"{}");
    let gone=restore::catalog::insert_for_test(&path.join("没有这个目录"),0,"Codex","lost-1","目录没了的那条",40,"{}");
    activate(&path.join("src")).unwrap();
    let there=current().unwrap().panes[0];
    let (asking,_cli)=there.inspect(first_turn);
    there.inspect(|a|{
        // 空白标签不列，只写了草稿的照列；没发过的字也搜得到标题。
        assert!(a.create_slot());
        a.chat.explicit=true;
        a.draft.replace("还没发的话");
        a.sync_draft_badge();
        assert!(a.create_slot());
        a.chat.explicit=true;
        a.chat.turn=1;
        a.reader.begin("在这里说过暗号甲乙丙","Codex");
        a.chat.set_subject("最近说的一句");
        a.chat.activity.set(100);
        assert!(a.create_slot());
    });
    activate(&path).unwrap();
    finder::open(frame).unwrap();
    probe::draw();
    let titles=probe::titles();
    assert_eq!(titles[0],"改一下新手引导","等确认的在最前：{titles:?}");
    for want in ["待发送草稿","在这里说过暗号甲乙丙","关掉的那条","目录没了的那条"] { assert!(titles.iter().any(|t|t==want),"{want} {titles:?}"); }
    assert_eq!(titles.len(),5,"{titles:?}");
    assert!(probe::states().contains(&"已关闭".to_owned()));
    // 说过的话、正文、项目都搜得到。
    for (q,want) in [("最近说的","在这里说过暗号甲乙丙"),("暗号甲乙丙","在这里说过暗号甲乙丙"),("关掉","关掉的那条"),("新手 claude","改一下新手引导")] {
        probe::search(q);
        assert_eq!(probe::titles(),[want],"{q}");
    }
    probe::search("根本没有");
    assert!(probe::titles().is_empty());
    probe::draw();
    probe::press(13);
    assert!(probe::open(),"没有可去的，窗口留着");
    // 打不开的写明原因，搜索词留着，换一条就能走。
    probe::search("目录没了");
    probe::press(13);
    assert!(probe::open() && probe::failed().contains("失效") && probe::titles()==["目录没了的那条"]);
    probe::draw();
    probe::search("新手");
    probe::press(13);
    assert!(!probe::open());
    let pane=current().unwrap().panes.into_iter().find(|p|p.inspect(|a|a.find_key(asking).is_some())).unwrap();
    in_front(pane,asking);
    assert!(restore::catalog::entries().iter().any(|e|e.key==gone),"没打开的还留在列表里");
}

#[test]
fn enter_goes_back_to_the_last_chat_and_the_popup_never_keeps_the_keyboard() {
    let (window,home)=start();
    restore::catalog::reset();
    let frame=window.0;
    let keys=home[0].inspect(|a|["前一条","现在这条"].map(|t|{
        assert!(a.create_slot());
        a.chat.explicit=true;
        a.chat.turn=1;
        a.reader.begin(t,"Codex");
        a.chat.activity.set(if t=="前一条" { 100 } else { 200 });
        a.chat.key
    }));
    panes::locate(0);
    finder::open(frame).unwrap();
    assert_eq!((probe::titles(),probe::chosen().as_deref()),(vec!["现在这条".to_owned(),"前一条".into()],Some("前一条")));
    probe::press(38);
    assert_eq!(probe::chosen().as_deref(),Some("现在这条"));
    probe::press(40);
    probe::press(13);
    home[0].inspect(|a|assert_eq!(a.chat.key,keys[0]));
    // 点别处、改窗口大小都会收起，不留在画面上。
    finder::open(frame).unwrap();
    let (popup,_)=probe::window().unwrap();
    assert!(finder::input(&MSG { hwnd:home[0].hwnd,message:WM_LBUTTONDOWN,..Default::default() }));
    assert!(!probe::open() && !unsafe { IsWindow(Some(popup)).as_bool() });
    finder::open(frame).unwrap();
    unsafe { SetWindowPos(frame,None,0,0,900,600,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    assert!(!probe::open());
    // 窄窗口、英文、大字号下照样画得出来。
    crate::language::set(true);
    finder::open(frame).unwrap();
    probe::draw();
    crate::language::set(false);
    finder::dismiss();
}

#[test]
fn a_long_list_scrolls_freely_and_starts_on_the_chat_seen_before() {
    let (window,home)=start();
    restore::catalog::reset();
    let keys=home[0].inspect(|a|(0..14).map(|n|{
        assert!(a.create_slot());
        a.chat.explicit=true;
        a.chat.turn=1;
        a.reader.begin(&format!("第 {n} 条"),"Codex");
        a.chat.activity.set(100+n);
        a.chat.key
    }).collect::<Vec<_>>());
    panes::locate(0);
    // 先看第 3 条，再看第 13 条：打开时选中的是第 3 条，不是最近活动过的。
    for n in [3,13] { looked(home[0].hwnd,keys[n]); }
    finder::open(window.0).unwrap();
    assert_eq!(probe::chosen().as_deref(),Some("第 3 条"));
    probe::press(33);
    probe::press(33);
    assert_eq!(probe::place(),(0,0));
    // 滚到下面看着，每秒一次的刷新不把列表拉回选中的那行。
    for _ in 0..4 { probe::send(WM_MOUSEWHEEL,(-120i16 as u16 as usize)<<16,0.,0.); }
    let (_,top)=probe::place();
    assert!(top>0);
    probe::tick();
    assert_eq!(probe::place(),(0,top));
    // 拖滚动条、再放开：放开的那一下会当场再送一条消息进来。
    let (x,y)=probe::bar();
    probe::send(WM_LBUTTONDOWN,1,x,y);
    probe::send(WM_MOUSEMOVE,1,x,y+400.);
    assert!(probe::place().1>0);
    probe::send(WM_LBUTTONUP,0,x,y+400.);
    unsafe { assert!(GetCapture().is_invalid()); }
    let at=probe::place().1;
    probe::send(WM_MOUSEMOVE,0,x,y);
    assert_eq!(probe::place().1,at,"放开以后不再跟着鼠标走");
    // 有会话等确认时，先选中它。
    finder::dismiss();
    let cli=home[0].inspect(|a|{ let n=a.find_key(keys[5]).unwrap(); a.select_slot(n); let cli=fake_cli(a); cli.ask(a,"第 5 条"); cli.wait(a); let n=a.find_key(keys[13]).unwrap(); a.select_slot(n); cli });
    finder::open(window.0).unwrap();
    assert_eq!(probe::chosen().as_deref(),Some("第 5 条"),"{:?}",probe::titles());
    finder::dismiss();
    drop(cli);
}

#[test]
fn a_chosen_side_for_new_chats_is_not_changed_by_switching_around() {
    use sidebar::settings::{set,Setting};
    let (_window,home)=start();
    let open=||home[0].inspect(|a|{ assert!(a.add_agent("Codex",crate::window::sessions::Mode::Full)); a.chat.terminal.is_some() || a.chat.cli_wait });
    crate::window::terminal::tests::stage_clis();
    set(Setting::OpenAs(Some(false)));
    sidebar::remember_face(true);
    assert!(!open(),"选定了聊天，刚切过 CLI 也开在聊天");
    set(Setting::OpenAs(Some(true)));
    sidebar::remember_face(false);
    assert!(open(),"选定了 CLI，就总是 CLI");
    set(Setting::OpenAs(None));
    sidebar::remember_face(false);
    assert!(!open(),"跟上次一样");
}
