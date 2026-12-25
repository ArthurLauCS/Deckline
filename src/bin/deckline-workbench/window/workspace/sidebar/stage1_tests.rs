//! 会话列表的回归测试：归属筛选、有效主会话、协作归口、排序、关闭/归档/删除三态、自动归档、未读定位、首屏模型。
use super::*;
use super::super::tests::TestWindow;
use crate::window::workspace::restore::{self,catalog};

fn setup() -> (TestWindow,[Pane;2]) {
    catalog::reset();
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    for p in panes { with_app(p.hwnd,|a|a.draw(a.hwnd).unwrap()); }
    access(|b|b.draw().unwrap());
    (window,panes)
}

thread_local! {
    /// 本测试线程写的 Codex 原始记录，线程结束时删除。只在系统临时目录里，不碰本机真实的 CLI 记录。
    static ROLLOUTS:crate::config::TempDir=crate::config::TempDir(crate::config::temp_path());
}

/// 工作台建立的 Codex 原始记录，关闭后能按工作台记录完整重开。
fn rollout(dir:&Path,id:&str,question:&str)->PathBuf {
    ROLLOUTS.with(|root|{
        std::fs::create_dir_all(&root.0).unwrap();
        let file=root.0.join(format!("rollout-{id}.jsonl"));
        let header=format!(r#"{{"type":"session_meta","payload":{{"id":{},"cwd":{},"originator":"deckline_workbench"}}}}"#,crate::json::quote(id),crate::json::quote(&dir.to_string_lossy()));
        std::fs::write(&file,format!("{header}\n{}\n",format!(r#"{{"role":"user","content":{}}}"#,crate::json::quote(question)))).unwrap();
        file
    })
}

/// 发过一轮的 Codex 会话：有提问记录、线程编号和可重开的原始记录。
fn talk(a:&mut App,id:&str,question:&str) {
    a.reader.begin(question,"Codex");
    a.chat.id=id.into();
    a.chat.path=rollout(&a.directory,id,question);
}

/// 发过一轮、但拿不到可恢复原始记录的 Codex 会话。
fn talk_unrecoverable(a:&mut App,id:&str,question:&str) {
    a.reader.begin(question,"Codex");
    a.chat.id=id.into();
}

/// 已保存过一轮的 Claude 项目会话。
fn talk_claude(a:&mut App,access:Permission,question:&str)->String {
    assert!(a.create_project(access));
    a.reader.begin(question,"Claude");
    a.chat.turn=next_key();
    let p=a.chat.claude.as_mut().unwrap().project.as_mut().unwrap();
    p.save(question,"回答",&[],None).unwrap();
    p.resume=true;
    p.id.clone()
}

/// 重开后等正文从原始记录重建完成。会话不能停在断开、待恢复或读取中。
fn finish_reopen(pane:&Pane) {
    let end=Instant::now()+std::time::Duration::from_secs(5);
    loop {
        with_app(pane.hwnd,|a|a.draw(a.hwnd).unwrap());
        if !pane.inspect(|a|{ a.reopened(); a.chat.loading || a.chat.cold }) { break }
        assert!(Instant::now()<end,"正文没有在 5 秒内重建");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    pane.inspect(|a|assert!(!a.chat.disconnected && !a.chat.cold && !a.chat.loading,"重开后会话可用：{}",a.chat.status));
}

/// 关闭当前页签。
fn close_current(a:&mut App) {
    let n=a.sessions.active;
    let key=a.chat.key;
    a.close_slot(n);
    if (0..=a.sessions.others.len()).any(|i|a.slot(i).key==key) { a.close_slot(n); }
    assert!((0..=a.sessions.others.len()).all(|i|a.slot(i).key!=key),"页签应已关闭");
}

fn closed_rows()->Vec<feed::Row> { access(|b|b.chats().into_iter().filter(|r|r.closed).collect()).unwrap() }

#[test]
fn deep_large_tool_output_search_reaches_the_last_line_without_blocking_the_first_slice() {
    use crate::operation::{Operation,State};
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let key=left.inspect(|a|{
        talk(a,"thread-deep-output","搜索工具日志");
        let op=|state|Operation::local("1","Bash","test".into(),state,"echo","");
        a.reader.operation(op(State::Running),true);
        a.reader.tool_output("1",&format!("{}末行关键字",format!("{}\n","z".repeat(410)).repeat(8192)));
        a.reader.operation(op(State::Passed),true);
        a.reader.finish(false);
        a.chat.key
    });
    let start=Instant::now();
    let mut slices=Vec::new();
    let inline=access(|b|{
        b.feed.search="末行关键字".into();
        b.queue_search();
        let t=Instant::now();
        b.scan_text();
        slices.push(t.elapsed());
        b.feed.body.hits.contains_key(&key)
    }).unwrap();
    while access(|b|{
        let t=Instant::now();
        b.scan_text();
        slices.push(t.elapsed());
        b.feed.body.pending
    }).unwrap() {
        assert!(start.elapsed().as_secs()<10);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    eprintln!("global search UI max {:?}",slices.iter().max());
    let hit=access(|b|b.chats().into_iter().find(|row|row.target.session==key && row.location.contains("末行关键字")).unwrap().target).unwrap();
    run_action(Action::Visit(hit));
    left.inspect(|a|{
        let mut longest=std::time::Duration::ZERO;
        while a.reader.searching() {
            let t=Instant::now();
            a.reader.search_slice();
            longest=longest.max(t.elapsed());
            if a.reader.waiting_for_output() { std::thread::sleep(std::time::Duration::from_millis(1)); }
            assert!(start.elapsed().as_secs()<15);
        }
        eprintln!("reader search UI max {longest:?}");
        assert_eq!(a.reader.selected(),"末行关键字");
    });
    assert!(!inline,"不应在首个界面扫描片段同步解压大段工具日志");
}

#[test]
fn review_search_keeps_saved_replies_when_the_original_log_is_missing() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-missing-log","原问题");
        let path=a.chat.path.clone();
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"AA123456","task":"核对","answers":[[1,2,"Codex","仍然可见的协作答复"]],"delivered":true}]}"#).unwrap());
        close_current(a);
        std::fs::remove_file(path).unwrap();
    });
    assert_eq!(closed_rows().len(),1);
    access(|b|{
        b.feed.search="可见的协作答复".into();
        b.queue_search();
    });
    let start=Instant::now();
    while access(|b|{ b.scan_text(); b.feed.body.pending }).unwrap() {
        assert!(start.elapsed().as_secs()<5);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(closed_rows().iter().any(|row|row.location.contains("协作原文")));
    run_action(Action::Reopen(closed_rows()[0].target.session));
    let start=Instant::now();
    while left.inspect(|a|{
        a.draw(a.hwnd).unwrap();
        a.reopened();
        !a.reader.overlay_open()
    }) {
        assert!(start.elapsed().as_secs()<5,"原始记录缺失也应能查看已保存的协作原文");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    left.inspect(|a|assert!(a.chat.disconnected));
}

#[test]
fn fulltext_crosses_projects_and_finds_an_archived_answer_without_a_member_tab() {
    let (_window,[left,_])=setup();
    let root=current().unwrap().dir.clone();
    left.inspect(|a|{
        talk(a,"thread-archive","讨论解决方案");
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"AA123456","task":"核对","answers":[[1,2,"Codex","先查日志\\n跨项目匹配的结论"]],"delivered":true}]}"#).unwrap());
    });
    run_action(Action::OpenIn(root.join("src"),1));
    run_action(Action::Page(Tab::Chats));
    let other=panes::visible().unwrap()[0];
    other.inspect(|a|a.draft.replace("跨项目匹配的结论"));
    access(|b|{
        b.feed.search="跨项目匹配".into();
        b.queue_search();
        b.scan_text();
        assert!(b.chats().is_empty());
        b.set_scope(feed::Scope::All);
        b.scan_text();
        b.draw().unwrap();
        assert_eq!(b.chats().len(),1);
        assert!(b.chats()[0].location.contains("协作原文"));
    });
    let pick=access(|b|b.click(40.,b.tree_y()+28.)).unwrap().unwrap();
    run_action(pick);
    assert_eq!(current().unwrap().dir,root);
    left.inspect(|a|{ a.draw(a.hwnd).unwrap(); assert!(a.reader.overlay_open()); });
    run_action(Action::Back);
    other.inspect(|a|assert_eq!(a.draft.text(),"跨项目匹配的结论"));
}

#[test]
fn fulltext_finds_open_and_closed_bodies_and_jumps_after_reload() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-search","隐藏的 Needle中文 问题");
        a.chat.marks.name="上周计划".into();
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        talk(a,"thread-live","当前工作");
        a.reader.append("代码 Needle中文()",false);
    });
    access(|b|{
        b.feed.scope=feed::Scope::All;
        b.feed.search="needle中文".into();
        b.queue_search();
    });
    let start=Instant::now();
    while access(|b|{ b.scan_text(); b.feed.body.pending }).unwrap() {
        assert!(start.elapsed().as_secs()<5);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let rows=access(|b|b.chats()).unwrap();
    assert_eq!(rows.len(),2);
    assert!(rows.iter().all(|r|r.location.contains("Needle中文")));
    run_action(Action::Visit(rows.iter().find(|r|!r.closed).unwrap().target));
    left.inspect(|a|{
        while a.reader.searching() { a.reader.search_slice(); }
        assert!(a.reader.search_count().is_some());
    });
    run_action(Action::Reopen(rows.iter().find(|r|r.closed).unwrap().target.session));
    finish_reopen(&left);
    left.inspect(|a|{
        while a.reader.searching() { a.reader.search_slice(); }
        assert_eq!(a.search.text(),"needle中文");
        assert!(a.reader.search_count().is_some());
    });
    access(|b|{
        b.feed.search.clear();
        b.queue_search();
        assert!(b.feed.body.hits.is_empty());
    });
}

#[test]
fn closing_a_tab_keeps_the_main_chat_listed_and_it_reopens_to_continue() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let space=left.inspect(|a|{
        assert_eq!(key(&a.space),key(&current().unwrap().dir));
        talk(a,"thread-keep","整理会话列表");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        a.space.clone()
    });
    // 关闭页签后仍在会话列表，标为「已关闭 · 可重新打开」，不是删除。
    let rows=closed_rows();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].detail,"整理会话列表");
    assert_eq!(rows[0].kind,Change::Session("已关闭"));
    assert_eq!(rows[0].kind.label().0,"已关闭 · 可重新打开");
    assert!(rows[0].location.contains("Codex") && rows[0].location.contains("左栏"));
    let entry=catalog::find(rows[0].target.session).unwrap();
    assert_eq!((key(&entry.space),entry.agent.as_str(),entry.id.as_str()),(key(&space),"Codex","thread-keep"));
    // 点卡片重新打开：回到原栏位的新页签，按原编号续聊，目录里不再重复。
    let action=access(|b|{ b.draw().unwrap(); b.click(40.,b.tree_y()+10.) }).unwrap();
    assert!(matches!(action,Some(Action::Reopen(k)) if k==rows[0].target.session));
    run_action(action.unwrap());
    left.inspect(|a|{
        assert_eq!(a.chat.id,"thread-keep");
        assert_eq!(a.chat.number,entry.number);
    });
    // 正文从原始记录重建，会话可用、不停在断开状态。
    finish_reopen(&left);
    left.inspect(|a|assert!(a.reader.history.questions.iter().any(|(_,q)|q=="整理会话列表")));
    assert!(catalog::entries().is_empty());
    let rows=access(|b|b.chats()).unwrap();
    assert_eq!(rows.len(),1);
    assert!(!rows[0].closed);
}

#[test]
fn closed_owner_keeps_its_collaboration_and_peers_never_list_on_top() {
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"AA123456","task":"核对","answers":[[1,3,"Codex","完成"]],"delivered":true}]}"#).unwrap());
        talk(a,"thread-owner","派单核对目录");
    });
    right.inspect(|a|{
        assert!(a.create_slot());
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"dedicated":true,"latest":"AA123456","title":"核对目录"}"#).unwrap());
        a.reader.begin("核对目录","Codex");
        a.select_slot(0);
    });
    // 协作专用会话不单独成行，只挂在主会话下。
    let rows=access(|b|b.chats()).unwrap();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].children,1);
    left.inspect(|a|{
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
    });
    // 主会话关闭后协作关系仍在：已关闭的主会话下仍挂着原协作成员。
    let rows=access(|b|b.chats()).unwrap();
    assert_eq!(rows.len(),1);
    assert!(rows[0].closed && rows[0].children==1);
    let peers=catalog::find(rows[0].target.session).unwrap().peers;
    assert_eq!(peers,vec![(1,3,"Codex".to_owned(),"AA123456".to_owned())]);
    access(|b|b.feed.expanded.insert(rows[0].target.session));
    let rows=access(|b|b.chats()).unwrap();
    assert_eq!(rows.len(),2);
    assert!(rows[1].detail.starts_with("↳") && !rows[1].closed);
}

