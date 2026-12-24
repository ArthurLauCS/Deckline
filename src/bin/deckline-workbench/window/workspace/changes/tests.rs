use super::*;
use super::super::tests::TestWindow;

const PATCH:&str="diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -9,2 +12,2 @@\n-old\n+new\n context\ndiff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -0,0 +1 @@\n+other\n";

#[test]
fn unanchored_draft_cannot_create_a_note_and_find_stays_on_the_selected_file() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    open_view(left.hwnd,Some(PATCH.into()),true).unwrap();
    loaded(0);
    access(|m|{
        m.edit.replace("尚未选行");
        m.checkpoint();
        assert!(m.current_note().is_none());
        assert!(m.reviews.page(true).notes.is_empty());
        assert!(m.draft(true).is_err());
        assert_eq!(m.edit.text(),"尚未选行");
        m.edit.clear();
        m.query.replace("NEW");
        m.find(0);
        assert!(m.match_row.is_some_and(|i|m.lines[i].text=="+new"));
        m.find_files=true;
        m.query.replace("b.RS");
        m.find(0);
        assert_eq!(m.filtered,Some(vec![1]));
        assert_eq!(m.index,0);
        m.find(1);
    }).unwrap();
    loaded(1);
    dismiss();
}

#[test]
fn filtered_f6_wraps_and_title_switch_preserves_source_and_zoom() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    let key=left.inspect(|a|{ a.chat.patch=PATCH.into(); a.chat.key });
    select_source(left.hwnd,key,true,true);
    loaded(0);
    access(|m|{
        m.find_files=true;
        m.query.replace("b.rs");
        m.find(0);
        assert_eq!(m.visible_files(),1);
        for back in [false,true,false] { m.step_file(back); assert_eq!(m.index,1); }
        m.query.replace("nothing");
        m.find(0);
        assert_eq!(m.visible_files(),0);
        m.step_file(false);
        assert_eq!(m.index,1);
        m.query.clear();
        m.find(0);
        m.step_file(true);
        assert_eq!(m.index,0);
        m.step_file(true);
        assert_eq!(m.index,1);
    }).unwrap();
    let switch=||{
        let (hwnd,point)=access(|m|{
            m.find_open=false;
            m.draw().unwrap();
            let pt=(24.*m.scale) as isize;
            (m.hwnd,LPARAM((pt<<16)|pt))
        }).unwrap();
        unsafe { SendMessageW(hwnd,WM_LBUTTONDOWN,None,Some(point)); }
    };
    switch();
    assert_eq!(access(|m|m.source.is_none() && m.mode==Display::Zen),Some(true));
    switch();
    assert_eq!(access(|m|m.source.is_some() && m.mode==Display::Zen),Some(true));
    dismiss();
}

#[test]
fn review_context_menu_uses_clicked_file_without_selecting_or_staging() {
    use links::{Action,CLICKED};
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    open_view(left.hwnd,Some(PATCH.replace("a.rs","Cargo.toml").replace("b.rs","README.md").into()),true).unwrap();
    loaded(0);
    let (panel,scale,y)=access(|m|{
        m.draw().unwrap();
        (m.hwnd,m.scale,view::TOP+m.item()*1.5)
    }).unwrap();
    let send=|hwnd,msg,x:f32,y:f32|unsafe {
        let pos=LPARAM((((y*scale).round() as isize)<<16)|(x*scale).round() as isize);
        SendMessageW(hwnd,msg,None,Some(pos));
    };
    for index in [2,5] {
        send(panel,WM_RBUTTONUP,55.,y);
        let menu=unsafe { GetFocus() };
        assert_ne!(menu,panel);
        send(menu,WM_LBUTTONDOWN,40.,50.+32.*index as f32);
        if index==2 {
            send(menu,WM_LBUTTONDOWN,super::super::sidebar::menu::active_x(),50.+super::super::sidebar::menu::active_y());
            assert!(matches!(CLICKED.take(),Some((path,Action::Once(_),_)) if path=="README.md"));
        } else {
            assert_eq!(CLICKED.take(),Some(("README.md".into(),Action::Relative,Some("README.md".into()))));
        }
        assert_eq!(access(|m|(m.index,m.confirm_after_read)),Some((0,false)));
    }
    access(|m|{
        assert!(m.menu_file(&m.root.join("deleted-file-test.md")));
        assert!(!m.menu_file(&m.root.join("../outside.md")));
    }).unwrap();
    dismiss();
}

#[test]
fn staged_and_unstaged_positions_and_notes_use_identity_after_reordering() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    HABIT.set(Habit { wrap:false,..HABIT.get() });
    let patch=PATCH.replace("context",&"x".repeat(140));
    open_view(left.hwnd,Some(patch.into()),true).unwrap();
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
    open(left.hwnd,Some(PATCH.replace("+new","+different").into())).unwrap();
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
    use crate::{codex::Event,patch::file_patch};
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
    open(left.hwnd,Some(patch.clone().into())).unwrap();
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
    send(WM_MOUSEMOVE,260.,120.);
    send(WM_LBUTTONUP,260.,120.);
    draw();
    assert_eq!(access(|m|m.file_width),Some(260.));
    let tool=|t:view::Tool|{ let [x,y,w,h]=access(|m|m.tools().find(|v|v.0==t).unwrap().1).unwrap(); click(x+w/2.,y+h/2.); };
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
    tool(view::Tool::Unified);
    draw();
    access(|m|{ assert!(!m.is_split()); assert!(m.current_note().unwrap().render().unwrap().contains("旧行 9–10")); });
    tool(view::Tool::Zen);
    let (drawer,_)=draw();
    assert!(!zen() && drawer<=449.);
    tool(view::Tool::Zen);
    draw();
    assert!(zen());
    key(edit,13);
    tool(view::Tool::Split);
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
    open(left.hwnd,Some(patch.into())).unwrap();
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
            assert_eq!(receive().as_deref().map(crate::dispatch::original),Some(*answer));
            assert!(a.chat.started.is_some());
            for event in [Event::Running,Event::Patch("待更新的差异".into()),Event::Patch(PATCH.replace("+new",&format!("+{n}"))),
                Event::Text("已处理".into()),Event::Done] { events.send(event).unwrap(); }
            a.poll(a.hwnd);
            assert!(a.chat.last_time.contains("完成") && a.chat.last_time.contains("+2 −1"));
            assert!(!a.chat.busy && a.chat.started.is_none());
        }
        assert_eq!(a.reader.patches.len(),2);
        assert!(Arc::ptr_eq(&a.chat.patch,a.reader.patches.last_key_value().unwrap().1));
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

