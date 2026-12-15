use super::*;
use super::super::tests::TestWindow;

const PATCH:&str="diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -9,2 +12,2 @@\n-old\n+new\n context\ndiff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -0,0 +1 @@\n+other\n";

#[test]
fn staged_and_unstaged_positions_and_notes_use_identity_after_reordering() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    let patch=PATCH.replace("context",&"x".repeat(140));
    open_view(left.hwnd,Some(patch),true).unwrap();
    loaded(0);
    access(|m|{
        let staged=File { path:"a.rs".into(),kind:"已暂存" };
        let edited=File { path:"a.rs".into(),kind:"未暂存" };
        m.files=vec![staged.clone(),edited.clone()].into();
        m.split=false;
        m.top=2;
        m.column=36;
        m.selection=Some((1,2));
        m.edit.replace("暂存区");
        m.save().unwrap();
        m.park_edit();
        m.index=1;
        m.top=1;
        m.column=6;
        m.selection=Some((3,3));
        m.edit.replace("工作区");
        m.save().unwrap();
        m.park_edit();
        m.files=vec![edited,staged].into();
        m.top=0;
        m.column=0;
        m.resume_file();
        assert_eq!((m.top,m.column),(2,36));
        m.revisit(0,true);
        assert_eq!(m.selection,Some((1,2)));
        m.draft(false).unwrap();
        assert_eq!(m.notes.len(),1);
        assert_eq!(m.notes[0].file.kind,"未暂存");
        m.index=0;
        m.resume_file();
        assert_eq!((m.top,m.column),(1,6));
    });
    left.inspect(|a|assert!(a.draft.text().contains("已暂存") && !a.draft.text().contains("未暂存")));
    dismiss();
}

#[test]
fn comment_actions_target_the_selected_note_and_keep_the_other_one() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    open_view(left.hwnd,Some(PATCH.into()),true).unwrap();
    loaded(0);
    access(|m|{
        for (row,body) in [(1,"第一条"),(2,"第二条"),(3,"第三条")] {
            m.selection=Some((row,row));
            m.lane=Lane::Both;
            m.edit.replace(body);
            m.save().unwrap();
        }
        m.park_edit();
        assert!(!m.comment_action(0,1,0));
        assert_eq!(m.edit.text(),"第二条");
        m.edit.replace("更新后的第二条");
        m.save().unwrap();
        assert!(!m.comment_action(0,0,2));
        assert_eq!(m.notes.len(),2);
        assert!(m.comment_action(0,0,1));
        assert_eq!(m.notes.len(),1);
        assert!(m.notes[0].render().unwrap().contains("第三条"));
    });
    left.inspect(|a|{
        let s=a.draft.text();
        assert!(s.contains("更新后的第二条") && !s.contains("第一条") && !s.contains("第三条"));
        assert!(!a.chat.busy);
    });
    dismiss();
}

#[test]
fn reviews_survive_switch_close_restart_and_stale_code() {
    let saved={
        let (frame,[left,_])=build().unwrap();
        let _window=TestWindow(frame);
        sidebar::install(frame).unwrap();
        left.inspect(|a|{ a.chat.patch=PATCH.into(); a.chat.explicit=true; });
        open(left.hwnd,Some(PATCH.into())).unwrap();
        loaded(0);
        access(|m|{
            m.selection=Some((1,2));
            m.edit.replace("原代码");
            m.save().unwrap();
            m.choose(1);
        });
        loaded(1);
        access(|m|{ m.selection=Some((1,1)); m.edit.replace("另一处"); m.flat=true; m.split=false; });
        dismiss();
        left.inspect(|a|{ assert_eq!(a.chat.patch_seen,PATCH.len()); assert!(a.create_slot()); });
        open(left.hwnd,Some(PATCH.into())).unwrap();
        loaded(0);
        access(|m|assert!(m.notes.is_empty()));
        dismiss();
        left.inspect(|a|a.select_slot(0));
        crate::json::Json::parse(&restore::snapshot().unwrap()).unwrap()
    };
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    restore::restore(&saved).unwrap();
    open(left.hwnd,Some(PATCH.replace("+new","+different"))).unwrap();
    loaded(1);
    access(|m|{
        assert!(m.flat && !m.split);
        assert_eq!(m.edit.text(),"另一处");
        m.draft(false).unwrap();
        assert_eq!(m.notes.len(),1);
        m.jump=Some(0);
        m.choose(0);
    });
    loaded(0);
    access(|m|{
        assert!(m.selection.is_none() && m.hint.contains("原行已变"));
        assert_eq!(m.edit.text(),"原代码");
        m.edit.replace("修改旧评论");
        m.draft(true).unwrap();
        assert!(m.notes.is_empty());
    });
    dismiss();
    left.inspect(|a|{
        assert!(!a.chat.reviews.pending());
        let text=a.draft.text();
        assert!(text.contains("修改旧评论") && text.contains("+new") && !text.contains("+different"));
        assert_eq!(text.matches("另一处").count(),1);
    });
}