#[test]
fn closed_chats_archive_restore_and_delete_without_touching_cli_files() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    // Codex 的原始会话文件：删除只动工作台自己的记录。
    let raw=left.inspect(|a|{
        talk(a,"thread-del","要删除的会话");
        restore::claim(&a.space,"Codex","thread-del");
        assert!(a.create_slot());
        a.select_slot(0);
        let raw=a.slot(0).path.clone();
        close_current(a);
        raw
    });
    let original=std::fs::read_to_string(&raw).unwrap();
    let target=closed_rows()[0].target;
    // 归档移出默认列表，归入「已归档」，可还原。
    library::apply(target,library::Edit::Archive(true));
    assert!(closed_rows().is_empty());
    access(|b|b.toggle_chat_filter(library::ChatButton::Archive));
    assert_eq!(closed_rows().len(),1);
    // 手动移出归档同步刷新最近活动，下一次定时检查不会立刻又收回去。
    catalog::sweep(30,catalog::now()+40*86_400);
    let stale=catalog::find(target.session).unwrap();
    assert!(stale.marks.archived);
    library::apply(target,library::Edit::Archive(false));
    assert!(closed_rows().is_empty());
    access(|b|b.toggle_chat_filter(library::ChatButton::Archive));
    assert_eq!(closed_rows().len(),1);
    assert!(catalog::find(target.session).unwrap().activity+5>=catalog::now(),"移出归档即为最近活动");
    access(|b|b.shelf.archive_days=1);
    assert_eq!(auto_archive(),0,"刚移出归档的不会被下一次检查收回");
    // 改名与置顶也作用在已关闭的会话上。
    library::apply(target,library::Edit::Pin(true));
    assert!(closed_rows()[0].pinned);
    // 删除：经子菜单确认后才执行，只移出列表，CLI 原始文件原样保留。
    library::apply(target,library::Edit::Delete);
    assert!(closed_rows().is_empty() && catalog::entries().is_empty());
    assert!(raw.is_file());
    assert_eq!(std::fs::read_to_string(&raw).unwrap(),original);
}

#[test]
fn deleting_an_open_chat_waits_for_running_tasks_and_keeps_cli_files() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let target=left.inspect(|a|{
        talk(a,"thread-open","运行中的会话");
        a.chat.busy=true;
        Target::at(a.hwnd,&a.chat,None)
    });
    library::apply(target,library::Edit::Delete);
    left.inspect(|a|assert_eq!(a.chat.key,target.session,"运行中不删除"));
    left.inspect(|a|{ a.chat.busy=false; assert!(a.create_slot()); a.select_slot(0); });
    library::apply(target,library::Edit::Delete);
    left.inspect(|a|assert!((0..=a.sessions.others.len()).all(|i|a.slot(i).key!=target.session)));
    assert!(catalog::entries().is_empty(),"删除后不进入已关闭列表");
    assert!(access(|b|b.chats()).unwrap().is_empty());
    left.inspect(|a|assert!(a.sessions.closed.iter().all(|c|c.id!="thread-open"),"删除后不能从最近关闭里找回"));
}

#[test]
fn restart_keeps_the_closed_list_archive_marks_and_collaboration() {
    let saved={
        let (_window,[left,_])=setup();
        left.inspect(|a|{
            a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"BB123456","task":"复核","answers":[[1,3,"Claude","完成"]],"delivered":true}]}"#).unwrap());
            talk(a,"thread-restart","重启后还在");
            a.chat.marks.name="重启验收".into();
            assert!(a.create_slot());
            talk(a,"thread-archived","已归档的会话");
            a.chat.marks.archived=true;
            assert!(a.create_slot());
            a.select_slot(0);
            close_current(a);
            a.select_slot(0);
            close_current(a);
        });
        assert_eq!(catalog::entries().len(),2);
        restore::snapshot().unwrap()
    };
    catalog::reset();
    let (_next,_)=setup();
    restore::restore(&crate::json::Json::parse(&saved).unwrap()).unwrap();
    let mut list=catalog::entries();
    list.sort_by_key(|e|e.id.clone());
    assert_eq!(list.len(),2);
    assert_eq!(list[0].id,"thread-archived");
    assert!(list[0].marks.archived);
    assert_eq!((list[1].id.as_str(),list[1].marks.name.as_str()),("thread-restart","重启验收"));
    assert_eq!(list[1].peers,vec![(1,3,"Claude".to_owned(),"BB123456".to_owned())]);
    run_action(Action::Page(Tab::Chats));
    let rows=closed_rows();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].detail,"重启验收");
    // 重启后重新打开，协作记录随快照恢复。
    run_action(Action::Reopen(rows[0].target.session));
    let desk=current().unwrap();
    let pane=desk.panes.iter().find(|p|p.inspect(|a|a.chat.id=="thread-restart")).unwrap();
    pane.inspect(|a|{
        assert!(a.chat.relay.present());
        assert_eq!(a.chat.marks.name,"重启验收");
        assert_eq!(a.chat.access,Permission::Read,"按关闭前的权限恢复");
    });
    finish_reopen(pane);
}

#[test]
fn worktree_scope_keeps_other_projects_and_missing_folders_out() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let here=left.inspect(|a|{ talk(a,"thread-here","当前工作树"); a.space.clone() });
    let sibling=here.join("src");
    let missing=here.join("已删除的工作树");
    catalog::insert_for_test(&sibling,0,"Codex","thread-sibling","同项目另一工作树",catalog::now(),"{}");
    catalog::insert_for_test(Path::new(r"C:\另一个项目"),1,"Claude","thread-other","其他项目",catalog::now(),"{}");
    catalog::insert_for_test(&missing,0,"Gemini","thread-lost","失效目录里的会话",catalog::now(),"{}");
    let titles=||access(|b|{ let mut v=b.chats().into_iter().map(|r|r.detail).collect::<Vec<_>>(); v.sort(); v }).unwrap();
    // 默认只看当前工作树。
    assert_eq!(titles(),["当前工作树"]);
    access(|b|{
        b.update(vec![Project { prunable:0,title:"同一项目".into(),trees:vec![Tree::folder(here.clone()),Tree::folder(sibling.clone())] }]);
        b.set_scope(feed::Scope::Project);
    });
    assert_eq!(titles(),["同项目另一工作树","当前工作树"]);
    // 全部项目：其他项目与失效目录都在，失效目录单独标明。
    access(|b|b.set_scope(feed::Scope::All));
    assert_eq!(titles().len(),4);
    let lost=access(|b|b.chats().into_iter().find(|r|r.detail=="失效目录里的会话")).unwrap().unwrap();
    assert!(lost.place.starts_with("失效目录"),"{}",lost.place);
    // 失效目录的会话不能误开，原样留在列表里。
    assert!(feed::reopen(lost.target.session).is_err());
    assert_eq!(catalog::entries().len(),3);
    // 归一化：同一目录换斜杠和大小写仍算当前工作树。
    access(|b|{
        b.set_scope(feed::Scope::Tree);
        b.selected=PathBuf::from(here.to_string_lossy().to_uppercase().replace('\\',"/"));
    });
    assert_eq!(titles(),["当前工作树"]);
}

#[test]
fn list_sorts_pinned_then_attention_then_recent_activity() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let now=catalog::now();
    left.inspect(|a|{
        talk(a,"t-old","较早");
        a.chat.activity.set(now-3*86_400);
        for (id,title,age) in [("t-new","最新",60),("t-mid","中间",3600)] {
            assert!(a.create_slot());
            talk(a,id,title);
            a.chat.activity.set(now-age);
        }
        assert!(a.create_slot());
        talk(a,"t-unread","有新回复");
        a.chat.activity.set(now-7*86_400);
        a.chat.unread=true;
        assert!(a.create_slot());
        talk(a,"t-pin","置顶的旧会话");
        a.chat.activity.set(now-30*86_400);
        a.chat.marks.pinned=true;
        a.select_slot(1);
    });
    let titles=access(|b|b.chats().into_iter().map(|r|r.detail).collect::<Vec<_>>()).unwrap();
    assert_eq!(titles,["置顶的旧会话","有新回复","最新","中间","较早"]);
    let stamps=access(|b|b.chats().into_iter().map(|r|r.stamp).collect::<Vec<_>>()).unwrap();
    assert!(stamps.iter().all(|s|!s.is_empty()),"{stamps:?}");
}

#[test]
fn auto_archive_covers_every_period_and_protects_busy_pending_draft_and_pinned() {
    let now=1_800_000_000;
    for days in [1u8,3,7,15,30] {
        let span=u64::from(days)*86_400;
        assert!(!catalog::expired(now-span+1,days,now));
        assert!(catalog::expired(now-span,days,now));
        assert!(!catalog::expired(now-span,0,now),"关闭时不归档");
        assert!(!catalog::expired(0,days,now),"活动时刻未知时不归档");
    }
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    let old=catalog::now()-8*86_400;
    left.inspect(|a|{
        talk(a,"a-plain","超期的普通会话");
        for (id,title) in [("a-busy","运行中"),("a-pin","置顶"),("a-draft","有草稿"),("a-fresh","最近还在用"),("a-ask","待回答")] {
            assert!(a.create_slot());
            talk(a,id,title);
        }
        for i in 0..=a.sessions.others.len() { a.slot_mut(i).activity.set(old); }
        a.slot_mut(1).busy=true;
        a.slot_mut(2).marks.pinned=true;
        a.slot_mut(3).spare.push_back(("没发出去".into(),Default::default()));
        a.slot_mut(4).activity.set(catalog::now());
        a.select_slot(5);
    });
    // 待回答的请求也算待审批。
    left.inspect(|a|{
        let (q,h)=crate::codex::sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","questions":[{"id":"q","header":"确认","question":"继续吗","isOther":true}]}"#);
        a.chat.tasks.push(q,h);
        a.select_slot(4);
    });
    // 已关闭的会话一样按期限归档；有草稿的不收。
    catalog::insert_for_test(&right.inspect(|a|a.space.clone()),1,"Claude","c-closed","已关闭的旧会话",old,"{}");
    let drafted=catalog::insert_for_test(&right.inspect(|a|a.space.clone()),1,"Claude","c-drafted","已关闭但有草稿",old,"{}");
    assert!(catalog::find(drafted).is_some());
    access(|b|b.shelf.archive_days=0);
    assert_eq!(auto_archive(),0,"默认关闭，仅手动");
    access(|b|b.shelf.archive_days=7);
    // 带草稿的已关闭会话：在目录里标记有草稿。
    catalog::set_draft_for_test(drafted,true);
    assert_eq!(auto_archive(),2);
    left.inspect(|a|{
        let archived=(0..=a.sessions.others.len()).filter(|&i|a.slot(i).marks.archived).map(|i|a.slot(i).id.clone()).collect::<Vec<_>>();
        assert_eq!(archived,["a-plain"]);
    });
    let list=catalog::entries();
    assert!(list.iter().find(|e|e.id=="c-closed").unwrap().marks.archived);
    assert!(!list.iter().find(|e|e.id=="c-drafted").unwrap().marks.archived);
    // 再跑一次不重复计数。
    assert_eq!(auto_archive(),0);
    // 当前正在显示的页签即使超期也不收。
    left.inspect(|a|a.chat.activity.set(old));
    assert_eq!(auto_archive(),0,"正在显示的当前页签不自动归档");
    left.inspect(|a|{ assert!(!a.chat.marks.archived); a.select_slot(0); });
    assert_eq!(auto_archive(),1,"切走后不再显示，超期照常归档");
}

#[test]
fn auto_archive_setting_round_trips_and_ignores_unknown_periods() {
    for (line,days) in [("auto-archive|1",1),("auto-archive|3",3),("auto-archive|7",7),("auto-archive|15",15),("auto-archive|30",30),("auto-archive|5",0),("auto-archive|x",0)] {
        let mut shelf=shelf::Shelf::default();
        shelf.read_for_test(line);
        assert_eq!(shelf.archive_days,days,"{line}");
        let text=shelf.text_for_test();
        assert_eq!(text.contains("auto-archive|"),days>0,"{text}");
    }
}

#[test]
fn unread_divider_marks_new_rows_and_return_resumes_from_the_first_unread() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(12));
        a.reader.tail();
        a.chat.id="thread-read".into();
        a.draw(a.hwnd).unwrap();
        a.draw(a.hwnd).unwrap();
        let seen=a.reader.history.rows.len();
        assert_eq!(a.chat.seen_rows,seen,"真实在看时记下读到的位置");
        assert!(a.create_slot());
        // 离开期间收到新回复：从离开前读到的位置标出未读起点。
        let c=a.slot_mut(0);
        c.parked.append("\n\n新回复第一段\n\n新回复第二段\n",false);
        c.unread=true;
        c.unread_from=Some(c.seen_rows);
        c.follow=true;
        a.select_slot(0);
        assert_eq!(a.reader.top_row(),Some(seen),"停在末尾离开的，返回时从第一条未读接着看");
        a.draw(a.hwnd).unwrap();
        assert_eq!(a.reader.unread_row,Some(seen),"正文里画出未读分割线");
        assert!(!a.reader.unread_hint);
        // 新内容不足一屏，定位后末尾也已整行可见，即算看完。
        a.draw(a.hwnd).unwrap();
        assert!(!a.chat.unread,"定位后最新内容已在视口内看完");
        // 用户主动上翻后离开：返回不抢位置，保留未读并在顶部提示「回到未读」。
        a.reader.jump(a.reader.history.questions[2].0);
        a.follow=false;
        a.draw(a.hwnd).unwrap();
        let top=a.reader.top_row();
        a.select_slot(1);
        let c=a.slot_mut(0);
        assert!(c.unread_from.is_none(),"看过后离开，旧分割线收起");
        c.parked.append("\n\n又一条新回复\n",false);
        c.unread=true;
        c.unread_from=Some(c.parked.history.rows.len()-1);
        a.select_slot(0);
        assert_eq!(a.reader.top_row(),top);
        assert!(a.chat.unread,"停在上翻的位置，没看到新内容，不算已读");
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread && a.reader.unread_hint,"顶部提示「回到未读」");
        // 点「回到未读」：回到分割线，提示收起；滚到底看完才算已读。
        assert!(a.back_to_unread());
        assert_eq!(a.reader.top_row(),a.chat.unread_from);
        assert!(a.chat.unread,"刚回到分割线还没看完，不立即清");
        a.draw(a.hwnd).unwrap();
        assert!(!a.reader.unread_hint);
        a.draw(a.hwnd).unwrap();
        assert!(!a.chat.unread,"最新内容整行看完即算已读");
    });
}