#[test]
#[ignore="本机性能测量，长差异滚动与末行定位"]
fn stage4_large_diff() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    let line=format!("+let x = \"{}\";\n","x".repeat(120));
    let patch=format!("diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -0,0 +1,18000 @@\n{}+最后一行\n",line.repeat(17_999));
    let start=Instant::now();
    open_view(left.hwnd,Some(patch.into()),true).unwrap();
    loaded(0);
    access(|m|{
        m.draw().unwrap();
        let first=start.elapsed();
        let mut samples=Vec::new();
        for _ in 0..100 {
            let t=Instant::now();
            m.event(WM_KEYDOWN,WPARAM(34),LPARAM(0));
            m.draw().unwrap();
            samples.push(t.elapsed());
        }
        assert!(m.top>0);
        samples.sort_unstable();
        let t=Instant::now();
        m.query.replace("最后一行");
        m.find(0);
        m.draw().unwrap();
        assert_eq!(m.match_row,Some(m.lines.len()-1));
        eprintln!("18000 lines, first {first:?}, PageDown p95 {:?}, find last {:?}",samples[95],t.elapsed());
    }).unwrap();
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
fn compact_tree_hover_and_click_follow_the_file_after_merging_folders() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    open_view(left.hwnd,Some(PATCH.replace("a.rs","Core/Config/a.rs").replace("b.rs","Battle/Domain/b.rs").into()),true).unwrap();
    loaded(0);
    access(|m|{
        m.draw().unwrap();
        assert_eq!((m.tree[0].name.as_str(),m.tree[0].count),("Battle/Domain",1));
        assert_eq!(m.tree[2].name,"Core/Config");
        for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
            PAL.set(theme);
            for large in [false,true] {
                m.fonts=Rc::new(Fonts::from_metrics(Metrics::for_size(large)).unwrap());
                assert_eq!(m.item(),if large { 30. } else { 28. });
                m.file_width=if large { 440. } else { 280. };
                m.draw().unwrap();
                let scale=m.scale;
                let pos=|x:f32,y:f32|LPARAM((((y*scale).round() as isize)<<16)|(x*scale).round() as isize);
                let y=view::TOP+m.item()*1.5;
                let edge=m.file_width.min((m.dimensions().0-330.).max(0.));
                for (offset,q) in [(70.,view::Quick::Open),(46.,view::Quick::Index),(22.,view::Quick::Copy)] {
                    let pt=pos(edge-offset,y);
                    m.event(WM_MOUSEMOVE,WPARAM(0),pt);
                    m.draw().unwrap();
                    assert!(matches!(m.event(WM_LBUTTONDOWN,WPARAM(0),pt),Some(view::Action::Shortcut(actual,1)) if actual==q));
                    m.event(WM_LBUTTONUP,WPARAM(0),pt);
                    assert_eq!(m.index,0);
                }
                m.event(0x02a3,WPARAM(0),LPARAM(0));
                assert!(m.motion.hovered().is_none());
            }
        }
        PAL.set(Theme::Warm);
        assert!(!m.shortcut(view::Quick::Index,0));
        assert!(!m.hint.is_empty());
        m.source=None;
        Arc::make_mut(&mut m.files)[0].kind="未暂存";
        assert!(m.shortcut(view::Quick::Index,0));
    }).unwrap();
    dismiss();
}

