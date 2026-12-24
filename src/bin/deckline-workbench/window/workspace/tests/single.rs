//! 一个窗口、一栏会话：默认布局。另一栏照常在后台，换过去、换回来都不丢东西。
use super::*;
use screens::{Mode,mode};

fn start()->(TestWindow,[Pane;2]) {
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    for p in panes { p.inspect(|a|a.chat.flow=None); }
    unsafe { SetWindowPos(frame,None,0,0,1500,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    screens::resize().unwrap();
    screens::set_single(true);
    columns::follow();
    (window,panes)
}

fn on(pane:Pane)->bool { unsafe { GetWindowLongW(pane.hwnd,GWL_STYLE) as u32 & WS_VISIBLE.0!=0 } }

/// 这一栏在主窗口里的左右边界。
fn span(pane:Pane)->(i32,i32) {
    let mut r=RECT::default();
    let mut at=POINT::default();
    unsafe { GetWindowRect(pane.hwnd,&mut r).unwrap(); let _=ClientToScreen(screens::frame(),&mut at); }
    (r.left-at.x,r.right-at.x)
}

fn inner(frame:HWND)->i32 { let mut r=RECT::default(); unsafe { GetClientRect(frame,&mut r).unwrap(); } r.right }

#[test]
fn one_column_fills_the_window_and_the_other_keeps_its_work() {
    let (window,[left,right])=start();
    assert!(on(left) && !on(right));
    assert_eq!(span(left).1,inner(window.0));
    assert!(foreground(left.hwnd) && !foreground(right.hwnd) && screens::covered(right.hwnd));
    left.inspect(|a|a.draft.replace("左边没发的话"));
    right.inspect(|a|a.draft.replace("右边没发的话"));
    left.draw();
    // 左栏标签后面出现「另有 1 条」，点它换过去。
    let (x,y)=left.inspect(|a|{
        let w=a.size.0 as f32/a.scale;
        let l=a.header_layout(w);
        assert_eq!(a.sessions.peer.map(|p|p.0),Some(1));
        let [x,y,w0,h]=l.area(tabs::Hit::Peer);
        assert_eq!(a.header_hit(w,x+w0/2.,y+h/2.),Some(tabs::Hit::Peer));
        assert!(x+w0<l.area(tabs::Hit::View)[0]);
        ((x+w0/2.) as i32,(y+h/2.) as i32)
    });
    left.click(x,y);
    assert!(on(right) && !on(left) && panes::side()==1);
    assert_eq!(span(right).1,inner(window.0));
    right.inspect(|a|assert_eq!(a.draft.text(),"右边没发的话"));
    panes::locate(0);
    assert!(on(left) && !on(right));
    left.inspect(|a|assert_eq!(a.draft.text(),"左边没发的话"));
    // 只有一栏时会话名前不提左右，选回两栏才标。
    assert!(screens::seat(1," ").is_empty());
    // 选回两栏，两边都在，选择记住了。
    screens::set_single(false);
    assert_eq!(screens::seat(1," "),"右栏 ");
    // 中间隔着 10 宽的拖动条。
    let bar=10*unsafe { GetDpiForWindow(window.0) } as i32/96;
    assert!(on(left) && on(right) && span(left).1+bar==span(right).0);
    assert_eq!(sidebar::columns(),Some(false));
    screens::set_single(true);
    assert_eq!((sidebar::columns(),on(left),on(right)),(Some(true),true,false));
}

#[test]
fn visiting_a_chat_of_the_hidden_column_shows_it() {
    let (_window,[left,right])=start();
    let (key,turn)=right.inspect(|a|{ a.draft.replace("右边"); (a.chat.key,a.chat.turn) });
    sidebar::visit_step(right.hwnd,key,turn).unwrap();
    assert!(on(right) && !on(left));
    let key=left.inspect(|a|a.chat.key);
    sidebar::visit_step(left.hwnd,key,0).unwrap();
    assert!(on(left) && !on(right));
    // 滚轮只给看得见的那一栏。
    let (a,b)=span(left);
    let mut at=POINT { x:(a+b)/2,y:400 };
    unsafe { let _=ClientToScreen(screens::frame(),&mut at); }
    let target=wheel(&[left,right],LPARAM(((at.y as isize)<<16)|at.x as u16 as isize));
    assert!(target.is_none_or(|h|h!=right.hwnd && h!=right.draft));
}

#[test]
fn each_worktree_reopens_the_column_that_was_used() {
    let (_window,[_,right])=start();
    let home=current().unwrap().dir.clone();
    panes::locate(1);
    activate(&home.join("src")).unwrap();
    assert_eq!(panes::side(),0,"新工作树从左栏开始");
    activate(&home).unwrap();
    assert!(panes::side()==1 && on(right));
}

#[test]
fn layouts_switch_between_all_four_choices() {
    let (window,[left,right])=start();
    assert_eq!(screens::layout_name(),"一栏会话");
    let narrow=screens::minimum(window.0).x;
    screens::set_single(false);
    assert_eq!(screens::layout_name(),"两栏会话并排");
    assert!(screens::minimum(window.0).x>narrow);
    screens::switch(Mode::Chats).unwrap();
    assert!(mode()==Mode::Chats && !screens::single() && on(left) && on(right));
    screens::set_single(true);
    screens::switch(Mode::Joined).unwrap();
    assert!(screens::single() && on(left)!=on(right));
    screens::switch(Mode::Overview).unwrap();
    assert!(screens::single() && on(left)!=on(right));
    screens::switch(Mode::Joined).unwrap();
}