#[test]
fn gemini_keeps_each_edit_and_returns_comments_to_its_own_draft() {
    use crate::{codex::Event,history::file_patch};
    let (frame,[left,right])=build().unwrap();
    let _window=TestWindow(frame);
    left.inspect(|a|a.draft.replace("另一栏不动"));
    let patch=right.inspect(|a|{
        a.init_gemini(crate::gemini::Session::direct());
        a.reader.begin("修改两份样本","Gemini");
        a.chat.busy=true;
        a.chat.last_reply=Some(String::new());
        let (_clicks,send)=a.chat.gemini.as_mut().unwrap().simulated_turn("修改两份样本");
        for name in ["one.rs","two.rs"] {
            let diff=file_patch(name,Some("first\nold\nlast\n"),"first\nnew\nlast\n").unwrap();
            send(Event::Patch(diff));
        }
        send(Event::Text("两处修改".into()));
        send(Event::Done);
        a.poll(a.hwnd);
        a.draw(a.hwnd).unwrap();
        assert!(a.chat.last_time.contains("+2 −2"));
        assert_eq!(a.reader.patches.len(),1);
        a.draft.replace("已有草稿");
        a.chat.patch.clone()
    });
    open(right.hwnd,Some(patch)).unwrap();
    loaded(0);
    access(|m|{
        assert_eq!(m.files.len(),2);
        assert_eq!(m.files[0].path,"one.rs");
        assert_eq!(m.files[1].path,"two.rs");
        m.draw().unwrap();
        m.selection=Some((1,2));
        m.edit.replace("第一处保留吗");
        m.save().unwrap();
        m.choose(1);
    }).unwrap();
    loaded(1);
    access(|m|{
        m.selection=Some((2,2));
        m.edit.replace("第二处加测试");
        m.save().unwrap();
        m.draft(true).unwrap();
    }).unwrap();
    right.inspect(|a|{
        let text=a.draft.text();
        assert!(text.starts_with("已有草稿") && text.contains("旧行 2 新行 2"));
        assert!(text.contains("one.rs") && text.contains("第一处保留吗"));
        assert!(text.contains("two.rs") && text.contains("第二处加测试"));
        assert!(!a.chat.busy);
    });
    left.inspect(|a|assert_eq!(a.draft.text(),"另一栏不动"));
    dismiss();
}