#[test]
fn zen_tree_and_pending_comments_survive_switching_projects() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    let home=current().unwrap().dir.clone();
    let patch=PATCH.replace("a.rs","src/bin/app/a.rs");
    open_view(left.hwnd,Some(patch.clone().into()),true).unwrap();
    loaded(0);
    access(|m|{
        m.draw().unwrap();
        assert_eq!(m.tree[0].name,"src/bin/app");
        assert_eq!(m.counts,[Some((1,1)),Some((1,0))]);
        let y=((view::TOP+m.item()/2.)*m.scale) as isize;
        m.event(WM_LBUTTONDOWN,WPARAM(0),LPARAM((y<<16)|32));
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
    open_view(left.hwnd,Some(patch.into()),true).unwrap();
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
fn drawer_shrinks_to_rail_at_944_and_reopens_in_zen() {
    let (frame,pair)=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    let scale=unsafe { GetDpiForWindow(frame) } as f32/96.;
    let resize=|w:f32|unsafe {
        SetWindowPos(frame,None,0,0,(w*scale).round() as i32,(690.*scale).round() as i32,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap();
        screens::resize().unwrap();
    };
    resize(1680.);
    open(pair[1].hwnd,Some(PATCH.into())).unwrap();
    loaded(0);
    let preferred=access(|m|{assert!(!m.collapsed && m.mode==Display::Drawer); m.preferred}).unwrap();
    resize(944.);
    let rail=access(|m|{
        m.draw().unwrap();
        assert!(m.collapsed && (m.size.0 as f32/m.scale-36.).abs()<1.);
        assert_eq!(m.preferred,preferred);
        m.hwnd
    }).unwrap();
    for pane in pair {
        pane.inspect(|a|{
            a.draw(a.hwnd).unwrap();
            let w=a.size.0 as f32/a.scale;
            assert!(w>=420.,"{w}");
            let (q,h)=crate::codex::sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","questions":[{"id":"q","header":"补充","question":"说明","isOther":true}]}"#);
            a.chat.tasks.push(q.clone(),h);
            a.draw(a.hwnd).unwrap();
            let mut rc=RECT::default();
            unsafe { GetClientRect(a.answer.hwnd,&mut rc).unwrap(); }
            assert!(rc.right as f32/a.scale>150.);
            eprintln!("944 DIP: pane={w}, input={} DIP",rc.right as f32/a.scale);
            a.chat.tasks.resolve(&q.key());
            let mut approval=History::default();
            approval.line(crate::history::Kind::Code,&"long command ".repeat(500));
            a.chat.tasks.push(crate::codex::Request::local_approval("a","long",false),approval);
            a.click_bar(40.,w);
            a.draw(a.hwnd).unwrap();
            let controls=a.input_layout(w,0.);
            let left=controls.buttons().map(|(_,r)|r[0]).fold(w,f32::min);
            let choices=a.chat.tasks.approvals(w,0.).collect::<Vec<_>>();
            assert_eq!(choices.len(),2);
            eprintln!("approval width={} DIP, action x={left}",choices[0].2[2]);
            for (_,_,[x,_,span,_]) in choices { assert!(span>=190. && x+span<left); }
        });
    }
    unsafe { SendMessageW(rail,WM_LBUTTONDOWN,None,Some(LPARAM(12))); }
    assert!(zen());
    resize(650.);
    present(Display::Drawer).unwrap();
    assert_eq!(access(|m|m.collapsed),Some(true));
    for pane in pair { pane.inspect(|a|{ a.draw(a.hwnd).unwrap(); assert!(a.size.0 as f32/a.scale>=420.); }); }
    // 窗口太窄自己折起的，放宽后自己展开；用户点折起的，宽窄来回都不动。
    resize(1680.);
    assert_eq!(access(|m|(m.collapsed,m.preferred)),Some((false,preferred)));
    access(|m|m.collapsed=true).unwrap();
    resize(944.);
    resize(1680.);
    assert_eq!(access(|m|m.collapsed),Some(true));
    unsafe { SendMessageW(rail,WM_LBUTTONDOWN,None,Some(LPARAM(12))); }
    assert_eq!(access(|m|(m.collapsed,m.preferred)),Some((false,preferred)));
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

const WORDS:&str="diff --git a/w.rs b/w.rs\n--- a/w.rs\n+++ b/w.rs\n@@ -1,2 +1,2 @@\n-let a = foo(1, 2);\n+let b = foo(3, 2);\n same // fn note\n";

#[test]
fn horizontal_limits_follow_the_visible_lane_and_keep_the_last_screen() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    let patch=PATCH.replace("other",&format!("{}tail","中\t".repeat(50)));
    open_view(left.hwnd,Some(patch.into()),true).unwrap();
    loaded(0);
    access(|m|{
        HABIT.set(Habit { wrap:false,..HABIT.get() });
        m.split=true;
        m.draw().unwrap();
        assert!(m.hbar().is_none());
        m.event(WM_KEYDOWN,WPARAM(39),LPARAM(0));
        assert_eq!(m.column,0);
        m.query.replace("context");
        m.find(0);
        assert!(m.match_row.is_some());
        assert_eq!(m.column,0);
        m.choose(1);
    }).unwrap();
    loaded(1);
    access(|m|{
        m.draw().unwrap();
        assert_eq!(m.longest,305);
        let end=m.longest-m.visible_columns();
        for _ in 0..40 { m.event(WM_KEYDOWN,WPARAM(39),LPARAM(0)); }
        assert_eq!(m.column,end);
        let [x,y,width,_]=m.hbar().unwrap();
        assert!((x+width-(m.dimensions().0-14.)).abs()<0.01);
        let scale=m.scale;
        let pos=|x:f32,y:f32|LPARAM((((y*scale).round() as isize)<<16)|(x*scale).round() as isize);
        m.event(WM_LBUTTONDOWN,WPARAM(0),pos(x+3.,y+2.));
        m.event(WM_MOUSEMOVE,WPARAM(0),pos(0.,y));
        assert_eq!(m.column,0);
        m.event(WM_MOUSEMOVE,WPARAM(0),pos(m.dimensions().0,y));
        m.event(WM_LBUTTONUP,WPARAM(0),pos(m.dimensions().0,y));
        assert_eq!(m.column,end);
        m.event(WM_MOUSEWHEEL,WPARAM((120<<16)|4),LPARAM(0));
        assert_eq!(m.column,end-10);
        m.event(WM_KEYDOWN,WPARAM(39),LPARAM(0));
        assert_eq!(m.column,end);
        m.column=0;
        m.query.replace("tail");
        m.find(0);
        assert_eq!(m.column,end);
        m.draw().unwrap();
        let mut metrics=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        unsafe { m.cells.layout(1).unwrap().GetMetrics(&mut metrics).unwrap(); }
        let expected=m.visible_columns() as f32*m.text_width("0",&m.fonts.diff);
        assert!((metrics.widthIncludingTrailingWhitespace-expected).abs()<0.5,"{metrics:?} {expected}");
        m.split=false;
        m.draw().unwrap();
        assert_eq!(m.column,m.longest-m.visible_columns());
        assert!(m.column<end);
        m.mode=Display::Drawer;
        m.size.0=(448.*scale) as u32;
        m.fonts=Rc::new(Fonts::from_metrics(Metrics::for_size(true)).unwrap());
        m.event(WM_KEYDOWN,WPARAM(39),LPARAM(0));
        for _ in 0..40 { m.event(WM_MOUSEWHEEL,WPARAM(((-120i16 as u16 as usize)<<16)|4),LPARAM(0)); }
        assert_eq!(m.column,305-m.visible_columns());
        m.positions.push((m.files[m.index].clone(),0,304));
        m.resume_file();
        assert_eq!(m.column,305-m.visible_columns());
    }).unwrap();
    dismiss();
}

#[test]
fn split_diff_merges_hunk_heads_and_caches_word_marks_across_scrolling() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    // 额外的长行让横移四列在宽屏也合法，保留对短行词级标记的检查。
    open_view(left.hwnd,Some(WORDS.replace("same",&"x".repeat(512)).into()),true).unwrap();
    loaded(0);
    access(|m|{
        HABIT.set(Habit { wrap:false,..HABIT.get() });
        m.split=true;
        m.draw().unwrap();
        assert!(m.is_split());
        assert_eq!(m.lines[0].text,"@@ -1,2 +1,2 @@");
        assert_eq!(m.cells.marks(0).len(),1,"hunk head is drawn once across both columns");
        let (old,new)=(m.cells.marks(1),m.cells.marks(2));
        assert_eq!((old.len(),new.len()),(1,1));
        assert_eq!(new[0].len(),2,"each changed word has its own mark");
        let [(a,b),(c,_)]=new[0][..] else { panic!() };
        assert!(b>a && c>b);
        let layout=m.cells.layout(2).unwrap();
        m.draw().unwrap();
        assert_eq!(m.cells.layout(2).unwrap(),layout,"unchanged rows reuse the cached layout");
        assert!(m.cells.len()<=2*m.page()+2);
        let width=b-a;
        m.column=4;
        m.draw().unwrap();
        let shifted=m.cells.marks(2)[0].clone();
        assert_eq!(shifted.len(),2);
        assert!((a-shifted[0].0-4.*width).abs()<0.6 && (c-shifted[1].0-4.*width).abs()<0.6,"{a} {c} {shifted:?}");
        m.split=false;
        m.column=0;
        for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
            PAL.set(theme);
            for large in [false,true] {
                m.fonts=Rc::new(Fonts::from_metrics(Metrics::for_size(large)).unwrap());
                m.draw().unwrap();
                assert_eq!(m.cells.marks(2)[0].len(),2);
            }
        }
        PAL.set(Theme::Warm);
    }).unwrap();
    dismiss();
}

#[test]
fn drawer_statuses_fit_before_the_filename_in_both_sizes() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    open_view(left.hwnd,Some(PATCH.into()),false).unwrap();
    loaded(0);
    access(|m|{
        m.size.0=(448.*m.scale) as u32;
        for large in [false,true] {
            m.fonts=Rc::new(Fonts::from_metrics(Metrics::for_size(large)).unwrap());
            for kind in ["已暂存","未暂存","未跟踪"] {
                let width=m.kind_width();
                assert!(width>m.text_width(kind,&m.fonts.single));
                assert!(m.dimensions().0-width-30.-78.>250.);
            }
        }
    }).unwrap();
    dismiss();
}