#[test]
fn reading_position_and_unread_start_survive_a_restart() {
    let reader=Reader::new(History::demo(20));
    for row in [0,3,reader.history.questions[5].0,reader.history.questions[5].0+2,reader.history.rows.len()-1] {
        assert_eq!(restore::locate(&reader,restore::anchor(&reader,row)),Some(row),"{row}");
    }
    // 重建后这一问变短：收在这一问的末行，不跳到别的提问。
    let (q,_)=restore::anchor(&reader,reader.history.questions[5].0);
    let next=reader.history.questions[6].0;
    assert_eq!(restore::locate(&reader,(q,10_000)),Some(next-1));
    assert_eq!(restore::locate(&reader,(999,0)),None);
    let dir=std::env::current_dir().unwrap();
    let target=reader.history.questions[7].0+1;
    let mut c=chat::Chat::new(&dir);
    let (q,d)=restore::anchor(&reader,target);
    c.position=Some((q,d,12.));
    let rebuilt=restore::restored_reader(&mut c,History::demo(20));
    assert_eq!(rebuilt.top_row(),Some(target),"上翻的阅读位置原样放回");
    assert_eq!(rebuilt.top_offset(),12.);
    // 未读：没有上翻位置时从第一条未读开始。
    let mut c=chat::Chat::new(&dir);
    let unread=reader.history.questions[9].0;
    c.unread=true;
    c.pending_unread=Some(restore::anchor(&reader,unread));
    let rebuilt=restore::restored_reader(&mut c,History::demo(20));
    assert_eq!(c.unread_from,Some(unread));
    assert_eq!(rebuilt.top_row(),Some(unread));
    assert_eq!(c.seen_rows,unread);
}

#[test]
fn saved_sessions_carry_activity_position_and_unread_start() {
    let saved={
        let (_window,[left,_])=setup();
        left.inspect(|a|{
            a.switch(true);
            a.init_gemini(crate::gemini::Session::with_access(crate::gemini::Access::Full));
            a.reader=Reader::new(History::demo(15));
            a.chat.explicit=true;
            a.chat.activity.set(1_700_000_000);
            let row=a.reader.history.questions[4].0;
            a.reader.place(row,0.);
            a.chat.unread=true;
            a.chat.unread_from=Some(a.reader.history.questions[6].0);
        });
        restore::snapshot().unwrap()
    };
    let j=crate::json::Json::parse(&saved).unwrap();
    let row=j.get("desks").arr()[0].get("panes").arr()[0].arr().iter().find(|v|v.get("activity").u64()==1_700_000_000).cloned().unwrap();
    assert_eq!(row.get("position").arr().len(),3);
    assert_eq!(row.get("unreadAt").arr().len(),2);
    assert!(row.get("unread").bool());
}

#[test]
fn blank_draft_temporary_and_team_tabs_never_enter_the_closed_list() {
    let (_window,[left,right])=setup();
    left.inspect(|a|{
        // 空白页签。
        assert!(a.create_slot());
        assert!(a.create_slot());
        close_current(a);
        // 只有草稿、没发过消息的页签：关闭需确认，但不进会话列表。
        a.draft.replace("只写了草稿");
        close_current(a);
        // 临时会话。
        assert!(a.create_slot());
        a.fresh(true);
        a.reader.begin("临时问题","Codex");
        a.chat.id="thread-temp".into();
        close_current(a);
    });
    right.inspect(|a|{
        // 协作专用会话只收起，不进会话列表。
        assert!(a.create_slot());
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"dedicated":true,"latest":"CC123456","title":"协作"}"#).unwrap());
        a.reader.begin("协作问题","Codex");
        a.chat.id="thread-team".into();
        let n=a.sessions.active;
        a.close_slot(n);
    });
    assert!(catalog::entries().is_empty(),"{:?}",catalog::entries().iter().map(|e|e.id.clone()).collect::<Vec<_>>());
}

fn row_named(title:&str)->feed::Row { access(|b|b.chats().into_iter().find(|r|r.detail==title)).unwrap().unwrap_or_else(||panic!("列表里没有「{title}」")) }

const TEAM:&str=r#"{"history":[{"id":"DD123456","task":"复核","answers":[[1,2,"Codex","完成"]],"delivered":true}]}"#;

/// 删除后的会话 Ctrl+Shift+T 不能复活；撤销关闭以会话列表为准，不绕过归档、不覆盖改名；有协作记录的会话也能撤销关闭。
#[test]
fn deleted_chats_never_come_back_and_undo_close_follows_the_list() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-gone","要删的会话");
        assert!(a.create_slot());
        talk(a,"thread-kept","改名归档的会话");
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(TEAM).unwrap());
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        a.select_slot(0);
        close_current(a);
        assert!(a.info.contains("可从会话列表重新打开"),"{}",a.info);
    });
    // 在列表里删除一条、给另一条改名并归档。
    library::apply(row_named("要删的会话").target,library::Edit::Delete);
    let kept=row_named("改名归档的会话").target;
    assert!(catalog::update(kept.session,|m|m.name="列表里改的名".into()));
    library::apply(kept,library::Edit::Archive(true));
    left.inspect(|a|{
        a.reopen_tab();
        assert_eq!(a.chat.id,"thread-kept","有协作记录的会话也能撤销关闭");
        assert!(a.chat.relay.present(),"协作关系随列表记录回来");
        assert_eq!(a.chat.marks.name,"列表里改的名","不被旧副本覆盖");
        assert!(a.chat.marks.archived,"撤销关闭不绕过归档");
        assert!(a.info.contains("已归档"),"{}",a.info);
        a.reopen_tab();
        assert!((0..=a.sessions.others.len()).all(|i|a.slot(i).id!="thread-gone"),"已删除的会话不能复活");
        assert!(a.info.contains("没有可撤销关闭的会话"),"{}",a.info);
    });
    assert!(catalog::entries().is_empty());
}

/// 从「已归档」打开仅浏览不取消归档；发送新消息时自动回到活跃列表。
#[test]
fn archived_chats_stay_archived_while_browsing_and_return_when_a_message_is_sent() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-arch","归档后再聊");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
    });
    library::apply(row_named("归档后再聊").target,library::Edit::Archive(true));
    access(|b|b.toggle_chat_filter(library::ChatButton::Archive));
    run_action(Action::Reopen(row_named("归档后再聊").target.session));
    left.inspect(|a|{
        assert_eq!(a.chat.id,"thread-arch");
        assert!(a.chat.marks.archived,"打开查看不改归档");
        assert!(a.info.contains("发新消息后回到会话列表"),"{}",a.info);
    });
    assert_eq!(access(|b|b.chats().len()).unwrap(),1,"仍在已归档视图里");
    access(|b|b.toggle_chat_filter(library::ChatButton::Archive));
    assert!(access(|b|b.chats().is_empty()).unwrap(),"默认列表里还没有它");
    // 正文从原始记录重建完成，会话可用。
    finish_reopen(&left);
    let (client,emit,_receive)=Client::local_queue();
    let key=left.inspect(|a|{
        a.chat.client=Some(client);
        a.draft.replace("继续这条");
        let hwnd=a.hwnd;
        a.submit(hwnd);
        // 相邻交互：已发出但后台还没确认受理时仍在已归档里，被拒收不会提前解除。
        assert!(a.chat.busy && a.chat.marks.archived && a.chat.unarchive_pending,"受理前不提前解除归档");
        a.chat.key
    });
    emit.send(crate::codex::Event::Running).unwrap();
    left.inspect(|a|{ a.poll(a.hwnd); assert!(!a.chat.marks.archived,"后台确认受理后回到活跃列表"); });
    assert!(access(|b|b.chats().iter().any(|r|!r.closed && r.target.session==key)).unwrap(),"回到默认会话列表");
}

/// 删除通用对话里的会话不改变原始记录的归属，不会出现在主工作树的历史里。
#[test]
fn deleting_a_general_chat_keeps_its_history_out_of_the_main_tree() {
    let (_window,_)=setup();
    let root=current().unwrap().dir.clone();
    let general=crate::projects::general(&root);
    restore::claim(&general,"Codex","thread-general");
    catalog::insert_for_test(&general,0,"Codex","thread-general","通用对话里的会话",catalog::now(),"{}");
    assert!(!restore::owns(&root,"Codex","thread-general"));
    catalog::delete(&general,"Codex","thread-general","").unwrap();
    assert!(catalog::entries().is_empty());
    assert!(!restore::owns(&root,"Codex","thread-general"),"主工作树历史不列出被删的通用对话");
    assert!(restore::owns(&general,"Codex","thread-general"),"原始记录仍归通用对话");
}

/// 关闭时记录暂时存不下——保留页签、输入与草稿并说明，不提示已关闭、列表里也不缺这条。
#[test]
fn a_close_that_cannot_be_saved_keeps_the_tab() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        talk(a,"thread-files","附件还在读");
        a.draft.replace("没发的话");
        let _loading=a.files.loading_for_test();
        assert!(a.create_slot());
        a.select_slot(0);
        let key=a.chat.key;
        a.close_slot(0);
        a.close_slot(0);
        assert_eq!(a.chat.key,key,"页签保留");
        assert_eq!(a.draft.text(),"没发的话");
        assert!(a.info.contains("附件仍在读取") && a.info.contains("页签已保留"),"{}",a.info);
        assert!(catalog::entries().is_empty());
        assert!(a.sessions.recent.is_empty() && a.sessions.closed.is_empty());
    });
}

/// 从 Claude 项目历史或 Codex 历史重开仍在会话列表里的会话，与列表同一份记录：协作关系、草稿与关闭后改过的标记都回来；
/// 权限按历史入口的承诺恢复为只读，绝不沿用或放宽成关闭前的完整权限；重开后正文重建完成、会话可用。
#[test]
fn reopening_from_history_keeps_team_draft_and_marks() {
    use crate::claude::project::Project;
    let (_window,[left,_])=setup();
    let id=left.inspect(|a|{
        let id=talk_claude(a,Permission::Full,"Claude 派单整理");
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(TEAM).unwrap());
        a.draft.replace("留着的草稿");
        close_current(a);
        id
    });
    let entry=catalog::entries()[0].clone();
    assert_eq!(entry.mode,"完整权限","关闭前是完整权限");
    assert!(catalog::update(entry.key,|m|m.name="列表里改的名".into()));
    left.inspect(|a|{
        a.chat.menu=true;
        // 「Claude 历史」列表把这一条标为「项目只读」。
        let p=Project::reopen(&a.directory,&id,Permission::Read).unwrap();
        a.load_saved(Some(p));
        assert!(a.chat.project().is_some_and(|p|p.id==id));
        assert!(a.chat.relay.present(),"协作关系保留");
        assert_eq!(a.chat.marks.name,"列表里改的名");
        assert_eq!(a.draft.text(),"留着的草稿");
        // 界面写着「项目只读」，续聊不能带着完整权限。
        assert_eq!(a.chat.access,Permission::Read);
        assert_eq!(a.chat.project().unwrap().access,Permission::Read,"发给 Claude 的项目权限同为只读");
        assert_eq!(a.chat.mode_key(),"只读");
    });
    finish_reopen(&left);
    left.inspect(|a|assert_eq!(a.chat.access,Permission::Read,"正文重建后仍是只读"));
    assert!(catalog::entries().is_empty(),"列表里不重复");
    // 再关闭：列表记下的是只读，之后从列表重开也不会回到完整权限。
    left.inspect(|a|{ a.draft.clear(); assert!(a.create_slot()); let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).project().is_some_and(|p|p.id==id)).unwrap(); a.select_slot(n); close_current(a); });
    assert_eq!(catalog::entries()[0].mode,"只读");
    // Codex 历史入口：完整权限关闭，从历史打开同样只读。
    left.inspect(|a|{
        assert!(a.create_slot());
        a.full_thread();
        talk(a,"thread-history","Codex 派单");
        assert_eq!(a.chat.access,Permission::Full);
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(TEAM).unwrap());
        assert!(a.create_slot());
        let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).id=="thread-history").unwrap();
        a.select_slot(n);
        close_current(a);
        let entry=crate::codex::Entry { id:"thread-history".into(),title:String::new(),updated:0,path:PathBuf::new(),model:String::new(),effort:String::new() };
        // 在一个空白的 Codex 页签里打开 Codex 历史。
        assert!(a.create_slot());
        let hwnd=a.hwnd;
        a.browse(hwnd,Some(entry));
        assert_eq!(a.chat.id,"thread-history");
        assert!(a.chat.relay.present());
        assert_eq!(a.chat.access,Permission::Read,"从历史打开恢复只读");
    });
    finish_reopen(&left);
    // 同一会话从会话列表重开则保留关闭前的权限。
    left.inspect(|a|{
        assert!(a.create_slot());
        a.full_thread();
        talk(a,"thread-list","从列表重开");
        assert!(a.create_slot());
        let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).id=="thread-list").unwrap();
        a.select_slot(n);
        close_current(a);
    });
    let key=catalog::entries().into_iter().find(|e|e.id=="thread-list").unwrap().key;
    run_action(Action::Reopen(key));
    left.inspect(|a|assert_eq!((a.chat.id.as_str(),a.chat.access),("thread-list",Permission::Full)));
    finish_reopen(&left);
}

