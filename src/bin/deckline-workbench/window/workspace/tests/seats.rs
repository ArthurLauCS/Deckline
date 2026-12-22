//! 分栏：单人会话拖标签分栏，团队会话自动分两栏，主对话在左在右由用户定。
use super::*;
use columns::{Role,follow};

fn start()->(TestWindow,[Pane;2]) {
    let (frame,panes)=build().unwrap();
    let window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    unsafe { SetWindowPos(frame,None,0,0,1500,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    for p in panes { p.inspect(|a|a.chat.flow=None); }
    screens::set_single(true);
    follow();
    (window,panes)
}

fn on(pane:Pane)->bool { unsafe { GetWindowLongW(pane.hwnd,GWL_STYLE) as u32 & WS_VISIBLE.0!=0 } }

fn left_of(pane:Pane)->i32 { let mut r=RECT::default(); unsafe { GetWindowRect(pane.hwnd,&mut r).unwrap(); } r.left }

/// 左边一栏里放两条会话，返回它们的编号键。
fn two_chats(pane:Pane)->[u64;2] {
    pane.inspect(|a|{
        a.draft.replace("第一条");
        let first=a.chat.key;
        assert!(a.create_slot());
        a.chat.flow=None;
        a.draft.replace("第二条");
        [first,a.chat.key]
    })
}

#[test]
fn dragging_a_tab_to_an_edge_splits_and_dragging_it_back_merges() {
    let (_window,[a,b])=start();
    let [first,second]=two_chats(a);
    let number=a.inspect(|a|a.chat.number);
    columns::drop_tab(a.hwnd,second,true);
    assert!(!screens::single() && on(a) && on(b) && left_of(a)<left_of(b));
    b.inspect(|b|{
        assert_eq!((b.chat.key,b.chat.number,b.draft.text().as_str()),(second,number,"第二条"));
        assert!(b.sessions.others.is_empty(),"空白标签不留着");
    });
    a.inspect(|a|assert_eq!((a.chat.key,a.draft.text().as_str()),(first,"第一条")));
    // 最后一条拖回去，空了的那栏收掉，内容都在。
    columns::drop_tab(b.hwnd,second,false);
    assert!(screens::single() && on(a) && !on(b));
    a.inspect(|a|{
        assert_eq!((a.chat.key,a.draft.text().as_str()),(second,"第二条"));
        let i=a.find_key(first).unwrap();
        assert_eq!(a.slot(i).draft,"第一条");
    });
}

#[test]
fn dropping_on_the_left_edge_puts_the_new_column_on_the_left() {
    let (_window,[a,b])=start();
    let [_,second]=two_chats(a);
    columns::drop_tab(a.hwnd,second,false);
    assert!(on(a) && on(b) && left_of(b)<left_of(a));
    assert_eq!((columns::at(0),columns::at(1)),(1,0));
    // 键盘和拖动条都按看到的左右走。
    columns::swap();
    assert!(left_of(a)<left_of(b));
}

#[test]
fn a_narrow_window_keeps_one_column() {
    let (window,[a,b])=start();
    let [_,second]=two_chats(a);
    let scale=unsafe { GetDpiForWindow(window.0) } as f32/96.;
    unsafe { SetWindowPos(window.0,None,0,0,(700.*scale) as i32,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    screens::resize().unwrap();
    columns::drop_tab(a.hwnd,second,true);
    assert!(screens::single() && on(a) && !on(b));
    a.inspect(|a|assert!(a.find_key(second).is_some()));
}

#[test]
fn team_chats_split_by_themselves_and_the_main_side_is_remembered() {
    let (_window,[a,b])=start();
    assert!(screens::single());
    a.inspect(|a|{ a.draft.replace("主对话的话"); a.chat.flow=Some(crate::profile::Flow::Auto); });
    follow();
    assert!(!screens::single() && on(a) && on(b) && left_of(a)<left_of(b));
    assert_eq!((columns::lead(),a.inspect(|a|a.sessions.role),b.inspect(|b|b.sessions.role)),(Some(0),Role::Main,Role::Member));
    assert!(b.inspect(|b|b.board()),"还没派活时队友栏说明怎么分工");
    // 新会话开在主对话那一栏。
    assert_eq!(columns::home(b.hwnd),a.hwnd);
    columns::swap();
    assert!(left_of(b)<left_of(a) && columns::main_right());
    // 收起、展开都记住主对话在右边。
    columns::fold();
    assert!(screens::single() && on(a) && !on(b));
    assert_eq!(columns::split(),Some(false));
    columns::open_team();
    assert!(!screens::single() && left_of(b)<left_of(a));
    // 换回单人，队友栏自己收掉，草稿还在。
    a.inspect(|a|a.chat.flow=None);
    follow();
    assert!(screens::single() && on(a) && !on(b) && columns::lead().is_none());
    a.inspect(|a|assert_eq!(a.draft.text(),"主对话的话"));
}

#[test]
fn a_folded_team_stays_folded_after_a_restart() {
    let saved={
        let (_window,[a,_])=start();
        a.inspect(|a|{ a.draft.replace("团队任务"); a.chat.flow=Some(crate::profile::Flow::Auto); });
        follow();
        columns::fold();
        assert!(screens::single());
        crate::json::Json::parse(&restore::snapshot().unwrap()).unwrap()
    };
    let (_window,_)=start();
    restore::restore(&saved).unwrap();
    follow();
    assert_eq!(columns::split(),Some(false));
    assert!(screens::single());
    columns::open_team();
    assert_eq!(columns::split(),Some(true));
}

#[test]
fn a_main_chat_moves_together_with_its_teammates() {
    let (_window,[a,b])=start();
    let owner=a.inspect(|a|{
        a.draft.replace("还没发的");
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"AA123456","task":"核对","answers":[[1,3,"Codex","完成"]],"delivered":true}]}"#).unwrap());
        a.chat.key
    });
    let mate=b.inspect(|b|{
        assert!(b.create_slot());
        assert_eq!(b.chat.number,3);
        b.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"dedicated":true,"latest":"AA123456","title":"核对目录"}"#).unwrap());
        let key=b.chat.key;
        b.select_slot(0);
        key
    });
    let desk=current().unwrap();
    assert!(columns::shift(&desk,0,owner,true));
    b.inspect(|b|assert_eq!((b.chat.key,b.draft.text().as_str()),(owner,"还没发的")));
    a.inspect(|a|assert!(a.find_key(mate).is_some(),"空闲的队友换到对面"));
    let (a,b)=(desk.apps[0].borrow(),desk.apps[1].borrow());
    let i=a.find_key(mate).unwrap();
    assert!(b.chat.relay.leads(a.slot(i)),"搬完还认得自己的队友");
}