#[test]
fn staged_and_unstaged_rows_differ_and_narrow_zen_drops_the_file_column() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    open_view(left.hwnd,Some(PATCH.into()),true).unwrap();
    loaded(0);
    access(|m|{
        m.files=vec![File { path:"src/a.rs".into(),kind:"已暂存" },File { path:"src/a.rs".into(),kind:"未暂存" },File { path:"b.rs".into(),kind:"未暂存" }].into();
        m.states.resize(3,data::Change { code:'M',from:None,origin:String::new() });
        m.counts.resize(3,None);
        m.tree=tree::rows(&m.files,&m.closed);
        assert_eq!((m.stage_tag(0),m.stage_tag(1),m.stage_tag(2)),(Some("已暂存"),Some("未暂存"),None));
        for flat in [false,true] {
            m.flat=flat;
            m.draw().unwrap();
        }
        assert!(m.code_x()>=180.);
        m.file_width=200.;
        m.size=(((m.file_width+330.-40.)*m.scale) as u32,m.size.1);
        assert_eq!(m.code_x(),0.,"no empty shell column when it cannot fit");
        assert_eq!(m.file_hit(10.,view::TOP+5.),None);
    }).unwrap();
    dismiss();
}

fn shown(hwnd:HWND)->bool { unsafe { GetWindowLongW(hwnd,GWL_STYLE) as u32 & WS_VISIBLE.0!=0 } }