/// 切换发送方式留下的草稿、顺便问草稿，关闭前后都受自动归档保护。
#[test]
fn drafts_left_in_other_send_modes_protect_from_auto_archive() {
    use crate::window::steer::Mode;
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let old=catalog::now()-40*86_400;
    left.inspect(|a|{
        talk(a,"thread-steer","切换方式留下草稿");
        a.chat.compose.drafts[Mode::Steer as usize].0="立即调整的草稿".into();
        assert!(a.create_slot());
        talk(a,"thread-btw","只有顺便问草稿");
        a.chat.btw_draft="顺便问一句".into();
        assert!(a.create_slot());
        for i in 0..=a.sessions.others.len() { a.slot_mut(i).activity.set(old); }
        // 打开时：两条都有未发内容，不收。
        assert!(a.has_unsent(a.slot(0)) && a.has_unsent(a.slot(1)));
    });
    access(|b|b.shelf.archive_days=30);
    assert_eq!(auto_archive(),0);
    left.inspect(|a|{
        a.select_slot(0);
        close_current(a);
        a.select_slot(0);
        close_current(a);
    });
    // 关闭后：目录按同一份判断记下有草稿。
    assert!(catalog::entries().iter().all(|e|e.draft),"{:?}",catalog::entries().iter().map(|e|(e.id.clone(),e.draft)).collect::<Vec<_>>());
    assert_eq!(auto_archive(),0,"关闭后同样不收");
}

/// 用户正在上翻读旧内容时新回复不算已读；首段文字即使续写在预留的空行里也落在未读分割线之后。
#[test]
fn a_reply_arriving_while_reading_older_text_stays_unread() {
    use crate::codex::Event;
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(20));
        a.reader.tail();
        a.chat.id="thread-up".into();
        let (client,emit,_)=Client::local_queue();
        a.chat.client=Some(client);
        let hwnd=a.hwnd;
        // 发出问题后在底部看着，回复的空行已预留。
        a.reader.begin("新的问题","Codex");
        a.follow=true;
        a.chat.busy=true;
        a.chat.last_reply=Some(String::new());
        a.draw(hwnd).unwrap();
        a.draw(hwnd).unwrap();
        let reply=a.reader.history.rows.len()-1;
        assert_eq!(a.chat.seen_rows,reply,"生成中的末行还会变长，不算看完");
        // 上翻去读旧内容。
        a.reader.jump(a.reader.history.questions[3].0);
        a.follow=false;
        a.draw(hwnd).unwrap();
        emit.send(Event::Text("首段新回复".into())).unwrap();
        a.poll(hwnd);
        assert_eq!(a.chat.unread_from,Some(reply),"未读起点在首段之前");
        assert!(a.reader.history.rows[reply].text.contains("首段新回复"));
        emit.send(Event::Done).unwrap();
        a.poll(hwnd);
        assert!(a.chat.unread,"正在上翻时完成的回复仍是未读");
        a.draw(hwnd).unwrap();
        assert!(a.chat.unread && a.reader.unread_hint,"顶部提示「回到未读」");
        assert!(a.back_to_unread());
        assert!(a.chat.unread && a.reader.top_row()==Some(reply),"回到未读起点，看完前保留未读");
        a.reader.tail();
        a.draw(a.hwnd).unwrap();
        assert!(!a.chat.unread,"滚到底看完最新内容才清未读");
    });
}

/// 重启恢复时未读起点与上翻位置都保留，装入其他页签切走不会清掉未读起点，当前页也不会被拉到未读行。
#[test]
fn restart_keeps_the_unread_start_and_the_reading_position_together() {
    let (saved,unread)={
        let (_window,[left,_])=setup();
        let unread=left.inspect(|a|{
            a.switch(true);
            // Gemini 正文随存档立即恢复。
            let turns=(0..8).map(|i|format!(r#"["问题 {i}","回答 {i} 第一段\n\n回答 {i} 第二段\n\n回答 {i} 第三段"]"#)).collect::<Vec<_>>().join(",");
            let mut session=crate::gemini::Session::with_access(crate::gemini::Access::Full);
            session.load_turns(&crate::json::Json::parse(&format!(r#"{{"turns":[{turns}]}}"#)).unwrap()).unwrap();
            a.init_gemini(session);
            a.chat.explicit=true;
            let rows=a.reader.history.rows.len();
            assert!(rows>=10,"{rows}");
            a.reader.place(1,0.);
            a.chat.unread=true;
            a.chat.unread_from=Some(rows-2);
            assert!(a.create_slot());
            a.chat.explicit=true;
            a.select_slot(0);
            a.reader.place(1,0.);
            // 重启前当前页是另一条，Gemini 会话先装入、随后被切走。
            a.select_slot(1);
            rows-2
        });
        (restore::snapshot().unwrap(),unread)
    };
    catalog::reset();
    let (_next,[left,_])=setup();
    restore::restore(&crate::json::Json::parse(&saved).unwrap()).unwrap();
    left.inspect(|a|{
        let n=(0..=a.sessions.others.len()).find(|&i|a.slot(i).unread).expect("未读状态保留");
        assert_eq!(a.slot(n).unread_from,Some(unread),"未读起点没被中途切换清掉");
        a.select_slot(n);
        assert_eq!(a.reader.top_row(),Some(1),"上翻位置保留，不被拉到未读行");
        assert!(a.chat.unread && a.unread_hint());
    });
}

/// 从侧栏返回会话不跳底、不覆盖用户上翻的位置。
#[test]
fn returning_from_the_sidebar_keeps_the_reading_position() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let target=left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(20));
        a.reader.tail();
        a.chat.id="thread-pos".into();
        a.draw(a.hwnd).unwrap();
        a.reader.jump(a.reader.history.questions[4].0);
        a.follow=false;
        a.draw(a.hwnd).unwrap();
        let t=Target::at(a.hwnd,&a.chat,None);
        assert!(a.create_slot());
        t
    });
    let top=left.inspect(|a|a.slot(0).parked.top_row());
    feed::visit(target,None).unwrap();
    left.inspect(|a|assert_eq!(a.reader.top_row(),top,"侧栏返回不跳底"));
}

/// 搜索命中已关闭会话后按回车与点击一致，直接重新打开。
#[test]
fn enter_on_a_closed_search_hit_reopens_it() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-enter","回车重开的会话");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
    });
    let input=access(|b|{
        b.feed.search="回车重开".into();
        b.draw().unwrap();
        assert!(b.feed.shown.first().is_some_and(|r|r.closed));
        b.chat_input.hwnd
    }).unwrap();
    let msg=MSG { hwnd:input,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
    assert!(library::key_down(&msg,false));
    assert!(catalog::entries().is_empty());
    left.inspect(|a|assert_eq!(a.chat.id,"thread-enter"));
}

/// 从列表重开旧会话，项目这次还没打开过的，标签行上就只有它；用户写了字的空白标签不动。
#[test]
fn reopening_a_closed_chat_leaves_no_blank_tab_beside_it() {
    let (_window,[left,_])=setup();
    screens::set_single(true);
    let root=current().unwrap().dir.clone();
    for (folder,question,draft) in [("src","上周问过的",""),("docs","上月问过的","没发的话")] {
        activate(&root).unwrap();
        left.inspect(|a|{ assert!(a.create_slot()); talk_gemini(a,question); close_current(a); });
        let entry=catalog::take(catalog::entries()[0].key).unwrap();
        let row=catalog::row(&entry).unwrap();
        let space=root.join(folder);
        if !draft.is_empty() { activate(&space).unwrap(); current().unwrap().panes[0].inspect(|a|{ a.preset(&["Codex"],false); a.draft.replace(draft); }); }
        let key=catalog::insert_for_test(&space,0,"Gemini",&entry.id,question,catalog::now(),&row);
        feed::reopen(key).unwrap();
        let pane=current().unwrap().panes[0];
        assert_eq!(current().unwrap().dir,space);
        finish_reopen(&pane);
        pane.inspect(|a|{
            assert!(a.reader.history.questions.iter().any(|(_,q)|q==question));
            let rest=a.sessions.others.iter().map(|c|c.draft.as_str()).collect::<Vec<_>>();
            assert!(if draft.is_empty() { rest.is_empty() } else { rest.contains(&draft) },"{rest:?}");
        });
        catalog::reset();
    }
}

/// 以前聊过、标签都关了的项目，点项目名只有一条空白的。接着重开旧会话或新开一条，空白的那条让开，选的是哪家、什么权限都一样。
#[test]
fn the_blank_tab_of_a_known_project_gives_way() {
    use crate::window::sessions::Mode;
    let (_window,[left,_])=setup();
    screens::set_single(true);
    left.inspect(|a|{ assert!(a.create_slot()); talk_gemini(a,"上周问过的"); close_current(a); });
    let row=catalog::row(&catalog::entries()[0]).unwrap();
    let root=crate::config::TempDir(crate::config::temp_path());
    let mut n=0;
    for agent in STARTERS { for access in [Permission::Read,Permission::Review,Permission::Full] { for fresh in [false,true] {
        n+=1;
        access_first(agent);
        remember_permission(access);
        let space=root.0.join(n.to_string());
        std::fs::create_dir_all(&space).unwrap();
        let key=catalog::insert_for_test(&space,0,"Gemini",&format!("old-{n}"),"上周问过的",catalog::now(),&row);
        activate(&space).unwrap();
        let pane=current().unwrap().panes[0];
        let look=||pane.inspect(|a|(a.sessions.others.len(),a.chat.agent()));
        assert_eq!(look(),(0,agent));
        if fresh { pane.inspect(|a|assert!(a.add_agent("Gemini",Mode::Full))); } else { feed::reopen(key).unwrap(); }
        assert_eq!(look(),(0,"Gemini"),"{agent} {access:?} {fresh}");
    }}}
    // 「顺便问」问过答完的，空白标签里只有这一问，也不能清掉。
    access_first("Claude");
    let space=root.0.join("btw");
    std::fs::create_dir_all(&space).unwrap();
    let key=catalog::insert_for_test(&space,0,"Gemini","old-btw","上周问过的",catalog::now(),&row);
    activate(&space).unwrap();
    let pane=current().unwrap().panes[0];
    let asked=pane.inspect(|a|{ a.side_question_for_test("顺便问的","答完了"); a.chat.key });
    feed::reopen(key).unwrap();
    pane.inspect(|a|assert!(a.find_key(asked).is_some()));
}

fn access_first(agent:&str) { access(|b|b.shelf.reserved.insert("new_project".into(),agent.into())); }

/// 协作子会话有待审批时冒泡到主会话行，按冒泡后的状态排序，归属位置行仍在。
#[test]
fn team_requests_bubble_up_sort_first_and_keep_the_place() {
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    let now=catalog::now();
    left.inspect(|a|{
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"EE123456","task":"核对","answers":[[1,4,"Codex","完成"]],"delivered":true}]}"#).unwrap());
        talk(a,"thread-owner","有协作待审批的主会话");
        a.chat.activity.set(now-5*86_400);
        assert!(a.create_slot());
        talk(a,"thread-new","刚有新回复的会话");
        a.chat.activity.set(now);
        a.chat.unread=true;
        a.select_slot(0);
    });
    right.inspect(|a|{
        assert!(a.create_slot());
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"dedicated":true,"latest":"EE123456","title":"核对目录"}"#).unwrap());
        a.reader.begin("核对目录","Codex");
        let (q,h)=crate::codex::sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","questions":[{"id":"q","header":"确认","question":"继续吗","isOther":true}]}"#);
        a.chat.busy=true;
        a.chat.tasks.push(q,h);
        a.select_slot(0);
    });
    let rows=access(|b|b.chats()).unwrap();
    assert_eq!(rows[0].detail,"有协作待审批的主会话","冒泡后按最终状态排在最前");
    assert!(matches!(rows[0].kind,Change::Request(..)));
    assert!(rows[0].assist.is_some(),"一键直达处理");
    assert!(!rows[0].place.is_empty(),"项目与工作树位置仍在");
    assert_eq!(rows[1].detail,"刚有新回复的会话");
}