#[test]
fn zen_keeps_source_lines_notes_windows_and_draft_across_displays() {
    use screens::{switch,Mode};
    let (frame,[left,right])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    let scale=unsafe { GetDpiForWindow(frame) } as f32/96.;
    unsafe { SetWindowPos(frame,None,0,0,(1020.*scale) as i32,(768.*scale) as i32,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE|SWP_SHOWWINDOW).unwrap(); }
    screens::resize().unwrap();
    left.inspect(|a|{ a.draft.replace("原草稿"); });
    right.inspect(|a|{ a.draft.replace("另一栏"); });
    let patch=PATCH.replace("-old\n+new","-old\n-gone\n+new");
    open(left.hwnd,Some(patch.clone())).unwrap();
    loaded(0);
    let draw=||access(|m|{ m.draw().unwrap(); m.dimensions() }).unwrap();
    let (w,_)=draw();
    let (hwnd,edit,serial)=access(|m|(m.hwnd,m.edit.hwnd,m.serial)).unwrap();
    let send=|msg,x:f32,y:f32|{
        let scale=unsafe { GetDpiForWindow(hwnd) } as f32/96.;
        let pos=LPARAM((((y*scale).round() as i32)<<16 | (x*scale).round() as i32) as isize);
        unsafe { SendMessageW(hwnd,msg,None,Some(pos)); }
    };
    let click=|x,y|{ send(WM_LBUTTONDOWN,x,y); send(WM_LBUTTONUP,x,y); };
    let key=|hwnd,vk|assert!(input(&MSG{hwnd,message:WM_KEYDOWN,wParam:WPARAM(vk),..Default::default()}));
    assert!(zen());
    assert!(unsafe { !IsWindowVisible(left.hwnd).as_bool() && !IsWindowVisible(right.hwnd).as_bool() && IsWindowVisible(sidebar::window().unwrap()).as_bool() });
    send(WM_LBUTTONDOWN,280.,120.);
    send(WM_MOUSEMOVE,315.,120.);
    send(WM_LBUTTONUP,315.,120.);
    draw();
    assert_eq!(access(|m|m.file_width),Some(315.));
    click(w-80.,132.);
    assert!(access(|m|m.selection).unwrap().is_none());
    send(WM_LBUTTONDOWN,405.,132.);
    send(WM_MOUSEMOVE,w-75.,106.);
    send(WM_LBUTTONUP,w-75.,106.);
    access(|m|{
        assert_eq!(m.lane,Lane::Old);
        m.edit.replace("旧代码");
        let text=m.current_note().unwrap().render().unwrap();
        assert!(text.contains("旧行 9–10") && !text.contains("+new") && !text.contains("新行"));
    });
    click(w-289.,20.);
    draw();
    access(|m|{ assert!(!m.is_split()); assert!(m.current_note().unwrap().render().unwrap().contains("旧行 9–10")); });
    click(w-140.,20.);
    let (drawer,_)=draw();
    assert!(!zen() && drawer<=449.);
    click(drawer-170.,20.);
    draw();
    assert!(zen());
    key(edit,13);
    click(w-210.,20.);
    draw();
    click(w-80.,106.);
    access(|m|{
        assert_eq!(m.lane,Lane::New);
        m.edit.replace("新代码");
        assert!(m.current_note().unwrap().render().unwrap().contains("新行 12"));
        assert_eq!(m.notes.len(),1);
    });
    key(edit,27);
    assert!(zen());
    assert_eq!(unsafe { GetFocus() },hwnd);
    key(hwnd,27);
    assert!(!zen());
    assert!(unsafe { IsWindowVisible(left.hwnd).as_bool() && IsWindowVisible(right.hwnd).as_bool() });
    open(left.hwnd,Some(patch)).unwrap();
    assert!(zen());
    for mode in [Mode::Overview,Mode::Chats,Mode::Joined] {
        switch(mode).unwrap();
        draw();
        let host=screens::diff_host();
        assert_eq!(unsafe {GetParent(hwnd).unwrap()},host);
        let mut bounds=RECT::default();
        unsafe {GetClientRect(host,&mut bounds).unwrap();}
        access(|m|{
            assert_eq!(m.serial,serial);
            let mut bar=RECT::default();
            if mode==Mode::Joined { unsafe {GetClientRect(sidebar::window().unwrap(),&mut bar).unwrap();} assert!(bar.right>0 && bar.right<100); }
            assert_eq!(m.size,((bounds.right-bar.right) as u32,(bounds.bottom-chrome::height(host)) as u32));
            assert_eq!(m.notes.len(),1);
            assert_eq!(m.edit.text(),"新代码");
            assert_eq!(m.selection,Some((3,3)));
        });
        for pane in [left,right] {
            assert_eq!(unsafe {IsWindowVisible(pane.hwnd).as_bool()},unsafe {GetParent(pane.hwnd).unwrap()}!=host);
        }
    }
    left.inspect(|a|{
        assert!(a.create_slot());
        a.draft.replace("第二个标签的草稿");
    });
    let (w,h)=draw();
    click(w-60.,h-24.);
    assert!(window().is_none());
    left.inspect(|a|{
        assert_eq!(unsafe {GetFocus()},a.draft.hwnd);
        let text=a.draft.text();
        assert!(text.starts_with("原草稿") && text.contains("旧代码") && text.contains("新代码"));
        assert_eq!(a.slot(1).draft,"第二个标签的草稿");
    });
    right.inspect(|a|assert_eq!(a.draft.text(),"另一栏"));
}

