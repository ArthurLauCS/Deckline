use super::*;
use super::super::tests::TestWindow;
use crate::codex::sample_request;

#[test]
fn completed_dispatch_rejection_is_logged_once_and_keeps_retry() {
    let (_window,[_,pane])=setup();
    let (client,events,first)=crate::codex::Client::local_queue();
    pane.inspect(|a|{
        a.chat.client=Some(client);
        a.draft.replace("开工");
        a.submit(a.hwnd);
        assert!(first().is_some());
        for event in [crate::codex::Event::Running,crate::codex::Event::Text("DECKLINE_DISPATCH old one Codex\n检查目录".into()),crate::codex::Event::Done] {
            events.send(event).unwrap();
        }
        a.poll(a.hwnd);
        a.poll(a.hwnd);
        assert!(a.chat.relay.can_resend());
        assert_eq!(a.info,crate::dispatch::Failure::Expired.message());
        assert_eq!(access(|b|b.feed.log.iter().filter(|row|row.target.session==a.chat.key && row.kind==Change::Failed && row.detail==a.info).count()),Some(1));
    });
}

#[test]
fn footer_clicks_toggle_without_reopening_in_message_loop() {
    let (_window,_pair)=setup();
    for small in [false,true] {
        let (hwnd,lparam)=access(|b|{
            b.collapsed=small;
            let x=if small { 18. } else { b.footer().into_iter().find(|e|matches!(e.3,Action::Quota)).unwrap().0+8. };
            (b.hwnd,LPARAM((((b.size.1 as f32-32.*b.scale) as isize)<<16)|(x*b.scale) as isize))
        }).unwrap();
        for shown in [true,false,true] {
            monitor::outside(&MSG {hwnd,message:WM_LBUTTONDOWN,lParam:lparam,..Default::default()});
            unsafe { SendMessageW(hwnd,WM_LBUTTONDOWN,None,Some(lparam)); SendMessageW(hwnd,WM_LBUTTONUP,None,Some(lparam)); }
            assert_eq!(monitor::selected(true),shown);
        }
        monitor::outside(&MSG {hwnd,message:WM_LBUTTONDOWN,..Default::default()});
        assert!(monitor::window().is_none());
    }
}

#[test]
fn quota_opens_from_wide_and_collapsed_sidebar_without_navigation() {
    let (_window,pair)=setup();
    for small in [false,true] {
        let action=access(|b|{
            b.collapsed=small;
            b.usage.example();
            let y=b.size.1 as f32/b.scale-32.;
            b.click(if small { 18. } else { let (x,w,_,_)=b.footer().into_iter().find(|e|matches!(e.3,Action::Quota)).unwrap(); x+w/2. },y).unwrap()
        }).unwrap();
        assert!(matches!(action,Action::Quota));
        run_action(action);
        unsafe { SendMessageW(monitor::window().unwrap(),WM_PAINT,None,None); }
        assert!(monitor::checks_usage_area());
        assert_eq!(panes::visible().unwrap().map(|p|p.hwnd),pair.map(|p|p.hwnd));
        assert!(monitor::escape());
    }
}