/// 分割线标签不被裁切；英文界面临时权限不残留中文；临时会话不进长期列表。
#[test]
fn divider_label_stays_visible_and_temporary_chats_stay_out_of_the_list() {
    let header=40.;
    assert!(crate::reader::divider_label_top(header,header,header+400.)>=header,"贴顶时画在线下");
    assert_eq!(crate::reader::divider_label_top(header+100.,header,header+400.),header+91.);
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        assert!(a.create_slot());
        a.fresh(true);
        a.reader.begin("临时问题","Codex");
        a.chat.turn=next_key();
        crate::language::set(true);
        assert_eq!(a.chat.mode(),"Temporary");
        crate::language::set(false);
        assert_eq!(a.chat.mode(),"临时");
    });
    assert!(access(|b|b.chats().is_empty()).unwrap(),"有对话的临时会话不进长期列表");
    left.inspect(|a|assert!((0..=a.sessions.others.len()).any(|i|a.slot(i).temporary),"仍在标签栏里"));
}

/// 发过一轮、没有服务编号的 Gemini 本地问答。
fn talk_gemini(a:&mut App,question:&str) {
    let mut session=crate::gemini::Session::with_access(crate::gemini::Access::Full);
    session.load_turns(&crate::json::Json::parse(&format!(r#"{{"turns":[[{},"回答"]]}}"#,crate::json::quote(question))).unwrap()).unwrap();
    a.init_gemini(session);
    a.chat.explicit=true;
}

fn slot_with(a:&App,f:impl Fn(&chat::Chat)->bool)->Option<usize> { (0..=a.sessions.others.len()).find(|&i|f(a.slot(i))) }

/// 没有服务编号的 Gemini 会话关闭、撤销、再关闭始终覆盖写同一个正文文件；删除后列表、索引与文件一起移除，撤销也找不回。
#[test]
fn local_gemini_chats_keep_one_fixed_file_and_delete_removes_it() {
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir.0).unwrap();
    // 只数正文文件；目录索引 index.bin 关闭、删除时单独同步落盘。
    let files=||std::fs::read_dir(&dir.0).unwrap().filter(|e|e.as_ref().unwrap().file_name()!="index.bin").count();
    let (_window,[left,_])=setup();
    catalog::set_folder(Some(dir.0.clone()));
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        a.switch(true);
        talk_gemini(a,"本地问答");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
    });
    assert_eq!(files(),1,"关闭写一个正文文件");
    let entry=catalog::find(row_named("本地问答").target.session).unwrap();
    assert!(entry.id.starts_with("local-"),"{}",entry.id);
    let file=entry.file().to_owned();
    // Ctrl+Shift+T 撤销：认同一个本地编号与文件。
    left.inspect(|a|{
        a.reopen_tab();
        assert_eq!(a.chat.local_id,entry.id);
        assert_eq!(a.chat.closed_file,file);
        a.draft.clear();
        close_current(a);
    });
    assert_eq!(files(),1,"再次关闭覆盖写同一个文件，不另生成");
    let again=catalog::find(row_named("本地问答").target.session).unwrap();
    assert_eq!((again.id.as_str(),again.file()),(entry.id.as_str(),file.as_str()));
    // 从列表重开后删除：真正移出列表、索引和正文文件。
    run_action(Action::Reopen(again.key));
    let target=left.inspect(|a|{ assert_eq!(a.chat.local_id,entry.id); Target::at(a.hwnd,&a.chat,None) });
    left.inspect(|a|{ assert!(a.create_slot()); a.select_slot(0); });
    library::apply(target,library::Edit::Delete);
    assert!(catalog::entries().is_empty());
    assert!(access(|b|b.chats().iter().all(|r|r.detail!="本地问答")).unwrap(),"列表里不再出现");
    assert_eq!(files(),0,"正文文件随删除移除");
    left.inspect(|a|{
        a.reopen_tab();
        assert!(slot_with(a,|c|c.local_id==entry.id).is_none(),"删除后撤销不能复活");
    });
    catalog::set_folder(None);
}

/// 左栏关闭 → 右栏重开并续写 → 右栏关闭 → 左栏 Ctrl+Shift+T，取回的是列表里的最新记录，不是左栏的旧副本。
#[test]
fn undo_close_after_another_pane_reopened_returns_the_latest_record() {
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-cross","两栏轮流打开");
        a.draft.replace("左栏的旧草稿");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
    });
    let entry=crate::codex::Entry { id:"thread-cross".into(),title:String::new(),updated:0,path:PathBuf::new(),model:String::new(),effort:String::new() };
    right.inspect(|a|{
        a.switch(true);
        assert!(a.create_slot());
        let hwnd=a.hwnd;
        a.browse(hwnd,Some(entry));
        assert_eq!(a.chat.id,"thread-cross");
        assert_eq!(a.draft.text(),"左栏的旧草稿");
    });
    finish_reopen(&right);
    right.inspect(|a|{
        a.draft.replace("右栏改过的新草稿");
        a.chat.marks.name="右栏改的名".into();
        close_current(a);
    });
    left.inspect(|a|{
        a.reopen_tab();
        assert_eq!(a.chat.id,"thread-cross");
        assert_eq!(a.draft.text(),"右栏改过的新草稿","不复活左栏旧副本");
        assert_eq!(a.chat.marks.name,"右栏改的名");
        assert_eq!(a.chat.access,Permission::Read,"右栏从历史打开的只读随最新记录保留");
    });
    finish_reopen(&left);
    assert!(catalog::entries().is_empty(),"列表不重复");
    right.inspect(|a|assert!(slot_with(a,|c|c.id=="thread-cross").is_none()));
}

/// 在列表里删除后，两栏的撤销关闭记录都清掉。
#[test]
fn deleting_from_the_list_clears_undo_in_both_panes() {
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-both","两栏都关过");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
    });
    let key=row_named("两栏都关过").target.session;
    right.inspect(|a|{
        a.switch(true);
        let entry=catalog::take(key).unwrap();
        a.reopen_listed(entry,false).unwrap();
        assert!(a.create_slot());
        let n=slot_with(a,|c|c.id=="thread-both").unwrap();
        a.select_slot(n);
        close_current(a);
    });
    library::apply(row_named("两栏都关过").target,library::Edit::Delete);
    assert!(catalog::entries().is_empty());
    for pane in [left,right] {
        pane.inspect(|a|{
            a.reopen_tab();
            assert!(slot_with(a,|c|c.id=="thread-both").is_none(),"删除后任何一栏都撤销不回来");
        });
    }
}

/// 已对话但没有可恢复记录的 Codex 会话关闭前如实提示「仅本次运行可撤销，重启后不保留」，不进列表，本次运行内可撤销。
#[test]
fn unrecoverable_chats_warn_before_closing_and_undo_only_in_this_run() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk_unrecoverable(a,"thread-lost","没有原始记录");
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(TEAM).unwrap());
        assert!(a.create_slot());
        a.select_slot(0);
        let key=a.chat.key;
        a.close_slot(0);
        assert_eq!(a.chat.key,key,"第一次只提示，不关闭");
        assert!(a.info.contains("记录无法完整恢复") && a.info.contains("协作记录"),"{}",a.info);
        assert!(a.info.contains("协作记录也不能保留") && a.info.contains("重启前可用 Ctrl+Shift+T 撤销"),"{}",a.info);
        a.close_slot(0);
        assert!(slot_with(a,|c|c.key==key).is_none());
        assert!(a.info.contains("重启前可用 Ctrl+Shift+T 连同协作记录一起撤销"),"{}",a.info);
    });
    assert!(catalog::entries().is_empty(),"不进会话列表");
    left.inspect(|a|{
        a.reopen_tab();
        assert_eq!(a.chat.id,"thread-lost");
        assert!(a.chat.relay.present(),"协作记录随内存副本回来");
    });
    // 能完整恢复的会话关闭不额外提示。
    left.inspect(|a|{
        assert!(a.create_slot());
        talk(a,"thread-fine","有原始记录");
        assert!(a.create_slot());
        let n=slot_with(a,|c|c.id=="thread-fine").unwrap();
        a.select_slot(n);
        let key=a.chat.key;
        a.close_slot(n);
        assert!(slot_with(a,|c|c.key==key).is_none(),"可恢复的会话直接关闭");
        assert!(a.info.contains("可从会话列表重新打开"),"{}",a.info);
    });
}

/// 临时会话与没发过消息的页签不能归档。
#[test]
fn temporary_and_blank_tabs_cannot_be_archived() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let (temp,blank)=left.inspect(|a|{
        a.fresh(true);
        a.reader.begin("临时问题","Codex");
        a.chat.id="thread-temp".into();
        let temp=Target::at(a.hwnd,&a.chat,None);
        assert!(!library::archivable(a,&a.chat));
        assert!(a.create_slot());
        let blank=Target::at(a.hwnd,&a.chat,None);
        assert!(!library::archivable(a,&a.chat));
        (temp,blank)
    });
    library::apply(temp,library::Edit::Archive(true));
    library::apply(blank,library::Edit::Archive(true));
    left.inspect(|a|for i in 0..=a.sessions.others.len() { assert!(!a.slot(i).marks.archived,"第 {i} 个页签不应被归档"); });
}

/// 窗口最小化时当前页签仍算正在显示，不被自动归档。
#[test]
fn the_current_tab_of_a_minimized_window_is_not_auto_archived() {
    let (window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-min","最小化时的当前页");
        a.chat.activity.set(catalog::now()-40*86_400);
    });
    unsafe { let _=ShowWindow(window.0,SW_MINIMIZE); }
    access(|b|b.shelf.archive_days=1);
    assert_eq!(auto_archive(),0);
    left.inspect(|a|assert!(!a.chat.marks.archived));
}

/// A 在底部离开 → B → 回 A，新内容超过一屏：定位到未读起点、不跳底、不秒清；
/// 上翻后显示「回到未读」；滚到底才清。再次定位后明确离开才清。
#[test]
fn returning_with_more_than_a_screen_of_new_content_keeps_unread_until_read() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(6));
        a.reader.tail();
        a.chat.id="thread-long".into();
        a.draw(a.hwnd).unwrap();
        a.draw(a.hwnd).unwrap();
        let seen=a.reader.history.rows.len();
        assert_eq!(a.chat.seen_rows,seen);
        assert!(a.create_slot());
        let c=a.slot_mut(0);
        let long=(0..80).map(|i|format!("新回复第 {i} 段，内容足够长以超过一屏。")).collect::<Vec<_>>().join("\n\n");
        c.parked.append(&format!("\n\n{long}\n"),false);
        c.unread=true;
        c.unread_from=Some(c.seen_rows);
        c.follow=true;
        a.select_slot(0);
        assert_eq!(a.reader.top_row(),Some(seen),"定位到未读起点，不跳到底部");
        for _ in 0..3 { a.draw(a.hwnd).unwrap(); }
        assert!(a.chat.unread,"新内容超过一屏，没看完不清未读");
        assert!(!a.reader.sees_end());
        // 上翻：提示「回到未读」。
        a.reader.jump(a.reader.history.questions[1].0);
        a.follow=false;
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread && a.reader.unread_hint,"上翻时仍能「回到未读」");
        assert!(a.back_to_unread());
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread);
        // 滚到底看完才清。
        a.reader.tail();
        a.draw(a.hwnd).unwrap();
        assert!(!a.chat.unread,"滚到底看完即已读");
        // 再来一屏以上新内容：定位后明确离开即清。
        assert!(a.create_slot());
        let c=a.slot_mut(0);
        c.parked.append(&format!("\n\n{long}\n"),false);
        c.unread=true;
        c.unread_from=Some(c.seen_rows);
        c.follow=true;
        a.select_slot(0);
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread);
        a.select_slot(1);
        assert!(!a.slot(0).unread && a.slot(0).unread_from.is_none(),"看到未读起点后明确离开即清");
    });
}

/// 英文界面下欢迎页、历史提示没有中文残留。
#[test]
fn welcome_and_history_notes_have_no_chinese_in_english_mode() {
    let cjk=|s:&str|s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c));
    crate::language::set(true);
    let dir=std::env::temp_dir();
    for h in [History::full(),History::review(),History::welcome_at(false,&dir),History::welcome_at(true,&dir)] {
        for r in &h.rows { assert!(!cjk(&r.text),"{}",r.text); }
    }
    crate::language::set(false);
}

