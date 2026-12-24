//! CLI 里的一轮和聊天里的一轮一样算进度、发提醒；换会话、关页签、收回时都不丢东西。
use super::*;
use super::super::tests::TestWindow;
use crate::window::terminal::tests::fake_cli;

fn setup()->(TestWindow,[Pane;2]) {
    restore::catalog::reset();
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    for p in panes { with_app(p.hwnd,|a|a.draw(a.hwnd).unwrap()); }
    (window,panes)
}

/// 一条存过一轮的 Claude 项目会话。
fn claude(a:&mut App,question:&str)->String {
    assert!(a.create_project(Permission::Full));
    a.reader.begin(question,"Claude");
    let p=a.chat.claude.as_mut().unwrap().project.as_mut().unwrap();
    p.save(question,"回答",&[],None).unwrap();
    p.resume=true;
    p.id.clone()
}

fn logged(a:&App,kind:Change)->usize { access(|b|b.feed.log.iter().filter(|r|r.target.session==a.chat.key && r.kind==kind).count()).unwrap() }

#[test]
fn a_cli_turn_moves_the_sidebar_and_lands_in_the_progress_list() {
    let (_window,[left,_])=setup();
    motion::enable(true);
    left.inspect(|a|{
        claude(a,"旧问题");
        let cli=fake_cli(a);
        assert_eq!(activity(a),[0;3]);
        cli.ask(a,"把登录页改成深色\n第二行");
        assert_eq!(activity(a),[0,0,1]);
        assert_eq!((a.chat.subject.as_str(),a.chat.display(false)),("把登录页改成深色",Change::Running));
        assert!(a.chat.started.is_some() && logged(a,Change::Running)==1);
    });
    for collapsed in [false,true] {
        access(|b|{ b.collapsed=collapsed; b.alert=None; assert!(b.wants_animation(false),"展开和收成窄边条都要动"); b.draw().unwrap(); }).unwrap();
    }
    access(|b|assert_eq!(b.running_item().unwrap().detail,"把登录页改成深色")).unwrap();
}

#[test]
fn an_answer_nobody_saw_is_marked_and_seeing_the_cli_clears_it() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        claude(a,"旧问题");
        let cli=fake_cli(a);
        let key=a.chat.key;
        // 正看着：答完只记一笔，不标未读。
        cli.ask(a,"一");
        cli.finish(a);
        assert!(!a.chat.unread && a.chat.started.is_none() && logged(a,Change::Done)==1);
        // 去了别的页签：答完要标出来，也发提醒。
        cli.ask(a,"二");
        assert!(a.create_slot());
        cli.finish(a);
        let n=a.find_key(key).unwrap();
        assert!(a.slot(n).unread && activity(a)==[0,1,0]);
        assert!(desktop::queued().contains(&Change::Done));
        // 自己又接着答了一轮：没看过的和正在跑的都要看得到。
        cli.ask(a,"三");
        assert_eq!(activity(a),[0,1,1]);
        cli.finish(a);
        // 翻回来看到 CLI 画面就算看过。
        a.select_slot(n);
        a.draw(a.hwnd).unwrap();
        assert!(a.cli_visible() && !a.chat.unread && activity(a)==[0;3]);
        // 聊天那边的进程早已收掉，CLI 开着就不写「已休眠」，关了才写。
        assert!(a.chat.asleep() && a.chat.display(false)==Change::Session("当前"));
        a.chat.terminal=None;
        assert_eq!(a.chat.display(false),Change::Session("已休眠"));
    });
}

#[test]
fn a_cli_waiting_for_an_answer_is_a_request_and_opens_on_the_cli_side() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        claude(a,"旧问题");
        let cli=fake_cli(a);
        cli.ask(a,"改文件");
        a.toggle_cli();
        cli.wait(a);
        assert_eq!((a.chat.display(false),activity(a)),(Change::Asking,[1,0,0]));
        assert!(logged(a,Change::Asking)==1 && !a.reclaim_cli());
        a.draw(a.hwnd).unwrap();
        a.show_waiting_cli();
        assert!(a.cli_visible());
        // 关页签先说清后果，再点一次才放弃这一步。
        a.close_slot(a.sessions.active);
        assert!(a.info.contains("等你确认") && cli.got().is_empty(),"{}",a.info);
        a.close_slot(a.sessions.active);
        assert_eq!(cli.got(),["关闭"]);
    });
}