#[test]
fn tabs_reorder_without_changing_the_current_chat() {
    let (_window,[a,_])=start();
    let [first,second]=two_chats(a);
    let third=a.inspect(|a|{ assert!(a.create_slot()); a.draft.replace("第三条"); a.select_slot(1); a.chat.key });
    assert_eq!(third,second);
    let order=||a.inspect(|a|(0..=a.sessions.others.len()).map(|i|a.slot(i).key).collect::<Vec<_>>());
    let last=order()[2];
    columns::reorder(a.hwnd,first,2);
    assert_eq!(order(),[second,last,first]);
    columns::reorder(a.hwnd,second,1);
    assert_eq!(order(),[last,second,first]);
    a.inspect(|a|assert_eq!((a.chat.key,a.draft.text().as_str()),(second,"第二条")));
}

#[test]
fn an_untouched_changes_panel_gives_way_to_the_team_column() {
    let (window,[a,_])=start();
    let scale=unsafe { GetDpiForWindow(window.0) } as f32/96.;
    unsafe { SetWindowPos(window.0,None,0,0,(1424.*scale) as i32,820,SWP_NOMOVE|SWP_NOACTIVATE|SWP_NOZORDER).unwrap(); }
    screens::resize().unwrap();
    a.inspect(|a|a.git=true);
    sidebar::save_review(true);
    changes::follow();
    assert!(changes::window().is_some(),"一栏时够宽，自动打开");
    a.inspect(|a|a.chat.flow=Some(crate::profile::Flow::Auto));
    follow();
    changes::follow();
    assert!(changes::window().is_none() && sidebar::review(),"两栏放不下，先让位，以后还会自己回来");
    columns::fold();
    changes::follow();
    assert!(changes::window().is_some());
    // 用户点过的不自动关。
    unsafe { SendMessageW(changes::window().unwrap().0,WM_LBUTTONDOWN,None,Some(LPARAM((300<<16)|200))); SendMessageW(changes::window().unwrap().0,WM_LBUTTONUP,None,Some(LPARAM((300<<16)|200))); }
    columns::open_team();
    changes::follow();
    assert!(changes::window().is_some());
}