/// 同一会话仍以完整权限开在本栏时，Claude 历史这一行不再写「项目只读」，而是写明「已开 · 完整」；
/// 点它切回原页并明确说明仍按完整权限继续，不改动原页权限，也不在用户不知情下按完整权限续发。
#[test]
fn history_read_only_entry_never_silently_resumes_an_open_full_access_tab() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        let id=talk_claude(a,Permission::Full,"完整权限聊过");
        let full=a.chat.key;
        let project=a.chat.project().cloned().unwrap();
        assert!(a.create_slot(),"切到别的页签，原页仍开着");
        let (badge,raised)=a.history_badge(a.opened_project(&id),"项目只读");
        assert_eq!((badge.as_str(),raised),("已开·完整",true),"历史行不对仍开着的完整权限页承诺只读");
        assert_eq!(a.history_badge(None,"项目只读").0,"项目只读");
        a.load_saved(Some(project));
        assert_eq!(a.chat.key,full,"切回原页，不另开");
        assert_eq!(a.chat.access,Permission::Full,"不改动原页权限");
        assert!(a.info.contains("完整权限") && a.info.contains("「只读」不适用"),"{}",a.info);
        // 原页本来就是只读时照常切回，不额外提示。
        a.chat.access=Permission::Read;
        assert!(a.create_slot());
        let (badge,raised)=a.history_badge(a.opened_project(&id),"项目只读");
        assert_eq!((badge.as_str(),raised),("已打开",false));
    });
}

/// A 在底部等回复 → 切到别的项目 → A 收到超过一屏的新内容 → 从侧栏「全部项目」直接点回 A 原来正在显示的会话：
/// 定位到第一条未读，不跳底、不秒清；上翻能看到「回到未读」，滚到底看完才清。
#[test]
fn returning_from_another_project_via_the_sidebar_starts_at_the_first_unread() {
    let (_window,[left,_])=setup();
    let original=current().unwrap().dir.clone();
    let (target,start)=left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(6));
        a.reader.tail();
        a.follow=true;
        a.chat.id="thread-away".into();
        a.draw(a.hwnd).unwrap();
        a.draw(a.hwnd).unwrap();
        (Target::at(a.hwnd,&a.chat,None),a.reader.history.rows.len())
    });
    activate(&original.join("src")).unwrap();
    left.inspect(|a|{
        // 离开期间收到新回复：跟随到底的阅读器已经停在末尾。
        let long=(0..80).map(|i|format!("跨项目新回复第 {i} 段，足够长以超过一屏。")).collect::<Vec<_>>().join("\n\n");
        a.reader.append(&format!("\n\n{long}\n"),true);
        a.mark_unread_start();
        a.chat.unread=true;
        assert_eq!(a.chat.unread_from,Some(start));
    });
    feed::visit(target,None).unwrap();
    left.inspect(|a|{
        assert!(a.chat.unread,"切回当下不秒清");
        assert_eq!(a.reader.top_row(),Some(start),"定位到第一条未读，不跳到底部");
        for _ in 0..3 { a.draw(a.hwnd).unwrap(); }
        assert!(a.chat.unread && !a.reader.sees_end(),"没看完不清");
        a.reader.jump(a.reader.history.questions[1].0);
        a.follow=false;
        a.draw(a.hwnd).unwrap();
        assert!(a.reader.unread_hint,"上翻时顶部可见「回到未读」");
        a.reader.tail();
        a.draw(a.hwnd).unwrap();
        assert!(!a.chat.unread,"滚到底看完即已读");
    });
}

/// 窗口回到前台、或其他不经过切页签的入口第一次重画时，跟随到底的阅读器已越过第一条未读：先定位，不把末屏当作看过。
#[test]
fn the_first_draw_after_coming_back_does_not_treat_the_last_screen_as_read() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(6));
        a.reader.tail();
        a.follow=true;
        a.chat.id="thread-front".into();
        a.draw(a.hwnd).unwrap();
        let start=a.reader.history.rows.len();
        let long=(0..80).map(|i|format!("后台新回复第 {i} 段，足够长以超过一屏。")).collect::<Vec<_>>().join("\n\n");
        a.reader.append(&format!("\n\n{long}\n"),true);
        a.mark_unread_start();
        a.chat.unread=true;
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread,"第一次重画不清");
        assert_eq!(a.reader.top_row(),Some(start),"先定位到第一条未读");
        // 用户自己按 End 跳到底：视为有意跳过，不再被拉回。
        a.reader.tail();
        a.chat.unread_seen=true;
        a.draw(a.hwnd).unwrap();
        assert!(!a.chat.unread);
    });
}

/// 长回复还在生成时切走再切回：只记了起点、尚未标为未读，同样从第一条未读接着看；上翻能「回到未读」。
#[test]
fn coming_back_while_a_long_reply_is_still_streaming_starts_at_the_first_new_row() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(6));
        a.reader.tail();
        a.chat.id="thread-stream".into();
        a.draw(a.hwnd).unwrap();
        a.draw(a.hwnd).unwrap();
        let start=a.reader.history.rows.len();
        assert!(a.create_slot());
        let c=a.slot_mut(0);
        c.busy=true;
        let long=(0..80).map(|i|format!("生成中第 {i} 段，足够长以超过一屏。")).collect::<Vec<_>>().join("\n\n");
        c.parked.append(&format!("\n\n{long}\n"),true);
        c.follow=true;
        c.unread_from=Some(c.seen_rows);
        assert!(!c.unread,"还在生成，尚未标为未读");
        a.select_slot(0);
        assert_eq!(a.reader.top_row(),Some(start),"生成中途切回也从第一条新内容接着看");
        a.draw(a.hwnd).unwrap();
        a.reader.jump(a.reader.history.questions[1].0);
        a.follow=false;
        a.draw(a.hwnd).unwrap();
        assert!(a.reader.unread_hint,"上翻时顶部可见「回到未读」");
        a.chat.busy=false;
    });
}

#[test]
fn parked_or_waiting_panes_drop_their_cached_frame_until_work_resumes() {
    let (_window,[left,_])=setup();
    let original=current().unwrap().dir.clone();
    left.inspect(|a|{
        a.switch(true);
        a.chat.busy=true;
        a.chat.started=Some(std::time::Instant::now());
        a.draw(a.hwnd).unwrap();
        assert!(a.pulse.frame.is_some());
    });
    activate(&original.join("src")).unwrap();
    left.inspect(|a|assert!(a.pulse.frame.is_none(),"切出后不再保留整帧"));
    activate(&original).unwrap();
    left.inspect(|a|{
        a.draw(a.hwnd).unwrap();
        assert!(a.pulse.frame.is_some());
        a.chat.tasks.ask_relay(10,"确认".into(),"是否继续".into());
        a.draw(a.hwnd).unwrap();
        assert!(a.pulse.frame.is_none(),"只等确认不需要保留整帧");
        a.chat.tasks=Default::default();
        a.draw(a.hwnd).unwrap();
        assert!(a.pulse.frame.is_some());
        a.chat.busy=false;
        a.chat.started=None;
    });
}

#[test]
fn input_history_drag_and_cancel_stay_in_their_original_pane() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        let hwnd=a.hwnd;
        a.switch(true);
        a.reader=Reader::new(History::demo(100));
        a.reader.tail();
        a.draw(hwnd).unwrap();
        let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
        let scale=a.scale;
        let at=|x:f32,y:f32|LPARAM(((y*scale) as isize)<<16 | (x*scale) as isize);
        let bottom=h-FOOT-a.composer(h)-a.task_bar()-a.file_bar()-a.feedback_height();
        let first=a.reader.top_row();
        for msg in [WM_LBUTTONDOWN,WM_LBUTTONUP] { a.event(hwnd,msg,WPARAM(0),at(w-90.,bottom-20.)); }
        a.draw(hwnd).unwrap();
        assert!(a.reader.input_list().is_some());
        a.event(hwnd,WM_LBUTTONDOWN,WPARAM(1),at(w-6.,bottom-55.));
        assert_eq!(unsafe { GetCapture() },hwnd);
        a.event(hwnd,WM_MOUSEMOVE,WPARAM(1),at(w-6.,50.));
        a.draw(hwnd).unwrap();
        assert_eq!(a.reader.input_list().unwrap().top_row(),None);
        assert_eq!(a.reader.top_row(),first);
        a.event(hwnd,WM_CANCELMODE,WPARAM(0),LPARAM(0));
        assert!(unsafe { GetCapture() }.is_invalid());
        assert!(a.seeking.is_none());
        a.reader.close_overlay();
        a.draw(hwnd).unwrap();
        a.event(hwnd,WM_LBUTTONDOWN,WPARAM(1),at(w-6.,200.));
        assert_eq!(unsafe { GetCapture() },hwnd);
        let original=a.sessions.active;
        assert!(a.create_slot());
        a.select_slot(original);
        assert!(unsafe { GetCapture() }.is_invalid());
        assert!(a.seeking.is_none());
    });
}

// 连续输出时，用户可以先回看旧内容，再一次滚动或拖动越过未读区。
fn manual_scroll_during_stream(drag:bool) {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(6));
        a.reader.tail();
        a.chat.busy=true;
        a.chat.id="thread-scroll".into();
        for _ in 0..2 { a.draw(a.hwnd).unwrap(); }
        let hwnd=a.hwnd;
        let mut pt=POINT { x:a.size.0 as i32/2, y:a.size.1 as i32/2 };
        unsafe { let _=ClientToScreen(hwnd,&mut pt); }
        let mouse=LPARAM((pt.y as isize)<<16 | pt.x as u16 as isize);
        let wheel=|ticks:i16| WPARAM(((ticks*120) as u16 as usize)<<16);
        assert!(a.follow);
        assert!(a.event(hwnd,WM_MOUSEWHEEL,wheel(16),mouse));
        a.draw(hwnd).unwrap();
        assert!(!a.follow);

        let old=(a.reader.top_row(),a.reader.top_offset());
        for _ in 0..4 {
            a.reader.append(&"\n\n正在输出，继续回看前面的正文。".repeat(22),a.follow);
            a.mark_unread_start();
            a.draw(hwnd).unwrap();
            assert_eq!((a.reader.top_row(),a.reader.top_offset()),old);
        }
        let start=a.unread_start().unwrap();
        assert!(!a.chat.unread_seen);
        if drag {
            let x=a.size.0 as isize-5;
            let at=|y:isize|LPARAM(y<<16 | x);
            let bottom=at(a.size.1 as isize-4);
            assert!(a.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),at(a.size.1 as isize/3)));
            assert!(a.seeking.is_some());
            a.event(hwnd,WM_MOUSEMOVE,WPARAM(1),bottom);
            a.event(hwnd,WM_LBUTTONUP,WPARAM(0),bottom);
        } else {
            for _ in 0..12 { a.event(hwnd,WM_MOUSEWHEEL,wheel(-16),mouse); }
        }
        a.draw(hwnd).unwrap();
        assert!(a.follow && a.reader.passed(start));
        for _ in 0..3 {
            a.reader.append("\n又一行正文",a.follow);
            a.draw(hwnd).unwrap();
            assert!(a.reader.sees_end() && a.follow,"滚到末尾后又回到了 {:?}，未读起点 {start}",a.reader.top_row());
        }
        a.chat.busy=false;
    });
}

#[test]
fn wheel_crosses_unread_during_stream() { manual_scroll_during_stream(false); }

#[test]
fn thumb_crosses_unread_during_stream() { manual_scroll_during_stream(true); }

/// 接回后台任务时，正文重放完、未读起点放回之前不判断已读，不会先清标记后放起点。
#[test]
fn replay_keeps_unread_until_the_saved_start_is_back() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(20));
        a.reader.tail();
        a.follow=true;
        a.chat.id="thread-replay".into();
        a.chat.unread=true;
        a.chat.unread_from=None;
        a.chat.pending_unread=Some((2,0));
        a.chat.replaying=true;
        a.draw(a.hwnd).unwrap();
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread && a.chat.pending_unread.is_some(),"重放期间不清未读");
        a.chat.replaying=false;
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.unread,"放回起点后仍未读");
        let row=a.chat.unread_from.expect("未读起点已放回");
        assert_eq!(a.reader.top_row(),Some(row),"从第一条未读接着看");
    });
}

