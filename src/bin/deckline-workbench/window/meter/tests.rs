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
fn early_disconnect_restores_unconfirmed_settings_without_replacing_new_choices() {
    let mut m=sample();
    let original=m.last.settings.clone();
    let preferred=Settings {model:"gemini-4-neon".into(),effort:"low".into()};
    m.next=Some(preferred.clone());
    m.begin();
    m.restore_unconfirmed();
    assert_eq!(m.next,Some(preferred.clone()));
    m.begin();
    m.next=Some(original.clone());
    m.restore_unconfirmed();
    assert_eq!(m.next,Some(original));
    assert!(m.checking.is_none());
    m.begin();
    m.confirm(preferred);
    m.restore_unconfirmed();
    assert!(m.next.is_none());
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
    app.pick_meter(hwnd,270.,TOP+10.,1144.,781.);
    assert!(app.chat.meter.tab==Tab::Effort(0));
    assert!(app.chat.meter.drag(980.,1144.));
    assert_eq!(app.chat.meter.next.as_ref().unwrap().effort,"xhigh");
    app.chat.meter.scroll(small,9,false);
    assert_eq!(app.chat.meter.top,0);
    app.draw(hwnd).unwrap();
    assert!(app.chat.meter.drag(-5.,1144.));
    app.event(hwnd,WM_LBUTTONUP,WPARAM(0),LPARAM(0));
    assert!(app.chat.meter.tab==Tab::Models);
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
fn slider_updates_only_the_clicked_model_and_can_be_undone() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.chat.meter=sample();
    app.chat.meter.tab=Tab::Models;
    for width in [380.,480.,680.,1160.] {
        app.pick_meter(hwnd,40.,TOP+ROW+8.,width,750.);
        let choice=app.chat.meter.next.as_ref().unwrap();
        assert_eq!(choice.model,"gpt-6.2-sol");
        assert_eq!(choice.effort,"medium");
        let [_,_,(undo,_)]=tabs(width);
        app.pick_meter(hwnd,undo.start+8.,HEADER+20.,width,750.);
        assert!(app.chat.meter.next.is_none());
    }
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn context_ratio_uses_the_providers_own_window_and_distinguishes_unknown() {
    let mut m=sample();
    assert_eq!(m.context().unwrap().2,20);
    m.gemini=Some((1,0));
    assert_eq!(m.context().unwrap().2,21);
    m.last.tokens.as_mut().unwrap().window=Some(0);
    assert!(m.context().is_none());
    assert!(m.overview().iter().any(|v|v.1.contains("未知")));
    m.gemini=None;
    m.claude=Some(Default::default());
    assert!(m.context().is_none());
    m.claude.as_mut().unwrap().add(Some(crate::claude::usage::Tokens { context:Some((0,1000)),..Default::default() }));
    assert_eq!(m.context().unwrap().2,0);
}

#[test]
fn usage_bars_keep_missing_data_and_zero_separate() {
    let bar=|m:&Meter,key:&str|m.overview().into_iter().find(|row|row.0==key).and_then(|r|r.3);
    let mut m=sample();
    assert_eq!(bar(&m,"每周"),Some(0.75));
    assert_eq!(bar(&m,"输入缓存命中"),Some(0.85));
    m.last.tokens=None;
    assert_eq!(bar(&m,"上下文占用"),None);
    let mut stats=crate::claude::usage::Stats::default();
    stats.add(Some(crate::claude::usage::Tokens {input:2,read:6,..Default::default()}));
    m.claude=Some(stats);
    assert_eq!(bar(&m,"读取缓存"),Some(0.75));
    assert_eq!(bar(&m,"输出"),Some(0.));
}

#[test]
fn claude_and_gemini_use_the_same_picker_and_keep_their_settings_local() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.init_claude(None,History::claude());
    app.open_meter(hwnd,Tab::Models,false);
    app.pick_meter(hwnd,680.,TOP+16.,720.,680.);
    assert_eq!(app.chat.meter.next.as_ref().unwrap(),&Settings {model:"opus".into(),effort:"max".into()});
    app.event(hwnd,WM_KEYDOWN,WPARAM(0x1b),LPARAM(0));
    assert!(!app.chat.meter.open() && unsafe { GetCapture() }!=hwnd);
    assert!(app.chat.client.is_none());
    assert!(app.new_gemini());
    assert!(app.starter(720.,680.).is_some());
    app.chat.meter.models=vec![Model { text_only:true,name:"Gemini".into(),id:"gemini-4-neon".into(),efforts:vec!["low".into(),"high".into()],default:"high".into() }];
    app.open_meter(hwnd,Tab::Models,false);
    app.pick_meter(hwnd,248.,TOP+16.,720.,680.);
    app.event(hwnd,WM_LBUTTONUP,WPARAM(0),LPARAM(0));
    assert_eq!(app.chat.meter.next.as_ref().unwrap(),&Settings {model:"gemini-4-neon".into(),effort:"low".into()});
    app.open_meter(hwnd,Tab::Usage,true);
    assert!(app.chat.meter.gemini.is_some() && app.chat.meter.claude.is_none() && app.chat.client.is_none());
    app.draw(hwnd).unwrap();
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
fn footer_toggles_and_outside_click_never_submit_or_change_draft() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    assert!(a.create_project(Permission::Full));
    a.draft.replace("保持草稿");
    a.draw(hwnd).unwrap();
    let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
    let click=|a:&mut App,x:f32,y:f32| {
        let pos=LPARAM(((y*a.scale) as isize)<<16 | (x*a.scale) as isize);
        a.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),pos);
        a.event(hwnd,WM_LBUTTONUP,WPARAM(0),pos);
        a.draw(hwnd).unwrap();
    };
    for x in [42.,w-36.] {
        click(&mut a,x,h-16.);
        let panel=a.meter_panel(w,h);
        assert!(a.chat.meter.open() && panel.y>HEADER && panel.y+panel.height<h-FOOT-COMPOSER);
        click(&mut a,x,h-16.);
        assert!(!a.chat.meter.open());
    }
    click(&mut a,42.,h-16.);
    click(&mut a,w-36.,h-16.);
    assert!(a.chat.meter.tab==Tab::Usage);
    click(&mut a,w-50.,h-FOOT-COMPOSER+16.);
    assert!(!a.chat.meter.open() && !a.chat.busy);
    click(&mut a,w-36.,h-16.);
    a.event(hwnd,WM_KEYDOWN,WPARAM(27),LPARAM(0));
    assert!(!a.chat.meter.open());
    assert_eq!(a.draft.text(),"保持草稿");
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn context_click_keeps_its_position_while_showing_a_notice() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    assert!(app.create_project(Permission::Read));
    app.draft.replace("保留输入");
    for hint in ["","正在打开项目","附件无法读取，请核对文件"] {
        app.info=hint.into();
        app.draw(hwnd).unwrap();
        let (w,h)=(app.size.0 as f32/app.scale,app.size.1 as f32/app.scale);
        let (x,y)=(w-usage_width(w)+15.,h-FOOT+16.);
        app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),LPARAM((((y*app.scale) as isize)<<16)|(x*app.scale) as isize));
        assert!(app.chat.meter.tab==Tab::Usage);
        app.draw(hwnd).unwrap();
        app.chat.meter.close();
        assert_eq!(app.draft.text(),"保留输入");
    }
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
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
    let panel=app.meter_panel(w,h);
    click(&mut app,panel.x+52.,panel.y+TOP-HEADER+10.);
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
    assert!(rows.iter().any(|(k,v,..)|k=="每周" && v.starts_with("剩余 75%") && v.contains("2026-12-")));
    assert!(rows.iter().all(|(k,..)|k!="5 小时"));
    assert_eq!(duration(74200),"1分14秒");
    assert_eq!(period(Some(300)),"5 小时");
    assert_eq!(period(None),"额度");
    assert_eq!(count(None),"—");
}
