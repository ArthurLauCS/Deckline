use super::*;
use crate::codex::usage::Usage;
use crate::json::Json;

fn sample() -> Meter {
    let mut m=Meter::default();
    for name in ["gpt-6.3-astra","gpt-6.2-sol","gpt-6.2-astra","gpt-6.1-terra"] {
        m.models.push(Model { text_only:false,name:name.to_uppercase(),id:name.into(),default:"medium".into(),efforts:["low","medium","high","xhigh"].map(String::from).to_vec() });
    }
    m.last.settings=Settings { model:"gpt-6.3-astra".into(),effort:"high".into() };
    m.last.duration=Some(74200);
    m.last.tokens=Some(Usage { context:Some(173456),window:Some(828400),input:Some(1200421),cached:Some(1024321),output:Some(3762),reasoning:Some(450),total:Some(1204183) });
    m.limits=Limits::parse(&Json::parse(r#"{"rateLimits":{"primary":{"usedPercent":25,"windowDurationMins":10080,"resetsAt":1797652921}}}"#).unwrap()).unwrap();
    m
}

#[test]
fn resized_picker_selects_the_visible_row_and_preserves_drafts() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.draft.replace("保留这条草稿");
    app.chat.meter=sample();
    app.chat.meter.tab=Tab::Models;
    let small=TOP+COMPOSER+FOOT+ROW*2.;
    app.chat.meter.scroll(small,9,false);
    assert_eq!(app.chat.meter.top,2);
    app.draw(hwnd).unwrap();
    app.pick_meter(hwnd,68.,TOP+10.,1144.,781.);
    assert!(app.chat.meter.tab==Tab::Effort(0));
    app.chat.meter.scroll(small,9,false);
    app.draw(hwnd).unwrap();
    app.pick_meter(hwnd,68.,TOP+10.,1144.,781.);
    assert_eq!(app.chat.meter.next.as_ref().unwrap().effort,"low");
    assert_eq!(app.chat.meter.last.settings.effort,"high");
    assert_eq!(app.draft.text(),"保留这条草稿");
    app.chat.meter.tab=Tab::Usage;
    app.draw(hwnd).unwrap();
    app.event(hwnd,WM_KEYDOWN,WPARAM(0x1b),LPARAM(0));
    assert!(!app.chat.meter.open());
    app.switch(false);
    app.switch(true);
    assert_eq!(app.draft.text(),"保留这条草稿");
    assert!(app.chat.meter.next.is_some());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn late_ack_does_not_reapply_settings_or_discard_a_new_choice() {
    let mut m=sample();
    let first=Settings { model:"alpha".into(),effort:"low".into() };
    let second=Settings { model:"beta".into(),effort:"high".into() };
    m.next=Some(first.clone());
    m.begin();
    m.finish();
    assert!(m.next.is_none());
    assert!(m.caption().contains("未确认"));
    m.next=Some(second.clone());
    assert!(!m.confirm(first.clone()));
    assert_eq!(m.current(),&first);
    assert_eq!(m.next,Some(second));
    m.begin();
    assert!(m.confirm(first));
    assert!(m.pending().is_none());
}

#[test]
fn meter_clicks_do_not_change_models_while_busy_or_consume_search() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.chat.meter=sample();
    app.draw(hwnd).unwrap();
    let w=app.size.0 as f32/app.scale;
    let h=app.size.1 as f32/app.scale;
    let click=|app:&mut App,x:f32,y:f32| {
        let pos=LPARAM(((y*app.scale) as isize)<<16 | (x*app.scale) as isize);
        app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),pos);
        app.event(hwnd,WM_LBUTTONUP,WPARAM(0),pos);
    };
    click(&mut app,48.,h-18.);
    assert!(app.chat.meter.tab==Tab::Models);
    app.chat.busy=true;
    click(&mut app,52.,TOP+10.);
    assert!(app.chat.meter.tab==Tab::Models && app.chat.meter.next.is_none());
    app.chat.busy=false;
    click(&mut app,w-218.,17.);
    assert!(!app.chat.meter.open());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn pending_selection_and_timing_are_session_local() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.change_thread("a".into(),"sample".into(),History::welcome(false),false);
    app.chat.meter=sample();
    app.chat.meter.next=Some(Settings { model:"gpt-6.2-sol".into(),effort:"medium".into() });
    app.change_thread("b".into(),"other".into(),History::welcome(false),false);
    assert_eq!(app.chat.meter.current().model,"other");
    assert!(app.chat.meter.next.is_none() && app.chat.meter.last.tokens.is_none() && app.chat.meter.last.duration.is_none());
    app.change_thread("a".into(),"sample".into(),History::welcome(false),false);
    let m=&mut app.chat.meter;
    assert_eq!(m.next.as_ref().unwrap().model,"gpt-6.2-sol");
    m.begin();
    m.last.duration=Some(1234);
    m.finish();
    assert_eq!(m.time(),"1.2 秒");
    assert!(!m.tick());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn reset_time_is_local_and_missing_period_is_not_labeled_five_hours() {
    let m=sample();
    let rows=m.overview();
    assert!(rows.iter().any(|(k,v,_)|k=="每周" && v.starts_with("剩余 75%") && v.contains("2026-12-")));
    assert!(rows.iter().all(|(k,_,_)|k!="5 小时"));
    assert_eq!(duration(74200),"1分14秒");
    assert_eq!(period(Some(300)),"5 小时");
    assert_eq!(period(None),"额度");
    assert_eq!(count(None),"—");
}
