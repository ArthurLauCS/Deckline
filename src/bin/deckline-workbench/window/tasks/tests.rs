use super::*;
use crate::codex::sample_request;

fn question() -> (Arc<Request>,History) {
    sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","isBlocking":false,"questions":[
        {"id":"rule","header":"跨天规则","question":"跨天后，未领取的奖励怎么处理？","isOther":true,"options":[
            {"label":"保留到次日 (Recommended)","description":"保留领取资格，直到玩家领取。"},
            {"label":"每天清空","description":"每天刷新时跟随任务一起清空。"}]},
        {"id":"note","header":"补充说明","question":"有哪些需要复测的情况？","isOther":true}]}"#)
}

fn approval() -> (Arc<Request>,History) {
    sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"cargo test --release --bin deckline-workbench","cwd":"C:/example","reason":"验证跨天补领奖励。"}"#)
}

fn click(app:&mut App,hwnd:HWND,x:i32,y:i32) {
    app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),LPARAM(((y<<16)|x) as isize));
    app.event(hwnd,WM_LBUTTONUP,WPARAM(0),LPARAM(((y<<16)|x) as isize));
}

#[test]
fn pending_answers_do_not_move_to_a_different_slot() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (a,h)=question();
    app.chat.tasks.push(a.clone(),h);
    app.chat.busy=true;
    app.click_bar(50.,800.);
    app.answer.replace("第一条尚未确认");
    app.chat.tasks.edit_changed();
    assert!(app.create_slot());
    assert_eq!(app.badge(),"待处理 1");
    assert!(app.answer.text().is_empty());
    let (b,h)=question();
    app.chat.tasks.push(b.clone(),h);
    app.chat.busy=true;
    app.click_bar(50.,800.);
    app.answer.replace("第二条不同回答");
    app.chat.tasks.edit_changed();
    for (index,request,answer) in [(0,&a,"第一条尚未确认"),(1,&b,"第二条不同回答")] {
        app.select_slot(index);
        app.click_bar(50.,800.);
        assert!(Arc::ptr_eq(request,&app.chat.tasks.queue[0].request));
        assert_eq!(app.answer.text(),answer);
        assert!(!app.chat.tasks.queue[0].sending);
    }
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn navigate_requests_without_sending_or_losing_the_draft() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.review_thread();
    assert!(app.chat.review);
    app.draft.replace("下一条未发草稿");
    let (q,h)=question();
    app.chat.tasks.push(q.clone(),h);
    let (cmd,h)=approval();
    app.chat.tasks.push(cmd.clone(),h);
    app.chat.tasks.plan(Plan { steps:vec![("读取记录".into(),"completed".into()),("验证修改".into(),"inProgress".into())],explanation:String::new() });
    app.chat.busy=true;
    app.draw(hwnd).unwrap();
    let w=(app.size.0 as f32/app.scale) as i32;
    let y=(app.size.1 as f32/app.scale-FOOT-COMPOSER) as i32;
    let press=|app:&mut App,x:i32,y:i32|click(app,hwnd,(x as f32*app.scale).round() as i32,(y as f32*app.scale).round() as i32);
    press(&mut app,80,y-20);
    app.draw(hwnd).unwrap();
    assert!(app.chat.tasks.answering());
    assert!(app.chat.tasks.queue[0].reply().is_none());
    press(&mut app,90,134);
    assert_eq!(app.chat.tasks.queue[0].answers[0].choice,Some(0));
    press(&mut app,w-190,y+20);
    app.draw(hwnd).unwrap();
    assert_eq!(app.chat.tasks.queue[0].index,1);
    app.answer.replace("中文和表情 😀");
    app.chat.tasks.edit_changed();
    press(&mut app,347,y-20);
    app.draw(hwnd).unwrap();
    assert!(Arc::ptr_eq(&cmd,&app.chat.tasks.queue[0].request));
    assert!(app.chat.tasks.queue[0].reply().is_none());
    assert!(app.chat.tasks.resolve(&cmd));
    app.answer.clear();
    press(&mut app,80,y-20);
    app.draw(hwnd).unwrap();
    assert_eq!(app.answer.text(),"中文和表情 😀");
    let Some(Reply::Answer(answers))=app.chat.tasks.queue[0].reply() else { panic!() };
    assert_eq!(answers,["保留到次日 (Recommended)","中文和表情 😀"]);
    press(&mut app,w-180,y+60);
    assert_eq!(app.chat.tasks.queue[0].index,0);
    app.answer.replace("我有其他想法");
    assert!(app.chat.tasks.edit_changed());
    press(&mut app,215,y-20);
    app.draw(hwnd).unwrap();
    assert!(app.chat.tasks.view==View::Plan);
    assert_eq!(app.chat.tasks.queue[0].answers[0].text,"我有其他想法");
    assert!(app.chat.tasks.resolve(&q));
    app.chat.tasks.finish();
    app.chat.tasks.record(State::Declined);
    app.chat.tasks.record(State::Failed);
    assert!(app.chat.tasks.summary().contains("1 项失败  ·  1 项已拒绝"));
    app.chat.busy=false;
    press(&mut app,w-68,y-20);
    app.draw(hwnd).unwrap();
    press(&mut app,w-190,y+20);
    assert_eq!(app.draft.text(),"下一条未发草稿");
    assert!(!app.chat.busy && !app.chat.tasks.open());
    app.fresh(false);
    assert!(!app.chat.review && !app.chat.tasks.available());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