#[test]
fn overview_task_titles_follow_project_alias_and_worktree() {
    let (_window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    let other=root.join("src");
    left.inspect(|a|{
        a.chat.busy=true;
        a.chat.started=Some(Instant::now()-std::time::Duration::from_secs(73));
        a.chat.status="正在核对改动和测试结果".into();
        a.chat.tasks.plan(crate::codex::Plan { explanation:String::new(),steps:vec![
            ("读取变更".into(),"completed".into()),("验证两栏".into(),"inProgress".into())
        ] });
    });
    right.inspect(|a|{ question(a,"选择要检查的文件"); });
    screens::switch(screens::Mode::Overview).unwrap();
    let parent=unsafe { GetParent(window().unwrap()).unwrap() };
    unsafe { SetWindowPos(parent,None,0,0,1220,760,SWP_NOZORDER|SWP_NOACTIVATE|SWP_NOMOVE).unwrap(); }
    screens::resize().unwrap();
    access(|b|{
        let first=root.parent().unwrap().to_path_buf();
        b.shelf.aliases.insert(key(&first),"工作台".into());
        b.shelf.icons.insert(key(&first),"cards".into());
        b.shelf.colors.insert(key(&first),0);
        b.update(vec![Project { prunable:0,title:"Dev".into(),trees:vec![
            Tree { primary:None,dir:first,branch:"main".into(),main:true },
            Tree { primary:None,dir:root.clone(),branch:"feature/sidebar".into(),main:false },
            Tree { primary:None,dir:other,branch:"feature/reader".into(),main:false }
        ] }]);
        b.draw().unwrap();
        assert_eq!(b.task_title(&root),format!("工作台 / {}",projects::name(&root)));
        assert_eq!(b.tree_y(),b.tab_y()+TABS+34.);
    }).unwrap();
    screens::switch(screens::Mode::Joined).unwrap();
}

#[test]
fn failed_turn_replaces_only_its_own_pending_approval_alert() {
    let (_window,[left,right])=setup();
    monitor::reminder(Reminders::Important);
    left.inspect(|a|record(a.hwnd,&a.chat,Change::Request(8,"命令待审批"),"审批"));
    right.inspect(|a|record(a.hwnd,&a.chat,Change::Closed,"连接中断"));
    assert_eq!(access(|b|b.alert.as_ref().unwrap().0.request),Some(Some(8)));
    left.inspect(|a|record(a.hwnd,&a.chat,Change::Failed,"失败"));
    assert_eq!(access(|b|b.alert.as_ref().unwrap().0.request),Some(None));
}

#[test]
fn important_only_keeps_unread_and_does_not_replace_pending_approval_with_a_reply() {
    let (_window,[left,right])=setup();
    monitor::reminder(Reminders::Important);
    left.inspect(|a|{
        a.chat.unread=true;
        record(a.hwnd,&a.chat,Change::Done,"已完成");
    });
    assert!(access(|b|b.shelf.reminders==Reminders::Important && b.alert.is_none() && b.items(false).len()==1).unwrap());
    right.inspect(|a|record(a.hwnd,&a.chat,Change::Request(7,"等待审批"),"审批"));
    left.inspect(|a|record(a.hwnd,&a.chat,Change::Partial,"工具出错"));
    assert_eq!(access(|b|b.alert.as_ref().unwrap().0.request),Some(Some(7)));
    monitor::reminder(Reminders::All);
    assert!(access(|b|b.shelf.reminders==Reminders::All).unwrap());
}

fn deliver_wake(a:&mut App) {
    let mut msg=MSG::default();
    unsafe { assert!(PeekMessageW(&mut msg,Some(a.hwnd),BACKEND_READY,BACKEND_READY,PM_REMOVE).as_bool()); }
    a.event(a.hwnd,msg.message,msg.wParam,msg.lParam);
}

#[test]
fn idle_project_exit_keeps_unread_and_does_not_raise_a_second_alert() {
    use crate::codex::Event;
    let (_window,[pane,_])=setup();
    pane.inspect(|a| {
        a.chat.menu=true;
        assert!(a.create_project(Permission::Read));
        a.reader.begin("测试","Claude");
        a.chat.last_reply=Some(String::new());
        a.chat.claude.as_mut().unwrap().inject(vec![Event::Running,Event::Text("第一条".into()),Event::Done]);
        a.chat.busy=true;
        a.select_slot(0);
        a.poll(a.hwnd);
        let before=access(|b|b.feed.history().len()).unwrap();
        a.sessions.others[0].claude.as_mut().unwrap().inject(vec![Event::Closed("退出".into())]);
        assert!(!a.slot(1).polling());
        deliver_wake(a);
        assert!(a.slot(1).asleep() && !a.slot(1).disconnected && a.slot(1).unread);
        assert_eq!(before,access(|b|b.feed.history().len()).unwrap());
        a.select_slot(1);
        assert_eq!(activity(a),[0,0,0]);
        assert!(a.chat.last_reply.as_deref()==Some("第一条"));
    });
}

#[test]
fn project_disconnect_during_approval_never_replays_or_deletes_a_draft() {
    use crate::codex::Event;
    let (_window,[pane,_])=setup();
    pane.inspect(|a| {
        a.chat.menu=true;
        assert!(a.create_project(Permission::Review));
        let s=a.chat.claude.as_mut().unwrap();
        s.project.as_mut().unwrap().resume=true;
        s.inject(vec![Event::Closed("模拟进程退出".into())]);
        a.chat.busy=true;
        a.draft.replace("待发送草稿");
        question(a,"等我批准");
        assert_eq!(activity(a),[1,0,0]);
        a.poll(a.hwnd);
        assert_eq!(activity(a),[0,0,0]);
        assert_eq!(a.chat.display(true),Change::Closed);
        assert!(a.chat.asleep() && !a.chat.disconnected && !a.chat.tasks.available());
        assert_eq!(a.draft.text(),"待发送草稿");
    });
}

#[test]
fn project_open_sleep_resume_and_real_background_reply_have_distinct_states() {
    use crate::{codex::Event,history::operation::{Operation,State}};
    let (_window,[_,pane])=setup();
    pane.inspect(|a| {
        a.chat.menu=true;
        assert!(a.create_project(Permission::Read));
        assert!(a.chat.project().is_some() && !a.chat.asleep() && !a.chat.busy && !a.chat.complete);
        assert_eq!(activity(a),[0,0,0]);
        a.reader.begin("查一下","Claude");
        a.chat.claude.as_mut().unwrap().inject(vec![
            Event::Running,Event::Text("让我先看一下".into()),
            Event::Tool(Operation::local("read","Read","读取文件".into(),State::Running,"proof.txt","")),
            Event::Tool(Operation::local("read","Read","读取文件".into(),State::Passed,"proof.txt","样本内容")),
            Event::Text("**代号**是甲".into()),Event::Done,
        ]);
        a.chat.busy=true;
        a.select_slot(0);
        a.poll(a.hwnd);
        assert_eq!(activity(a),[0,1,0]);
        assert!(a.slot(1).unread);
        assert_eq!(a.slot(1).last_reply.as_deref(),Some("**代号**是甲"));
        assert_eq!(a.slot(1).subject,"代号是甲");
        assert!(access(|b|b.alert.is_some()).unwrap());
        a.select_slot(1);
        assert!(access(|b|b.alert.is_none()).unwrap());
        a.chat.menu=true;
        a.pick_session(a.hwnd,276.,HEADER+26.,760.);
        assert!(a.chat.asleep() && !a.chat.menu);
        a.event(a.hwnd,BACKEND_READY,WPARAM(a.chat.key as usize),LPARAM(1));
        assert!(!a.chat.disconnected && !a.chat.unread);
        a.select_slot(0);
        a.select_slot(1);
        assert_eq!(activity(a),[0,0,0]);
    });
    assert!(access(|b|b.alert.is_none() && b.items(false).is_empty() && b.feed.history().len()==2).unwrap());
}

#[test]
fn queued_exit_after_a_reply_is_seen_and_temporary_text_stays_private() {
    use crate::codex::Event;
    let (_window,[pane,_])=setup();
    pane.inspect(|a|{
        assert!(a.new_claude());
        a.chat.busy=true;
        a.reader.begin("临时提问","Claude");
        a.chat.claude.as_mut().unwrap().inject(vec![
            Event::Running,Event::Text("临时回复".into()),Event::Done,Event::Closed("已退出".into())
        ]);
        deliver_wake(a);
        a.poll(a.hwnd);
        assert!(!a.chat.polling() && a.chat.disconnected);
        assert!(!a.chat.subject.contains("临时回复"));
    });
}

#[test]
fn separate_overview_routes_a_pending_question_and_restores_a_folded_sidebar() {
    let (window,panes)=setup();
    let root=current().unwrap().dir.clone();
    let second=root.join("src");
    with_app(panes[1].hwnd,|a|{ question(a,"在右栏处理"); });
    run_action(Action::Open(second.clone()));
    access(|b|b.collapsed=true);
    screens::switch(screens::Mode::Overview).unwrap();
    let tab=access(|b| {
        b.draw().unwrap();
        assert!(b.overview() && b.expanded());
        assert_ne!(unsafe { GetParent(b.hwnd).unwrap() },window.0);
        let (x,width,_)=b.tabs()[1];
        b.click(x+width*0.5,b.tab_y()+14.).unwrap()
    }).unwrap();
    run_action(tab);
    let visit=access(|b| {
        b.draw().unwrap();
        assert!(b.tab()==Tab::Inbox);
        b.click(b.list_left()+100.,b.tree_y()+15.).unwrap()
    }).unwrap();
    run_action(visit);
    assert_eq!(current().unwrap().dir,root);
    assert_eq!(with_app(panes[1].hwnd,|a|a.chat.tasks.answering()),Some(true));
    let back=access(|b| {
        b.draw().unwrap();
        b.click(b.project_width()-48.,b.size.1 as f32/b.scale-63.).unwrap()
    }).unwrap();
    run_action(back);
    assert_eq!(current().unwrap().dir,second);
    screens::switch(screens::Mode::Joined).unwrap();
    assert_eq!(access(|b|b.collapsed),Some(true));
}


fn setup() -> (TestWindow,[Pane;2]) {
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    for p in panes { with_app(p.hwnd,|a|a.draw(a.hwnd).unwrap()); }
    access(|b|b.draw().unwrap());
    (window,panes)
}

fn question(a:&mut App,name:&str) -> crate::codex::Request {
    let (q,h)=sample_request("item/tool/requestUserInput",&format!(r#"{{"turnId":"t","itemId":"q","questions":[{{"id":"q","header":"确认","question":"{name}","isOther":true}}]}}"#));
    a.chat.busy=true;
    a.chat.tasks.push(q.clone(),h);
    q
}

fn click_row(index:usize) {
    let action=access(|b| {
        b.draw().unwrap();
        b.click(40.,b.tree_y()+index as f32*ITEM+10.).unwrap()
    }).unwrap();
    run_action(action);
}

#[test]
fn chats_list_only_real_conversations_and_follow_the_worktree_scope() {
    // 默认只列当前工作树里已发生实际对话的主会话；草稿和空白页签不列；可切到本项目全部工作树与全部项目。
    let (_window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    let other=root.join("src");
    run_action(Action::Page(Tab::Chats));
    assert!(access(|b|b.chats().is_empty()).unwrap());
    left.inspect(|a|{
        a.draft.replace("不要显示的未发草稿");
        a.switch(false);
        a.draft.replace("本地预览也不能显示");
    });
    right.inspect(|a|{
        // 有对话的临时会话只在打开期间留在标签栏，不进长期的主会话列表。
        assert!(a.new_claude());
        a.reader.begin("临时问题","Claude");
        a.chat.subject="临时答复".into();
    });
    assert_eq!(access(|b|b.chats().len()).unwrap(),0,"只有草稿的页签与临时会话都不列");
    right.inspect(|a|{
        assert!(a.create_project(Permission::Full));
        a.reader.begin("项目问题","Claude");
    });
    assert_eq!(access(|b|b.chats().len()).unwrap(),1);
    run_action(Action::Open(other.clone()));
    let pane=current().unwrap().panes[0];
    pane.inspect(|a|a.chat.unread=true);
    access(|b|{
        assert!(b.tab()==Tab::Chats);
        assert_eq!(b.feed.scope,feed::Scope::Project,"默认看整个项目");
        b.feed.scope=feed::Scope::Tree;
        let rows=b.chats();
        assert_eq!(rows.len(),1,"只看当前工作树");
        assert_eq!(rows[0].kind,Change::Unread);
        b.draw().unwrap();
        // 宽窄栏顶部都有范围按钮，直接点一下依次切换；窄栏只把归档收进「⋯」筛选菜单。
        let bar=b.chat_bar();
        let &(l,w,_)=bar.buttons.iter().find(|v|matches!(v.2,library::ChatButton::Scope|library::ChatButton::ScopeShort)).expect("顶部一键切换范围");
        assert!(b.click(l+w/2.,b.tree_y()-18.).is_none());
        if let Some(&(l,w,_))=bar.buttons.iter().find(|v|v.2==library::ChatButton::Filters) {
            assert!(matches!(b.click(l+w/2.,b.tree_y()-18.),Some(Action::ChatFilters)));
        }
        assert_eq!(b.feed.scope,feed::Scope::Project);
        // 还不知道两个目录属于同一项目时，本项目范围只含当前工作树。
        assert_eq!(b.chats().len(),1);
        b.toggle_chat_filter(library::ChatButton::Scope);
        assert_eq!(b.feed.scope,feed::Scope::All);
        let rows=b.chats();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0].kind,Change::Unread);
        assert_eq!(rows[1].detail,"项目问题");
        assert!(rows.iter().all(|r|r.detail!="待发送草稿"));
        b.draw().unwrap();
        assert!(b.click(b.list_left()+b.feed_width()-75.,b.tree_y()+48.).is_none());
        b.draw().unwrap();
        assert!(b.feed.peek.is_some());
        b.feed.peek=None;
        b.set_scope(feed::Scope::Project);
        b.update(vec![Project { prunable:0,title:"同一项目".into(),trees:vec![Tree::folder(root),Tree::folder(other)] }]);
        assert_eq!(b.chats().len(),2,"同一项目的两个工作树");
        b.set_scope(feed::Scope::Tree);
        assert_eq!(b.chats().len(),1);
    }).unwrap();
    pane.inspect(|a|assert!(a.chat.unread));
    access(|b|b.set_scope(feed::Scope::All));
    click_row(1);
    right.inspect(|a|{
        assert!(a.chat.active && !a.chat.temporary && a.chat.project().is_some());
        assert!(!a.chat.busy);
        // 临时会话仍在标签栏里，没有被丢掉。
        assert!((0..=a.sessions.others.len()).any(|i|a.slot(i).temporary));
    });
    left.inspect(|a|assert_eq!(a.slot(0).draft,"不要显示的未发草稿"));
}

#[test]
fn chat_preview_tracks_its_session_across_resorting_without_reading_it() {
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    let session=right.inspect(|a|{ a.chat.busy=true; a.chat.key });
    access(|b|{
        b.draw().unwrap();
        b.click(b.list_left()+b.feed_width()-75.,b.tree_y()+48.);
        assert_eq!(b.feed.peek.as_ref().unwrap().kind,Change::Running);
    });
    left.inspect(|a|{ question(a,"优先处理"); });
    right.inspect(|a|{ a.chat.busy=false; a.chat.unread=true; });
    access(|b|{
        b.draw().unwrap();
        let row=b.feed.peek.as_ref().unwrap();
        assert_eq!(row.target.session,session);
        assert_eq!(row.kind,Change::Unread);
        assert_ne!(b.feed.shown[0].target.session,session);
    });
    right.inspect(|a|assert!(a.chat.unread));
}

#[test]
fn inputs_overlay_does_not_acknowledge_a_hidden_answer() {
    let (_window,[home,_])=setup();
    home.inspect(|a|{
        a.reader.begin("只看输入","Codex");
        a.draw(a.hwnd).unwrap();
        let w=a.size.0 as f32/a.scale;
        let h=a.size.1 as f32/a.scale;
        let bottom=h-a.composer(h)-a.feedback_height()-a.task_bar()-a.file_bar()-FOOT;
        assert!(a.reader.click_overlay(w-100.,bottom-20.));
        a.chat.unread=true;
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread,"只看输入时不应把新回复标为已读");
        a.reader.close_overlay();
        a.draw(a.hwnd).unwrap();
        assert!(!a.chat.unread);
    });
}

#[test]
fn returning_to_a_menu_preserves_unread_until_the_reply_is_visible() {
    let (_window,[home,_])=setup();
    let root=current().unwrap().dir.clone();
    run_action(Action::Open(root.join("src")));
    let work=current().unwrap().panes[0];
    let next=work.inspect(|a|Target::at(a.hwnd,&a.chat,None));
    run_action(Action::Open(root));
    home.inspect(|a|a.chat.menu=true);
    remember(home.hwnd,home.hwnd);
    run_action(Action::Visit(next));
    home.inspect(|a|{
        a.chat.unread=true;
        record(a.hwnd,&a.chat,Change::Done,"后台回复");
    });
    run_action(Action::Back);
    home.draw();
    home.inspect(|a|{
        assert!(a.chat.menu && a.chat.unread);
        assert_eq!(activity(a),[0,1,0]);
        assert!(access(|b|b.alert.is_some()).unwrap());
        a.chat.menu=false;
    });
    home.draw();
    home.inspect(|a|assert!(!a.chat.unread));
    assert!(access(|b|b.alert.is_none()).unwrap());
}

#[test]
fn rename_pin_search_and_archive_use_session_identity_and_preserve_requests() {
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    let target=right.inspect(|a|{
        a.reader.begin("已经发过的问题","Codex");
        a.draft.replace("不能搜到的内容");
        Target::at(a.hwnd,&a.chat,None)
    });
    left.inspect(|a|{ question(a,"待回复"); });
    library::apply(target,library::Edit::Name);
    access(|b|{
        assert_eq!(b.editing,Some(target));
        assert!(b.chat_options(40.,b.tree_y()+12.).is_none());
        b.chat_input.replace("  验收清单  ");
    }).unwrap();
    library::finish(true);
    library::apply(target,library::Edit::Pin(true));
    access(|b|{
        assert_eq!(b.chats()[0].target,target);
        b.feed.search="验收 右栏 codex".into();
        assert_eq!(b.chats().len(),1);
        assert_eq!(b.chats()[0].detail,"验收清单");
        b.feed.search="不能搜到".into();
        assert!(b.chats().is_empty());
        b.feed.search.clear();
    }).unwrap();
    library::apply(target,library::Edit::Archive(true));
    let request=access(|b|{
        assert_eq!(b.chats().len(),1);
        let request=b.chats()[0].target;
        b.feed.archived=true;
        assert_eq!(b.chats()[0].target,target);
        request
    }).unwrap();
    library::apply(request,library::Edit::Archive(true));
    left.inspect(|a|assert!(!a.chat.marks.archived && a.chat.tasks.pending().is_some()));
    library::apply(target,library::Edit::Archive(false));
    right.inspect(|a|assert!(!a.chat.marks.archived && a.draft.text()=="不能搜到的内容"));
}

#[test]
fn display_priority_preserves_underlying_state_and_request_identity() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        assert_eq!(a.chat.display(false).priority(),5);
        assert_eq!(a.chat.display(true).priority(),4);
        a.chat.busy=true;
        assert_eq!(a.chat.display(true),Change::Running);
        a.chat.unread=true;
        assert_eq!(a.chat.display(true),Change::Unread);
        a.chat.outcome=Some(Change::Interrupted);
        assert_eq!(a.chat.display(true),Change::Interrupted);
        let request=question(a,"选择");
        let id=a.chat.local_request().unwrap().0;
        assert_eq!(a.chat.display(true),Change::Request(id,"等你回答"));
        a.chat.git_wait=Some((next_key(),1,"git".into()));
        let git=a.chat.git_request().unwrap().0;
        assert_eq!(a.chat.display(true),Change::Request(git,"等你确认 Git 操作"));
        assert!(a.chat.display(true).hint().contains("Alt+↓"));
        assert_eq!(activity(a),[2,0,0]);
        a.chat.git_wait=None;
        a.chat.tasks.resolve(&request.key());
        assert_eq!(a.chat.display(true),Change::Interrupted);
        a.chat.outcome=None;
        assert_eq!(a.chat.display(true),Change::Unread);
        a.chat.tasks.record(crate::history::operation::State::Declined);
        assert_eq!(a.chat.display(true),Change::Denied);
        assert!(a.chat.busy && a.chat.unread);
    });
}

