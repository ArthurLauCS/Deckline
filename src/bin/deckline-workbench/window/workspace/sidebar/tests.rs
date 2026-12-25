use super::*;

#[test]
fn appearance_preserves_selection_reading_position_and_busy_panes() {
    let (frame,[left,right])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    left.inspect(|a|{
        a.switch(false);
        a.reader=Reader::new(History::demo(15));
        a.reader.jump(10);
        a.draft.replace("保留草稿和选区");
        a.draft.select(1,4);
    });
    right.inspect(|a|a.chat.busy=true);
    left.draw();
    let anchor=left.inspect(|a|a.reader.top_glyph());
    for (theme,large) in [(Theme::Paper,true),(Theme::Ink,true),(Theme::Warm,false)] {
        appearance(theme,large,false).unwrap();
        left.draw();
        right.draw();
        left.inspect(|a|{
            assert_eq!(a.draft.text(),"保留草稿和选区");
            assert_eq!(a.draft.selection(),(1,4));
            assert_eq!(a.reader.top_glyph().0,anchor.0);
            assert_eq!(a.fonts.metrics.body,Metrics::for_size(large).body);
            for w in [324.,478.,640.,960.] { a.input_layout(w,0.).check_right(w); }
        });
        right.inspect(|a|assert!(a.chat.busy));
        access(|b|{
            b.draw().unwrap();
            let l=b.layout();
            assert!(l.project_end<=l.tabs && l.list+SIZE.get().tree<=l.list_end);
            assert_eq!(PAL.theme(),theme);
            if b.expanded() {
                let mut rc=RECT::default();
                unsafe { GetClientRect(b.search.hwnd,&mut rc).unwrap(); }
                let height=if large { 25. } else { 21. };
                assert_eq!(rc.bottom,(height*b.scale).round() as i32);
            }
        }).unwrap();
    }
}

/// 拖动条是分层子窗口，主窗口连子窗口一起重画也带不到它。换主题不单独通知，两栏中间就留着一条旧颜色。
#[test]
fn a_new_theme_repaints_the_seam_between_the_columns() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let seam=splitter::bar();
    unsafe {
        SetWindowPos(frame,None,-24000,0,1500,800,SWP_NOACTIVATE|SWP_NOZORDER|SWP_SHOWWINDOW).unwrap();
        screens::resize().unwrap();
        assert!(IsWindowVisible(seam).as_bool());
        let _=UpdateWindow(seam);
        assert!(!GetUpdateRect(seam,None,false).as_bool(),"换主题前没有等着重画的");
        appearance(Theme::Paper,false,false).unwrap();
        let waiting=GetUpdateRect(seam,None,false).as_bool();
        appearance(Theme::Warm,false,false).unwrap();
        assert!(waiting,"拖动条跟着换颜色");
    }
}

