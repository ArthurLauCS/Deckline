use super::*;
mod split;
mod agents;
use std::{thread,time::Duration};

#[test]
fn switch_worktrees_preserves_both_readers_drafts_and_background_events() {
    let (frame,first)=build().unwrap();
    let _window=TestWindow(frame);
    let path=current().unwrap().dir.clone();
    for (i,pane) in first.iter().enumerate() {
        pane.draw();
        pane.inspect(|a|a.switch(false));
        pane.draw();
        pane.inspect(|a| {
            a.search.replace("99");
            a.reader.find("99".into(),false);
            while a.reader.searching() { a.reader.search_slice(); }
            a.draft.replace(&format!("原目录草稿{i}"));
            a.draft.select(1,3);
        });
        pane.draw();
    }
    activate(&path.join("src")).unwrap();
    let second=current().unwrap().panes;
    for pane in second {
        pane.draw();
        pane.inspect(|a| {
            assert!(a.draft.text().is_empty() && a.search.text().is_empty());
            assert_eq!(a.directory,path.join("src"));
            assert!(copy_rows(&a.reader.history.rows).contains(&a.directory.display().to_string()));
            a.draft.replace("第二个目录");
        });
    }
    let (req,h)=crate::codex::sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"cargo test","cwd":"C:/example","reason":"测试"}"#);
    first[1].inspect(|a| {
        a.chat.tasks.push(req,h);
        a.chat.busy=true;
        assert_eq!(activity(a),[1,0,0]);
    });
    second[1].inspect(|a|assert_eq!(activity(a),[0,0,0]));
    activate(&path).unwrap();
    for (i,pane) in current().unwrap().panes.iter().enumerate() {
        pane.draw();
        assert_eq!(pane.hwnd,first[i].hwnd);
        pane.inspect(|a| {
            assert_eq!(a.draft.text(),format!("原目录草稿{i}"));
            assert_eq!(a.draft.selection(),(1,3));
            assert_eq!(a.reader.selected(),"99");
            assert_eq!(a.search.text(),"99");
        });
    }
    activate(&path.join("src")).unwrap();
    second[0].inspect(|a|assert_eq!(a.draft.text(),"第二个目录"));
    assert_eq!(DESKS.with_borrow(|ds|ds.len()),2);
}

#[test]
#[ignore = "两条临时只读会话交替切换实际工作树，核对工具输出中的工作目录"]
fn live_worktrees() {
    if std::env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
    let (frame,first)=build().unwrap();
    let _window=TestWindow(frame);
    let path=current().unwrap().dir.clone();
    let second=path.parent().unwrap().to_owned();
    let send=|pane:Pane| {
        pane.draw();
        pane.inspect(|a| {
            a.fresh(true);
            a.draft.replace("只读验证。请只执行一次 PowerShell 命令 (Get-Location).Path，不要切换目录或指定其他目录。最后只回复该命令的输出。");
            a.submit(a.hwnd);
            assert!(a.chat.busy);
            a.draft.replace("保留的草稿");
        });
    };
    send(first[0]);
    activate(&second).unwrap();
    let other=current().unwrap().panes[1];
    send(other);
    let start=Instant::now();
    let mut both=false;
    while [first[0],other].iter().any(|p|p.inspect(|a|a.chat.polling())) {
        assert!(start.elapsed()<Duration::from_secs(150));
        for p in [first[0],other] {
            unsafe { SendMessageW(p.hwnd,WM_TIMER,Some(WPARAM(chat::POLL)),None); }
        }
        if [first[0],other].iter().all(|p|p.inspect(|a|a.chat.generating())) {
            let pid=first[0].inspect(|a|a.chat.client.as_ref().unwrap().pid());
            assert_ne!(pid,0);
            assert_eq!(pid,other.inspect(|a|a.chat.client.as_ref().unwrap().pid()));
            both=true;
        }
        thread::sleep(Duration::from_millis(15));
    }
    for (pane,dir) in [(first[0],&path),(other,&second)] {
        pane.inspect(|a| {
            let h=&a.reader.history;
            eprintln!("{} {} outputs={} unread={}",dir.display(),a.chat.status,h.outputs.len(),a.chat.unread);
            assert!(h.outputs.values().any(|o|o.load().unwrap().iter().any(|r|key(Path::new(r.text.trim()))==key(dir))),"{}",copy_rows(&h.rows));
            assert_eq!(a.draft.text(),"保留的草稿");
            assert_eq!(a.chat.unread,pane.hwnd==first[0].hwnd);
        });
    }
    assert!(both);
    activate(&path).unwrap();
    first[0].inspect(|a|assert!(!a.chat.unread));
}