#[test]
fn chats_group_requests_per_session_and_route_to_first_pending_item() {
    let (_window,[left,_])=setup();
    let first=left.inspect(|a|{
        question(a,"先问");
        let first=a.chat.tasks.items().next().unwrap().0;
        question(a,"再问");
        assert!(a.create_slot());
        a.draft.replace("编辑中");
        first
    });
    run_action(Action::Page(Tab::Chats));
    access(|b|{
        let rows=b.chats();
        // 只有草稿、还没发过消息的页签不进会话列表。
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0].target.request,Some(first));
        assert_eq!(b.items(false).len(),2);
    }).unwrap();
    click_row(0);
    left.inspect(|a|{
        assert_eq!(a.chat.tasks.current_key(),Some(first));
        assert_eq!(a.slot(1).draft,"编辑中");
    });
}

#[test]
fn claude_temporary_content_stays_out_of_the_activity_log() {
    let (_window,panes)=setup();
    with_app(panes[1].hwnd,|a|{
        assert!(a.new_claude());
        record(a.hwnd,&a.chat,Change::Done,"不能出现在动态的内容");
    });
    let row=access(|b|b.feed.history()[0].clone()).unwrap();
    assert_eq!(row.agent,"Claude");
    assert!(!row.detail.contains("不能出现在动态"));
}