#[test]
fn root_notifications_refresh_the_live_sidebar_and_drop_old_roots() {
    let (frame,[pane,_])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let repo=tmp.0.join("new");
    std::fs::create_dir(&tmp.0).unwrap();
    let bar=window().unwrap();
    let wait=|done:&dyn Fn(&Sidebar)->bool|{
        let start=Instant::now();
        while access(|b|done(b))!=Some(true) {
            let mut msg=MSG::default();
            unsafe {
                while PeekMessageW(&mut msg,Some(bar),0,0,PM_REMOVE).as_bool() { DispatchMessageW(&msg); }
            }
            assert!(start.elapsed().as_secs()<8,"等待工作树刷新超时");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    pane.inspect(|a|{ a.draft.replace("不动选区"); a.draft.select(1,3); });
    access(|b|{ b.shelf.roots=vec![tmp.0.clone()]; b.scan(); });
    wait(&|b|b.watching.is_some() && b.loading.is_none());
    // 空目录模拟主仓入口，扫描只调用只读的 worktree list。
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    wait(&|b|b.project(&repo).is_some());
    let meta=repo.join(".git/worktrees");
    std::fs::create_dir(&meta).unwrap();
    wait(&|b|b.watching.as_ref().is_some_and(|w|w.watches_trees(&repo)));
    std::fs::remove_dir(&meta).unwrap();
    wait(&|b|b.watching.as_ref().is_some_and(|w|!w.watches_trees(&repo)));
    std::fs::remove_dir(repo.join(".git")).unwrap();
    std::fs::remove_dir(&repo).unwrap();
    wait(&|b|b.project(&repo).is_none());
    access(|b|{ b.shelf.roots.clear(); b.scan(); });
    wait(&|b|b.loading.is_none() && b.shelf.roots.is_empty());
    pane.inspect(|a|{ assert_eq!(a.draft.text(),"不动选区"); assert_eq!(a.draft.selection(),(1,3)); });
}

#[test]
fn live_scan_preserves_draft_and_removes_only_empty_missing_trees() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let base=crate::config::TempDir(crate::config::temp_path());
    let work=base.0.join("feature");
    linked(&base.0,&work);
    activate(&work).unwrap();
    selected(work.clone());
    let [left,right]=current().unwrap().panes;
    left.inspect(|a|{ a.draft.replace("还没发"); a.draft.select(0,2); });
    let main=base.0.clone();
    let list=|branch:&str|{
        let mut trees=vec![Tree::folder(main.clone())];
        if !branch.is_empty() { trees.push(Tree { dir:work.clone(),branch:branch.into(),main:false,primary:None }); }
        vec![Project { prunable:0,title:"项目".into(),trees }]
    };
    for branch in ["first","next"] {
        access(|b|{
            b.merge_scan(list(branch));
            assert_eq!(b.project(&work).unwrap().1.branch,branch);
            assert!(b.labels[&work].contains(branch));
        }).unwrap();
        left.inspect(|a|{ assert_eq!(a.draft.text(),"还没发"); assert_eq!(a.draft.selection(),(0,2)); });
    }
    std::fs::remove_dir_all(&work).unwrap();
    let check=|keep:bool|access(|b|{
        b.merge_scan(list(""));
        assert_eq!(b.missing.contains(&key(&work)),keep);
        assert_eq!(b.project(&work).is_some(),keep);
        if keep { assert_eq!(b.list[b.tree_index[&key(&work)].0].root(),main); }
    }).unwrap();
    check(true);
    activate(&main).unwrap();
    open_in(work.clone(),None);
    assert_eq!(current().unwrap().dir,work);
    left.inspect(|a|{ assert_eq!(a.draft.text(),"还没发"); a.draft.clear(); });
    right.inspect(|a|a.chat.busy=true);
    check(true);
    right.inspect(|a|a.chat.busy=false);
    check(false);
    access(|b|b.merge_scan(list("recovered")));
    left.inspect(|a|a.chat.btw_draft="只剩旁聊草稿".into());
    check(true);
    left.inspect(|a|a.chat.btw_draft.clear());
    check(false);
    for kind in ["attachment","review"] {
        access(|b|b.merge_scan(list("recovered")));
        left.inspect(|a|{
            if kind=="attachment" {
                a.files=attachments::Attachments::restore(&crate::json::Json::parse(r#"[[1,"文档.txt","待发内容"]]"#).unwrap()).unwrap();
            } else {
                a.chat.reviews=changes::Reviews::load(&crate::json::Json::parse(r#"[{"notes":[[["a.rs","未暂存"],0,"1","abc",[[1,1]],"待提交",true]]}]"#).unwrap());
            }
        });
        check(true);
        left.inspect(|a|{ a.files=Default::default(); a.chat.reviews=Default::default(); });
        check(false);
    }
    let (req,h)=crate::codex::sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"cargo test","cwd":"C:/example"}"#);
    right.inspect(|a|a.chat.tasks.push(req,h));
    access(|b|b.merge_scan(list("recovered")));
    check(true);
}

/// 在 `main` 仓库下登记一棵工作树，文件和 `git worktree add` 写的一样。
fn linked(main:&Path,tree:&Path) {
    let meta=main.join(".git/worktrees").join(tree.file_name().unwrap());
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::create_dir_all(tree).unwrap();
    std::fs::write(meta.join("commondir"),"../..\n").unwrap();
    std::fs::write(tree.join(".git"),format!("gitdir: {}\n",meta.display())).unwrap();
}

#[test]
fn a_deleted_worktree_stays_with_its_project_even_after_a_restart() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let main=tmp.0.join("Repo");
    // 一棵建在仓库旁边，一棵建在仓库里面。
    let trees=[tmp.0.join("wt_topic"),main.join("inside")];
    for t in &trees { linked(&main,t); }
    let scan=||projects::scan(&[],dirs());
    let home=|dir:&Path|access(|b|{ b.merge_scan(scan()); b.project(dir).map(|(p,_)|p.root().to_owned()) }).unwrap();
    let saved={
        let (frame,_)=build().unwrap();
        let _window=super::super::tests::TestWindow(frame);
        install(frame).unwrap();
        for t in &trees {
            activate(t).unwrap();
            selected(t.clone());
            current().unwrap().panes[0].inspect(|a|a.draft.replace("还没发"));
            assert_eq!(home(t),Some(main.clone()));
        }
        // 删到一半：文件夹还在，里面的 .git 先没了。
        for t in &trees { std::fs::remove_file(t.join(".git")).unwrap(); }
        for t in &trees { assert_eq!(home(t),Some(main.clone()),"删到一半 {}",t.display()); }
        for t in &trees { std::fs::remove_dir_all(t).unwrap(); }
        for t in &trees { assert_eq!(home(t),Some(main.clone()),"删掉以后 {}",t.display()); }
        restore::snapshot().unwrap()
    };
    // 以前的存档没记属于哪个仓库，建在仓库里面的那棵照样认得出来。
    let old=saved.split(r#""home":"#).map(|s|s.split_once(r#","side""#).map_or(s.into(),|(_,rest)|format!(r#""side"{rest}"#))).collect::<String>();
    assert!(!old.contains(r#""home""#));
    for (text,known) in [(&saved,[true,true]),(&old,[false,true])] {
        let (frame,_)=build().unwrap();
        let _window=super::super::tests::TestWindow(frame);
        install(frame).unwrap();
        restore::restore(&crate::json::Json::parse(text).unwrap()).unwrap();
        for (t,known) in trees.iter().zip(known) {
            assert_eq!(home(t),Some(if known { &main } else { t }.clone()),"重启以后 {}",t.display());
            assert!(access(|b|b.missing.contains(&key(t))).unwrap());
        }
    }
}

#[test]
fn a_removed_project_stays_out_until_it_is_opened_again() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let [a,b]=["Alpha","Beta"].map(|n|tmp.0.join(n));
    for d in [&a,&b] { std::fs::create_dir_all(d).unwrap(); }
    let rescan=||access(|s|s.merge_scan(projects::scan(&[],dirs()))).unwrap();
    let listed=|d:&Path|access(|s|s.project(d).is_some()).unwrap();
    let remove=|d:&Path|if let Some(id)=access(|s|s.project(d).map(|(p,_)|key(p.root()))).flatten() { organize::apply(Command::Remove(id)) };
    let draft=|d:&Path|DESKS.with_borrow(|ds|ds.iter().find(|x|key(&x.dir)==key(d)).unwrap().panes[0]).inspect(|a|a.draft.text());
    for d in [&a,&b] {
        open_in(d.clone(),None);
        current().unwrap().panes[0].inspect(|x|x.draft.replace("留着"));
    }
    rescan();
    // 菜单里有这一项。
    organize::menu(Key::Project(key(&a)),(20.,TOP+4.));
    let (_,rows)=menu::shown().unwrap();
    menu::dismiss();
    assert!(rows.iter().any(|r|r.0=="从侧边栏移除"),"{rows:?}");
    // 还有会话在忙，不让移走。
    let busy=|on:bool|DESKS.with_borrow(|ds|ds.iter().find(|x|key(&x.dir)==key(&a)).unwrap().panes[1]).inspect(|x|x.chat.busy=on);
    busy(true);
    remove(&a);
    assert!(listed(&a) && access(|s|s.notice.contains("处理完再移除")).unwrap());
    // 有一步被拒绝、但还在接着答的，和「顺便问」没答完的，都算在忙。
    let pane=|d:&Path,n:usize|DESKS.with_borrow(|ds|ds.iter().find(|x|key(&x.dir)==key(d)).unwrap().panes[n]);
    pane(&a,1).inspect(|x|x.chat.tasks.record(crate::operation::State::Declined));
    remove(&a);
    assert!(listed(&a),"被拒绝过一步，还在答");
    busy(false);
    pane(&a,1).inspect(|x|{ x.side_question_for_test("顺便问",""); let key=x.chat.key; x.btw.get_mut(&key).unwrap().exchanges[0].state=crate::window::btw::State::Answering; });
    remove(&a);
    assert!(listed(&a),"顺便问还没答完");
    pane(&a,1).inspect(|x|x.btw.clear());
    remove(&a);
    assert!(!listed(&a) && listed(&b) && key(&current().unwrap().dir)==key(&b));
    // 再扫描、再启动都不冒出来，草稿还在。
    rescan();
    assert!(!listed(&a) && draft(&a)=="留着");
    let text=access(|s|s.shelf.text_for_test()).unwrap();
    let mut again=shelf::Shelf::default();
    again.read_for_test(&text);
    assert!(again.hidden.contains(&key(&a)));
    // 再打开就回来，以后也在。
    open_in(a.clone(),None);
    assert!(listed(&a) && draft(&a)=="留着");
    open_in(b.clone(),None);
    rescan();
    assert!(listed(&a));
    // 从会话列表这样的地方打开也一样，当场回来，换走以后还在。
    remove(&a);
    assert!(!listed(&a));
    let target=pane(&a,0).inspect(|x|Target::at(x.hwnd,&x.chat,None));
    feed::visit(target,None).unwrap();
    assert!(listed(&a) && !access(|s|s.shelf.hidden.contains(&key(&a))).unwrap());
    open_in(b.clone(),None);
    rescan();
    assert!(listed(&a));
    // 移走的是正看着的，就回到另一个项目。
    remove(&b);
    assert!(!listed(&b) && key(&current().unwrap().dir)==key(&a));
    // 最后一个不让移，免得没有项目可看。
    for d in dirs() { if key(&d)!=key(&a) { remove(&d); } }
    remove(&a);
    assert!(listed(&a) && access(|s|s.notice.contains("先打开别的项目")).unwrap());
}

// 正看着的文件夹在外面被删了，这时移除别的项目，列表缩短，留着的行号不能指到外面去。
#[test]
fn removing_a_project_while_the_folder_in_view_is_gone_leaves_no_stale_rows() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let [a,b,c]=["Alpha","Beta","Gone"].map(|n|tmp.0.join(n));
    for d in [&a,&b,&c] { std::fs::create_dir_all(d).unwrap(); open_in(d.clone(),None); }
    let rescan=||access(|s|s.merge_scan(projects::scan(&[],dirs()))).unwrap();
    let id=|d:&Path|access(|s|s.project(d).map(|(p,_)|key(p.root()))).flatten();
    rescan();
    std::fs::remove_dir_all(&c).unwrap();
    rescan();
    assert!(id(&c).is_none(),"没有草稿的，文件夹没了就不列");
    for d in [&b,&a] {
        organize::apply(Command::Remove(id(d).unwrap()));
        assert!(id(d).is_none());
        access(|s|{
            let n=s.list.len();
            assert!(s.shelf.rows.iter().all(|r|!matches!(r,Row::Project(i) if *i>=n)) && s.found.0.iter().all(|&i|i<n) && s.found.1.iter().all(|&(i,_)|i<n),"{n} {:?} {:?}",s.shelf.rows,s.found);
        }).unwrap();
        redraw();
    }
}

// 文件夹已经不在、里面还有没发的草稿：移走以后没有地方能再打开它，先不让移。
#[test]
fn a_missing_folder_with_an_unsent_draft_is_not_removed() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let [a,b]=["Alpha","Beta"].map(|n|tmp.0.join(n));
    for d in [&a,&b] { std::fs::create_dir_all(d).unwrap(); open_in(d.clone(),None); }
    let pane=DESKS.with_borrow(|ds|ds.iter().find(|x|key(&x.dir)==key(&a)).unwrap().panes[0]);
    pane.inspect(|x|x.draft.replace("还没发"));
    let rescan=||access(|s|s.merge_scan(projects::scan(&[],dirs()))).unwrap();
    std::fs::remove_dir_all(&a).unwrap();
    rescan();
    let id=access(|s|s.project(&a).map(|(p,_)|key(p.root()))).flatten().unwrap();
    organize::apply(Command::Remove(id));
    assert!(access(|s|s.project(&a).is_some() && s.notice.contains("没发的草稿")).unwrap());
    // 清空草稿以后它自己消失。
    pane.inspect(|x|x.draft.clear());
    rescan();
    assert!(access(|s|s.project(&a).is_none()).unwrap());
}

#[test]
fn missing_editors_leave_no_dead_buttons_and_non_git_folders_explain_changes() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    access(|b|{
        for installed in [[false,false],[true,false],[false,true],[true,true]] {
            b.editors=[Editor::Code,Editor::Cursor].into_iter().zip(installed).filter_map(|(ed,ok)|ok.then_some(ed)).collect();
            let items=b.footer();
            assert_eq!(items.len(),3+usize::from(installed.contains(&true)));
            assert_eq!(items.iter().any(|e|matches!(e.3,Action::Editors)),installed.contains(&true));
        }
    });
    let dir=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir(&dir.0).unwrap();
    activate(&dir.0).unwrap();
    let pane=current().unwrap().panes[0];
    pane.draw();
    pane.inspect(|a|assert!(!a.git));
    super::super::tests::click_changes(frame,false);
    assert!(changes::window().is_none());
    pane.inspect(|a|assert!(a.header_info.as_ref().is_some_and(|(_,s)|s.contains("Git"))));
}

#[test]
fn directory_switch_keeps_order_last_tree_and_search_results() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    let dir=current().unwrap().dir.clone();
    let sub=dir.join("src");
    let target=dir.join("assets");
    let mut list:Vec<_>=(0..17).map(|n|Project { prunable:0,title:format!("项目{n}"),trees:vec![Tree::folder(dir.join(format!("project-{n}")))] }).collect();
    list.push(Project { prunable:0,title:"甲项目".into(),trees:vec![
        Tree { primary:None,dir:dir.clone(),branch:"main".into(),main:true }, Tree { primary:None,dir:sub.clone(),branch:"feat_C_example".into(),main:false }
    ] });
    list.push(Project { prunable:0,title:"乙项目".into(),trees:vec![Tree::folder(target.clone())] });
    let (edit,top)=access(|b| {
        b.draw().unwrap();
        b.update(list);
        b.top+=1;
        (b.search.hwnd,b.top)
    }).unwrap();
    run_action(Action::Open(sub.clone()));
    assert_eq!(top,access(|b|b.top).unwrap());
    run_action(Action::Open(target));
    let back=access(|b| {
        let y=TOP+(17-b.top) as f32*ROW+10.;
        b.click(18.,y).unwrap()
    }).unwrap();
    run_action(back);
    assert_eq!(current().unwrap().dir,sub);
    unsafe { let _=SetWindowTextW(edit,w!("EXAMPLE")); }
    assert_eq!(access(|b|b.matches()).unwrap(),(vec![17],vec![(17,1)]));
    access(|b| {
        b.recent.insert(key(&dir),dir.clone());
        assert_eq!(b.chosen_tree(17).unwrap().dir,sub);
        assert_eq!(b.project(&sub).unwrap().1.branch,"feat_C_example");
    });
    unsafe { let _=SetWindowTextW(edit,w!("乙项目")); }
    assert_eq!(access(|b|b.matches()).unwrap(),(vec![18],vec![(18,0)]));
    let enter=MSG { hwnd:edit,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
    assert!(key_down(&enter,false));
    assert_eq!(current().unwrap().dir,dir.join("assets"));
    assert_eq!(access(|b|b.query.clone()).unwrap(),"");
    assert_eq!(DESKS.with_borrow(|ds|ds.len()),3);
    unsafe { SetWindowTextW(edit,w!("甲项目")).unwrap(); }
    let down=MSG { wParam:WPARAM(40),..enter };
    assert!(key_down(&down,false));
    assert_eq!(access(|b|b.highlight),Some(1));
    assert!(key_down(&enter,false));
    assert_eq!(current().unwrap().dir,sub);
    assert_eq!(access(|b|b.highlight),Some(0));
}

#[test]
fn project_width_and_height_are_independent_and_resettable() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let scale=unsafe { GetDpiForWindow(frame) } as f32/96.;
    unsafe { SetWindowPos(frame,None,0,0,(1440.*scale) as i32,(920.*scale) as i32,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    screens::resize().unwrap();
    let (hwnd,end,rows)=access(|b|{ b.draw().unwrap(); (b.hwnd,b.project_end(),b.capacity()) }).unwrap();
    let send=|msg,x:f32,y:f32|unsafe {
        let pos=LPARAM((((y*scale).round() as i32)<<16 | (x*scale).round() as i32) as isize);
        SendMessageW(hwnd,msg,None,Some(pos));
    };
    send(WM_LBUTTONDOWN,HOME_WIDTH-2.,300.);
    send(WM_MOUSEMOVE,HOME_WIDTH+48.,300.);
    send(WM_LBUTTONUP,HOME_WIDTH+48.,300.);
    let width=access(|b| { b.draw().unwrap(); b.project_width() }).unwrap();
    assert!((width-HOME_WIDTH-50.).abs()<2.);
    send(WM_LBUTTONDOWN,100.,end);
    send(WM_MOUSEMOVE,100.,end+ROW*2.);
    send(WM_LBUTTONUP,100.,end+ROW*2.);
    assert_eq!(access(|b|b.capacity()),Some(rows+2));
    send(WM_LBUTTONDBLCLK,100.,end+ROW*2.);
    assert_eq!(access(|b|b.capacity()),Some(rows));
    send(WM_LBUTTONDBLCLK,width-2.,300.);
    assert_eq!(splitter::current_layout(),Default::default());
    send(WM_LBUTTONDOWN,100.,end);
    send(WM_MOUSEMOVE,100.,end+ROW*2.);
    send(WM_LBUTTONUP,100.,end+ROW*2.);
    splitter::reset();
    assert_eq!(access(|b|b.capacity()),Some(rows));
    toggle_motion();
    assert!(!motion::enabled());
    toggle_motion();
    assert!(motion::enabled());
}

#[test]
fn compact_sidebar_never_replaces_a_pane() {
    let (frame,panes)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    unsafe { SetWindowPos(frame,None,0,0,985,600,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    screens::resize().unwrap();
    let sizes=||panes.map(|p|unsafe {
        let mut r=RECT::default();
        GetClientRect(p.hwnd,&mut r).unwrap();
        r.right
    });
    let before=sizes();
    assert!(before[0]>420 && before[1]>=before[0]);
    assert_eq!(access(|b|b.expanded()),Some(false));
    run_action(Action::Toggle);
    assert_eq!(access(|b|b.expanded()),Some(true));
    assert_eq!(before,sizes());
    run_action(Action::Toggle);
    assert_eq!(before,sizes());
}

#[test]
fn fold_search_and_scroll_preserve_pinned_click_targets() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    let dir=current().unwrap().dir.clone();
    let paths:Vec<_>=(0..24).map(|n|dir.join(format!("目录 {n}"))).collect();
    let (bar,edit)=access(|b| {
        b.draw().unwrap();
        b.update(paths.iter().enumerate().map(|(i,path)|Project { prunable:0,title:format!("工具{i}"),trees:vec![Tree::folder(path.clone())] }).collect());
        b.top=0;
        (b.hwnd,b.search.hwnd)
    }).unwrap();
    let point=|row:usize| {
        let scale=unsafe { GetDpiForWindow(bar) } as f32/96.;
        LPARAM((((TOP+(row as f32+0.5)*ROW)*scale) as isize)<<16|72)
    };
    let send=|msg,row|unsafe { SendMessageW(bar,msg,None,Some(point(row))); };
    send(WM_LBUTTONDOWN,1);
    send(WM_MOUSEMOVE,0);
    send(WM_LBUTTONUP,0);
    let name=access(|b|b.rename.hwnd).unwrap();
    unsafe { SetWindowTextW(name,w!("工具箱")).unwrap(); }
    let enter=MSG { hwnd:name,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
    assert!(key_down(&enter,false));
    send(WM_LBUTTONDOWN,0);
    send(WM_LBUTTONUP,0);
    access(|b|{
        let g=b.shelf.deck.groups().next().unwrap();
        assert!(g.folded);
        assert_eq!(g.name,"工具箱");
        assert_eq!(g.members,vec![key(&paths[0]),key(&paths[1])]);
        assert_eq!(b.shelf.rows[1],Row::Project(2));
    });
    unsafe { SetWindowTextW(edit,w!("工具0")).unwrap(); }
    assert_eq!(access(|b|b.shelf.rows.clone()).unwrap(),vec![Row::Project(0)]);
    unsafe { SetWindowTextW(edit,w!("")).unwrap(); }
    organize::apply(Command::Pin(key(&paths[3])));
    organize::apply(Command::Rename(Key::Project(key(&paths[3]))));
    unsafe { SetWindowTextW(name,w!("常用简称")).unwrap(); }
    assert!(key_down(&enter,false));
    unsafe { SetWindowTextW(edit,w!("常用简称")).unwrap(); }
    assert_eq!(access(|b|b.shelf.rows.clone()).unwrap(),vec![Row::Project(3)]);
    unsafe { SetWindowTextW(edit,w!("工具3")).unwrap(); }
    assert_eq!(access(|b|b.shelf.rows.clone()).unwrap(),vec![Row::Project(3)]);
    unsafe { SetWindowTextW(edit,w!("")).unwrap(); }
    access(|b| {
        b.top=0;
        b.scroll(65.,TOP+ROW*1.5,8);
        assert_eq!(b.hover,Some(9));
        assert_eq!(b.row_at(65.,TOP+ROW*0.5),Some(Row::Project(3)));
        assert!(matches!(b.click(65.,TOP+ROW*0.5),Some(Action::Open(dir)) if dir==paths[3]));
        assert!(b.shelf.deck.groups().next().unwrap().folded);
        b.draw().unwrap();
        b.top=0;
    });
    send(WM_LBUTTONDOWN,2);
    send(WM_MOUSEMOVE,3);
    let before=access(|b|b.gesture.as_ref().unwrap().landing.clone());
    access(|b|b.scroll(70.,TOP+ROW*3.5,3));
    assert_ne!(before,access(|b|b.gesture.as_ref().unwrap().landing.clone()));
    assert!(key_down(&MSG { wParam:WPARAM(27),..enter },false));
    send(WM_LBUTTONUP,3);
    assert_eq!(access(|b|b.shelf.deck.groups().count()),Some(1));
    let group=access(|b|b.shelf.deck.groups().next().unwrap().id.clone()).unwrap();
    organize::apply(Command::Place(Key::Project(key(&paths[2])),DropTo::Into { group:group.clone(),anchor:None }));
    organize::apply(Command::Rename(Key::Group(group)));
    unsafe { SetWindowTextW(name,w!("改好的组名")).unwrap(); }
    assert!(key_down(&enter,false));
    organize::apply(Command::Undo);
    access(|b| {
        assert_eq!(b.shelf.deck.groups().next().unwrap().name,"改好的组名");
        assert!(b.shelf.deck.group_of(&key(&paths[2])).is_none());
        let id=b.shelf.deck.groups().next().unwrap().id.clone();
        b.shelf.deck.toggle(&Key::Group(id));
        b.shelf.arrange(&b.found.0,false);
        let group=b.shelf.rows.iter().position(|r|matches!(r,Row::Group(_))).unwrap();
        b.top=group+1-b.fixed();
        b.reveal_row(group+1);
        assert_eq!(b.row_index(b.fixed()),group);
    });
}

#[test]
fn progress_footer_never_changes_reminder_mode() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    access(|b|{
        let entries=b.footer();
        assert_eq!(entries.iter().filter(|v|matches!(v.3,Action::Monitor)).count(),1);
        assert!(!entries.iter().any(|v|matches!(v.3,Action::Sound|Action::Reminder(_))));
        for (l,width,_,action) in b.header().collect::<Vec<_>>() {
            let x=l+width/2.;
            assert_eq!(b.hover_control(x,20.),Some([l,9.,width,29.]));
            assert_eq!(std::mem::discriminant(&b.click(x,20.).unwrap()),std::mem::discriminant(&action));
        }
    });
}


#[test]
fn small_project_lists_shrink_unless_the_split_was_dragged() {
    for n in [0,1,3,7] {
        let auto=SidebarLayout::new(1100.,36.,false,n,0,0.);
        assert_eq!(auto.rows,n.max(3));
        let dragged=SidebarLayout::new(1100.,36.,false,n,9,64.);
        assert_eq!(dragged.rows,9);
        assert_eq!(dragged.footer-dragged.list_end,64.);
        assert_eq!(dragged.buttons,1054.);
    }
}

fn measured(fonts:&Fonts,fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,text:&str)->f32 {
    let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
    unsafe { fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,4096.,64.).unwrap().GetMetrics(&mut m).unwrap(); }
    m.widthIncludingTrailingWhitespace
}

#[test]
fn chat_search_keeps_room_and_buttons_fit_both_languages_and_sizes() {
    use library::{ChatButton,CHAT_INPUT_MIN,pick_filters,span};
    for large in [false,true] {
        let m=Metrics::for_size(large);
        let fonts=Fonts::from_metrics(m).unwrap();
        // 等宽估算不小于实际排版宽度，按钮与取消键不会被省略。
        for text in ["当前工作树","本项目全部","全部项目","当前","项目","全部","返回列表","已归档","⋯","保存","取消","This worktree","All worktrees","All projects","Tree","Repo","All","Back","Archived","Save","Cancel","Clear filter","Close preview"] {
            assert!(span(text,m.small)+1.>=measured(&fonts,&fonts.caption,text),"{text} {large} {} {}",span(text,m.small),measured(&fonts,&fonts.caption,text));
        }
        for text in ["确定","OK"] { assert!(span(text,m.action)+1.>=measured(&fonts,&fonts.action,text),"{text}"); }
        let width=|a:&str,b:&str|(span(a,m.small).max(span(b,m.small))+18.).ceil();
        // 窄栏仍保留一键切换范围的按钮，归档收进「⋯」菜单。
        for (lead,full,short) in [(library::SEARCH_LEAD,[(ChatButton::Scope,width("当前工作树","本项目全部").max(width("全部项目","全部项目"))),(ChatButton::Archive,width("返回列表","已归档"))],width("当前","项目").max(width("全部","全部"))),
            (library::SEARCH_LEAD,[(ChatButton::Scope,width("This worktree","All worktrees").max(width("All projects","All projects"))),(ChatButton::Archive,width("Back","Archived"))],width("Tree","Repo").max(width("All","All")))] {
            for pane in [278.,312.,420.,640.] {
                let room=pane-20.-lead;
                let narrow=[(ChatButton::ScopeShort,short),(ChatButton::Filters,width("⋯","⋯").max(36.))];
                let list=pick_filters(room,&full,&narrow);
                let input=room-list.iter().map(|v|v.1+4.).sum::<f32>()-6.;
                assert!(input>=CHAT_INPUT_MIN-6.,"{pane} {large} {input}");
                assert!(list.iter().any(|v|matches!(v.0,ChatButton::Scope|ChatButton::ScopeShort)),"任何宽度都能一键切换范围");
                if pane>=640. { assert_eq!(list.len(),2); }
            }
        }
    }
}

#[test]
fn chat_bar_rename_bar_and_rail_share_draw_and_click_geometry() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    access(|b|{
        b.select_page(Tab::Chats);
        let bar=b.chat_bar();
        assert!(bar.input[1]>=library::CHAT_INPUT_MIN-6.,"{:?}",bar.input);
        let mut edge=bar.field[0]+bar.field[1];
        for &(l,w,_) in &bar.buttons { assert!(l>=edge && w>=36.); edge=l+w; }
        assert!(edge<=b.list_left()+b.feed_width()-10.+0.1);
        let y=b.tree_y()-20.;
        if let Some(&(l,w,library::ChatButton::Filters))=bar.buttons.first() {
            assert!(matches!(b.click(l+w/2.,y),Some(Action::ChatFilters)));
        }
        let [input,width,ok,ok_w,cancel,cancel_w]=b.rename_bar();
        assert!(input+width<=ok && ok+ok_w<=cancel && cancel+cancel_w<=b.project_width()-10.);
        assert!(cancel_w>=library::span(crate::language::tr("取消","Cancel"),SIZE.get().small)+10.);
        let (size,scale)=(b.size,b.scale);
        b.collapsed=true;
        b.narrow=false;
        b.size=(RAIL as u32,800);
        b.scale=1.;
        assert!(!b.expanded());
        let top=view::rail_item(0);
        assert_eq!(b.hover_control(18.,top+10.),Some([3.,top,RAIL-6.,42.]));
        assert_eq!(b.hover_control(18.,20.),Some([3.,4.,RAIL-6.,36.]));
        assert!(matches!(b.click(18.,view::rail_item(2)+10.),Some(Action::Toggle)));
        assert!(matches!(b.click(18.,770.),Some(Action::Quota)));
        b.collapsed=false;
        (b.size,b.scale)=(size,scale);
    });
}

#[test]
fn running_spinner_and_star_keep_clear_of_the_project_name() {
    for large in [false,true] {
        SIZE.set(Metrics::for_size(large));
        let step=40.;
        let columns=278.-34.-step*3.;
        for j in 0..3 {
            let x=columns+j as f32*step+(step-30.)*0.5;
            let [mark,number,left]=view::count_slot(x,j==2);
            let radius=if j==2 { 7.5 } else { 2. };
            assert!(mark-radius>=left && number>=mark+radius-0.5 && x+31.-number>=16.,"{j}");
            assert!(left-view::NAME_GAP>=x-12.);
        }
    }
    SIZE.set(METRICS);
}

#[test]
fn session_permissions_fit_next_to_agent_and_number() {
    for large in [false,true] {
        let f=Fonts::from_metrics(Metrics::for_size(large)).unwrap();
        let size=f.metrics.small;
        for text in ["Full access","Read only","完整权限","只读"] {
            let width=view::stamp_width(text,size);
            assert!(width>=measured(&f,&f.single,text)+2.);
            assert!(278.-44.-width>=measured(&f,&f.single,"Right · Gemini #12"));
        }
    }
}

#[test]
fn paper_selection_is_brighter_than_unselected_rows_and_dots_follow_severity() {
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        PAL.set(theme);
        let lum=|c:u32|(c>>16&255)+(c>>8&255)+(c&255);
        if PAL.light { assert!(lum(view::chosen_fill(PAL.accent_soft))>lum(PAL.bg) && lum(PAL.accent_line)<lum(PAL.bg)); }
        else { assert_eq!(view::chosen_fill(PAL.accent_soft),PAL.accent_soft); }
        if PAL.light {
            for bg in [view::chosen_fill(PAL.accent_soft),PAL.surface] {
                assert!(crate::style::contrast(view::menu_ink(false),bg)>=4.5);
            }
        }
        assert_eq!(view::progress_dot(1,1,1),Some(PAL.neg));
        assert_eq!(view::progress_dot(0,2,1),Some(PAL.gold));
        assert_eq!(view::progress_dot(0,0,3),Some(PAL.pos));
        assert_eq!(view::progress_dot(0,0,0),None);
        assert_ne!(view::shown_tone(0x87c8ed),if PAL.light { 0x87c8ed } else { 0 });
    }
    PAL.set(Theme::Warm);
    assert_eq!(shelf::group_label("工具箱"),"工具箱");
    assert_eq!(shelf::group_label(shelf::TUCKED),"不常用");
}

#[test]
fn notice_colors_follow_the_kind_and_reset_when_the_text_changes() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    access(|b|{
        for (tone,expected) in [(Tone::Good,PAL.pos),(Tone::Warn,PAL.gold),(Tone::Bad,PAL.neg)] {
            b.set_notice("提示",tone);
            assert_eq!(b.notice_color(),expected);
        }
        b.notice="另一条".into();
        assert_eq!(b.notice_color(),PAL.text);
    });
}