pub(super) struct TestWindow(pub(super) HWND);

#[test]
#[ignore="单独测多工作区首次打开、切回及后台保留的私有工作集"]
fn switch_cost() {
    let (frame,panes)=build().unwrap();
    let _window=TestWindow(frame);
    let root=current().unwrap().dir.clone();
    let paths=["src","src/bin","src/view","scripts","assets","installer","src/bin/deckline-workbench","src/bin/deckline-workbench/window"];
    for p in panes { p.draw(); }
    let before=resources::Processes::app().bytes;
    for round in 0..2 {
        let mut samples=Vec::new();
        for dir in paths {
            let t=Instant::now();
            activate(&root.join(dir)).unwrap();
            for p in current().unwrap().panes { p.draw(); }
            current().unwrap().panes[0].inspect(|a|a.gfx.finish().unwrap());
            samples.push(t.elapsed().as_micros());
        }
        eprintln!("round={round} micros={samples:?} memory_delta_KiB={}",(resources::Processes::app().bytes as i64-before as i64)/1024);
        activate(&root).unwrap();
    }
}
impl Drop for TestWindow {
    fn drop(&mut self) {
        unsafe { let _=DestroyWindow(self.0); }
        shutdown();
    }
}

impl Pane {
    pub(super) fn inspect<T>(&self,f:impl FnOnce(&mut App)->T) -> T { with_app(self.hwnd,f).unwrap() }
    pub(super) fn draw(&self) { self.inspect(|a|a.draw(a.hwnd).unwrap()); }
    pub(super) fn click(&self,x:i32,y:i32) {
        let scale=unsafe { GetDpiForWindow(self.hwnd) } as f32/96.;
        let pos=LPARAM((((y as f32*scale) as i32)<<16 | (x as f32*scale) as i32) as isize);
        unsafe {
            for msg in [WM_LBUTTONDOWN,WM_LBUTTONUP] { SendMessageW(self.hwnd,msg,None,Some(pos)); }
        }
    }
}

#[test]
fn only_three_right_controls_and_both_manual_relay_routes_work() {
    let (frame,[pane,_])=build().unwrap();
    let _window=TestWindow(frame);
    pane.draw();
    pane.inspect(|a|{
        use tabs::Hit::*;
        for w in [300.,380.,446.,620.,960.] {
            let l=a.header_layout(w);
            let [permission,_,width,_]=l.area(Permission);
            assert!(permission+width<=l.tools-14.);
            for dx in (permission+width-l.tools) as i32..100 {
                let expected=match dx { 0..=27=>Some(Changes),32..=59=>Some(Search),64..=91=>Some(More),_=>None };
                assert_eq!(a.header_hit(w,l.tools+dx as f32,54.),expected);
            }
            a.sessions.search_open=true;
            assert_eq!(a.header_hit(w,l.tools-28.,54.),Some(Clear));
            a.sessions.search_open=false;
        }
    });
    let x=pane.inspect(|a|a.header_layout(a.size.0 as f32/a.scale).tools as i32+78);
    for slash in [false,true] {
        if slash {
            pane.inspect(|a|{
                a.draft.replace("/relay");
                assert!(a.command_changed());
                a.command_key(13);
                assert_eq!(a.draft.text(),"");
            });
        } else {
            pane.inspect(|a|a.draft.replace("保留任务"));
            pane.click(x,54);
            pane.click(x-70,HEADER as i32+25);
            pane.inspect(|a|assert_eq!(a.draft.text(),"保留任务"));
        }
        unsafe {
            let mut msg=MSG::default();
            assert!(PeekMessageW(&mut msg,Some(pane.hwnd),RELAY_MENU,RELAY_MENU,PM_REMOVE).as_bool());
            assert_eq!(msg.lParam.0,0);
            DispatchMessageW(&msg);
            assert!(FindWindowExW(Some(frame),None,w!("DecklineProjectMenu"),windows::core::PCWSTR::null()).is_ok());
        }
        sidebar::menu::dismiss();
    }
}