#[test]
fn a_dialog_on_the_screen_holds_the_command_until_it_is_answered() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        // Codex 和 AGY 不会报，看画面底部是不是停在选择题上。
        let cli=fake_cli(a);
        cli.screen(a,"Do you trust the contents of this project?\r\n> Yes, I trust this folder\r\n  No, exit\r\n  enter Confirm\r\n");
        assert_eq!(a.chat.display(false),Change::Asking);
        a.open_cli(Some("/status".into()));
        assert!(cli.got().is_empty(),"命令不能被当成对话框的回答");
        cli.screen(a,"\x1b[2J\x1b[H> ");
        assert_eq!(cli.got(),["\u{15}/status"]);
        assert_ne!(a.chat.display(false),Change::Asking);
    });
}

#[test]
fn clearing_inside_the_cli_starts_a_new_tab_in_place_and_keeps_the_old_chat() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        let old=claude(a,"第一件事");
        let (key,number,at)=(a.chat.key,a.chat.number,a.sessions.active);
        assert!(a.create_slot());
        a.select_slot(at);
        let tabs=a.sessions.others.len();
        let mut cli=fake_cli(a);
        let id="11111111-2222-4333-8444-555555555555";
        cli.moves(a,id);
        // 页签还在原位、原编号，已经是新会话；原来那条进了会话列表。
        assert_eq!((a.sessions.active,a.chat.number,a.sessions.others.len()),(at,number,tabs));
        assert!(a.chat.key!=key && a.cli_visible() && a.chat.access==Permission::Full && a.chat.project().unwrap().id==id);
        assert!(a.reader.history.questions.is_empty());
        let space=a.space.clone();
        assert!(restore::catalog::entries().iter().any(|e|e.id==old && e.title.contains("第一件事")));
        // 之后的回答记在新会话上。
        a.chat.project().unwrap().save("第二件事","好",&[],None).unwrap();
        cli.ask(a,"第二件事");
        cli.finish(a);
        assert!(a.slot_title(&a.chat)=="第二件事" && a.chat.project().unwrap().resume);
        a.toggle_cli();
        assert!(a.chat.cold && !a.cli_visible());
        // 再从列表里打开原来那条，内容还在。
        assert!(restore::catalog::take_session(&space,"Claude",&old).is_some());
    });
}

#[test]
fn a_blank_tab_that_only_opened_another_chat_leaves_nothing_behind() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        assert!(a.create_project(Permission::Full));
        let tabs=a.sessions.others.len();
        let mut cli=fake_cli(a);
        cli.moves(a,"11111111-2222-4333-8444-666666666666");
        assert_eq!(a.sessions.others.len(),tabs);
        assert!(restore::catalog::entries().is_empty() && a.sessions.closed.is_empty());
    });
}

#[test]
fn work_left_in_the_background_is_not_cut_off_silently() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        claude(a,"旧问题");
        let cli=fake_cli(a);
        cli.ask(a,"起一个开发服务器");
        cli.leave_running(a,true);
        cli.finish(a);
        // 答完了，不算等用户确认。
        assert_eq!((activity(a)[0],logged(a,Change::Asking),logged(a,Change::Done)),(0,0,1));
        a.toggle_cli();
        // 放着不管不会被自动收掉。
        a.chat.rest_cli(Instant::now()+std::time::Duration::from_secs(9000),true);
        assert!(cli.got().is_empty());
        // 从聊天发消息先提醒一次，再来一次才收回。
        assert!(a.warn_background() && a.info.contains("后台任务"),"{}",a.info);
        assert!(!a.warn_background());
        a.close_slot(a.sessions.active);
        assert!(a.info.contains("后台任务"),"{}",a.info);
        assert_eq!(cli.got(),[""; 0]);
        cli.leave_running(a,false);
        a.chat.rest_cli(Instant::now()+std::time::Duration::from_secs(20000),true);
        assert_eq!(cli.got(),["关闭"]);
    });
}