#[test]
fn precise_request_jump_returns_to_the_original_pane_not_the_active_slot() {
    let (_window,home)=setup();
    let root=current().unwrap().dir.clone();
    run_action(Action::Open(root.join("src")));
    let work=current().unwrap().panes;
    let (session,second)=with_app(work[1].hwnd,|a| {
        a.draft.replace("不应发送");
        question(a,"先问");
        question(a,"再问");
        let second=a.chat.tasks.items().last().unwrap().0;
        let id=a.chat.key;
        assert!(a.create_slot());
        a.draft.replace("另一会话");
        (id,second)
    }).unwrap();
    with_app(work[0].hwnd,|a|a.chat.unread=true);
    run_action(Action::Open(root.clone()));
    with_app(home[0].hwnd,|a| {
        a.draft.replace("保留我正在编辑的内容");
        a.draft.select(2,5);
    });
    remember(home[0].hwnd,home[0].draft);
    run_action(Action::Page(Tab::Inbox));
    let items=access(|b|b.items(false)).unwrap();
    assert_eq!(items.iter().map(|r|r.detail.as_str()).take(2).collect::<Vec<_>>(),["先问","再问"]);
    assert_eq!(items[2].kind,Change::Unread);
    click_row(1);
    with_app(work[1].hwnd,|a| {
        assert_eq!(a.chat.key,session);
        assert_eq!(a.chat.tasks.current_key(),Some(second));
        a.answer.replace("第二条的回答");
        assert_eq!(a.draft.text(),"不应发送");
    });
    assert_eq!(with_app(work[0].hwnd,|a|a.chat.unread),Some(true));
    next_item();
    assert_eq!(with_app(work[0].hwnd,|a|a.chat.unread),Some(false));
    next_item();
    with_app(work[1].hwnd,|a| {
        assert_ne!(a.chat.tasks.current_key(),Some(second));
        assert!(a.answer.text().is_empty());
    });
    next_item();
    assert_eq!(with_app(work[1].hwnd,|a|a.answer.text()).unwrap(),"第二条的回答");
    run_action(Action::Back);
    assert_eq!(current().unwrap().dir,root);
    with_app(home[0].hwnd,|a| {
        assert_eq!(a.draft.text(),"保留我正在编辑的内容");
        assert_eq!(a.draft.selection(),(2,5));
    });
    assert!(access(|b|b.feed.back.is_none()).unwrap());
}