/// 关闭页签时目录索引写盘失败：保留页签并如实说明，不留只在内存里的列表项，也不留新生成的正文文件；
/// 写盘成功后单独落盘的目录索引能在重启时找回刚关的会话。
#[test]
fn closing_keeps_the_tab_when_the_index_cannot_be_saved() {
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir.0).unwrap();
    let bodies=||std::fs::read_dir(&dir.0).unwrap().filter(|e|e.as_ref().unwrap().file_name()!="index.bin").count();
    let (_window,[left,_])=setup();
    catalog::set_folder(Some(dir.0.clone()));
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-disk","写盘失败也不丢");
        assert!(a.create_slot());
        a.select_slot(0);
        let key=a.chat.key;
        catalog::fail_index_for_test(true);
        a.close_slot(0);
        catalog::fail_index_for_test(false);
        assert!(slot_with(a,|c|c.key==key).is_some(),"目录写盘失败时保留页签");
        assert!(a.info.contains("保存失败，页签已保留"),"{}",a.info);
    });
    assert!(catalog::entries().is_empty(),"不留只在内存里的列表项");
    assert_eq!(bodies(),0,"新生成的正文文件一并撤回");
    left.inspect(|a|{
        let n=slot_with(a,|c|c.id=="thread-disk").unwrap();
        a.select_slot(n);
        close_current(a);
        assert!(a.info.contains("可从会话列表重新打开"),"{}",a.info);
    });
    assert_eq!(bodies(),1);
    // 模拟重启、工作现场来不及保存：按单独落盘的目录索引找回刚关的会话，旧现场里的同一页签不再装回。
    let index=catalog::read_index().expect("目录索引已同步落盘");
    let space=left.inspect(|a|a.space.clone());
    catalog::reset();
    catalog::load_index(&index);
    assert!(catalog::entries().iter().any(|e|e.id=="thread-disk"));
    assert!(catalog::superseded(&space,&crate::json::Json::parse(r#"{"id":"thread-disk"}"#).unwrap()),"旧现场里的这一页不再装回");
    catalog::set_folder(None);
    catalog::reset();
}

/// 删除会话时目录索引写盘失败：列表项与正文文件原样保留、不报告成功；成功后先落盘「已删除」再移除正文，重启不会冒出死条目。
#[test]
fn deleting_keeps_the_chat_listed_when_the_index_cannot_be_saved() {
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir.0).unwrap();
    let (_window,[left,_])=setup();
    catalog::set_folder(Some(dir.0.clone()));
    run_action(Action::Page(Tab::Chats));
    let space=left.inspect(|a|{
        talk(a,"thread-del","删除时写盘失败");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        a.space.clone()
    });
    let entry=catalog::find(row_named("删除时写盘失败").target.session).unwrap();
    let file=catalog::file_for_test(entry.key).unwrap();
    catalog::fail_index_for_test(true);
    library::apply(row_named("删除时写盘失败").target,library::Edit::Delete);
    catalog::fail_index_for_test(false);
    assert!(catalog::find(entry.key).is_some() && file.is_file(),"写盘失败时列表项与正文都在");
    library::apply(row_named("删除时写盘失败").target,library::Edit::Delete);
    assert!(catalog::entries().is_empty() && !file.exists());
    let index=catalog::read_index().unwrap();
    catalog::reset();
    catalog::load_index(&index);
    assert!(catalog::entries().is_empty(),"重启后不冒出已删除的死条目");
    assert!(catalog::superseded(&space,&crate::json::Json::parse(r#"{"id":"thread-del"}"#).unwrap()),"旧现场里的这一页也不再装回");
    catalog::set_folder(None);
    catalog::reset();
}

/// 只有文件头、后面没有一轮有效问答的记录不算能完整恢复。
#[test]
fn only_records_with_a_real_turn_count_as_recoverable() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        talk(a,"thread-empty","有提问");
        assert!(a.recoverable(&a.chat));
        let header=format!(r#"{{"type":"session_meta","payload":{{"id":"thread-empty","cwd":{},"originator":"deckline_workbench"}}}}"#,crate::json::quote(&a.directory.to_string_lossy()));
        std::fs::write(&a.chat.path,format!("{header}\n{{\"type\":\"turn_context\",\"payload\":{{}}}}\n")).unwrap();
        assert!(!a.recoverable(&a.chat),"文件头匹配、后面也有字节，但没有任何提问");
        talk_claude(a,Permission::Full,"有问答");
        assert!(a.recoverable(&a.chat));
        let file=a.chat.project().unwrap().file_for_test();
        let head=std::fs::read_to_string(&file).unwrap().lines().next().unwrap().to_owned();
        std::fs::write(&file,format!("{head}\n{{\"question\":\"\",\"answer\":\"\"}}\n{{残缺\n")).unwrap();
        assert!(!a.recoverable(&a.chat),"没有一轮有效问答");
        let key=a.chat.key;
        a.close_slot(a.sessions.active);
        assert_eq!(a.chat.key,key,"先如实提示，不直接关闭");
        assert!(a.info.contains("记录无法完整恢复"),"{}",a.info);
    });
}

/// 不进列表的会话只留最近 1 份内存撤销副本；撤销出的页已断开时如实说明无法直接续聊，不引导去会话列表找。
#[test]
fn unlisted_undo_keeps_one_copy_and_says_when_it_cannot_continue() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk_unrecoverable(a,"thread-one","第一条没有记录");
        assert!(a.create_slot());
        talk_unrecoverable(a,"thread-two","第二条没有记录");
        a.chat.disconnected=true;
        assert!(a.create_slot());
        for id in ["thread-one","thread-two"] {
            let n=slot_with(a,|c|c.id==id).unwrap();
            a.select_slot(n);
            close_current(a);
        }
        assert_eq!(a.sessions.closed.len(),1,"内存只留最近 1 份");
        a.reopen_tab();
        assert_eq!(a.chat.id,"thread-two");
        assert!(a.info.contains("无法直接续聊") && !a.info.contains("会话列表"),"{}",a.info);
        assert!(a.chat.status.contains("无法直接续聊"));
        let key=a.chat.key;
        a.reopen_tab();
        assert_eq!(a.chat.key,key,"更早的一份不再保留");
        assert!(a.info.contains("没有可撤销关闭的会话"),"{}",a.info);
    });
}

/// 同时有未发草稿与协作记录、又没有可恢复记录时，单页确认写明协作记录不能持久保留；批量确认同样单列这一项。
#[test]
fn closing_drafts_with_team_history_still_says_team_history_is_not_kept() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk_unrecoverable(a,"thread-mix","草稿加协作");
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(TEAM).unwrap());
        a.draft.replace("没发的草稿");
        assert!(a.create_slot());
        a.select_slot(0);
        a.close_slot(0);
        assert!(a.info.contains("有未发草稿") && a.info.contains("协作记录也不能保留"),"{}",a.info);
        a.draft.clear();
        a.sessions.confirm=None;
        // 批量整理：没有草稿的这类会话进集中确认条，协作记录单列一项。
        let keep=a.slot(1).key;
        a.close_group(keep,crate::window::sessions::Close::Others);
        let text=a.sessions.pending.as_ref().map(|p|p.text()).unwrap_or_default();
        assert!(text.contains("记录无法完整恢复") && text.contains("协作记录不能持久保留"),"{text}");
        assert!(text.contains("撤销最后 1 个"),"{text}");
    });
}

/// 首次关闭时原文暂不可读、只留了内存副本；之后原文恢复，另一栏重开并关闭入列：旧内存副本作废，撤销取回的是列表里的最新记录。
#[test]
fn a_memory_copy_is_dropped_once_the_same_chat_is_listed_from_another_pane() {
    let (_window,[left,right])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk_unrecoverable(a,"thread-late","原文暂时读不到");
        a.draft.replace("左栏的旧草稿");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        assert_eq!(a.sessions.closed.len(),1);
    });
    assert!(catalog::entries().is_empty());
    right.inspect(|a|{
        a.switch(true);
        talk(a,"thread-late","原文暂时读不到");
        a.draft.replace("右栏的新草稿");
        assert!(a.create_slot());
        let n=slot_with(a,|c|c.id=="thread-late").unwrap();
        a.select_slot(n);
        close_current(a);
    });
    assert_eq!(catalog::entries().len(),1,"这次收进会话列表");
    left.inspect(|a|{
        assert!(a.sessions.closed.is_empty(),"左栏的旧内存副本已作废");
        a.reopen_tab();
        assert_eq!(a.chat.id,"thread-late");
        assert_eq!(a.draft.text(),"右栏的新草稿","取回的是列表里的最新记录，不是左栏旧副本");
    });
    assert!(catalog::entries().is_empty());
}

/// 关闭后在列表里改名、移出归档，历史入口同步显示最新名称；英文界面的归档前缀、恢复提示与 Gemini 权限说明没有中文。
#[test]
fn history_rows_follow_list_edits_and_english_has_no_leftover_chinese() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let space=left.inspect(|a|{
        talk(a,"thread-name","原来的名字");
        a.chat.marks.archived=true;
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        a.space.clone()
    });
    assert_eq!(restore::title(&space,"Codex","thread-name","原来的名字"),"已归档 · 原来的名字");
    let key=catalog::entries()[0].key;
    catalog::update(key,|m|m.name="列表里改的名".into());
    catalog::unarchive(key);
    assert_eq!(restore::title(&space,"Codex","thread-name","原来的名字"),"列表里改的名","点开之前就显示最新名称");
    let cjk=|s:&str|s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c));
    crate::language::set(true);
    catalog::update(key,|m|{ m.archived=true; m.name.clear(); });
    assert_eq!(restore::title(&space,"Codex","thread-name","Old"),"Archived · Old");
    let dir=std::env::temp_dir();
    for access in [crate::gemini::Access::Read,crate::gemini::Access::Review,crate::gemini::Access::Full] {
        let h=History::gemini(&crate::gemini::Session::with_access(access),&dir);
        for r in &h.rows { assert!(!cjk(&r.text),"{}",r.text); }
    }
    left.inspect(|a|{
        let mut c=chat::Chat::new(&a.directory);
        let _=restore::restored_reader(&mut c,History::demo(1));
        assert!(!cjk(&c.status),"{}",c.status);
    });
    crate::language::set(false);
}

/// 相邻交互：搜索文字刚变、列表还没重画就按回车，也按当前筛选命中第一条并重新打开。
#[test]
fn enter_right_after_typing_a_search_reopens_the_first_hit() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    left.inspect(|a|{
        talk(a,"thread-quick","马上回车的会话");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
    });
    let input=access(|b|{
        b.draw().unwrap();
        // 与输入框文字变化时一样：更新筛选、清空已画好的行，不重画。
        b.feed.search="马上回车".into();
        b.feed.shown.clear();
        b.chat_input.hwnd
    }).unwrap();
    let msg=MSG { hwnd:input,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
    assert!(library::key_down(&msg,false));
    assert!(catalog::entries().is_empty(),"已重新打开");
    left.inspect(|a|assert_eq!(a.chat.id,"thread-quick"));
}

/// 相邻交互：窄栏第三行放不下时，提示与工作树名分成左右两段各自省略，工作树名不会被整段挤掉。
#[test]
fn narrow_third_row_keeps_room_for_the_worktree_name() {
    let size=12.;
    assert_eq!(view::third_split("待审批","feat-tree",400.,size),None,"放得下时整行照常画");
    assert_eq!(view::third_split("待审批","",60.,size),None);
    let (lead,tail)=view::third_split("待审批 · 允许执行命令 npm test","feature-very-long-worktree-name",160.,size).unwrap();
    assert!(tail>=40. && tail<=160.*0.45+1.,"工作树名至少留 40 像素：{tail}");
    assert!(lead>0. && lead+8.+tail<=160.+0.5,"两段不重叠：{lead} {tail}");
}

/// 模拟退出后重启：只用给定的旧工作现场和已单独落盘的目录索引恢复。
fn restart(old:&str,window:TestWindow)->(TestWindow,[Pane;2]) {
    drop(window);
    restore::reset();
    let (next,panes)=setup();
    restore::restore(&crate::json::Json::parse(old).unwrap()).unwrap();
    (next,panes)
}

fn open_ids(p:Pane)->Vec<String> { p.inspect(|a|(0..=a.sessions.others.len()).map(|i|a.slot(i).id.clone()).filter(|s|!s.is_empty()).collect()) }

/// 已在列表里的 A 重新打开后，又关掉 B。工作现场还停在 A 重开之前就退出：重启按较新的索引恢复，A 仍回到列表、不凭空消失，
/// B 也在列表里且不再按旧现场装回页签。工作现场已含 A 页签时，A 只作为页签回来，不在列表里重复。
#[test]
fn reopening_a_then_closing_b_before_the_workspace_is_saved_keeps_both_after_restart() {
    for saved_after_reopen in [false,true] {
        let dir=crate::config::TempDir(crate::config::temp_path());
        std::fs::create_dir_all(&dir.0).unwrap();
        let (window,[left,_])=setup();
        catalog::set_folder(Some(dir.0.clone()));
        run_action(Action::Page(Tab::Chats));
        left.inspect(|a|{
            talk(a,"thread-a","会话甲");
            assert!(a.create_slot());
            talk(a,"thread-b","会话乙");
            let n=slot_with(a,|c|c.id=="thread-a").unwrap();
            a.select_slot(n);
            close_current(a);
        });
        let mut old=restore::snapshot().unwrap();
        run_action(Action::Reopen(row_named("会话甲").target.session));
        left.inspect(|a|assert!(slot_with(a,|c|c.id=="thread-a").is_some(),"A 已重新打开"));
        if saved_after_reopen { old=restore::snapshot().unwrap(); }
        left.inspect(|a|{
            let n=slot_with(a,|c|c.id=="thread-b").unwrap();
            a.select_slot(n);
            close_current(a);
        });
        let (window,[left,_])=restart(&old,window);
        let listed=catalog::entries().into_iter().map(|e|e.id).collect::<std::collections::BTreeSet<_>>();
        let tabs=open_ids(left);
        assert!(!tabs.contains(&"thread-b".to_owned()),"B 已收进列表，不按旧现场装回页签");
        assert!(listed.contains("thread-b"));
        if saved_after_reopen {
            assert!(tabs.contains(&"thread-a".to_owned()) && !listed.contains("thread-a"),"A 作为页签回来，不在列表里重复：{tabs:?} {listed:?}");
        } else {
            assert!(listed.contains("thread-a") && !tabs.contains(&"thread-a".to_owned()),"A 回到列表，不会消失：{tabs:?} {listed:?}");
            // 从列表打开 A 读的是同一个固定正文文件。
            run_action(Action::Reopen(row_named("会话甲").target.session));
            assert!(open_ids(left).contains(&"thread-a".to_owned()));
        }
        drop(window);
        catalog::set_folder(None);
        restore::reset();
    }
}