#[test]
fn choosing_another_model_reopens_an_idle_cli() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        claude(a,"旧问题");
        let cli=fake_cli(a);
        a.toggle_cli();
        a.toggle_cli();
        assert!(cli.got().is_empty() && a.cli_visible());
        a.toggle_cli();
        a.chat.meter.next=Some(crate::codex::usage::Settings { model:"haiku".into(),effort:String::new() });
        assert_eq!(a.chat.cli_settings().model,"haiku");
        a.toggle_cli();
        assert!(a.chat.cli_wait);
        assert_eq!(cli.got(),["关闭"]);
    });
}

#[test]
fn closing_many_tabs_keeps_the_ones_whose_cli_is_not_done() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        let mut clis=Vec::new();
        for q in ["等确认","后台任务","正在回答","闲着"] {
            claude(a,q);
            let cli=fake_cli(a);
            match q { "等确认"=>cli.wait(a),"后台任务"=>cli.leave_running(a,true),"正在回答"=>cli.ask(a,"问题"),_=>{} }
            clis.push((a.chat.key,cli));
            assert!(a.create_slot());
        }
        let key=a.chat.key;
        a.close_group(key,sessions::Close::Others);
        let left=clis.iter().map(|(k,_)|a.find_key(*k).is_some()).collect::<Vec<_>>();
        assert_eq!(left,[true,true,true,false],"{}",a.info);
        // 正在回答时就算还有后台任务，也不能点两下就关掉。
        let (k,cli)=&clis[2];
        cli.leave_running(a,true);
        for _ in 0..2 { let n=a.find_key(*k).unwrap(); a.close_slot(n); }
        assert!(a.find_key(*k).is_some() && cli.got().is_empty());
    });
}

#[test]
fn a_tab_left_on_the_cli_side_comes_back_there_after_a_restart() {
    let (window,[left,_])=setup();
    left.inspect(|a|{
        claude(a,"旧问题");
        let _cli=fake_cli(a);
        assert!(a.create_slot());
        // 退出前交还 CLI，回到哪一面要记着。
        let c=a.slot_mut(a.sessions.active-1);
        assert!(c.shows_cli());
    });
    let data=restore::snapshot().unwrap();
    assert_eq!(data.matches(r#""cli":true"#).count(),1);
    left.inspect(|a|for i in 0..=a.sessions.others.len() { a.slot_mut(i).terminal=None; });
    drop(window);
    let (_next,[left,_])=setup();
    restore::restore(&crate::json::Json::parse(&data).unwrap()).unwrap();
    left.inspect(|a|{
        let back=(0..=a.sessions.others.len()).filter(|&i|a.slot(i).cli_wait).collect::<Vec<_>>();
        assert_eq!(back.len(),1);
        assert!(back[0]!=a.sessions.active && a.slot(back[0]).terminal.is_none());
    });
}

#[test]
fn a_menu_the_user_opened_is_not_a_request() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        claude(a,"旧问题");
        let cli=fake_cli(a);
        cli.ask(a,"一");
        cli.finish(a);
        // 自己敲 /status 打开的：不提醒，也不挡聊天发送和关闭。
        cli.menu(a);
        assert_eq!((activity(a),logged(a,Change::Asking)),([0;3],0));
        let t=a.chat.terminal.as_ref().unwrap();
        assert!(t.idle() && t.interrupts().is_none());
        // 菜单开着时不能替用户往里敲命令。
        a.open_cli(Some("/doctor".into()));
        assert!(cli.got().is_empty());
        cli.finish(a);
        assert_eq!(cli.got(),["\u{15}/doctor"]);
        // 做到一半停下来的才是等确认。
        cli.ask(a,"二");
        cli.menu(a);
        assert_eq!((activity(a),logged(a,Change::Asking)),([1,0,0],1));
        cli.finish(a);
        // 后台子任务在主回答结束以后来要权限，也是。
        cli.wait(a);
        assert_eq!((activity(a),logged(a,Change::Asking)),([1,0,0],2));
    });
}