#[test]
fn empty_diff_hides_headers_and_notes_and_guide_box_expands_on_click() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    open_view(left.hwnd,Some("".into()),true).unwrap();
    let start=Instant::now();
    while !access(|m|{ m.update(); m.files.is_empty() && !m.status.contains('…') }).unwrap() {
        assert!(start.elapsed().as_secs()<5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    access(|m|{
        m.draw().unwrap();
        assert_eq!(m.footer(),0.);
        assert_eq!(m.code_y(),view::TOP);
        assert!(!shown(m.edit.hwnd));
    }).unwrap();
    dismiss();
    open_view(left.hwnd,Some(PATCH.into()),true).unwrap();
    loaded(0);
    let (hwnd,scale,[x,y,w,h])=access(|m|{
        unsafe { let _=SetFocus(Some(m.hwnd)); }
        m.draw().unwrap();
        assert!(m.compact_notes() && m.footer()<80.);
        assert!(!shown(m.edit.hwnd));
        (m.hwnd,m.scale,m.guide())
    }).unwrap();
    let pos=LPARAM(((((y+h/2.)*scale) as isize)<<16)|((x+w/2.)*scale) as isize);
    unsafe { SendMessageW(hwnd,WM_LBUTTONDOWN,None,Some(pos)); SendMessageW(hwnd,WM_LBUTTONUP,None,Some(pos)); }
    access(|m|{
        m.draw().unwrap();
        assert!(!m.compact_notes() && m.footer()>=140.);
        assert_eq!(unsafe { GetFocus() },m.edit.hwnd);
        assert!(shown(m.edit.hwnd));
    }).unwrap();
    dismiss();
}

#[test]
fn themed_stage_confirm_and_note_menu_follow_keys_and_clicks() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    open_view(left.hwnd,Some(PATCH.into()),true).unwrap();
    loaded(0);
    let open=||access(|m|{
        m.source=None;
        Arc::make_mut(&mut m.files)[0].kind="未暂存";
        m.hint.clear();
        m.open_stage();
        assert!(m.popup.is_some());
        m.draw().unwrap();
        (m.hwnd,m.serial)
    }).unwrap();
    let key=|hwnd,vk|assert!(input(&MSG { hwnd,message:WM_KEYDOWN,wParam:WPARAM(vk),..Default::default() }));
    let (hwnd,serial)=open();
    key(hwnd,27);
    assert!(zen(),"Esc closes only the popup");
    assert_eq!(access(|m|(m.popup.is_none(),m.serial)),Some((true,serial)));
    open();
    let scale=access(|m|m.scale).unwrap();
    unsafe { SendMessageW(hwnd,WM_LBUTTONDOWN,None,Some(LPARAM((((view::TOP+4.)*scale) as isize)<<16|(4.*scale) as isize))); }
    assert_eq!(access(|m|(m.popup.is_none(),m.serial)),Some((true,serial)),"outside click cancels");
    open();
    key(hwnd,13);
    assert_eq!(access(|m|(m.popup.is_none(),m.serial)),Some((true,serial)),"Enter starts on Cancel");
    open();
    key(hwnd,39);
    key(hwnd,13);
    access(|m|{
        assert!(m.popup.is_none() && m.serial!=serial);
        assert!(m.status.contains("核对"));
    }).unwrap();
    loaded(0);
    access(|m|{
        m.status.clear();
        for (row,body) in [(1,"第一条"),(2,"第二条")] {
            m.selection=Some((row,row));
            m.lane=Lane::Both;
            m.edit.replace(body);
            m.save().unwrap();
        }
        m.open_notes(0,(40.,80.));
        let (_,rows)=m.popup_layout().unwrap();
        assert_eq!(rows.len(),2);
        let [x,y,w,h]=rows[1].area;
        let pt=LPARAM(((((y+h/2.)*m.scale) as isize)<<16)|((x+w/2.)*m.scale) as isize);
        m.event(WM_MOUSEMOVE,WPARAM(0),pt);
        m.event(WM_LBUTTONDOWN,WPARAM(0),pt);
        let (_,actions)=m.popup_layout().unwrap();
        assert_eq!(actions.len(),4);
        assert!(actions[3].danger);
        for _ in 0..2 { m.event(WM_KEYDOWN,WPARAM(40),LPARAM(0)); }
        m.event(WM_KEYDOWN,WPARAM(13),LPARAM(0));
        assert!(m.popup.is_none());
        assert_eq!(m.notes.len(),1);
        assert!(m.notes[0].render().unwrap().contains("第一条"));
        for theme in [Theme::Warm,Theme::Ink,Theme::Paper] { PAL.set(theme); m.open_notes(0,(9999.,9999.)); m.draw().unwrap(); }
        PAL.set(Theme::Warm);
        let ([x,y,w,h],_)=m.popup_layout().unwrap();
        let (pw,ph)=m.dimensions();
        assert!(x>=8. && y>=view::TOP && x+w<=pw && y+h<=ph);
    }).unwrap();
    dismiss();
}

fn click(hwnd:HWND,scale:f32,[x,y,w,h]:[f32;4]) {
    let pos=LPARAM(((((y+h/2.)*scale) as isize)<<16)|((x+w/2.)*scale) as isize);
    unsafe { SendMessageW(hwnd,WM_LBUTTONDOWN,None,Some(pos)); SendMessageW(hwnd,WM_LBUTTONUP,None,Some(pos)); }
}