/// 没有服务编号的 Gemini 旧对话随打开页保存过、旧页签上还没有本地编号。关闭或删除后来不及保存新现场就退出：
/// 重启时旧页签按问答原文算出同一个本地编号，关闭的只在列表里出现一次，删除的不会被带回来。
#[test]
fn local_gemini_chats_closed_or_deleted_before_the_workspace_is_saved_do_not_come_back() {
    for delete in [false,true] {
        let dir=crate::config::TempDir(crate::config::temp_path());
        std::fs::create_dir_all(&dir.0).unwrap();
        let (window,[left,_])=setup();
        catalog::set_folder(Some(dir.0.clone()));
        run_action(Action::Page(Tab::Chats));
        left.inspect(|a|{
            a.switch(true);
            talk_gemini(a,"没有编号的旧问答");
            assert!(a.chat.local_id.is_empty(),"第一次关页前页签上还没有本地编号");
            assert!(a.create_slot());
        });
        let old=restore::snapshot().unwrap();
        assert!(old.contains(r#""localId":"""#),"旧现场里的页签没记下本地编号");
        left.inspect(|a|{
            let n=slot_with(a,|c|c.gemini.is_some() && c.gemini.as_ref().unwrap().usage().0>0).unwrap();
            a.select_slot(n);
            close_current(a);
        });
        if delete { library::apply(row_named("没有编号的旧问答").target,library::Edit::Delete); }
        let (window,[left,_])=restart(&old,window);
        let tabs=left.inspect(|a|(0..=a.sessions.others.len()).filter(|&i|a.slot(i).gemini.as_ref().is_some_and(|g|g.usage().0>0)).count());
        assert_eq!(tabs,0,"旧页签不再装回");
        let listed=catalog::entries().into_iter().filter(|e|e.agent=="Gemini").count();
        assert_eq!(listed,usize::from(!delete),"关闭的只列一次，删除的不复活");
        drop(window);
        catalog::set_folder(None);
        restore::reset();
    }
}

/// 删除后来不及保存新现场就退出：旧现场带进来的工作台标记不再出现在历史入口。
#[test]
fn deleted_chats_lose_their_old_names_and_notes_after_restart() {
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir.0).unwrap();
    let (window,[left,_])=setup();
    catalog::set_folder(Some(dir.0.clone()));
    run_action(Action::Page(Tab::Chats));
    let space=left.inspect(|a|{
        talk(a,"thread-old-name","原题");
        a.chat.marks.name="删除前的名字".into();
        restore::note_turn(&a.chat,1,0,"完成","");
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        a.space.clone()
    });
    assert!(restore::title(&space,"Codex","thread-old-name","原题").contains("删除前的名字"));
    let old=restore::snapshot().unwrap();
    library::apply(row_named("删除前的名字").target,library::Edit::Delete);
    let (window,_)=restart(&old,window);
    assert_eq!(restore::title(&space,"Codex","thread-old-name","原题"),"原题","历史入口不再显示删除前的名字");
    assert!(restore::turn_notes("Codex","thread-old-name").is_empty(),"轮次标记一并剔除");
    drop(window);
    catalog::set_folder(None);
    restore::reset();
}

/// 有编号但原文读不到的打开页删除时索引写盘失败：刚留下的内存副本放回页签，不让会话凭空消失，也不报告成功。
#[test]
fn deleting_an_unlisted_chat_keeps_its_tab_when_the_index_cannot_be_saved() {
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&dir.0).unwrap();
    let (_window,[left,_])=setup();
    catalog::set_folder(Some(dir.0.clone()));
    run_action(Action::Page(Tab::Chats));
    let key=left.inspect(|a|{
        assert!(a.create_slot());
        talk_unrecoverable(a,"thread-unreadable","读不到原文");
        a.chat.explicit=true;
        a.chat.key
    });
    catalog::fail_index_for_test(true);
    let result=left.inspect(|a|a.delete_session(key));
    catalog::fail_index_for_test(false);
    let err=result.err().expect("写盘失败不报告删除成功");
    assert!(err.contains("页签已保留"),"{err}");
    left.inspect(|a|{
        assert!(slot_with(a,|c|c.key==key && c.id=="thread-unreadable").is_some(),"会话放回页签");
        assert!(a.sessions.closed.iter().all(|c|c.key!=key),"不同时留在撤销副本里");
    });
    // 写盘恢复后照常删除。
    assert!(left.inspect(|a|a.delete_session(key)).is_ok());
    left.inspect(|a|assert!(slot_with(a,|c|c.key==key).is_none()));
    catalog::set_folder(None);
}

/// 关闭后在列表里改名、移出归档，再从列表重开：历史入口的名称与列表一致，不回退到上次关闭时的旧标记。
#[test]
fn reopened_chats_keep_the_list_name_in_history_rows() {
    let (_window,[left,_])=setup();
    run_action(Action::Page(Tab::Chats));
    let space=left.inspect(|a|{
        talk(a,"thread-rename","原题");
        a.chat.marks.name="关闭时的名字".into();
        a.chat.marks.archived=true;
        assert!(a.create_slot());
        a.select_slot(0);
        close_current(a);
        a.space.clone()
    });
    let key=catalog::entries()[0].key;
    assert!(catalog::update(key,|m|{ m.name="列表里改的名字".into(); m.archived=false; }));
    run_action(Action::Reopen(key));
    assert_eq!(restore::title(&space,"Codex","thread-rename","原题"),"列表里改的名字");
}

/// 英文界面下，旧 Gemini 记录恢复与未完成任务的说明、请求失败与断线正文不再残留中文。
#[test]
fn english_restored_notes_and_failure_text_have_no_chinese() {
    let cjk=|s:&str|s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c));
    crate::language::set(true);
    for note in ["已导入历史问答，后续消息将新建本机会话。","上次退出时尚未收到最终结果，未自动重发。"] {
        assert!(!cjk(&crate::gemini::display_note(note)),"{note}");
    }
    let (_window,[_,left])=setup();
    crate::language::set(true);
    let (client,events,_first)=crate::codex::Client::local_queue();
    left.inspect(|a|{
        a.chat.client=Some(client);
        a.draft.replace("hello");
        let hwnd=a.hwnd;
        a.submit(hwnd);
    });
    events.send(crate::codex::Event::Failed("boom".into())).unwrap();
    left.inspect(|a|{
        a.poll(a.hwnd);
        let tail=a.reader.history.rows.iter().rev().take(3).map(|r|r.text.clone()).collect::<Vec<_>>().join("\n");
        assert!(tail.contains("Request failed · boom") && !cjk(&tail),"{tail}");
        assert!(!cjk(&a.chat.subject),"{}",a.chat.subject);
    });
    crate::language::set(false);
}

/// 在工作现场里找到这条会话保存的未读起点。
fn saved_unread_at(id:&str)->crate::json::Json {
    let snap=crate::json::Json::parse(&restore::snapshot().unwrap()).unwrap();
    snap.get("desks").arr().iter().flat_map(|d|d.get("panes").arr().iter().flat_map(|p|p.arr().iter())).find(|v|v.get("id").str()==Some(id))
        .map(|v|v.get("unreadAt").clone()).unwrap_or_else(||panic!("现场里没有 {id}"))
}

/// 切走后长回复还在生成时保存工作现场，起点照样存下；重启接回、重放期间再次保存不丢起点，
/// 重放完从第一条新内容接着看，不跳到底、不提前清未读。
#[test]
fn a_streaming_reply_keeps_its_unread_start_through_save_replay_and_restart() {
    let (_window,[left,_])=setup();
    let long=(0..80).map(|i|format!("生成中第 {i} 段，足够长以超过一屏。")).collect::<Vec<_>>().join("\n\n");
    let anchor=left.inspect(|a|{
        a.switch(true);
        a.reader=Reader::new(History::demo(6));
        a.reader.tail();
        a.chat.id="thread-live".into();
        a.chat.explicit=true;
        a.draw(a.hwnd).unwrap();
        a.draw(a.hwnd).unwrap();
        assert!(a.create_slot());
        let c=a.slot_mut(0);
        c.busy=true;
        c.parked.append(&format!("\n\n{long}\n"),true);
        c.unread_from=Some(c.seen_rows);
        assert!(!c.unread,"还在生成，尚未标为未读");
        restore::anchor(&c.parked,c.unread_from.unwrap())
    });
    let expected=format!("[{},{}]",anchor.0,anchor.1);
    let shown=|v:crate::json::Json|match v.arr() { [q,d]=>format!("[{},{}]",q.u64(),d.u64()), _=>"null".into() };
    assert_eq!(shown(saved_unread_at("thread-live")),expected,"生成中保存工作现场也存下未读起点");
    // 重启接回：正文尚在重放，起点还没放回。
    left.inspect(|a|{
        let n=slot_with(a,|c|c.id=="thread-live").unwrap();
        a.select_slot(n);
        a.reader=Reader::new(History::demo(6));
        a.reader.tail();
        a.follow=true;
        a.chat.busy=true;
        a.chat.unread=false;
        a.chat.unread_from=None;
        a.chat.position=None;
        a.chat.pending_unread=Some(anchor);
        a.chat.replaying=true;
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.pending_unread.is_some(),"重放期间不放、不清");
    });
    assert_eq!(shown(saved_unread_at("thread-live")),expected,"重放期间再次保存仍是原起点，不按没重建好的正文算");
    left.inspect(|a|{
        a.reader.append(&format!("\n\n{long}\n"),true);
        a.reader.tail();
        a.chat.replaying=false;
        a.draw(a.hwnd).unwrap();
        let row=restore::locate(&a.reader,anchor).unwrap();
        assert_eq!(a.chat.unread_from,Some(row),"重放完放回起点");
        assert_eq!(a.reader.top_row(),Some(row),"从第一条新内容接着看，不跳到底");
        a.chat.busy=false;
    });
}

/// Codex 原始记录里只有环境说明、空内容的用户消息时不算可恢复；
/// 断开页再次发送按实际情况说明，不给「从会话列表恢复」的死胡同引导。
#[test]
fn codex_records_with_only_environment_notes_are_not_recoverable_and_disconnected_tabs_say_so() {
    let (_window,[left,_])=setup();
    left.inspect(|a|{
        a.switch(true);
        talk(a,"thread-env","有提问");
        let header=format!(r#"{{"type":"session_meta","payload":{{"id":"thread-env","cwd":{},"originator":"deckline_workbench"}}}}"#,crate::json::quote(&a.directory.to_string_lossy()));
        let env=r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"},{"type":"input_text","text":"   "}]}}"#;
        std::fs::write(&a.chat.path,format!("{header}\n{env}\n")).unwrap();
        assert!(!a.recoverable(&a.chat),"只有环境说明，重开时一条可读提问都没有");
        a.chat.disconnected=true;
        a.draft.replace("继续");
        let hwnd=a.hwnd;
        a.submit(hwnd);
        assert!(a.info.contains("没有可恢复的记录") && !a.info.contains("会话列表"),"{}",a.info);
        let real=r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"真正的提问"}]}}"#;
        std::fs::write(&a.chat.path,format!("{header}\n{env}\n{real}\n")).unwrap();
        assert!(a.recoverable(&a.chat));
        a.submit(hwnd);
        assert!(a.info.contains("会话列表重新打开"),"{}",a.info);
    });
}

/// 窄栏第三行：长项目名先省略项目名，工作树名保留可辨认。
#[test]
fn narrow_third_row_shortens_the_project_name_before_the_worktree_name() {
    let size=12.;
    let context="一个非常非常长的项目名称用来挤占空间 / feature-tree · main";
    assert_eq!(view::fit_place("项目 / tree",400.,size),"项目 / tree","放得下时原样");
    let room=library::span("项目 / feature-tree · main",size);
    let fitted=view::fit_place(context,room,size);
    assert!(fitted.ends_with(" / feature-tree · main") && fitted.contains('…'),"{fitted}");
    assert!(library::span(&fitted,size)<=room+0.5,"{fitted}");
}

/// 只放一栏时切到别的项目，会话会收到正看的那一栏。点通知过去要开对会话，不能按切换前的位置找。
#[test]
fn visiting_another_project_follows_a_chat_that_moves_between_columns() {
    let (_window,_)=setup();
    screens::set_single(true);
    let root=current().unwrap().dir.clone();
    let gfx=current().unwrap().apps[0].borrow().gfx.clone();
    let index=open_desk(&root.join("src"),gfx).unwrap();
    let desk=DESKS.with_borrow(|ds|ds[index].clone());
    let target={
        let mut a=desk.apps[1].borrow_mut();
        talk(&mut a,"moved-first","第一条");
        assert!(a.create_slot());
        talk(&mut a,"moved-second","第二条");
        Target::at(a.hwnd,&a.chat,None)
    };
    feed::visit(target,None).unwrap();
    assert_eq!(current().unwrap().dir,desk.dir);
    let a=desk.apps[panes::side()].borrow();
    assert_eq!((a.chat.key,a.chat.id.as_str()),(target.session,"moved-second"));
}