#[test]
fn caption_does_not_close_on_drag_from_maximize_and_more_toggles() {
    let (frame,[pane,_])=build().unwrap();
    let _window=TestWindow(frame);
    pane.draw();
    for state in [true,false] {
        let x=pane.inspect(|a|a.header_layout(a.size.0 as f32/a.scale).tools as i32+78);
        pane.click(x,54);
        pane.inspect(|a|assert_eq!(a.commands_visible(),state));
    }
    unsafe {
        let bar=FindWindowExW(Some(frame),None,w!("DecklineTitle"),windows::core::PCWSTR::null()).unwrap();
        let mut r=RECT::default();
        GetClientRect(bar,&mut r).unwrap();
        let scale=GetDpiForWindow(bar) as f32/96.;
        let point=|n:f32|LPARAM(((16<<16)|(r.right-(n*scale) as i32)) as isize);
        SendMessageW(bar,WM_LBUTTONDOWN,None,Some(point(65.)));
        SendMessageW(bar,WM_LBUTTONUP,None,Some(point(22.)));
        let mut msg=MSG::default();
        assert!(!PeekMessageW(&mut msg,Some(frame),WM_SYSCOMMAND,WM_SYSCOMMAND,PM_REMOVE).as_bool());
    }
}

#[test]
fn word_shortcuts_reverse_selection_without_replacing_native_text() {
    let (frame,[left,_])=build().unwrap();
    let _window=TestWindow(frame);
    unsafe { let _=ShowWindow(frame,SW_SHOWNOACTIVATE); }
    left.draw();
    left.inspect(|a|{
        a.draft.replace("中文Test42，路径");
        a.draft.focus(false);
        a.draft.insert("。");
    });
    let key=|vk,shift| {
        let mut msg=MSG { hwnd:left.draft,message:WM_KEYDOWN,wParam:WPARAM(vk),..Default::default() };
        assert!(left.key(&mut msg,true,shift));
        left.inspect(|a|a.draft.selection())
    };
    assert_eq!(key(37,false),(11,11));
    assert_eq!(key(37,true),(9,11));
    assert_eq!(key(37,true),(8,11));
    assert_eq!(key(39,true),(9,11));
    assert_eq!(key(39,true),(11,11));
    assert_eq!(key(39,true),(11,12));
    assert_eq!(key(0x41,false),(0,12));
    unsafe { SendMessageW(left.draft,WM_UNDO,None,None); }
    left.inspect(|a|assert_eq!(a.draft.text(),"中文Test42，路径"));
}