#[test]
fn find_and_file_buttons_open_their_fields_in_the_drawer_and_zen() {
    let (frame,pair)=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    let scale=unsafe { GetDpiForWindow(frame) } as f32/96.;
    unsafe { SetWindowPos(frame,None,0,0,(1680.*scale) as i32,(690.*scale) as i32,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    screens::resize().unwrap();
    open(pair[1].hwnd,Some(PATCH.into())).unwrap();
    loaded(0);
    for zen_mode in [false,true] {
        if zen_mode { present(Display::Zen).unwrap(); }
        assert_eq!(zen(),zen_mode);
        for files in [false,true] {
            // 从真实按钮点进去：鼠标事件在面板借用中处理，打开查找条要等借用结束。
            let (hwnd,scale,area)=access(|m|{
                m.draw().unwrap();
                let tool=if files { view::Tool::Files } else { view::Tool::Find };
                (m.hwnd,m.scale,m.tools().find(|t|t.0==tool).unwrap().1)
            }).unwrap();
            click(hwnd,scale,area);
            access(|m|{
                assert!(m.find_open && m.find_files==files,"zen={zen_mode} files={files}");
                assert_eq!(unsafe { GetFocus() },m.query.hwnd);
                assert!(shown(m.query.hwnd));
                m.query.replace(if files { "b.RS" } else { "NEW" });
                m.find(0);
                if files { assert_eq!(m.filtered,Some(vec![1])); }
                else { assert!(m.match_row.is_some_and(|i|m.lines[i].text=="+new")); assert_eq!(m.find_count(),Some((1,1))); }
                m.query_key(27,false);
                assert!(!m.find_open && m.filtered.is_none() && m.match_row.is_none());
            }).unwrap();
        }
    }
    dismiss();
}

#[test]
fn note_menu_scrolls_to_every_comment_beyond_the_panel_height() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    let total=40;
    let patch=format!("diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -0,0 +1,{total} @@\n{}",(0..total).map(|i|format!("+line {i}\n")).collect::<String>());
    open_view(left.hwnd,Some(patch.into()),true).unwrap();
    loaded(0);
    access(|m|{
        let rows:Vec<usize>=(0..m.lines.len()).filter(|&i|m.lines[i].new.is_some()).collect();
        let fit=m.notes_fit();
        let count=(fit+3).min(rows.len());
        assert!(count>fit,"需要超过一屏的批注 {fit}");
        for (k,&row) in rows.iter().take(count).enumerate() {
            m.selection=Some((row,row));
            m.lane=Lane::Both;
            m.edit.replace(&format!("批注{k:02}"));
            m.save().unwrap();
        }
        assert_eq!(m.notes.len(),count);
        m.open_notes(0,(40.,80.));
        assert_eq!(m.popup_len(),count);
        let (_,shown)=m.popup_layout().unwrap();
        assert_eq!(shown.len(),fit);
        // 方向键走到最后一条，列表随之滚动，最后一条可见且可选。
        for _ in 0..count { m.event(WM_KEYDOWN,WPARAM(40),LPARAM(0)); }
        let (_,shown)=m.popup_layout().unwrap();
        let last=shown.last().unwrap();
        assert_eq!(last.item,count-1);
        let label=last.label.clone();
        // 打开最后一条并删除，只删它一条。
        m.event(WM_KEYDOWN,WPARAM(13),LPARAM(0));
        for _ in 0..2 { m.event(WM_KEYDOWN,WPARAM(40),LPARAM(0)); }
        m.event(WM_KEYDOWN,WPARAM(13),LPARAM(0));
        assert_eq!(m.notes.len(),count-1);
        let body=label.rsplit(" · ").next().unwrap();
        assert!(m.notes.iter().all(|n|!n.render().unwrap().contains(body)),"{body}");
        // 滚轮向下滚动后，点击可见行映射到完整列表里的那一条。
        m.open_notes(0,(40.,80.));
        m.event(WM_MOUSEWHEEL,WPARAM(((-120i16) as u16 as usize)<<16),LPARAM(0));
        let (_,shown)=m.popup_layout().unwrap();
        assert!(shown[0].item>0 && shown.last().unwrap().item==count-2);
        let [x,y,w,h]=shown[shown.len()-1].area;
        let pt=LPARAM(((((y+h/2.)*m.scale) as isize)<<16)|((x+w/2.)*m.scale) as isize);
        m.event(WM_LBUTTONDOWN,WPARAM(0),pt);
        assert!(matches!(m.popup,Some(popup::Popup::Notes { note:Some(_),.. })));
        let (_,actions)=m.popup_layout().unwrap();
        assert!(actions[0].label.starts_with('‹'));
        // 返回列表时停在刚才那一条。
        m.event(WM_KEYDOWN,WPARAM(38),LPARAM(0));
        m.event(WM_KEYDOWN,WPARAM(13),LPARAM(0));
        assert!(matches!(m.popup,Some(popup::Popup::Notes { note:None,hover:Some(k),.. }) if k==count-2));
        let (_,shown)=m.popup_layout().unwrap();
        assert!(shown.iter().any(|r|r.item==count-2));
        m.event(WM_KEYDOWN,WPARAM(27),LPARAM(0));
    }).unwrap();
    dismiss();
}

#[test]
fn unsent_comments_ask_in_a_themed_layer_before_exiting() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    open_view(left.hwnd,Some(PATCH.into()),true).unwrap();
    loaded(0);
    access(|m|{
        m.selection=Some((1,1));
        m.lane=Lane::Both;
        m.edit.replace("还没入草稿");
        m.save().unwrap();
    }).unwrap();
    let key=|vk:usize|assert!(sidebar::menu::input(&MSG { hwnd:frame,message:WM_KEYDOWN,wParam:WPARAM(vk),..Default::default() }));
    // 用 WM_NULL 代替真实的关闭消息，确认后重新投递也不会真的关掉测试窗口。
    assert!(!confirm_exit(frame,WM_NULL,WPARAM(0)));
    let (caption,rows)=sidebar::menu::shown().expect("应弹出工作台自绘的主题确认层，而不是系统消息框");
    assert!(caption.contains("未入草稿"));
    assert_eq!(rows.iter().map(|r|r.1).collect::<Vec<_>>(),[false,true],"退出项用警示红");
    // 鼠标打开时不预选；Esc 与「先不退出」都不放行。
    key(13);
    assert!(sidebar::menu::shown().is_some());
    key(27);
    assert!(sidebar::menu::shown().is_none());
    assert!(!confirm_exit(frame,WM_NULL,WPARAM(0)));
    key(40);
    key(13);
    assert!(sidebar::menu::shown().is_none());
    assert!(!confirm_exit(frame,WM_NULL,WPARAM(0)));
    // 选「仍要退出」后，下一次关闭直接放行，且只放行一次。
    key(40);
    key(40);
    key(13);
    assert!(sidebar::menu::shown().is_none());
    assert!(confirm_exit(frame,WM_NULL,WPARAM(0)));
    assert!(!confirm_exit(frame,WM_NULL,WPARAM(0)));
    sidebar::menu::dismiss();
    dismiss();
}