#[test]
fn switching_either_side_keeps_both_drafts_and_returns_as_a_pair() {
    let (_window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    let other=root.join("src");
    left.inspect(|a|a.draft.replace("左边原项目"));
    right.inspect(|a|{ a.draft.replace("右边原项目"); a.draft.select(1,3); });
    for side in 0..2 {
        run_action(Action::OpenIn(other.clone(),side));
        let pair=panes::visible().unwrap();
        assert_ne!(pair[0].hwnd,left.hwnd);
        assert_ne!(pair[1].hwnd,right.hwnd);
        assert_eq!(current().unwrap().dir,other);
        for mode in [screens::Mode::Overview,screens::Mode::Chats,screens::Mode::Joined] {
            screens::switch(mode).unwrap();
            assert_eq!(panes::visible().unwrap().map(|p|p.hwnd),pair.map(|p|p.hwnd));
            for p in pair { p.draw(); }
        }
        // 返回箭头只在最左边那一栏。
        for (i,p) in pair.into_iter().enumerate() { assert_eq!(p.inspect(|a|a.header_layout(a.size.0 as f32/a.scale).back),i==0); }
        pair[0].header_click(tabs::Hit::Back);
        assert_eq!(panes::visible().unwrap().map(|p|p.hwnd),[left.hwnd,right.hwnd]);
        assert_eq!(left.inspect(|a|a.draft.text()),"左边原项目");
        right.inspect(|a|{
            assert_eq!(a.draft.text(),"右边原项目");
            assert_eq!(a.draft.selection(),(1,3));
        });
    }
}

#[test]
fn pending_visit_and_return_always_switch_the_pair() {
    let (_window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    let target=right.inspect(|a|{ question(a,"定位右侧"); Target::at(a.hwnd,&a.chat,a.chat.tasks.items().next().map(|i|i.0)) });
    run_action(Action::OpenIn(root.join("src"),1));
    let origin=panes::visible().unwrap();
    remember(origin[0].hwnd,origin[0].draft);
    run_action(Action::Visit(target));
    assert_eq!(panes::visible().unwrap().map(|p|p.hwnd),[left.hwnd,right.hwnd]);
    assert!(right.inspect(|a|a.chat.tasks.answering()));
    run_action(Action::Back);
    assert_eq!(panes::visible().unwrap().map(|p|p.hwnd),origin.map(|p|p.hwnd));
    assert_eq!(current().unwrap().dir,root.join("src"));
}

#[test]
fn next_changes_both_panes_and_preserves_unseen_preview_slot() {
    let (_window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    run_action(Action::OpenIn(root.join("src"),1));
    let other=panes::visible().unwrap()[1];
    left.inspect(|a|{
        a.draft.replace("未发送");
        assert!(a.create_slot());
        question(a,"处理左侧的第二个会话");
        a.select_slot(0);
        a.switch(false);
        a.chat.unread=true;
    });
    remember(other.hwnd,other.draft);
    next_item();
    assert_eq!(panes::visible().unwrap().map(|p|p.hwnd),[left.hwnd,right.hwnd]);
    left.inspect(|a|{
        assert!(a.chat.tasks.answering());
        assert_eq!(a.sessions.active,1);
        assert!(a.slot(0).unread);
    });
}

#[test]
#[ignore="计时依赖本机显示器和桌面合成器"]
fn running_frame_intervals() {
    let (_window,[left,_])=setup();
    motion::enable(true);
    screens::switch(screens::Mode::Overview).unwrap();
    let hwnd=access(|b|b.hwnd).unwrap();
    let mut baseline=Vec::new();
    unsafe {
        let timer=SetTimer(Some(hwnd),8024,80,None);
        assert_ne!(timer,0);
        let mut start=Instant::now();
        while baseline.len()<10 {
            let mut msg=MSG::default();
            if PeekMessageW(&mut msg,Some(hwnd),WM_TIMER,WM_TIMER,PM_REMOVE).as_bool() && msg.wParam.0==timer {
                baseline.push(start.elapsed().as_micros());
                start=Instant::now();
            } else { std::thread::sleep(std::time::Duration::from_millis(1)); }
            assert!(start.elapsed().as_secs()<3);
        }
        let _=KillTimer(Some(hwnd),timer);
    }
    left.inspect(|a|{ a.chat.busy=true; a.chat.started=Some(Instant::now()); a.chat.status="正在验证逐帧更新".repeat(6); });
    access(|b|{ b.shelf.reminders=Reminders::All; b.draw().unwrap(); });
    let mut intervals=Vec::new();
    let mut start=Instant::now();
    for i in 0..64 {
        assert_eq!(crate::gfx::next_beat(hwnd),Some(true));
        if i>=4 { intervals.push(start.elapsed().as_micros()); }
        start=Instant::now();
        if i==63 { left.inspect(|a|a.chat.busy=false); }
        access(|b|{ b.frame_pending=false; b.draw().unwrap(); });
    }
    assert!(crate::gfx::no_beat(hwnd));
    baseline.sort();
    intervals.sort();
    println!("microseconds old median={} new median={} p95={} max={}",baseline[5],intervals[30],intervals[56],intervals[59]);
    assert!(intervals[30]<baseline[5]);
}

#[test]
fn remembered_new_access_does_not_overwrite_other_projects_or_history() {
    let (_window,[left,_])=setup();
    let original=current().unwrap().dir.clone();
    left.inspect(|a|{ a.chat.explicit=true; a.draft.replace("原来只读"); });
    remember_permission(Permission::Full);
    activate(&original.join("src")).unwrap();
    current().unwrap().panes[0].inspect(|a|{
        a.draft.replace("/new");
        a.command_changed();
        a.command_key(13);
        assert_eq!(a.chat.access,Permission::Full);
        a.change_thread("saved".into(),String::new(),History::demo(1),false);
        assert_eq!(a.chat.access,Permission::Read);
        assert_eq!(new_permission(),Permission::Full);
    });
    activate(&original).unwrap();
    left.inspect(|a|{
        assert_eq!(a.chat.access,Permission::Read);
        assert_eq!(a.draft.text(),"原来只读");
    });
}

#[test]
fn permission_choice_and_clear_are_shared_by_all_providers_and_leave_history_intact() {
    let (_window,[left,right])=setup();
    left.inspect(|a|{
        a.switch_permission(Permission::Full);
        assert_eq!(a.chat.access,Permission::Full);
    });
    for agent in ["Codex","Claude","Gemini"] {
        right.inspect(|a|{
            a.reset_saved();
            a.chat.menu=true;
            a.add_agent(agent,sessions::Mode::Full);
            assert_eq!(a.chat.agent(),agent);
            assert_eq!(a.chat.access,Permission::Full);
            let key=a.chat.key;
            a.reader=Reader::new(History::demo(1));
            a.draft.replace("/cl");
            a.command_changed();
            assert!(a.commands_visible());
            a.command_key(13);
            assert!(a.chat.key!=key && !a.chat.busy && a.reader.history.questions.is_empty());
            assert_eq!(a.chat.agent(),agent);
            assert_eq!(a.chat.access,Permission::Full);
            assert!(a.sessions.others.iter().any(|c|c.key==key && !c.parked.history.questions.is_empty()));
            a.switch_permission(Permission::Read);
            assert_eq!(new_permission(),Permission::Read);
            a.switch_permission(Permission::Full);
        });
    }
    assert_eq!(left.inspect(|a|a.chat.access),Permission::Full);
}

#[test]
fn deep_background_unread_stays_marked_without_a_running_frame_clock() {
    let (_window,[left,_])=setup();
    motion::enable(true);
    left.inspect(|a|a.chat.unread=true);
    access(|b|{
        b.alert=None;
        assert!(b.wants_animation(true));
        assert!(!b.wants_animation(false),"后台仅剩未读时应保留静态描边");
    }).unwrap();
    left.inspect(|a|{
        assert!(a.chat.unread);
        a.chat.unread=false;
        a.chat.busy=true;
    });
    access(|b|assert!(b.wants_animation(false),"后台仍在运行时继续刷新进度")).unwrap();
}

#[test]
fn motion_runs_only_for_active_tasks_and_the_usage_area_does_not_open_a_chat() {
    let (_window,[left,right])=setup();
    motion::enable(true);
    left.inspect(|a|{
        a.chat.busy=true;
        a.chat.started=Some(Instant::now()-std::time::Duration::from_secs(73));
        a.chat.status="正在执行 · 核对写入和读取结果".into();
    });
    right.inspect(|a|{ question(a,"选择这次的文件名"); });
    access(|b|{
        b.shelf.reminders=Reminders::All;
        b.draw().unwrap();
        assert!(b.animation.is_some());
        b.usage.example();
    });
    monitor::toggle().unwrap();
    let hwnd=monitor::window().unwrap();
    unsafe { SendMessageW(hwnd,WM_PAINT,None,None); }
    assert!(monitor::checks_usage_area());
    left.inspect(|a|{ a.chat.busy=false; a.chat.unread=true; });
    access(|b|{
        b.draw().unwrap();
        assert!(b.animation.is_some());
        motion::enable(false);
        b.draw().unwrap();
        assert!(b.animation.is_none());
        motion::enable(true);
    });
    left.inspect(|a|a.chat.unread=false);
    access(|b|{
        b.draw().unwrap();
        assert!(b.animation.is_none());
    });
    monitor::close();
}

#[test]
fn monitor_navigation_mute_and_progress_never_submit_an_answer() {
    let (_window,[left,right])=setup();
    left.inspect(|a|{
        a.chat.busy=true;
        a.chat.tasks.plan(crate::codex::Plan { explanation:String::new(),steps:vec![
            ("读取变更".into(),"completed".into()),("验证两栏".into(),"inProgress".into())
        ] });
        assert_eq!(a.chat.tasks.progress(),Some((1,2,"验证两栏")));
    });
    let target=right.inspect(|a|{
        a.draft.replace("这是策划草稿");
        question(a,"确认规则");
        let (key,label,detail)=a.chat.tasks.items().next().unwrap();
        record(a.hwnd,&a.chat,Change::Request(key,label),detail);
        Target::at(a.hwnd,&a.chat,Some(key))
    });
    assert_eq!(access(|b|b.alert.as_ref().map(|v|v.0)),Some(Some(target)));
    monitor::toggle().unwrap();
    let panel=monitor::window().unwrap();
    unsafe { SendMessageW(panel,WM_PAINT,None,None); }
    monitor::reminder(Reminders::Mute);
    assert!(access(|b|b.alert.is_none() && b.shelf.reminders==Reminders::Mute).unwrap());
    left.inspect(|a|record(a.hwnd,&a.chat,Change::Failed,"本地模拟失败"));
    assert!(access(|b|b.alert.is_none()).unwrap());
    let scale=unsafe { GetDpiForWindow(panel) } as f32/96.;
    let point=LPARAM((((94.*scale) as i32)<<16 | 85) as isize);
    unsafe { SendMessageW(panel,WM_LBUTTONDOWN,None,Some(point)); }
    assert!(monitor::window().is_none());
    right.inspect(|a| {
        assert_eq!(a.draft.text(),"这是策划草稿");
        assert_eq!(a.chat.tasks.current_key(),target.request);
        assert_eq!(a.chat.tasks.items().count(),1);
    });
    screens::switch(screens::Mode::Overview).unwrap();
    access(|b|{
        b.draw().unwrap();
        if b.docked() {
            assert_eq!(b.monitor.target(44.,100.),Some(target));
            assert_eq!(b.monitor.target(341.,100.),None);
            assert_eq!(b.monitor.target(44.,155.),None);
        }
    });
    screens::switch(screens::Mode::Joined).unwrap();
}

#[test]
fn previewing_a_request_keeps_both_editors_and_an_expired_target_is_safe() {
    let (_window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    let request=right.inspect(|a|question(a,"预览徽章规则"));
    let request_chat=right.inspect(|a|a.chat.key);
    run_action(Action::Open(root.join("src")));
    let mixed=panes::view();
    let pair=panes::visible().unwrap();
    for p in pair { p.inspect(|a|a.draft.replace("不要换掉")); }
    run_action(Action::Page(Tab::Inbox));
    access(|b|{
        b.draw().unwrap();
        assert!(b.click(b.list_left()+b.list_width()-38.,b.tree_y()+54.).is_none());
        b.draw().unwrap();
        assert_eq!(b.feed.peek.as_ref().unwrap().target.pane,right.hwnd);
    });
    assert_eq!(panes::view(),mixed);
    assert_ne!(left.hwnd,pair[0].hwnd);
    assert!(!right.inspect(|a|a.chat.tasks.answering()));
    right.inspect(|a|assert!(a.chat.tasks.resolve(&request.key())));
    let stale=access(|b|{
        b.draw().unwrap();
        b.click(b.list_left()+b.list_width()-125.,b.tree_y()-16.).unwrap()
    }).unwrap();
    run_action(stale);
    // 请求已经处理掉了，照样带到那条会话，说明一声；两边没发的字都不动。
    assert_ne!(panes::view(),mixed);
    right.inspect(|a|assert!(a.chat.key==request_chat && !a.chat.tasks.answering() && a.info.contains("已处理")));
    for p in pair { assert_eq!(p.inspect(|a|a.draft.text()),"不要换掉"); }
    assert_eq!(access(|b|b.feed.peek.is_none()),Some(true));
}

#[test]
fn overview_lists_worktrees_first_and_opens_both_panes() {
    let (_window,[left,right])=setup();
    let root=current().unwrap().dir.clone();
    let dir=root.join("src");
    screens::switch(screens::Mode::Overview).unwrap();
    let sub=screens::host(0);
    let bar=window().unwrap();
    let parent=unsafe { GetParent(bar).unwrap() };
    assert_ne!(parent,sub);
    let scale=unsafe { GetDpiForWindow(parent) } as f32/96.;
    unsafe { SetWindowPos(parent,None,0,0,(1640.*scale) as i32,(920.*scale) as i32,SWP_NOZORDER|SWP_NOACTIVATE|SWP_NOMOVE).unwrap(); }
    screens::resize().unwrap();
    let action=access(|b|{
        b.update(vec![Project { prunable:0,title:"开发".into(),trees:vec![Tree::folder(root.clone()),Tree::folder(dir.clone())] }]);
        b.draw().unwrap();
        assert_eq!(b.tree_y(),b.tab_y()+TABS+34.);
        let x=b.list_left()+40.;
        let y=b.tree_y()+TREE+22.;
        assert_eq!(b.tree_at(x,y).as_ref(),Some(&dir));
        Action::Open(b.tree_at(x,y).unwrap())
    }).unwrap();
    run_action(action);
    let pair=panes::visible().unwrap();
    assert_ne!(left.hwnd,pair[0].hwnd);
    assert_ne!(right.hwnd,pair[1].hwnd);
    assert_eq!(pair[1].inspect(|a|a.directory.clone()),dir);
}

#[test]
fn withdrawn_request_and_reused_slot_cannot_redirect_a_click() {
    let (_window,panes)=setup();
    let q=with_app(panes[0].hwnd,|a|question(a,"会被撤回")).unwrap();
    run_action(Action::Page(Tab::Inbox));
    access(|b|b.draw().unwrap());
    with_app(panes[0].hwnd,|a| {
        assert!(a.chat.tasks.resolve(&q.key()));
        let (request,h)=sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"cargo test","cwd":"C:/example","reason":"运行测试"}"#);
        a.chat.tasks.push(request,h);
        a.draft.replace("原草稿");
    });
    let stale=access(|b|b.click(40.,b.tree_y()+10.).unwrap()).unwrap();
    run_action(stale);
    // 说明写在会话那一栏上，后来的另一个请求不会被顺手点开。
    assert!(panes[0].inspect(|a|a.info.contains("撤回")));
    assert_eq!(with_app(panes[0].hwnd,|a|a.chat.tasks.answering()),Some(false));
    click_row(0);
    with_app(panes[0].hwnd,|a| {
        assert!(a.chat.tasks.answering());
        assert_eq!(a.draft.text(),"原草稿");
        record(a.hwnd,&a.chat,Change::Stopped,"已结束");
        a.chat.busy=false;
        a.fresh(true);
        a.draft.replace("已经换了会话");
    });
    run_action(Action::Page(Tab::Log));
    click_row(0);
    assert!(with_app(panes[0].hwnd,|a|a.info.contains("已关闭")).unwrap());
    assert_eq!(with_app(panes[0].hwnd,|a|a.draft.text()).unwrap(),"已经换了会话");
}

#[test]
fn pages_keep_filters_and_single_request_opens_its_owner() {
    let (_window,[left,right])=setup();
    let dir=current().unwrap().dir.clone();
    let root=access(|b|key(b.project(&dir).unwrap().0.root())).unwrap();
    let edit=access(|b|b.search.hwnd).unwrap();
    unsafe { SetWindowTextW(edit,w!("Workbench")).unwrap(); }
    run_action(Action::Page(Tab::Chats));
    access(|b|{
        b.feed.search="codex".into();
        b.feed.scope=feed::Scope::All;
        b.feed.archived=true;
        b.feed.top=13;
    });
    run_action(Action::Page(Tab::Log));
    access(|b|b.feed.top=7);
    run_action(Action::Filter(root.clone(),0));
    run_action(Action::Page(Tab::Trees));
    assert_eq!(access(|b|b.search.text()).unwrap(),"Workbench");
    run_action(Action::Page(Tab::Chats));
    access(|b|{
        assert_eq!(b.feed.top,13);
        assert!(b.feed.scope==feed::Scope::All && b.feed.archived);
        assert_eq!(b.chat_input.text(),"codex");
    }).unwrap();
    run_action(Action::Page(Tab::Log));
    assert_eq!(access(|b|b.feed.top),Some(7));
    run_action(Action::Page(Tab::Inbox));
    assert_eq!(access(|b|b.feed.filter.clone()).unwrap(),Some((root.clone(),0)));
    right.inspect(|a|{question(a,"one");});
    let action=access(|b|{
        b.collapsed=false;
        b.overlay=b.narrow;
        let (x,step)=b.columns();
        let row=b.hit_selected().unwrap();
        b.click(x+step/2.,TOP+(row-b.top) as f32*b.row_height()+10.).unwrap()
    }).unwrap();
    assert!(matches!(action,Action::Visit(t) if t.pane==right.hwnd && t.request.is_some()));
    run_action(action);
    right.inspect(|a|assert!(a.chat.tasks.open()));
    left.inspect(|a|{question(a,"two");});
    assert!(matches!(access(|b|b.project_action(root,0)),Some(Action::Filter(_,0))));
}

#[test]
fn builds_match_only_when_the_connected_host_reports_the_same_stamp() {
    use crate::wire::caps;
    let current=crate::host_tests::host_caps();
    assert_eq!(current&caps::ALL,caps::ALL);
    assert_eq!(current>>caps::BUILD_SHIFT,caps::current_build());
    assert_eq!(build_info(true,current)[2],crate::language::tr("构建一致","Matching builds"));
    assert_ne!(build_info(true,current)[2],build_info(true,current^(1<<caps::BUILD_SHIFT))[2]);
    assert_ne!(build_info(true,current)[2],build_info(true,caps::ALL)[2]);
    assert_eq!(build_info(false,current),build_info(false,0));
}

#[test]
fn permission_only_changes_invalidate_search_and_diagnostics_use_fixed_labels() {
    let (_window,[left,_])=setup();
    let target=left.inspect(|a|{
        a.chat.access=Permission::Read;
        a.chat.marks.name="constant".into();
        a.reader.begin("已经发过的问题","Codex");
        a.chat.key
    });
    let hits=||access(|b|{
        b.feed.search=Permission::Read.label().to_lowercase();
        b.chats().iter().any(|r|r.target.session==target)
    }).unwrap();
    assert!(hits());
    left.inspect(|a|a.chat.access=Permission::Full);
    assert!(!hits());
    let summary=diagnostic_summary(1.5,true,[true,false,true],Some(Change::Session("C:/private/token=secret")));
    assert!(summary.contains(crate::language::tr("工作台构建","Workbench build")),"{summary}");
    assert!(summary.contains("150%") && summary.contains("Host") && summary.contains("Gemini"));
    assert!(summary.contains(&format!("v{}",crate::wire::VERSION)));
    assert!(summary.contains(crate::language::tr("活跃会话","Active sessions")));
    assert!(!summary.contains("secret") && !summary.contains("private"));
}

#[test]
fn log_freezes_while_pending_counts_keep_updating_and_project_filter_is_local() {
    let (_window,panes)=setup();
    let root=current().unwrap().dir.clone();
    with_app(panes[0].hwnd,|a|record(a.hwnd,&a.chat,Change::Running,"第一条"));
    run_action(Action::Open(root.join("src")));
    run_action(Action::Page(Tab::Log));
    access(|b|b.feed.pause());
    with_app(current().unwrap().panes[1].hwnd,|a| {
        question(a,"其他项目");
        for n in 0..205 { record(a.hwnd,&a.chat,Change::Session("工具记录"),&format!("工具 {n}")); }
    });
    access(|b| {
        b.draw().unwrap();
        assert_eq!(b.feed.unseen,205);
        assert_eq!(b.feed.history().len(),1);
        assert_eq!(b.feed.history()[0].detail,"第一条");
        assert_eq!(b.items(false).len(),1);
        b.feed.pause();
        assert_eq!(b.feed.history().len(),200);
        assert_eq!(b.feed.history()[0].detail,"工具 204");
        assert_eq!(b.feed.history()[0].stamp.len(),8);
        assert_eq!(b.feed.unseen,0);
    });
    with_app(panes[0].hwnd,|a|question(a,"仅本项目"));
    run_action(Action::Filter(key(&root),0));
    let rows=access(|b|b.items(true)).unwrap();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].detail,"仅本项目");
}

#[test]
#[ignore="真实临时只读对话，后台提问、从待处理跳转并回答、返回原工作树"]
fn live_inbox() {
    if std::env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
    let (_window,panes)=setup();
    let home=current().unwrap().dir.join("src");
    let hwnd=panes[1].hwnd;
    with_app(hwnd,|a| {
        a.fresh(true);
        a.draft.replace("只读界面测试。请只调用一次 request_user_input，询问我选蓝色还是绿色，只问一道题，把蓝色放在第一项，允许自由回答。收到我的选择后只回复所选颜色。不要使用其他工具。");
        a.submit(hwnd);
        a.draft.replace("下一条不发送");
        assert!(a.chat.busy);
    });
    run_action(Action::Open(home.clone()));
    run_action(Action::Page(Tab::Inbox));
    let start=Instant::now();
    let mut replied=false;
    loop {
        assert!(start.elapsed().as_secs()<110);
        unsafe { SendMessageW(hwnd,WM_TIMER,Some(WPARAM(chat::POLL)),None); }
        if !replied && access(|b|!b.items(false).is_empty()).unwrap() {
            let rows=access(|b|b.items(false)).unwrap();
            assert!(matches!(rows[0].kind,Change::Request(_,"等你回答")));
            click_row(0);
            with_app(hwnd,|a| {
                a.draw(hwnd).unwrap();
                assert!(a.chat.tasks.answering());
                if !a.choose_answer(90.,134.) { a.answer.replace("蓝色"); }
                a.reply(false);
                assert_eq!(a.chat.tasks.items().count(),0,"{}",a.info);
                assert_eq!(a.draft.text(),"下一条不发送");
            });
            replied=true;
            run_action(Action::Back);
            assert_eq!(current().unwrap().dir,home);
        }
        if !with_app(hwnd,|a|a.chat.polling()).unwrap() { break }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    assert!(replied);
    let events=access(|b|b.feed.log.iter().map(|r|r.kind).collect::<Vec<_>>()).unwrap();
    eprintln!("inbox events={events:?}");
    assert!(events.contains(&Change::Resolved) && events.contains(&Change::Done));
    click_row(0);
    with_app(hwnd,|a| {
        assert!(!a.chat.unread);
        assert!(a.reader.history.rows.iter().rev().take_while(|r|r.kind!=history::Kind::Answer).any(|r|r.text.contains("蓝色")));
    });
}

#[test]
fn restored_collaboration_filters_by_task_and_keeps_the_original_worker() {
    let saved={
        let (_window,[left,right])=setup();
        left.inspect(|a|{
            a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"AA123456","task":"核对","answers":[[1,3,"Codex","完成"]],"delivered":true}]}"#).unwrap());
        });
        right.inspect(|a|{
            assert!(a.create_slot());
            a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"dedicated":true,"latest":"AA123456","title":"核对目录"}"#).unwrap());
            a.select_slot(0);
        });
        restore::snapshot().unwrap()
    };
    let (_next,[_left,right])=setup();
    restore::restore(&crate::json::Json::parse(&saved).unwrap()).unwrap();
    run_action(Action::Page(Tab::Chats));
    let target=access(|b|{
        let rows=b.chats();
        let owner=rows.iter().find(|r|r.children==1).unwrap().target;
        assert!(rows.iter().all(|r|!r.detail.starts_with("↳")));
        b.feed.search="aa123456".into();
        let found=b.chats();
        assert_eq!(found.len(),2);
        assert_eq!(found[0].target,owner);
        // 协作会话只挂在所属主会话下，不单独成行。
        assert!(found[1].detail.starts_with("↳"));
        b.feed.search.clear();
        assert!(b.chats().iter().all(|r|r.target!=found[1].target));
        found[1].target
    }).unwrap();
    run_action(Action::Visit(target));
    right.inspect(|a|{
        assert_eq!(a.chat.key,target.session);
        assert!(a.chat.relay.belongs("AA123456"));
        assert!(!a.chat.relay.belongs("other"));
        // 跳过去的当场就分好栏：这一栏是队友栏，只列这位主对话的队友。
        assert_eq!(a.header_layout(680.).count,1);
        a.close_slot(a.sessions.active);
        assert!(a.slot(1).relay.belongs("AA123456"));
    });
}
