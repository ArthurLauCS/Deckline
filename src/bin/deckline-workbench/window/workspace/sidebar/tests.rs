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
    std::fs::create_dir_all(&work).unwrap();
    activate(&work).unwrap();
    selected(work.clone());
    let [left,right]=current().unwrap().panes;
    left.inspect(|a|{ a.draft.replace("还没发"); a.draft.select(0,2); });
    let main=base.0.clone();
    let list=|branch:&str|{
        let mut trees=vec![Tree::folder(main.clone())];
        if !branch.is_empty() { trees.push(Tree { dir:work.clone(),branch:branch.into(),main:false,primary:None }); }
        vec![Project { title:"项目".into(),trees }]
    };
    for branch in ["first","next"] {
        access(|b|{
            b.merge_scan(list(branch));
            assert_eq!(b.project(&work).unwrap().1.branch,branch);
            assert!(b.labels[&work].contains(branch));
        }).unwrap();
        left.inspect(|a|{ assert_eq!(a.draft.text(),"还没发"); assert_eq!(a.draft.selection(),(0,2)); });
    }
    std::fs::remove_dir(&work).unwrap();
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

#[test]
fn missing_editors_leave_no_dead_buttons_and_non_git_folders_explain_changes() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    access(|b|{
        for installed in [[false,false],[true,false],[false,true],[true,true]] {
            b.editors=installed;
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
    let x=pane.inspect(|a|{assert!(!a.git);a.header_layout(a.size.0 as f32/a.scale).tools});
    pane.click(x as i32+14,54);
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
    let mut list:Vec<_>=(0..17).map(|n|Project { title:format!("项目{n}"),trees:vec![Tree::folder(dir.join(format!("project-{n}")))] }).collect();
    list.push(Project { title:"甲项目".into(),trees:vec![
        Tree { primary:None,dir:dir.clone(),branch:"main".into(),main:true }, Tree { primary:None,dir:sub.clone(),branch:"feat_C_example".into(),main:false }
    ] });
    list.push(Project { title:"乙项目".into(),trees:vec![Tree::folder(target.clone())] });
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
        b.update(paths.iter().enumerate().map(|(i,path)|Project { title:format!("工具{i}"),trees:vec![Tree::folder(path.clone())] }).collect());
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
