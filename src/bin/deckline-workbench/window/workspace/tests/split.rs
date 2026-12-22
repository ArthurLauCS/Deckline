use super::*;
use screens::{Mode,mode,switch};

fn start() -> (TestWindow,[Pane;2]) {
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    screens::resize().unwrap();
    for pane in panes { pane.draw(); }
    (window,panes)
}

fn parent(h:HWND) -> HWND { unsafe { GetParent(h).unwrap() } }

#[test]
fn example_actions_only_fill_an_empty_draft_and_stay_in_their_pane() {
    let (_window,panes)=start();
    for pane in &panes {
        pane.inspect(|a|{
            let [x,y,_]=a.starter(680.,800.).unwrap();
            let (i,_)=a.example_at(680.,800.,x+20.,y+96.).unwrap();
            a.insert_example(i);
            let before=a.draft.text();
            assert!(before.contains("希望得到的结果"));
            a.insert_example(1);
            assert_eq!(a.draft.text(),before);
            assert!(!a.chat.busy);
            a.search.replace("新会话");
            assert!(a.starter(680.,800.).is_none());
        });
    }
}

fn pointer(hwnd:HWND,msg:u32,x:f32,y:f32) {
    let scale=unsafe { GetDpiForWindow(hwnd) } as f32/96.;
    let pos=LPARAM((((y*scale).round() as i32)<<16 | ((x*scale).round() as i32&65535)) as isize);
    unsafe { SendMessageW(hwnd,msg,None,Some(pos)); }
}

#[test]
fn question_index_drag_collapse_and_return_use_the_laid_out_controls() {
    let (_window,[left,_])=start();
    unsafe { SetWindowPos(left.hwnd,None,0,0,1500,820,SWP_NOACTIVATE|SWP_NOZORDER|SWP_NOMOVE).unwrap(); }
    left.inspect(|a|{ a.reader=Reader::new(History::demo(20)); a.draft.replace("保留输入"); });
    left.draw();
    let nav=left.inspect(|a|a.reader.nav);
    assert!(nav>0.);
    pointer(left.hwnd,WM_LBUTTONDOWN,nav,HEADER+96.);
    pointer(left.hwnd,WM_MOUSEMOVE,328.,HEADER+96.);
    pointer(left.hwnd,WM_LBUTTONUP,328.,HEADER+96.);
    left.draw();
    let width=left.inspect(|a|a.reader.nav);
    assert!((width-328.).abs()<2.);
    for expected in [0.,width] {
        let [x,y,w,h]=left.inspect(|a|a.reader.nav_toggle().unwrap());
        pointer(left.hwnd,WM_LBUTTONDOWN,x+w/2.,y+h/2.);
        pointer(left.hwnd,WM_LBUTTONUP,x+w/2.,y+h/2.);
        left.draw();
        left.inspect(|a|{ assert_eq!(a.reader.nav,expected); assert_eq!(a.draft.text(),"保留输入"); });
    }
    assert!(questions(1).is_none());
}

