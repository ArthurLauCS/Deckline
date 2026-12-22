use super::*;
use super::picker::refresh_button;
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
#[ignore="语言设置在进程内共享，单独运行以免影响并行的中文断言"]
fn english_meter_switches_back_and_preserves_usage() {
    let mut meter=sample();
    crate::language::set(true);
    assert_eq!(meter.time(),"1m 14s");
    assert_eq!(period(Some(180)),"3h");
    for agent in 0..3 {
        if agent==1 { meter.gemini=Some((2,3)); }
        if agent==2 { meter.gemini=None; meter.claude=Some(Default::default()); }
        let rows=meter.overview();
        assert!(!rows.is_empty());
        for (title,value,_,_) in rows {
            assert!(!title.chars().chain(value.chars()).any(|c|('一'..='龥').contains(&c)),"{title} {value}");
        }
    }
    crate::language::set(false);
    assert_eq!(meter.time(),"1分14秒");
    assert_eq!(period(Some(180)),"3 小时");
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
fn narrow_sync_hits_both_edges_and_center_without_cancelling_a_choice() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (client,_events,_queue)=Client::local_queue();
    app.chat.client=Some(client);
    app.chat.meter=sample();
    app.chat.meter.tab=Tab::Models;
    for w in [276.,356.] {
        for undo in [false,true] {
            let choice=undo.then(||Settings { model:"gpt-6.3-astra".into(),effort:"medium".into() });
            app.chat.meter.next=choice.clone();
            crate::style::SIZE.set(Metrics::for_size(true));
            crate::language::set(true);
            let (sync,_,_)=refresh_button(w,undo);
            for x in [sync.start+1.,(sync.start+sync.end)/2.,sync.end-1.] {
                app.chat.meter.loading=false;
                app.pick_meter(hwnd,x,HEADER+19.,w,750.);
                assert!(app.chat.meter.loading,"{w} {undo} {x}");
                assert_eq!(app.chat.meter.next,choice);
            }
            app.pick_meter(hwnd,tabs(w)[2].0.start+1.,HEADER+19.,w,750.);
            assert!(app.chat.meter.next.is_none());
            crate::language::set(false);
            crate::style::SIZE.set(METRICS);
        }
    }
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn narrow_panels_keep_undo_and_refresh_apart_and_loading_whole() {
    for large in [false,true] {
        crate::style::SIZE.set(crate::style::Metrics::for_size(large));
        for en in [false,true] {
            crate::language::set(en);
            for w in [276.,356.,440.,500.,744.] {
                for undo in [false,true] {
                    let [_,usage,(reset,_)]=tabs(w);
                    let (refresh,sync,loading)=refresh_button(w,undo);
                    let left=if undo { reset.end } else { usage.0.end };
                    assert!(refresh.start>=left && refresh.end<=w-10.,"{w} {undo} {refresh:?} {left}");
                    // 标签要么完整放下，要么收成图标，不会出现 Loadi… 之类的半截字。
                    let room=refresh.end-refresh.start;
                    for label in [sync,loading] { assert!(mono_width(label,crate::style::SIZE.get().action)<=room-4.,"{w} {label} {room}"); }
                    for (r,label) in tabs(w) { assert!(mono_width(label,crate::style::SIZE.get().action)<=r.end-r.start-4.,"{w} {label}"); }
                }
                // 300、380 宽子栏在没有待撤销选择时，刷新按钮显示完整文字。
                assert_eq!(refresh_button(w,false).2,crate::language::tr("读取中","Loading"),"{w}");
            }
        }
    }
    crate::language::set(false);
    crate::style::SIZE.set(crate::style::METRICS);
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

#[test]
fn new_chats_show_the_model_and_effort_the_first_turn_will_use() {
    // 阶段 1 规则 8：三家新建会话在首条消息前就显示真实模型与具体推理档位，显示与首轮实发一致；
    // 读不到准确默认值时明确写出待选，不显示「默认」「账号默认模型」等泛称。
    use crate::language::tr;
    for en in [false,true] {
        crate::language::set(en);
        let hwnd=create().unwrap();
        let mut app=App::new(hwnd).unwrap();
        app.switch(true);
        // Codex：本机配置还没读到（清掉测试夹具里的本机默认值）。
        app.full_thread();
        app.chat.meter.defaults=Settings::default();
        assert!(app.first_turn());
        assert_eq!(app.model_caption(),tr("请选择模型与推理档位 ▾","Pick model & effort ▾"));
        assert!(app.first_settings().is_err());
        app.chat.meter.loading=true;
        assert_eq!(app.model_caption(),tr("正在读取模型… ▾","Loading model… ▾"));
        assert!(app.first_settings().is_err(),"读取中不能发送");
        // 读到本机配置：档位未写时按模型列表换成该模型的默认档位。
        let mut sample=sample();
        sample.last.settings=Settings::default();
        sample.defaults=Settings { model:"gpt-6.2-sol".into(),effort:String::new() };
        sample.loading=false;
        app.chat.meter=sample;
        assert_eq!(app.model_caption(),format!("gpt-6.2-sol · {} ▾",tr("中","Medium")));
        assert_eq!(app.first_settings().unwrap(),Settings { model:"gpt-6.2-sol".into(),effort:"medium".into() });
        app.chat.meter.loading=true;
        assert_eq!(app.first_settings().unwrap().effort,"medium","模型和档位已确定，额度慢不阻塞首发");
        app.chat.meter.loading=false;
        app.chat.meter.defaults.effort="xhigh".into();
        assert_eq!(app.model_caption(),format!("gpt-6.2-sol · {} ▾",tr("超高","Extra high")));
        // 发送前改档：显示所选，且所选就是首轮随消息带上的设置。
        app.chat.meter.next=Some(Settings { model:"gpt-6.1-terra".into(),effort:"low".into() });
        assert_eq!(app.model_caption(),format!("gpt-6.1-terra · {} ▾",tr("低","Low")));
        assert_eq!(app.first_settings().unwrap(),app.chat.meter.next.clone().unwrap());
        // Claude：首轮按本机 Claude 设置启动，显示同一份。
        assert!(app.create_slot());
        app.init_claude(None,History::claude());
        let settings=Settings { model:"opus".into(),effort:"xhigh".into() };
        app.chat.claude.as_mut().unwrap().settings=settings.clone();
        assert_eq!(app.model_caption(),format!("opus · {} ▾",tr("超高","Extra high")));
        assert_eq!(app.first_settings().unwrap(),settings);
        let args=crate::claude::launch_args(&app.chat.claude.as_ref().unwrap().settings);
        assert!(args.windows(4).any(|v|v==["--model","opus","--effort","xhigh"]),"{args:?}");
        // 本机设置没写模型或档位、或只写了「default」这类泛称：明确待选，不拿「账号默认模型」「默认」冒充。
        for model in ["","default","Default"] {
            app.chat.claude.as_mut().unwrap().settings=Settings { model:model.into(),effort:"high".into() };
            assert_eq!(app.model_caption(),tr("请选择模型与推理档位 ▾","Pick model & effort ▾"),"{model}");
            assert!(app.first_settings().is_err(),"{model}");
        }
        app.chat.claude.as_mut().unwrap().settings=Settings { model:"opus".into(),effort:String::new() };
        assert_eq!(app.model_caption(),format!("opus · {} ▾",tr("请选推理档位","pick effort")));
        assert!(!app.model_caption().contains(tr("默认","Default")));
        // Gemini：模型为工作台建会话时设定的值。模型目录还没读到时待选，不发送。
        assert!(app.new_gemini());
        let model=app.chat.gemini.as_ref().unwrap().settings().model;
        assert!(!model.is_empty());
        app.chat.meter.models.clear();
        assert_eq!(app.model_caption(),format!("{model} · {} ▾",tr("请选推理档位","pick effort")));
        assert!(app.first_settings().is_err());
        // 新口径：有具体档位列表的模型，读到默认档时显示并带上具体档位；没有默认档时要选定具体档位，不拿空的「默认」发送。
        app.chat.meter.models=vec![Model { text_only:true,name:"Gemini".into(),id:model.clone(),efforts:vec![String::new(),"low".into(),"high".into()],default:"high".into() }];
        assert_eq!(app.model_caption(),format!("{model} · {} ▾",tr("高","High")));
        assert_eq!(app.first_settings().unwrap(),Settings { model:model.clone(),effort:"high".into() });
        app.chat.meter.models[0].default.clear();
        assert!(app.first_settings().is_err_and(|e|e.contains(tr("具体推理档位","effort levels"))));
        assert_eq!(app.model_caption(),format!("{model} · {} ▾",tr("请选推理档位","pick effort")));
        // 新口径：本身没有档位列表的模型直接按「标准/默认」放行，底栏与面板统一写「标准/默认」。
        app.chat.meter.models[0].efforts=vec![String::new()];
        assert_eq!(app.first_settings().unwrap(),Settings { model:model.clone(),effort:String::new() });
        assert_eq!(app.model_caption(),format!("{model} · {} ▾",tr("标准/默认","Standard/default")));
        // 发出第一条后不再是首屏，照旧按会话的设置显示。
        app.reader.begin("问题","Gemini");
        assert!(!app.first_turn());
        drop(app);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
    crate::language::set(false);
}

#[test]
fn first_turn_panel_hides_the_empty_level_for_models_with_levels() {
    // 阶段 1 规则 8：首轮面板里有具体档位的 Gemini 模型不给空的「默认」档，滑条只有具体档位；
    // 没有档位列表的模型仍是唯一的「标准/默认」。之后各轮照旧可选空档（沿用本机会话设置）。
    let mut m=Meter::default();
    let levels=Model { text_only:true,name:"G".into(),id:"g".into(),efforts:vec![String::new(),"low".into(),"high".into()],default:String::new() };
    let plain=Model { text_only:true,name:"P".into(),id:"p".into(),efforts:vec![String::new()],default:String::new() };
    m.first=true;
    assert_eq!(m.levels(&levels),["low","high"]);
    assert_eq!(m.levels(&plain),[""]);
    m.first=false;
    assert_eq!(m.levels(&levels),["","low","high"]);
    // 面板拖到最左只能选到具体档位。
    m.first=true;
    m.models=vec![levels];
    m.tab=Tab::Effort(0);
    assert!(m.drag(0.,744.));
    assert_eq!(m.next,Some(Settings { model:"g".into(),effort:"low".into() }));
    // 打开面板时按是否首轮设定。
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    assert!(app.new_gemini());
    app.open_meter(hwnd,Tab::Models,false);
    assert!(app.chat.meter.first);
    app.chat.meter.close();
    app.reader.begin("问题","Gemini");
    app.open_meter(hwnd,Tab::Models,false);
    assert!(!app.chat.meter.first);
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn first_send_waits_for_a_confirmed_model_and_carries_exactly_what_is_shown() {
    // 阶段 1 规则 8：首发确认没有任何跳过开关。读不到准确默认值时不静默发送，打开模型面板请用户选定，草稿原样保留；
    // 确认后首轮显式带上显示的同一份，并与手选一样进入核对。
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (client,sent)=Client::local_settings();
    app.chat.client=Some(client);
    app.chat.meter.defaults=Settings::default();
    app.draft.replace("第一条");
    app.submit(hwnd);
    assert!(!app.chat.busy && sent().is_none(),"没确认模型不发送");
    assert_eq!(app.draft.text(),"第一条");
    assert!(app.chat.meter.open(),"直接打开模型面板供选择");
    assert!(app.chat.meter.first,"面板按首轮打开");
    assert!(app.info.contains("未能确认默认模型"),"{}",app.info);
    app.chat.meter.close();
    // 用户在面板里选定模型与档位：底栏显示所选，首发带上同一份。
    let chosen=Settings { model:"gpt-6.1-terra".into(),effort:"low".into() };
    app.chat.meter.next=Some(chosen.clone());
    assert!(app.model_caption().starts_with("gpt-6.1-terra · 低"));
    app.submit(hwnd);
    assert!(app.chat.busy);
    assert_eq!(sent(),Some(Some(chosen)));
    // 第二个新会话：本机配置读到了具体值，不用再选，首发显式带上显示的值（不是空的「沿用服务默认」），且进入核对。
    app.chat.busy=false;
    assert!(app.create_slot());
    let (client,sent)=Client::local_settings();
    app.chat.client=Some(client);
    app.chat.meter.defaults=Settings { model:"gpt-6.2-sol".into(),effort:"high".into() };
    assert!(app.model_caption().starts_with("gpt-6.2-sol · 高"));
    app.draft.replace("第二个会话的第一条");
    app.submit(hwnd);
    let shown=Settings { model:"gpt-6.2-sol".into(),effort:"high".into() };
    assert_eq!(sent(),Some(Some(shown.clone())));
    assert!(app.chat.meter.confirm(Settings { model:"gpt-6.2-sol".into(),effort:"low".into() }),"服务端回报与首发显示不一致时提醒");
    // Claude 首发：本机设置只写了泛称 default 时同样拦下，草稿保留。
    assert!(app.create_slot());
    app.init_claude(None,History::claude());
    app.chat.claude.as_mut().unwrap().settings=Settings { model:"default".into(),effort:"high".into() };
    app.draft.replace("Claude 第一条");
    app.submit(hwnd);
    assert!(!app.chat.busy && app.draft.text()=="Claude 第一条" && app.chat.meter.open());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn only_confirmed_codex_defaults_can_be_shared_with_another_tab() {
    let mut m=Meter { defaults:Settings { model:"local".into(),effort:String::new() },..Default::default() };
    m.next=Some(Settings { model:"手选模型".into(), effort:"high".into() });
    assert!(!m.defaults_ready(),"手选项不能冒充本机默认档位");
    m.models.push(Model { text_only:true,name:"local".into(),id:"local".into(),efforts:vec!["low".into()],default:"low".into() });
    assert!(m.defaults_ready(),"模型列表确认了该模型的具体档位");
    m.defaults.model="default".into();
    m.defaults.effort="low".into();
    assert!(!m.defaults_ready(),"泛称不能代替具体型号");
    m.defaults.model="other".into();
    m.loading=true;
    assert!(m.defaults_ready(),"已知模型与档位不必等用量");
}

#[test]
fn changing_access_during_startup_can_resume_an_incomplete_read_without_losing_a_choice() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.full_thread();
    a.draft.replace("等我确认后再发");
    let chosen=Settings { model:"手选模型".into(),effort:"high".into() };
    let m=&mut a.chat.meter;
    m.primed_by=1234;
    m.loading=true;
    m.models.clear();
    m.defaults=Settings { model:"尚未读到档位".into(),effort:String::new() };
    m.next=Some(chosen.clone());
    a.switch_permission(Permission::Review);
    assert_eq!(a.chat.access,Permission::Review);
    assert!(!a.chat.meter.loading && a.chat.meter.primed_by==0);
    assert!(a.chat.meter.defaults.model.is_empty(),"不把旧连接的半份配置交给其他页签");
    assert_eq!(a.first_settings().unwrap(),chosen);
    assert_eq!(a.draft.text(),"等我确认后再发");
    let m=&mut a.chat.meter;
    m.primed_by=1234;
    m.loading=true;
    m.defaults=Settings { model:"已经读到档位".into(),effort:"low".into() };
    a.switch_permission(Permission::Full);
    assert_eq!(a.chat.access,Permission::Full);
    assert_eq!(a.chat.meter.defaults.effort,"low");
    assert_eq!(a.chat.meter.next,Some(chosen));
    assert!(!a.chat.busy);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn pending_defaults_keep_draft_and_consume_ready_catalog_before_the_next_click() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    assert!(app.new_gemini());
    let id=app.chat.gemini.as_ref().unwrap().settings().model;
    let (tx,rx)=mpsc::channel();
    app.chat.meter.models.clear();
    app.chat.meter.catalog=Some(rx);
    app.draft.replace("加载期间的消息");
    app.submit(hwnd);
    assert_eq!(app.draft.text(),"加载期间的消息");
    assert!(!app.chat.busy && !app.chat.meter.open(),"仍在读取时不弹空白选择面板");
    assert!(app.header_info.is_some());
    tx.send(Ok(vec![Model { text_only:true,name:id.clone(),id,efforts:vec![String::new()],default:String::new() }])).unwrap();
    let n=app.sessions.active;
    assert!(app.slot_first_gate(n).is_none(),"结果已在队列，窗口通知还未处理时也能用已确认的配置");
    assert!(app.chat.meter.catalog.is_none() && !app.chat.busy);
    assert_eq!(app.draft.text(),"加载期间的消息");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn gemini_usage_page_and_model_switch_follow_the_first_turn_rules() {
    // 阶段 1 第四轮 #7：用量页与底栏、面板同一口径。有具体档位的模型首轮还没选时写「请选档位」，不把空档显示成「标准/默认」；
    // 本身没有档位列表的模型才是「标准/默认」。
    let levels=|id:&str|Model { text_only:true,name:id.to_uppercase(),id:id.into(),efforts:vec![String::new(),"low".into(),"high".into()],default:String::new() };
    let plain=Model { text_only:true,name:"P".into(),id:"p".into(),efforts:vec![String::new()],default:String::new() };
    let mut m=Meter::default();
    m.first=true;
    m.gemini=Some(Default::default());
    m.models=vec![levels("g"),levels("h"),plain.clone()];
    let shown=|m:&Meter|m.overview().into_iter().find(|r|r.0=="推理档位").map(|r|r.1).unwrap();
    m.defaults=Settings { model:"g".into(),effort:String::new() };
    assert_eq!(shown(&m),"请选档位");
    m.defaults=Settings { model:"p".into(),effort:String::new() };
    assert_eq!(shown(&m),effort(""),"无档位列表的模型才是标准/默认");
    m.next=Some(Settings { model:"g".into(),effort:"low".into() });
    assert_eq!(shown(&m),effort("low"),"首轮显示将要实发的档位");
    // 换模型：首轮点一个没有默认档的模型，不替用户沿用上一个模型的档位；之后各轮照旧沿用。
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    assert!(app.new_gemini());
    app.chat.meter.models=vec![levels("g"),levels("h"),plain];
    app.open_meter(hwnd,Tab::Models,false);
    assert!(app.chat.meter.first && app.chat.meter.catalog.is_none());
    app.chat.meter.next=Some(Settings { model:"g".into(),effort:"low".into() });
    app.pick_meter(hwnd,30.,TOP+ROW+5.,744.,900.);
    assert_eq!(app.chat.meter.next,Some(Settings { model:"h".into(),effort:String::new() }),"首轮不代选档位");
    assert!(app.first_settings().is_err(),"底栏与首发同样要求选定档位");
    app.chat.meter.first=false;
    app.chat.meter.next=Some(Settings { model:"g".into(),effort:"low".into() });
    app.pick_meter(hwnd,30.,TOP+ROW+5.,744.,900.);
    assert_eq!(app.chat.meter.next,Some(Settings { model:"h".into(),effort:"low".into() }),"之后各轮沿用已选的具体档位");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn claude_model_panel_starts_on_the_model_shown_in_the_bottom_bar() {
    // 阶段 1 第四轮 #7：Claude 新建页还没有服务回报时，打开模型面板按会话里将要实发的设置定位当前项，与底栏同步。
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    assert!(app.create_project(Permission::Full));
    app.chat.claude.as_mut().unwrap().settings=Settings { model:"claude-shown".into(),effort:"high".into() };
    app.chat.meter.defaults=Settings { model:"stale".into(),effort:"low".into() };
    let caption=app.model_caption();
    assert!(caption.starts_with("claude-shown"),"{caption}");
    app.open_meter(hwnd,Tab::Models,false);
    assert_eq!(app.chat.meter.current().model,"claude-shown","面板当前项与底栏一致");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn claude_panel_lists_the_exact_local_model_and_usage_pages_match_the_bottom_bar() {
    // 阶段 1 第五轮 #7：本机 Claude 设置写的是完整型号时，面板补上这一行并选中；Claude、Codex 用量页与底栏同一口径。
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    assert!(app.create_project(Permission::Full));
    let exact="claude-opus-4-1-20250805";
    app.chat.claude.as_mut().unwrap().settings=Settings { model:exact.into(),effort:"high".into() };
    assert!(app.model_caption().starts_with(exact));
    app.open_meter(hwnd,Tab::Models,false);
    {
        let m=&app.chat.meter;
        assert!(m.models.iter().any(|x|x.id==exact),"面板列出底栏显示的完整型号");
        assert_eq!(m.effective(m.next.as_ref().unwrap_or_else(||m.current())).model,exact,"该行为当前选中项");
        let rows=m.overview();
        assert!(rows.iter().any(|r|r.1==exact),"Claude 用量页写明首发型号");
        assert!(rows.iter().any(|r|r.1==effort("high")),"Claude 用量页写明首发档位");
    }
    app.chat.meter.close();
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
    // Codex：首轮显示将要实发的配置，空档按模型目录补成具体档位；手选值就是首发值，不另列「下轮」。
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    assert!(app.chat.claude.is_none() && app.chat.gemini.is_none() && app.first_turn());
    let m=&mut app.chat.meter;
    m.loading=false;
    m.defaults=Settings { model:"gpt-x".into(),effort:String::new() };
    m.models=vec![Model { id:"gpt-x".into(),name:"gpt-x".into(),default:"medium".into(),text_only:true,efforts:vec!["low".into(),"medium".into()] }];
    m.first=true;
    let caption=app.model_caption();
    let rows=app.chat.meter.overview();
    assert!(caption.contains(effort("medium")),"{caption}");
    assert!(rows.iter().any(|r|r.1=="gpt-x") && rows.iter().any(|r|r.1==effort("medium")),"空档按模型目录补齐，与底栏一致");
    app.chat.meter.next=Some(Settings { model:"gpt-x".into(),effort:"low".into() });
    let rows=app.chat.meter.overview();
    assert!(rows.iter().any(|r|r.1==effort("low")),"手选值即首发值");
    assert!(!rows.iter().any(|r|r.0==crate::language::tr("下轮","Next turn") || r.0.contains("下轮")),"首轮不另列「下轮」");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