/// 主对话带两位队友，返回队友的编号键。
fn team_of_two(a:Pane,b:Pane)->[u64;2] {
    a.inspect(|a|{
        a.chat.flow=Some(crate::profile::Flow::Auto);
        a.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"history":[{"id":"AA123456","task":"核对","answers":[[1,3,"Codex","完成"],[1,4,"Codex","完成"]],"delivered":true}]}"#).unwrap());
    });
    b.inspect(|b|{
        let keys=[0,1].map(|_|{
            assert!(b.create_slot());
            b.chat.relay=relay::Ticket::load(&crate::json::Json::parse(r#"{"dedicated":true,"latest":"AA123456","title":"核对目录"}"#).unwrap());
            b.sessions.previews.insert(b.chat.key);
            b.chat.key
        });
        b.select_slot(0);
        keys
    })
}

#[test]
fn a_teammate_that_needs_an_answer_comes_forward_once_and_never_over_typing() {
    let (_window,[a,b])=start();
    let [one,two]=team_of_two(a,b);
    follow();
    b.inspect(|b|{
        assert_eq!(b.sessions.team,[one,two]);
        assert!(!b.board() && (b.chat.key==one || b.chat.key==two));
        let i=b.find_key(one).unwrap();
        b.select_slot(i);
    });
    let ask=|b:&mut App,key:u64,id:&str|{
        let i=b.find_key(key).unwrap();
        let (q,h)=crate::codex::sample_request("item/tool/requestUserInput",&format!(r#"{{"turnId":"t","itemId":"{id}","questions":[{{"id":"q","header":"确认","question":"继续吗","isOther":true}}]}}"#));
        b.slot_mut(i).busy=true;
        b.slot_mut(i).tasks.push(q,h);
    };
    b.inspect(|b|ask(b,two,"q1"));
    follow();
    b.inspect(|b|{
        assert_eq!(b.chat.key,two,"等用户处理的翻到前面");
        let i=b.find_key(one).unwrap();
        b.select_slot(i);
    });
    // 用户自己翻走后不再抢回来。
    follow();
    b.inspect(|b|assert_eq!(b.chat.key,one));
    // 正在给队友写话时，新的请求也不换走。
    b.inspect(|b|{ b.draft.replace("补充一句"); ask(b,one,"q2"); });
    follow();
    b.inspect(|b|assert_eq!((b.chat.key,b.draft.text().as_str()),(one,"补充一句")));
}

#[test]
fn opening_a_teammate_brings_its_main_chat_along() {
    let (_window,[a,b])=start();
    let [one,_]=team_of_two(a,b);
    let owner=a.inspect(|a|{
        let key=a.chat.key;
        a.draft.replace("主对话");
        assert!(a.create_slot());
        a.chat.flow=None;
        a.draft.replace("另一条单人会话");
        key
    });
    follow();
    assert!(screens::single() && columns::lead().is_none());
    // 从侧栏或提醒里点开队友。
    let turn=b.inspect(|b|b.slot(b.find_key(one).unwrap()).turn);
    sidebar::visit_step(b.hwnd,one,turn).unwrap();
    follow();
    assert!(!screens::single() && on(a) && on(b));
    assert_eq!((a.inspect(|a|a.chat.key),b.inspect(|b|b.chat.key)),(owner,one));
}

#[test]
fn closing_the_last_teammate_keeps_the_team_column_and_the_two_column_choice() {
    let (_window,[a,b])=start();
    screens::set_single(false);
    let team=team_of_two(a,b);
    // 这一栏只有队友，没有空白页签垫着。
    b.inspect(|b|{ let i=b.find_key(team[0]).unwrap(); b.select_slot(i); b.close_slot(0); assert_eq!(b.sessions.others.len(),1); });
    follow();
    assert_eq!(columns::lead(),Some(0));
    for key in team {
        b.inspect(|b|{ let i=b.find_key(key).unwrap(); b.close_slot(i); });
        follow();
    }
    assert!(!screens::prefers_single() && on(a) && on(b));
    assert!(b.inspect(|b|b.board()),"队友都关了，回到分工说明");
}