#[test]
fn short_link_hover_and_click_share_the_source_location() {
    use crate::window::links::{CLICKED,Action};
    let (_window,[left,_])=start();
    for (text,rel,line) in [("chrome.rs:107",r"chrome.rs","107:1"),("chrome/time.rs:43:9",r"chrome\time.rs","43:9")] {
        left.inspect(|a|{
            a.directory=PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let mut h=History::default();
            h.line(history::Kind::Text,text);
            a.reader=Reader::new(h);
        });
        left.draw();
        let y=left.inspect(|a|(81..300).find(|&y|a.reader.link_at(39.,y as f32).is_some()).unwrap() as f32+3.);
        pointer(left.hwnd,WM_MOUSEMOVE,39.,y);
        let expected=format!(r"{}\src\bin\deckline-workbench\window\workspace\{rel}:{line}",env!("CARGO_MANIFEST_DIR"));
        let start=Instant::now();
        while left.inspect(|a|a.link_tip.as_ref().map(|v|v.tip())).as_ref()!=Some(&expected) {
            assert!(start.elapsed().as_secs()<4,"悬停应显示 {expected}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        pointer(left.hwnd,WM_LBUTTONDOWN,39.,y);
        pointer(left.hwnd,WM_LBUTTONUP,39.,y);
        assert_eq!(CLICKED.take(),Some((format!("{rel}:{line}"),Action::Open,None)));
    }
}

#[test]
fn output_link_click_right_menu_and_drag_are_distinct() {
    use crate::window::links::{CLICKED,Action};
    let (_window,[left,_])=start();
    left.inspect(|a|{
        let mut h=History::default();
        h.line(history::Kind::Text,"[文档](https://example.org/api)");
        h.line(history::Kind::Text,"src/main.rs:27:3");
        a.reader=Reader::new(h);
    });
    left.draw();
    let locate=|web:bool|left.inspect(|a|{
        (81..300).find_map(|y|a.reader.link_at(39.,y as f32).filter(|v|v.address().starts_with("https")==web).map(|_|y as f32+3.)).unwrap()
    });
    let (web,file)=(locate(true),locate(false));
    pointer(left.hwnd,WM_LBUTTONDOWN,39.,web);
    pointer(left.hwnd,WM_LBUTTONUP,39.,web);
    assert_eq!(CLICKED.take(),Some(("https://example.org/api".into(),Action::Open,None)));
    pointer(left.hwnd,WM_LBUTTONDOWN,39.,file);
    pointer(left.hwnd,WM_MOUSEMOVE,104.,file);
    pointer(left.hwnd,WM_LBUTTONUP,104.,file);
    assert!(CLICKED.take().is_none());
    assert!(!left.inspect(|a|a.reader.selected()).is_empty());
    pointer(left.hwnd,WM_LBUTTONDOWN,39.,file);
    pointer(left.hwnd,WM_LBUTTONUP,39.,file);
    assert_eq!(CLICKED.take(),Some((r"src\main.rs:27:3".into(),Action::Open,None)));
    for (index,action,text) in [(1,Action::Reveal,None),(5,Action::Relative,Some(r"src\main.rs".to_string())),(6,Action::Name,Some("main.rs".to_string()))] {
        pointer(left.hwnd,WM_RBUTTONUP,39.,file);
        let menu=unsafe { GetFocus() };
        assert_ne!(menu,left.hwnd);
        pointer(menu,WM_LBUTTONDOWN,40.,50.+32.*index as f32);
        assert_eq!(CLICKED.take(),Some((r"src\main.rs:27:3".into(),action,text)));
    }
}

#[test]
fn local_html_menu_dispatches_browser_and_system_separately() {
    use crate::window::links::{CLICKED,Action};
    let (_window,[left,_])=start();
    for (file,expected) in [
        ("report.HTML", [Action::Browser,Action::System]),
        ("note.htm#L4", [Action::Browser,Action::System]),
    ] {
        left.inspect(|a|{
            let mut h=History::default();
            h.line(history::Kind::Text,file);
            a.reader=Reader::new(h);
        });
        left.draw();
        let y=left.inspect(|a|(81..180).find(|&y|a.reader.link_at(39.,y as f32).is_some()).unwrap() as f32+3.);
        for (n,action) in expected.into_iter().enumerate() {
            pointer(left.hwnd,WM_RBUTTONUP,39.,y);
            let menu=unsafe { GetFocus() };
            pointer(menu,WM_LBUTTONDOWN,40.,50.+32.*(n+2) as f32);
            assert_eq!(CLICKED.take().unwrap().1,action,"{file}");
        }
    }
}

#[test]
fn locked_windows_never_leave_a_gap_when_the_seam_reverses() {
    let (window,_)=start();
    switch(Mode::Overview).unwrap();
    if !screens::dock::locked() { return }
    let side=parent(sidebar::window().unwrap());
    let bounds=|hwnd|unsafe { let mut r=RECT::default(); GetWindowRect(hwnd,&mut r).unwrap(); r };
    let overlap=bounds(side).right-bounds(window.0).left;
    for (active,edge) in [(side,WMSZ_RIGHT),(window.0,WMSZ_LEFT)] {
        unsafe { SendMessageW(active,WM_ENTERSIZEMOVE,None,None); }
        let initial=bounds(active);
        for dx in [85,-67,42,-40,0] {
            let mut r=initial;
            if active==side { r.right+=dx; } else { r.left+=dx; }
            unsafe {
                SendMessageW(active,WM_SIZING,Some(WPARAM(edge as usize)),Some(LPARAM(&mut r as *mut RECT as isize)));
                assert!(bounds(side).right-bounds(window.0).left>=overlap);
                SetWindowPos(active,None,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOZORDER|SWP_NOACTIVATE).unwrap();
            }
            assert_eq!(bounds(side).right-bounds(window.0).left,overlap);
        }
        unsafe { SendMessageW(active,WM_EXITSIZEMOVE,None,None); }
    }
}

/// 按住中间的拖动条，`dx` 是相对按下位置移动了多少 DIP。拖动条自己会跟着走，所以按屏幕位置换算。
fn seam()->impl Fn(u32,f32) {
    let left=||{ let mut r=RECT::default(); unsafe { GetWindowRect(splitter::bar(),&mut r).unwrap(); } r.left };
    let start=left();
    move |msg,dx|{
        let scale=unsafe { GetDpiForWindow(splitter::bar()) } as f32/96.;
        pointer(splitter::bar(),msg,5.+dx-(left()-start) as f32/scale,250.);
    }
}

// 规则 6：单双栏取分栏器的真实布局。合在一个窗口里并排时，把分隔条拖到让一栏占 75% 以上也仍是双栏、不限宽；
// 左右对话分屏时每栏独占窗口，才按单栏限宽。
#[test]
fn dragging_the_seam_far_to_one_side_never_turns_a_pair_into_a_single_column() {
    let (window,[left,right])=start();
    let scale=unsafe { GetDpiForWindow(window.0) } as f32/96.;
    unsafe { SetWindowPos(window.0,None,-24000,0,(2400.*scale) as i32,(800.*scale) as i32,SWP_NOACTIVATE|SWP_NOZORDER|SWP_SHOWWINDOW).unwrap(); }
    for pane in [left,right] { pane.draw(); }
    let drag=seam();
    for (msg,dx) in [(WM_LBUTTONDOWN,0.),(WM_MOUSEMOVE,1500.),(WM_LBUTTONUP,1500.)] { drag(msg,dx); }
    let (mut own,mut other)=(RECT::default(),RECT::default());
    unsafe { GetClientRect(left.hwnd,&mut own).unwrap(); GetClientRect(right.hwnd,&mut other).unwrap(); }
    assert!(own.right*4>=(own.right+other.right)*3,"左栏已拖到占两栏 75% 以上：{}/{}",own.right,own.right+other.right);
    left.draw();
    assert!(!crate::window::workspace::single_column(left.hwnd) && !crate::window::workspace::single_column(right.hwnd),"并排双栏不限宽");
    switch(Mode::Chats).unwrap();
    for pane in [left,right] { pane.draw(); }
    assert!(crate::window::workspace::single_column(left.hwnd) && crate::window::workspace::single_column(right.hwnd),"左右对话分屏时每栏独占窗口");
    switch(Mode::Joined).unwrap();
}

#[test]
fn middle_drag_keeps_both_painted_surfaces_flush_before_returning() {
    let (window,[left,right])=start();
    let scale=unsafe { GetDpiForWindow(window.0) } as f32/96.;
    unsafe {
        SetWindowPos(window.0,None,-24000,0,(1540.*scale) as i32,(720.*scale) as i32,SWP_NOACTIVATE|SWP_NOZORDER|SWP_SHOWWINDOW).unwrap();
    }
    for pane in [left,right] { pane.draw(); }
    let drag=seam();
    drag(WM_LBUTTONDOWN,0.);
    assert!(splitter::active(splitter::Handle::Middle));
    for dx in [80.,-110.,42.,-12.] {
        drag(WM_MOUSEMOVE,dx);
        // 左栏、拖动条、右栏一直紧挨着，中间不露缝。
        let mut edge=None;
        for hwnd in [left.hwnd,splitter::bar(),right.hwnd] {
            let mut r=RECT::default();
            unsafe { GetWindowRect(hwnd,&mut r).unwrap(); }
            if let Some(x)=edge { assert_eq!(x,r.left); }
            edge=Some(r.right);
        }
        for pane in [left,right] {
            let mut r=RECT::default();
            unsafe { GetWindowRect(pane.hwnd,&mut r).unwrap(); }
            assert_eq!(pane.inspect(|a|a.size.0 as i32),r.right-r.left,"pending paint during drag");
        }
    }
    assert!(splitter::cancel());
    for pane in [left,right] { pane.inspect(|a|assert_eq!(a.buffer_width,a.size.0)); }
}

#[test]
fn independent_sizes_survive_switches_and_drag_cancellation() {
    let (window,[left,right])=start();
    let scale=unsafe { GetDpiForWindow(window.0) } as f32/96.;
    unsafe { SetWindowPos(window.0,None,0,0,(1450.*scale) as i32,(900.*scale) as i32,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    screens::resize().unwrap();
    for pane in [left,right] { pane.draw(); }
    left.inspect(|a|a.switch(false));
    left.inspect(|a|{
        a.draft.replace("选区不应丢失");
        a.draft.select(1,4);
        a.reader.jump(60);
    });
    left.draw();
    let height=left.inspect(|a|a.size.1 as f32/a.scale);
    let y=height-COMPOSER-FOOT;
    pointer(left.hwnd,WM_LBUTTONDOWN,170.,y);
    pointer(left.hwnd,WM_MOUSEMOVE,170.,y-100.);
    pointer(left.hwnd,WM_LBUTTONUP,170.,y-100.);
    let inputs=splitter::current_layout().inputs;
    assert!((inputs[0]-188.).abs()<1.1 && inputs[1]==COMPOSER);
    left.draw();
    assert_eq!(left.inspect(|a|a.reader.top_glyph().0),60);
    let drag=seam();
    drag(WM_LBUTTONDOWN,0.);
    drag(WM_MOUSEMOVE,90.);
    assert!(splitter::current_layout().ratio>0.54);
    assert!(splitter::cancel());
    assert_eq!(splitter::current_layout().ratio,0.5);
    for pane in [left,right] { pane.draw(); }
    drag(WM_LBUTTONDOWN,0.);
    drag(WM_MOUSEMOVE,-72.);
    drag(WM_LBUTTONUP,-72.);
    let single=splitter::current_layout();
    assert!(single.ratio<0.47);
    switch(Mode::Overview).unwrap();
    assert_eq!(splitter::current_layout(),Default::default());
    switch(Mode::Chats).unwrap();
    assert_eq!(splitter::current_layout(),Default::default());
    switch(Mode::Joined).unwrap();
    assert_eq!(splitter::current_layout(),single);
    left.draw();
    left.inspect(|a| {
        assert_eq!(a.draft.text(),"选区不应丢失");
        assert_eq!(a.draft.selection(),(1,4));
        assert_eq!(a.reader.top_glyph().0,60);
    });
    pointer(left.hwnd,WM_LBUTTONDBLCLK,170.,height-FOOT-inputs[0]);
    assert_eq!(splitter::current_layout().inputs[0],COMPOSER);
}

#[test]
fn corrupted_layout_values_cannot_hide_a_pane() {
    use splitter::Layout;
    assert!(Layout::decode("0|280|3|NaN|120|150").is_none());
    assert!(Layout::decode("2|280|3|0.6|-25|150").is_none());
    assert!(Layout::decode("3|280|3|0.6|100|150").is_none());
    let custom=Layout { width:342.,ratio:0.57,rows:12,inputs:[123.,192.] };
    assert_eq!(Layout::decode(custom.encode(2).trim().strip_prefix("layout|").unwrap()),Some((2,custom)));
}

#[test]
fn wide_view_fitting_all_does_not_lose_tail_or_manual_jump() {
    let (_window,[pane,_])=start();
    pane.inspect(|a| {
        let mut h=History::default();
        for _ in 0..100 { h.line(history::Kind::Text,"测试宽屏"); }
        a.reader=Reader::new(h);
        a.reader.tail();
    });
    let resize=|width,height| {
        unsafe { SetWindowPos(pane.hwnd,None,0,0,width,height,SWP_NOACTIVATE|SWP_NOZORDER|SWP_NOMOVE).unwrap(); }
        pane.draw();
    };
    resize(560,550);
    let last=pane.inspect(|a|a.reader.top_glyph());
    resize(1300,5200);
    resize(560,550);
    assert_eq!(pane.inspect(|a|a.reader.top_glyph()),last);
    pane.inspect(|a|a.reader.jump(62));
    pane.draw();
    resize(1300,5200);
    resize(560,550);
    assert_eq!(pane.inspect(|a|a.reader.top_glyph()),(62,0));
}

#[test]
fn dual_windows_share_one_taskbar_owner_and_minimize_together() {
    let (window,panes)=start();
    for mode in [Mode::Chats,Mode::Overview] {
        switch(mode).unwrap();
        let extra=if mode==Mode::Overview { parent(sidebar::window().unwrap()) }
            else { panes.iter().map(|p|parent(p.hwnd)).find(|&h|h!=window.0).unwrap() };
        unsafe {
            assert_eq!(GetWindow(extra,GW_OWNER).unwrap(),window.0);
            assert_eq!(GetWindowLongW(extra,GWL_EXSTYLE) as u32&WS_EX_APPWINDOW.0,0);
            SendMessageW(extra,WM_SYSCOMMAND,Some(WPARAM(SC_MINIMIZE as usize)),None);
            assert!(IsIconic(window.0).as_bool());
            assert!(!foreground(panes[0].hwnd) && !foreground(panes[1].hwnd));
            let _=ShowWindow(window.0,SW_SHOWNOACTIVATE);
            assert!(!IsIconic(window.0).as_bool() && !IsIconic(extra).as_bool());
        }
        switch(Mode::Joined).unwrap();
    }
}

#[test]
fn minimized_chat_is_not_read_by_switching_desks_on_its_peer() {
    let (window,panes)=start();
    switch(Mode::Chats).unwrap();
    let hidden=panes.iter().find(|p|parent(p.hwnd)!=window.0).unwrap();
    let extra=parent(hidden.hwnd);
    unsafe { let _=ShowWindow(extra,SW_SHOWMINNOACTIVE); }
    assert!(unsafe { IsIconic(extra).as_bool() });
    assert!(!foreground(hidden.hwnd));
    hidden.inspect(|a|a.chat.unread=true);
    let visible=panes.iter().find(|p|parent(p.hwnd)==window.0).unwrap();
    remember(visible.hwnd,visible.draft);
    let dir=current().unwrap().dir.clone();
    activate(&dir).unwrap();
    assert!(hidden.inspect(|a|a.chat.unread));
    unsafe { let _=ShowWindow(extra,SW_SHOWNOACTIVATE); }
    assert!(foreground(hidden.hwnd));
    assert!(!hidden.inspect(|a|a.chat.unread));
}

#[test]
fn wrapping_and_merging_keeps_the_text_under_the_top_line() {
    let (_window,[left,_])=start();
    let before=left.inspect(|a| {
        let mut h=History::default();
        h.line(history::Kind::Text,&"界面测试".repeat(310));
        for _ in 0..100 { h.line(history::Kind::Text,"后续消息"); }
        a.reader=Reader::new(h);
        a.draw(a.hwnd).unwrap();
        a.reader.scroll(226.);
        a.draw(a.hwnd).unwrap();
        a.reader.top_glyph()
    });
    assert!(before.1>100);
    for layout in [Mode::Chats,Mode::Overview,Mode::Chats,Mode::Joined] {
        switch(layout).unwrap();
        left.draw();
        let glyph=left.inspect(|a|a.reader.top_glyph());
        assert_eq!(glyph.0,before.0);
        assert!(glyph.1>0,"{layout:?} {before:?} -> {glyph:?}");
        if layout==Mode::Joined { assert_eq!(glyph,before); }
    }
}

#[test]
fn detach_close_and_reopen_keep_native_edits_pending_questions_and_hidden_desks() {
    let (window,panes)=start();
    let frame=window.0;
    let root=current().unwrap().dir.clone();
    let bar=sidebar::window().unwrap();
    for (i,pane) in panes.iter().enumerate() {
        pane.inspect(|a| {
            a.draft.replace(&format!("保留草稿 {i}"));
            a.draft.select(1,3);
            a.search.replace("新会话");
            a.reader.find("新会话".into(),false);
            while a.reader.searching() { a.reader.search_slice(); }
        });
    }
    let request=panes[1].inspect(|a| {
        let (q,h)=crate::codex::sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","questions":[{"id":"q","header":"确认","question":"保留哪些内容？","isOther":true}]}"#);
        a.chat.tasks.push(q,h);
        a.chat.busy=true;
        a.click_bar(60.,500.);
        a.answer.replace("保留未提交的答案");
        a.chat.tasks.current_key().unwrap()
    });
    switch(Mode::Overview).unwrap();
    let extra=parent(bar);
    assert_ne!(extra,frame);
    for pane in panes { assert_eq!(parent(pane.hwnd),frame); pane.draw(); }
    switch(Mode::Chats).unwrap();
    assert_ne!(parent(panes[0].hwnd),parent(panes[1].hwnd));
    assert_eq!(parent(bar),parent(panes[0].hwnd));
    activate(&root.join("src")).unwrap();
    let more=current().unwrap().panes;
    for (index,pane) in more.iter().enumerate() {
        assert_eq!(parent(pane.hwnd),parent(panes[index].hwnd));
        pane.draw();
        pane.inspect(|a|a.draft.replace("第二个工作树"));
    }
    unsafe { SendMessageW(extra,WM_CLOSE,None,None); }
    assert_eq!(mode(),Mode::Joined);
    assert!(!unsafe { IsWindow(Some(extra)).as_bool() });
    assert_eq!(parent(bar),frame);
    for pane in panes.into_iter().chain(more) { assert_eq!(parent(pane.hwnd),frame); }
    activate(&root).unwrap();
    for (i,pane) in panes.iter().enumerate() {
        pane.draw();
        pane.inspect(|a| {
            assert_eq!(a.draft.text(),format!("保留草稿 {i}"));
            assert_eq!(a.draft.selection(),(1,3));
            assert_eq!(a.reader.selected(),"新会话");
            if i==1 {
                assert_eq!(a.chat.tasks.current_key(),Some(request));
                assert_eq!(a.answer.text(),"保留未提交的答案");
            }
        });
    }
    switch(Mode::Overview).unwrap();
    unsafe { SendMessageW(parent(bar),WM_CLOSE,None,None); }
    assert_eq!(mode(),Mode::Joined);
    activate(&root.join("src")).unwrap();
    assert_eq!(more[1].inspect(|a|a.draft.text()),"第二个工作树");
}

#[test]
#[ignore="真实 Codex 双栏同时生成时切换两种分屏布局，再关闭副窗口"]
fn live_split() {
    if std::env::var("DECKLINE_LIVE_CODEX").as_deref()!=Ok("1") { return }
    let (window,panes)=start();
    let tags=["DL8907","DL1302"];
    for (i,pane) in panes.iter().enumerate() {
        pane.inspect(|a| {
            a.fresh(true);
            a.draft.replace(&format!("只做输出测试，不使用任何工具。第一行单独写 {}，接下来逐行列出从 1 到 48 的整数。",tags[i]));
            a.submit(a.hwnd);
            assert!(a.chat.busy,"{}",a.info);
            a.draft.replace(&format!("输入框 {i}"));
        });
    }
    let start=Instant::now();
    let mut original=None;
    let mut steps=0;
    let mut samples:[Vec<u128>;3]=std::array::from_fn(|_|Vec::new());
    while panes.iter().any(|p|p.inspect(|a|a.chat.polling())) {
        assert!(start.elapsed()<Duration::from_secs(150));
        for p in panes { unsafe { SendMessageW(p.hwnd,WM_TIMER,Some(WPARAM(chat::POLL)),None); } }
        if panes.iter().all(|p|p.inspect(|a|a.chat.generating())) {
            let identities=panes.map(|p|p.inspect(|a|(a.chat.client.as_ref().unwrap().pid(),a.chat.id.clone())));
            assert_eq!(identities[0].0,identities[1].0);
            assert_ne!(identities[0].1,identities[1].1);
            assert_eq!(&identities,original.get_or_insert_with(||identities.clone()));
            if steps==0 || steps<3 && samples[steps-1].len()>=24 {
                match steps {
                    0=>switch(Mode::Overview).unwrap(),
                    1=>switch(Mode::Chats).unwrap(),
                    _=>{
                        let extra=panes.iter().map(|p|parent(p.hwnd)).find(|h|*h!=window.0).unwrap();
                        unsafe { SendMessageW(extra,WM_CLOSE,None,None); }
                    }
                }
                steps+=1;
            }
            let t=Instant::now();
            let i=samples[steps-1].len()%2;
            panes[i].inspect(|a|a.draft.insert("测"));
            for p in panes { p.draw(); }
            panes[i].inspect(|a|a.gfx.finish().unwrap());
            samples[steps-1].push(t.elapsed().as_micros());
            unsafe { SendMessageW(panes[i].draft,WM_CHAR,Some(WPARAM(8)),None); }
        }
        thread::sleep(Duration::from_millis(16));
    }
    assert_eq!(steps,3);
    assert_eq!(mode(),Mode::Joined);
    for (i,pane) in panes.iter().enumerate() {
        assert_eq!(parent(pane.hwnd),window.0);
        pane.inspect(|a| {
            let rows=&a.reader.history.rows;
            let last=rows.iter().rposition(|r|r.kind==history::Kind::Answer).unwrap();
            let answer=copy_rows(&rows[last+1..]);
            assert!(answer.contains(tags[i]) && !answer.contains(tags[1-i]),"{}",a.chat.status);
            assert_eq!(a.draft.text(),format!("输入框 {i}"));
        });
    }
    for (label,times) in ["overview","split","joined"].into_iter().zip(samples) {
        crate::window::tests::report(label,times);
    }
}