/// 一栏会话、窗口够宽，改动栏设为常开。
fn docked()->(TestWindow,Pane) {
    let (frame,[left,right])=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    unsafe { SetWindowPos(frame,None,0,0,1500,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    left.inspect(|a|a.chat.flow=None);
    right.inspect(|a|a.chat.flow=None);
    screens::set_single(true);
    columns::follow();
    sidebar::save_review(true);
    left.inspect(|a|a.git=true);
    left.draw();
    (window,left)
}

fn note(body:&str)->Note {
    let file=File { path:"a.rs".into(),kind:"未暂存" };
    let mut line=Line::default();
    (line.old,line.new,line.text)=(Some(1),Some(1)," x".into());
    Note::new(file,&[line],Lane::Both,body.into())
}

/// 右侧改动栏正开着，而且是这条会话的。
fn showing(parent:HWND,key:u64)->bool { access(|m|m.parent==parent && m.key==key && m.mode==Display::Drawer && !m.collapsed)==Some(true) }

#[test]
fn docked_panel_follows_the_chat_without_taking_the_focus() {
    let (_window,left)=docked();
    follow();
    let first=left.inspect(|a|a.chat.key);
    assert!(showing(left.hwnd,first));
    assert_ne!(unsafe { GetFocus() },window().unwrap().0);
    access(|m|m.notes.push(note("第一条会话的评论"))).unwrap();
    // 换到另一条会话：同一个面板，不重建，评论各归各。
    let panel=window().unwrap().0;
    let second=left.inspect(|a|{ assert!(a.create_slot()); a.chat.key });
    follow();
    assert!(showing(left.hwnd,second) && window().unwrap().0==panel);
    assert!(access(|m|m.notes.is_empty()).unwrap());
    left.inspect(|a|a.select_slot(0));
    follow();
    assert_eq!(access(|m|m.notes.len()),Some(1));
    // 收起以后不再自动打开，没加入草稿的评论还在。
    hide();
    follow();
    assert!(!showing(left.hwnd,first) && !sidebar::review());
    open(left.hwnd,None).unwrap();
    assert!(sidebar::review() && access(|m|m.notes.len())==Some(1));
    // 不是仓库的目录不占地方。
    let other=left.inspect(|a|{ a.git=false; assert!(a.create_slot()); a.chat.key });
    follow();
    assert!(window().is_none() && !showing(left.hwnd,other));
}

/// 按住改动栏左边的拖动条，拖到离当前位置 `dx` 的地方，中间停一下再松手。
fn drag_grip(dx:f32)->Option<f32> {
    let (hwnd,scale)=access(|m|{ m.draw().unwrap(); (m.hwnd,m.scale) }).unwrap();
    let mut at=RECT::default();
    unsafe { GetWindowRect(hwnd,&mut at).unwrap(); }
    let send=|msg,dx:f32|unsafe {
        let mut now=RECT::default();
        GetWindowRect(hwnd,&mut now).unwrap();
        let x=(at.left-now.left) as f32+(5.+dx)*scale;
        SendMessageW(hwnd,msg,None,Some(LPARAM(((300.*scale) as isize)<<16|(x.round() as i32 as u16 as isize))));
    };
    send(WM_LBUTTONDOWN,0.);
    send(WM_MOUSEMOVE,dx/2.);
    send(WM_MOUSEMOVE,dx);
    let tip=access(|m|{ m.draw().unwrap(); m.dimensions().0 });
    send(WM_LBUTTONUP,dx);
    tip
}

#[test]
fn the_grip_resizes_folds_expands_and_resets_the_panel() {
    let (_window,left)=docked();
    let scale=unsafe { GetDpiForWindow(left.hwnd) } as f32/96.;
    follow();
    let width=||access(|m|{ m.draw().unwrap(); m.dimensions().0 }).unwrap();
    let chat=||{ let mut r=RECT::default(); unsafe { GetClientRect(left.hwnd,&mut r).unwrap(); } r.right as f32/scale };
    let auto=width();
    assert!(auto>=448. && chat()>=456.,"默认两边都不挤：{auto} {}",chat());
    drag_grip(-120.);
    assert!((width()-auto-120.).abs()<2.,"往左拖变宽");
    assert!((HABIT.get().drawer-auto-120.).abs()<2.);
    // 拖得够宽时文件列表挪到左边，再宽就能并排。
    drag_grip(-(830.-width()));
    access(|m|{ m.draw().unwrap(); assert!(m.wide() && m.code_x()>200. && m.mode==Display::Drawer); }).unwrap();
    assert!(chat()>=340.,"{}",chat());
    drag_grip(9999.);
    assert_eq!(access(|m|(m.collapsed,m.mode)),Some((true,Display::Drawer)),"往右拖过头折起来");
    access(|m|m.collapsed=false).unwrap();
    screens::resize().unwrap();
    assert!(width()>800.,"展开后还是折起前的宽度");
    drag_grip(-9999.);
    assert!(zen(),"往左拖过头放大看");
    present(Display::Drawer).unwrap();
    let hwnd=access(|m|{ m.draw().unwrap(); m.hwnd }).unwrap();
    unsafe { SendMessageW(hwnd,WM_LBUTTONDBLCLK,None,Some(LPARAM((300<<16)|4))); }
    assert_eq!(HABIT.get().drawer,0.);
    assert!((width()-auto).abs()<2.,"双击恢复自动宽度");
    let saved=widths();
    set_widths(&crate::json::Json::parse("[448,300]").unwrap());
    let h=HABIT.get();
    assert_eq!((h.drawer,h.tree,h.wrap,h.beside),(0.,300.,true,true),"以前保存的固定宽度改成自动");
    set_widths(&crate::json::Json::parse(&saved).unwrap());
    assert_eq!(widths(),saved);
}

#[test]
fn the_chat_stays_beside_the_expanded_diff_and_can_be_hidden() {
    let (_window,left)=docked();
    HABIT.set(Habit { beside:true,..HABIT.get() });
    follow();
    present(Display::Zen).unwrap();
    let scale=unsafe { GetDpiForWindow(left.hwnd) } as f32/96.;
    let frame=screens::diff_host();
    let place=|hwnd|{ let mut r=RECT::default(); unsafe { GetWindowRect(hwnd,&mut r).unwrap(); MapWindowPoints(None,Some(frame),std::slice::from_raw_parts_mut((&mut r as *mut RECT).cast(),2)); } r };
    let panel=window().unwrap().0;
    access(|m|{ m.draw().unwrap(); assert!(m.zen_beside()); }).unwrap();
    assert!(shown(left.hwnd) && !screens::covered(left.hwnd),"会话看得见，新回复算看过");
    let (chat,diff)=(place(left.hwnd),place(panel));
    assert_eq!(chat.right,diff.left,"会话和改动挨着，没有缝也不重叠");
    assert!(((chat.right-chat.left) as f32/scale-400.).abs()<2.);
    drag_grip(-40.);
    assert!((HABIT.get().chat-360.).abs()<2.,"往左拖，会话让出地方");
    // 会话里换到另一条，改动跟着换，窗口不重建。
    let second=left.inspect(|a|{ assert!(a.create_slot()); a.chat.key });
    follow();
    assert!(zen() && window().unwrap().0==panel && access(|m|m.key)==Some(second));
    let (hwnd,scale,area)=access(|m|{ m.draw().unwrap(); (m.hwnd,m.scale,m.tools().find(|t|t.0==view::Tool::Chat).unwrap().1) }).unwrap();
    click(hwnd,scale,area);
    assert!(zen() && !shown(left.hwnd) && screens::covered(left.hwnd),"收起会话，改动占满");
    let area=access(|m|{ m.draw().unwrap(); assert_eq!(m.grip(),0.); m.tools().find(|t|t.0==view::Tool::Chat).unwrap().1 }).unwrap();
    click(hwnd,scale,area);
    assert!(zen() && shown(left.hwnd));
    // 会话拖到太窄就收起；窗口太窄时也自动收起，放宽后自己回来。
    drag_grip(-9999.);
    assert!(zen() && !shown(left.hwnd) && !HABIT.get().beside);
    toggle_chat();
    unsafe { SetWindowPos(frame,None,0,0,(860.*scale) as i32,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    screens::resize().unwrap();
    assert!(zen() && !shown(left.hwnd) && HABIT.get().beside);
    unsafe { SetWindowPos(frame,None,0,0,1500,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    screens::resize().unwrap();
    assert!(shown(left.hwnd));
    back(false);
    assert!(!zen() && shown(left.hwnd));
}

#[test]
fn long_lines_wrap_and_every_wrapped_row_selects_its_own_line() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    let long=format!("let total = {}end;","value + ".repeat(60));
    let patch=format!("diff --git a/w.rs b/w.rs\n--- a/w.rs\n+++ b/w.rs\n@@ -1,3 +1,3 @@ fn demo() {{\n-short\n+{long}\n next\n@@ -40 +40 @@\n+{}\n",(0..60).map(|i|format!("line {i}")).collect::<Vec<_>>().join("\n+"));
    open_view(left.hwnd,Some(patch.into()),true).unwrap();
    loaded(0);
    access(|m|{
        m.split=false;
        m.draw().unwrap();
        assert!(m.max_column()==0 && m.hbar().is_none(),"换行时没有横向滚动");
        let rows=m.lines[2].folds(m.visible_columns()).1.len();
        assert!(rows>1);
        assert_eq!((m.visual(2),m.visual(3)),(2,2+rows));
        let (scale,row,top)=(m.scale,m.fonts.metrics.diff_row(),m.code_y());
        let pos=|m:&Panel,visual:usize|LPARAM((((top+(visual as f32+0.5)*row)*scale) as isize)<<16|(m.code_x()+200.) as isize);
        for (visual,raw) in [(1,1),(2,2),(1+rows,2),(2+rows,3)] {
            m.event(WM_LBUTTONDOWN,WPARAM(0),pos(m,visual));
            m.event(WM_CAPTURECHANGED,WPARAM(0),LPARAM(0));
            assert_eq!(m.selection,Some((raw,raw)),"第 {visual} 个可视行");
        }
        m.selection=None;
        // 切换换行、并排时，最上面那行代码不动。
        m.top=m.visual(6);
        for tool in [view::Tool::Wrap,view::Tool::Wrap,view::Tool::Split,view::Tool::Unified] {
            let [x,y,w,h]=m.tools().find(|t|t.0==tool).unwrap().1;
            m.event(WM_LBUTTONDOWN,WPARAM(0),LPARAM((((y+h/2.)*scale) as isize)<<16|((x+w/2.)*scale) as isize));
            m.draw().unwrap();
            assert_eq!(m.top_line(),6,"{tool:?}");
        }
        // 上一处 / 下一处按改动块走。
        m.top=0;
        m.event(WM_KEYDOWN,WPARAM(0x76),LPARAM(0));
        assert_eq!(m.top_line(),4);
        assert!(m.hint.contains("2 / 2"));
    }).unwrap();
    dismiss();
}

#[test]
fn comments_go_into_the_open_cli_or_the_chat_draft() {
    let (_window,left)=docked();
    follow();
    access(|m|m.notes.push(note("这里要判空"))).unwrap();
    let mut read=left.inspect(crate::window::terminal::tests::idle_cli);
    access(|m|m.draft(true)).unwrap().unwrap();
    let typed=read();
    assert!(typed.starts_with("\x1b[200~") && typed.ends_with("\x1b[201~") && typed.contains("这里要判空"),"{typed}");
    left.inspect(|a|assert!(a.draft.text().is_empty() && a.cli_visible()));
    assert!(access(|m|m.notes.is_empty()).unwrap());
    // CLI 不认整段粘贴时切回聊天，写进草稿，不会一行行提交。
    access(|m|m.notes.push(note("第二处"))).unwrap();
    left.inspect(|a|a.chat.terminal=None);
    let mut read=left.inspect(crate::window::terminal::tests::plain_cli);
    access(|m|m.draft(true)).unwrap().unwrap();
    assert!(read().is_empty());
    left.inspect(|a|assert!(a.draft.text().contains("第二处") && !a.cli_visible()));
}