#[test]
fn completing_two_turns_keeps_each_patch_and_timing_with_its_answer() {
    use crate::codex::{Client,Event};
    let (frame,[pane,_])=build().unwrap();
    let _window=TestWindow(frame);
    let (client,events,receive)=Client::local_queue();
    pane.inspect(|a|{
        a.chat.client=Some(client);
        for (n,answer) in ["第一轮","第二轮"].iter().enumerate() {
            a.draft.replace(answer);
            a.submit(a.hwnd);
            assert_eq!(receive().as_deref(),Some(*answer));
            assert!(a.chat.started.is_some());
            for event in [Event::Running,Event::Patch("待更新的差异".into()),Event::Patch(PATCH.replace("+new",&format!("+{n}"))),
                Event::Text("已处理".into()),Event::Done] { events.send(event).unwrap(); }
            a.poll(a.hwnd);
            assert!(a.chat.last_time.contains("完成") && a.chat.last_time.contains("+2 −1"));
            assert!(!a.chat.busy && a.chat.started.is_none());
        }
        assert_eq!(a.reader.patches.len(),2);
        for (i,(&row,diff)) in a.reader.patches.iter().enumerate() {
            assert!(a.reader.history.rows[row].text.contains("秒"));
            assert!(diff.contains(&format!("+{i}")) && !diff.contains("待更新"));
        }
    });
    pane.draw();
}