#[test]
fn general_slot_sits_on_top_opens_its_own_desk_and_survives_live_scans() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    let base=crate::config::TempDir(crate::config::temp_path());
    let main=base.0.join("Repo");
    let work=base.0.join("Repo-feature");
    for d in [main.join(".git"),work.clone()] { std::fs::create_dir_all(d).unwrap(); }
    let general=projects::general(&main);
    let list=|branch:&str|vec![Project { prunable:1,title:"甲仓库".into(),trees:vec![
        Tree::general_of(&main),
        Tree { dir:main.clone(),branch:"main".into(),main:true,primary:None },
        Tree { dir:work.clone(),branch:branch.into(),main:false,primary:Some(main.clone()) },
    ] }];
    let (edit,before)=access(|b|{ b.draw().unwrap(); b.update(list("first")); (b.search.hwnd,DESKS.with_borrow(Vec::len)) }).unwrap();
    // 点项目头仍回到主工作树，不默认进通用对话。
    access(|b|{
        let i=b.list.iter().position(|p|p.title=="甲仓库").unwrap();
        assert!(b.list[i].trees[0].general());
        assert_eq!(b.chosen_tree(i).unwrap().dir,main);
    }).unwrap();
    run_action(Action::Open(general.clone()));
    assert_eq!(current().unwrap().dir,general);
    assert!(!general.exists());
    let [g_left,_]=current().unwrap().panes;
    g_left.inspect(|a|{
        assert_eq!(a.directory,main);
        assert!(a.git && a.draft.text().is_empty());
        a.draft.replace("通用草稿");
        a.chat.marks.name="通用会话".into();
    });
    run_action(Action::Open(main.clone()));
    assert_eq!(current().unwrap().dir,main);
    let [m_left,_]=current().unwrap().panes;
    assert_ne!(m_left.hwnd,g_left.hwnd);
    m_left.inspect(|a|{
        assert_eq!(a.directory,main);
        assert_eq!(a.draft.text(),"");
        assert_ne!(a.chat.marks.name,"通用会话");
        a.draft.replace("主草稿");
        a.chat.busy=true;
    });
    assert_eq!(DESKS.with_borrow(Vec::len),before+2);
    // 主工作树运行中只计在主工作树，不串到通用对话。
    access(|b|{
        let general_index=b.tree_index[&key(&general)];
        let main_index=b.tree_index[&key(&main)];
        assert_ne!(general_index,main_index);
        assert_eq!(general_index.1,0);
    }).unwrap();
    g_left.inspect(|a|{ assert_eq!(a.draft.text(),"通用草稿"); assert_eq!(activity(a),[0,0,0]); });
    m_left.inspect(|a|{ assert_eq!(activity(a)[2],1); a.chat.busy=false; });
    run_action(Action::Open(general.clone()));
    g_left.inspect(|a|assert_eq!(a.draft.text(),"通用草稿"));
    // 存下的现场记着每个项目上次停在哪棵工作树，别的工作树后来才答完也不变。
    m_left.inspect(|a|a.chat.activity.set(u64::MAX>>12));
    let saved=crate::json::Json::parse(&restore::snapshot().unwrap()).unwrap();
    access(|b|b.recent.clear()).unwrap();
    recall(saved.get("recent"));
    access(|b|{ let i=b.list.iter().position(|p|p.title=="甲仓库").unwrap(); assert_eq!(b.chosen_tree(i).unwrap().dir,general); }).unwrap();
    // 0.6 存下的没有这一项，回到会话最近用过的那棵，不去空着的那棵另开新会话。
    for (g,m,want) in [(9,5,&general),(5,9,&main)] {
        g_left.inspect(|a|a.chat.activity.set(g));
        m_left.inspect(|a|a.chat.activity.set(m));
        access(|b|{
            b.recent.clear();
            let i=b.list.iter().position(|p|p.title=="甲仓库").unwrap();
            assert_eq!(&b.chosen_tree(i).unwrap().dir,want);
        }).unwrap();
    }
    // 实时扫描刷新后仍排在最前、不算失效、标题与标签带通用对话。
    for branch in ["next","again"] {
        access(|b|{
            b.merge_scan(list(branch));
            let (p,t)=b.project(&general).unwrap();
            assert!(t.general() && key(&p.trees[0].dir)==key(&general));
            assert!(!b.missing.contains(&key(&general)));
            assert!(b.labels[&general].contains("通用对话") && !b.labels[&general].contains("next"));
            assert_eq!(b.project(&work).unwrap().1.branch,branch);
            assert_eq!(p.prunable,1);
        }).unwrap();
    }
    assert_eq!(current().unwrap().dir,general);
    unsafe { SetWindowTextW(edit,w!("通用")).unwrap(); }
    access(|b|{
        let (_,trees)=b.matches();
        assert!(trees.iter().any(|&(i,j)|key(&b.list[i].trees[j].dir)==key(&general)));
        assert!(!trees.iter().any(|&(i,j)|key(&b.list[i].trees[j].dir)==key(&main)));
    }).unwrap();
    crate::language::set(true);
    access(|b|b.label_projects()).unwrap();
    unsafe { SetWindowTextW(edit,w!("General")).unwrap(); }
    access(|b|{
        assert!(b.labels[&general].contains("General"));
        let (_,trees)=b.matches();
        assert!(trees.iter().any(|&(i,j)|key(&b.list[i].trees[j].dir)==key(&general)));
    }).unwrap();
    crate::language::set(false);
    unsafe { SetWindowTextW(edit,w!("")).unwrap(); }
    // 复制路径、打开编辑器用实际根目录，不写入虚拟段。
    assert_eq!(access(|b|projects::real(&b.selected).to_owned()).unwrap(),main);
}