#[test]
fn enter_shift_enter_and_held_enter_target_only_the_focused_draft() {
    let (frame,[pane,other])=build().unwrap();
    let _window=TestWindow(frame);
    let (client,_events,next)=crate::codex::Client::local_queue();
    pane.inspect(|a|{ a.chat.client=Some(client); a.draft.replace("发送一次"); });
    let mut key=MSG { hwnd:pane.draft,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
    assert!(!other.key(&mut key,false,false));
    assert!(!pane.key(&mut key,false,true));
    assert!(next().is_none());
    assert!(pane.key(&mut key,false,false));
    assert_eq!(next().as_deref(),Some("发送一次"));
    pane.inspect(|a|a.draft.replace("不应误入队列"));
    key.lParam=LPARAM(1<<30);
    assert!(pane.key(&mut key,false,false));
    pane.inspect(|a|assert!(!a.chat.queued() && a.draft.text()=="不应误入队列"));
}

#[test]
fn commands_survive_resizing_and_never_send_the_slash_as_a_prompt() {
    let (frame,[pane,_])=build().unwrap();
    let _window=TestWindow(frame);
    pane.draw();
    pane.inspect(|a|{
        a.draft.replace("/");
        assert!(a.command_changed());
        a.size.1=(395.*a.scale) as u32;
        for _ in 0..30 { a.command_key(40); }
        a.size.1=(892.*a.scale) as u32;
        let w=a.size.0 as f32/a.scale;
        let y=892.-FOOT-a.composer(892.)-32.;
        assert!(a.command_mouse(w,892.,45.,y,true));
        assert!(!a.chat.busy);
        a.draft.replace("/steer");
        assert!(a.command_changed());
        a.command_key(27);
        assert_eq!(a.draft.text(),"/steer");
        a.draft.replace("/my-custom");
        assert!(a.command_changed());
        a.command_key(13);
        assert_eq!(a.draft.text(),"/my-custom");
    });
}

#[test]
fn submit_shortcut_queues_once_and_preserves_preview_drafts_while_running() {
    let (frame,[pane,_])=build().unwrap();
    let _window=TestWindow(frame);
    pane.inspect(|a|{
        a.chat.busy=true;
        a.draft.replace("下一步");
        a.event(a.hwnd,SUBMIT,WPARAM(0),LPARAM(0));
        assert!(a.chat.queued() && a.chat.busy && !a.chat.stopping);
        assert!(a.draft.text().is_empty());
        a.draft.replace("后一条");
        a.event(a.hwnd,SUBMIT,WPARAM(0),LPARAM(0));
        assert!(a.chat.queued() && a.info.contains("保留"));
        assert_eq!(a.draft.text(),"后一条");
        a.toggle_queue();
        a.chat.busy=false;
        a.switch(false);
        a.draft.replace("预览下一步");
        a.replay=Some(Vec::new().into_iter());
        a.event(a.hwnd,SUBMIT,WPARAM(0),LPARAM(0));
        assert!(a.replay.is_some());
        assert_eq!(a.draft.text(),"预览下一步");
    });
}

#[test]
fn panes_keep_focus_search_and_drafts_when_resized_or_switched() {
    let (frame,[left,right])=build().unwrap();
    let _window=TestWindow(frame);
    for (pane,draft) in [(left,"左栏草稿"),(right,"右栏草稿")] {
        pane.draw();
        pane.inspect(|a| {
            assert!(a.chat.active && a.chat.client.is_none());
            a.draft.replace(draft);
        });
        pane.inspect(|a|a.switch(false));
        pane.draw();
        pane.inspect(|a|assert!(!a.chat.active && a.draft.text().is_empty()));
    }
    for (pane,query) in [(left,"99"),(right,"37")] {
        pane.inspect(|a|a.search.replace(query));
        let mut msg=MSG { hwnd:pane.search,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
        assert!(!pane.key(&mut msg,false,false));
        assert_eq!(msg.hwnd,pane.hwnd);
        unsafe { DispatchMessageW(&msg); }
    }
    while left.search_idle() | right.search_idle() {}
    for w in [945,1296,1851,1000] {
        unsafe { SetWindowPos(frame,None,0,0,w,640,SWP_NOACTIVATE|SWP_NOZORDER|SWP_NOMOVE).unwrap(); }
        for (pane,query) in [(left,"99"),(right,"37")] {
            pane.draw();
            pane.inspect(|a|assert_eq!(a.reader.selected(),query));
        }
        let (l,r)=(left.inspect(|a|a.size.0),right.inspect(|a|a.size.0));
        assert!(l>400 && (l..=l+1).contains(&r));
    }
    left.click(75,20);
    left.inspect(|a|assert_eq!(a.draft.text(),"左栏草稿"));
    right.inspect(|a|assert_eq!(a.reader.selected(),"37"));
    right.click(75,20);
    right.inspect(|a|assert_eq!(a.draft.text(),"右栏草稿"));
    unsafe { SetFocus(Some(right.draft)).unwrap_or_default(); }
    left.inspect(|a|a.change_thread("restored".into(),String::new(),History::welcome(false),false));
    assert_eq!(unsafe { GetFocus() },right.draft);
}

#[test]
fn pointer_scroll_stays_in_hovered_pane_and_late_updates_keep_focus() {
    let (frame,[left,right])=build().unwrap();
    let _window=TestWindow(frame);
    for pane in [left,right] {
        pane.draw();
        pane.inspect(|a|a.switch(false));
        pane.draw();
    }
    unsafe {
        let _=SetFocus(Some(left.draft));
        let pos=|target| {
            let mut r=RECT::default();
            GetWindowRect(target,&mut r).unwrap();
            LPARAM((((r.top+r.bottom)/2)<<16 | ((r.left+r.right)/2 & 0xffff)) as isize)
        };
        assert_eq!(wheel(&[left,right],pos(left.draft)),Some(left.draft));
        assert_eq!(wheel(&[left,right],pos(right.draft)),Some(right.draft));
        let at=pos(right.hwnd);
        let target=wheel(&[left,right],at).unwrap();
        assert_eq!(target,right.hwnd);
        let before=left.inspect(|a|a.reader.reading_question());
        for _ in 0..10 { SendMessageW(target,WM_MOUSEWHEEL,Some(WPARAM(((-120i32)<<16) as usize)),Some(at)); }
        right.draw();
        assert_ne!(right.inspect(|a|a.reader.reading_question()),before);
        assert_eq!(left.inspect(|a|a.reader.reading_question()),before);
        assert_eq!(GetFocus(),left.draft);
    }
}

#[test]
fn parallel_decisions_and_session_lists_are_separate() {
    let (frame,[left,right])=build().unwrap();
    let _window=TestWindow(frame);
    for (pane,name) in [(left,"左"),(right,"右")] {
        pane.draw();
        pane.inspect(|a| {
            a.draft.replace(name);
            a.chat.id=name.into();
            let (req,h)=crate::codex::sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","questions":[{"id":"q","header":"请确认","question":"要改什么？","isOther":true}]}"#);
            a.chat.tasks.push(req,h);
            let (cmd,preview)=crate::codex::sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"cargo test","cwd":"C:/example","reason":"运行测试"}"#);
            a.chat.tasks.push(cmd,preview);
            a.chat.busy=true;
            a.click_bar(50.,460.);
        });
        pane.draw();
        pane.inspect(|a|a.answer.replace(&format!("{name}回答")));
    }
    left.inspect(|a| {
        a.click_bar(355.,464.);
        assert!(!a.chat.tasks.answering());
        assert_eq!(other_pane(a.hwnd,|peer|peer.has_thread("右")),Some(true));
        assert!(a.create_slot());
        assert!(!a.chat.tasks.answering());
        assert_eq!(a.badge(),"待处理 1");
    });
    right.inspect(|a| {
        assert_eq!(a.answer.text(),"右回答");
        assert_eq!(a.draft.text(),"右");
        assert!(a.chat.tasks.answering());
        assert_eq!(other_pane(a.hwnd,|peer|peer.has_thread("左")),Some(true));
    });
    left.inspect(|a| {
        a.select_slot(0);
        a.click_bar(50.,460.);
        assert_eq!(a.answer.text(),"左回答");
        a.click_bar(285.,464.);
        assert!(a.chat.tasks.answering() && a.answer.text().is_empty());
        assert_eq!(a.draft.text(),"左");
    });
}

#[test]
#[ignore = "两条真实临时只读会话，共用一个服务，测量两栏同时更新时的绘制和输入"]
fn live_dual_panes() {
    if std::env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
    let (frame,panes)=build().unwrap();
    let _window=TestWindow(frame);
    let codes=["BLUE4521","LIME8729"];
    for (i,pane) in panes.iter().enumerate() {
        pane.draw();
        pane.inspect(|a| {
            a.fresh(true);
            a.draft.replace(&format!("禁止使用工具。第一行只写代号 {}，接着逐行输出从 1 到 60 的整数，每行一个。",codes[i]));
        });
        let mut msg=MSG { hwnd:pane.draft,message:WM_KEYDOWN,wParam:WPARAM(13),..Default::default() };
        assert!(pane.key(&mut msg,true,false));
        pane.inspect(|a| {
            assert!(a.chat.busy,"{}",a.info);
            a.draft.replace(&format!("草稿{i}"));
        });
    }
    let start=Instant::now();
    let mut samples=Vec::new();
    let mut shared_pid=0;
    loop {
        assert!(start.elapsed()<Duration::from_secs(120));
        for pane in panes { unsafe { SendMessageW(pane.hwnd,WM_TIMER,Some(WPARAM(chat::POLL)),None); } }
        if !panes.iter().any(|p|p.inspect(|a|a.chat.polling())) { break }
        if panes.iter().all(|p|p.inspect(|a|a.chat.generating())) {
            shared_pid=panes[0].inspect(|a|a.chat.client.as_ref().unwrap().pid());
            assert_ne!(shared_pid,0);
            assert_eq!(panes[1].inspect(|a|a.chat.client.as_ref().unwrap().pid()),shared_pid);
            let i=samples.len()%2;
            let t=Instant::now();
            panes[i].inspect(|a|a.draft.insert("测"));
            panes[1-i].inspect(|a|a.reader.scroll(if samples.len()%4<2 { -78. } else { 78. }));
            for pane in panes { pane.draw(); }
            panes[i].inspect(|a|a.gfx.finish().unwrap());
            samples.push(t.elapsed().as_micros());
            panes[i].inspect(|a|assert_eq!(a.draft.text(),format!("草稿{i}测")));
            unsafe { SendMessageW(panes[i].draft,WM_CHAR,Some(WPARAM(8)),None); }
        }
        thread::sleep(Duration::from_millis(16));
    }
    for (i,pane) in panes.iter().enumerate() {
        pane.inspect(|a| {
            let rows=&a.reader.history.rows;
            let last=rows.iter().rposition(|r|r.kind==history::Kind::Answer).unwrap();
            let output=copy_rows(&rows[last+1..]);
            assert!(output.contains(codes[i]) && !output.contains(codes[1-i]),"第 {} 栏 {}",i+1,a.chat.status);
            assert_eq!(a.draft.text(),format!("草稿{i}"));
            assert!(!a.chat.id.is_empty());
            assert_eq!(other_pane(a.hwnd,|peer|peer.has_thread(&a.chat.id)),Some(false));
        });
    }
    assert_ne!(shared_pid,0);
    super::super::tests::report("dual",samples);
}