#[test]
fn turn_viewer_appends_only_selected_rows_to_the_original_draft() {
    let (frame,[left,right])=build().unwrap();
    let _window=TestWindow(frame);
    left.inspect(|a|{ a.draft.replace("保留原文"); a.draft.select(0,2); });
    open(left.hwnd,Some(PATCH.into())).unwrap();
    let start=Instant::now();
    loop {
        if access(|m|{ m.update(); !m.lines.is_empty() }).unwrap() { break }
        assert!(start.elapsed().as_secs()<5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    access(|m|{
        m.draw().unwrap();
        assert_eq!(m.files.len(),2);
        m.selection=Some((2,1));
        m.edit.replace("为什么改名");
        m.save().unwrap();
        m.selection=Some((3,3));
        m.edit.replace("保留");
        m.draft(false).unwrap();
        assert_eq!(m.notes.len(),1);
        m.key+=1;
        assert!(m.draft(true).is_err());
        assert_eq!(m.notes.len(),1);
        m.key-=1;
        m.draft(true).unwrap();
        assert!(m.notes.is_empty());
    }).unwrap();
    left.inspect(|a|{
        let draft=a.draft.text();
        assert!(draft.starts_with("保留原文"));
        assert!(draft.contains("旧行 9 新行 12") && draft.contains("为什么改名"));
        assert!(draft.contains("context") && !draft.contains("other"));
        assert!(!a.chat.busy);
    });
    right.inspect(|a|assert!(a.draft.text().is_empty()));
    dismiss();
}

fn loaded(file:usize) {
    let start=Instant::now();
    while !access(|m|{ m.update(); m.index==file && !m.lines.is_empty() }).unwrap() {
        assert!(start.elapsed().as_secs()<5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn zen_tree_and_pending_comments_survive_switching_projects() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    let home=current().unwrap().dir.clone();
    let patch=PATCH.replace("a.rs","src/bin/app/a.rs");
    open_view(left.hwnd,Some(patch.clone()),true).unwrap();
    loaded(0);
    access(|m|{
        m.draw().unwrap();
        assert_eq!(m.tree[0].name,"src/bin/app");
        assert_eq!(m.counts,[Some((1,1)),Some((1,0))]);
        m.event(WM_LBUTTONDOWN,WPARAM(0),LPARAM(((62<<16)|32) as isize));
        assert_eq!(m.tree.len(),2);
        m.selection=Some((1,2));
        m.edit.replace("项目一未提交评论");
    }).unwrap();
    activate(&home.join("src")).unwrap();
    assert!(!zen());
    let other=current().unwrap().panes[0];
    open_view(other.hwnd,Some(PATCH.into()),true).unwrap();
    loaded(0);
    access(|m|{ assert!(m.edit.text().is_empty()); m.edit.replace("项目二评论"); }).unwrap();
    activate(&home).unwrap();
    open_view(left.hwnd,Some(patch),true).unwrap();
    loaded(0);
    access(|m|{
        assert_eq!(m.edit.text(),"项目一未提交评论");
        assert_eq!(m.selection,Some((1,2)));
        assert_eq!(m.tree.len(),2);
    }).unwrap();
    shutdown();
}

#[test]
fn rapid_switch_and_drag_keep_the_file_and_comment_together() {
    let (frame,[left,right])=build().unwrap();
    let _window=TestWindow(frame);
    open(right.hwnd,Some(PATCH.into())).unwrap();
    loaded(0);
    let (hwnd,scale)=access(|m|{
        m.draw().unwrap();
        m.choose(1);
        m.choose(0);
        m.choose(1);
        (m.hwnd,m.scale)
    }).unwrap();
    loaded(1);
    let send=|msg,x:f32,y:f32|{
        let pos=LPARAM((((y*scale) as i32)<<16 | (x*scale) as i32) as isize);
        unsafe { SendMessageW(hwnd,msg,None,Some(pos)); }
    };
    let click=|x,y|{ send(WM_LBUTTONDOWN,x,y); send(WM_LBUTTONUP,x,y); };
    click(80.,51.);
    loaded(0);
    send(WM_LBUTTONDOWN,141.,185.);
    send(WM_MOUSEMOVE,155.,161.);
    send(WM_LBUTTONUP,155.,161.);
    let footer=access(|m|{
        assert_eq!(m.selection,Some((2,1)));
        m.edit.replace("两行一起看");
        m.size.1 as f32/m.scale-24.
    }).unwrap();
    click(85.,81.);
    loaded(1);
    access(|m|{ assert_eq!(m.notes.len(),1); assert_eq!(m.index,1); }).unwrap();
    loaded(1);
    click(142.,161.);
    access(|m|m.edit.replace("另一处")).unwrap();
    click(access(|m|m.size.0 as f32/m.scale-72.).unwrap(),footer);
    right.inspect(|a|{
        let draft=a.draft.text();
        for value in ["a.rs","b.rs","两行一起看","另一处","-old","+new","+other"] { assert!(draft.contains(value),"{draft}"); }
        assert!(!draft.contains("context") && !a.chat.busy);
    });
    left.inspect(|a|assert!(a.draft.text().is_empty()));
    dismiss();
}

#[test]
fn pane_follows_its_host_and_unfolds_without_losing_a_comment() {
    use screens::{switch,Mode};
    let (frame,[_,right])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    let scale=unsafe { GetDpiForWindow(frame) } as f32/96.;
    unsafe { SetWindowPos(frame,None,0,0,(966.*scale) as i32,(520.*scale) as i32,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    open(right.hwnd,Some(PATCH.into())).unwrap();
    loaded(0);
    assert!(zen());
    present(Display::Drawer).unwrap();
    let hwnd=access(|m|{
        m.draw().unwrap();
        assert_eq!(m.mode,Display::Drawer);
        m.selection=Some((1,2));
        m.edit.replace("跨屏评论");
        m.collapsed=true;
        m.hwnd
    }).unwrap();
    screens::resize().unwrap();
    access(|m|{ m.draw().unwrap(); assert!(m.size.0 as f32/m.scale<38.); }).unwrap();
    for mode in [Mode::Chats,Mode::Overview,Mode::Joined] {
        switch(mode).unwrap();
        assert_eq!(unsafe { GetParent(hwnd).unwrap() },screens::host(1));
    }
    unsafe { SendMessageW(hwnd,WM_LBUTTONDOWN,None,Some(LPARAM(12))); }
    access(|m|{
        m.draw().unwrap();
        assert!(!m.collapsed);
        assert_eq!(m.edit.text(),"跨屏评论");
        m.draft(true).unwrap();
    }).unwrap();
    right.inspect(|a|assert!(a.draft.text().contains("跨屏评论")));
    dismiss();
}
