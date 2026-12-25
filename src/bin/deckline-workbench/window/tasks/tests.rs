use super::*;

#[test]
fn replay_preserves_pending_limits_without_treating_unconfirmed_text_as_sent() {
    let mut tasks=Tasks::default();
    tasks.remember_input("让两家协作",false);
    tasks.restrict_order("只给 Claude 只读调查");
    tasks.replay();
    tasks.remember_input("让两家协作",false);
    assert_eq!(tasks.brief.as_deref(),Some("让两家协作"));
    assert_eq!(tasks.order_targets,Some(2));
    assert_eq!(tasks.read_only_order,7);
    tasks.remember_input("改为交给 Gemini",true);
    assert_eq!(tasks.order_targets,Some(0));
    tasks.replay();
    tasks.remember_input("让两家协作",false);
    assert_eq!(tasks.order_targets,Some(0),"恢复不能重新放开已经取消的派单");
}

#[test]
fn failed_tools_let_the_queue_continue_and_a_denial_stops_it() {
    let mut tasks=Tasks::default();
    tasks.record_operation(&crate::operation::Operation::local("a","Bash","执行命令".into(),State::Failed,"","钩子拦截"));
    assert!(tasks.can_continue() && !tasks.denied());
    tasks.record_operation(&crate::operation::Operation::local("b","Bash","拒绝".into(),State::Declined,"",""));
    assert!(!tasks.can_continue() && tasks.denied());
}
use crate::codex::sample_request;

#[test]
fn completed_reads_without_status_and_source_listings_allow_delivery() {
    use crate::history::operation::Operation;
    let mut tasks=Tasks::default();
    for raw in [
        r#"{"id":"a","type":"ImageView","path":"example.png"}"#,
        r#"{"id":"b","type":"imageView","path":"example.png"}"#,
        r#"{"id":"c","type":"webSearch","query":"example"}"#,
        r#"{"id":"d","type":"Extension","kind":"web_search","query":"example"}"#,
        r#"{"id":"e","type":"commandExecution","status":"completed","exitCode":0,"aggregatedOutput":"eprintln!(\"Deckline 已拦截未授权的 Git 操作\");"}"#,
        r#"{"id":"f","type":"commandExecution","status":"completed","exitCode":0,"stderr":"Deckline 已拦截未授权的 Git 操作"}"#,
    ] {
        let op=Operation::new(crate::json::Json::parse(raw).unwrap(),true).unwrap();
        assert_eq!(op.state,State::Passed,"{raw}");
        tasks.record_operation(&op);
    }
    tasks.final_received=true;
    assert!(tasks.end_turn(false,Some("已读完源码和搜索结果")));
}

#[test]
fn declined_guard_and_interrupted_tools_remain_terminal() {
    use crate::history::operation::Operation;
    let mut incomplete=Tasks::default();
    incomplete.record_operation(&Operation::local("1","Bash","检查".into(),State::Running,"ls",""));
    assert!(incomplete.can_continue());
    assert!(!incomplete.end_turn(false,Some("只有中间结果")));
    for (stopping,reply) in [(true,"有正文"),(false,"  ")] {
        let mut tasks=Tasks { final_received:true,..Default::default() };
        tasks.record_operation(&Operation::local("a","patchUpdated","未结束".into(),State::Running,"",""));
        assert!(!tasks.end_turn(stopping,Some(reply)));
    }
    for state in [State::Declined,State::Stopped,State::Unknown] {
        let mut tasks=Tasks::default();
        tasks.record(state);
        tasks.record(State::Passed);
        tasks.final_received=true;
        assert!(!tasks.end_turn(false,Some("有正文")));
    }
    for s in ["Deckline blocked this operation. Do not retry or use alternative tools.","Deckline: this Git operation was not approved. Do not retry."] {
        let mut tasks=Tasks::default();
        tasks.record_operation(&Operation::local("1","Bash","检查".into(),State::Failed,"",s));
        tasks.final_received=true;
        assert!(!tasks.end_turn(false,Some("有正文")));
    }
    let raw=r#"{"id":"a","type":"commandExecution","status":"failed","exitCode":126,"stderr":"Deckline 已拦截未授权的 Git 操作"}"#;
    let op=Operation::new(crate::json::Json::parse(raw).unwrap(),true).unwrap();
    assert_eq!(op.state,State::Declined);
}

#[test]
fn arrow_and_enter_advance_the_current_question_and_only_send_once() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.init_gemini(crate::gemini::Session::direct());
    a.chat.busy=true;
    a.draft.replace("不要发送");
    let (rx,_send)=a.chat.gemini.as_mut().unwrap().simulated_turn("提问");
    let (request,h)=question();
    a.chat.tasks.push(request.clone(),h);
    a.draw(hwnd).unwrap();
    for w in [446.,640.] { a.input_layout(w,0.).check_right(w); }
    let key=|a:&mut App,v|a.event(hwnd,WM_KEYDOWN,WPARAM(v),LPARAM(0));
    key(&mut a,13);
    assert_eq!(a.chat.tasks.queue[0].index,0);
    for v in [40,40,38,13] { key(&mut a,v); }
    assert_eq!(a.chat.tasks.queue[0].index,1);
    a.answer.replace("跨天\r\n重开");
    a.chat.tasks.edit_changed();
    a.event(hwnd,WM_KEYDOWN,WPARAM(13),LPARAM(1<<30));
    assert!(rx.try_recv().is_err());
    key(&mut a,13);
    key(&mut a,13);
    let (tag,Reply::Answer(values))=rx.try_recv().unwrap() else { panic!("未收到提问回答") };
    assert!(request.matches(&tag));
    assert_eq!(values,["保留到次日 (Recommended)","跨天\r\n重开"]);
    assert!(rx.try_recv().is_err());
    assert_eq!(a.draft.text(),"不要发送");
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

fn question() -> (Request,History) {
    sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","isBlocking":false,"questions":[
        {"id":"rule","header":"跨天规则","question":"跨天后，未领取的奖励怎么处理？","isOther":true,"options":[
            {"label":"保留到次日 (Recommended)","description":"保留领取资格，直到玩家领取。"},
            {"label":"每天清空","description":"每天刷新时跟随任务一起清空。"}]},
        {"id":"note","header":"补充说明","question":"有哪些需要复测的情况？","isOther":true}]}"#)
}

fn approval() -> (Request,History) {
    sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"cargo test --release --bin deckline-workbench","cwd":"C:/example","reason":"验证跨天补领奖励。"}"#)
}

fn click(app:&mut App,hwnd:HWND,x:i32,y:i32) {
    app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),LPARAM(((y<<16)|x) as isize));
    app.event(hwnd,WM_LBUTTONUP,WPARAM(0),LPARAM(((y<<16)|x) as isize));
}

#[test]
#[ignore="英文设置进程共享，单独串行验证三套主题和大字号"]
fn english_approval_and_question_dpi() {
    let hwnd=create().unwrap();
    crate::language::set(true);
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    assert_eq!(chat::git_label(),"Confirm Git action");
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        PAL.set(theme);
        for large in [false,true] {
            let m=Metrics::for_size(large);
            SIZE.set(m);
            a.fonts=Rc::new(Fonts::from_metrics(m).unwrap());
            let (q,h)=question();
            a.chat.tasks.push(q.clone(),h);
            assert_eq!(a.chat.tasks.pending(),Some("Waiting for answer"));
            a.draw(hwnd).unwrap();
            a.chat.tasks.resolve(&q.key());
            let (req,h)=approval();
            a.chat.tasks.push(req.clone(),h);
            a.click_bar(40.,428.);
            a.draw(hwnd).unwrap();
            assert_eq!(a.chat.tasks.pending(),Some("Waiting for approval"));
            for dpi in [96,120,144,192] {
                let scale=dpi as f32/96.;
                let span=(944.*scale-16.*scale-2.*(36.*scale).round()) as i32;
                let left=workspace::splitter::mid(span,scale);
                let w=left.min(span-left) as f32/scale;
                let controls=a.input_layout(w,0.);
                let edge=controls.buttons().map(|(_,r)|r[0]).fold(w,f32::min);
                assert!(field_width(w)-26.>=150.);
                let fits=|text:&str,width:f32,height:f32|unsafe {
                    let line=a.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&a.fonts.action,1000.,height).unwrap();
                    let mut metrics=Default::default();
                    line.GetMetrics(&mut metrics).unwrap();
                    assert!(metrics.width<width && metrics.height<=height,"{text} {width} {height} {dpi}");
                };
                for (_,label,[x,_,width,h]) in a.chat.tasks.approvals(w,0.) {
                    assert!(x+width<edge);
                    fits(&format!("●  {label}"),width,h);
                }
                for (key,[_,_,width,h]) in controls.buttons() {
                    fits(if key==composer::Input::Answer { "Choose first" } else { "Stop" },width,h);
                }
            }
            a.chat.tasks.resolve(&req.key());
        }
    }
    crate::language::set(false);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn ime_keeps_draft_visible_until_composition_ends() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.draft.replace("还在组字");
    a.draw(hwnd).unwrap();
    let draft=a.draft.hwnd;
    let visible=||unsafe { GetWindowLongW(draft,GWL_STYLE) as u32 & WS_VISIBLE.0!=0 };
    unsafe { SendMessageW(draft,WM_IME_STARTCOMPOSITION,None,None); }
    let focus=unsafe { GetFocus() };
    let (q,h)=question();
    a.chat.tasks.push(q,h);
    a.draw(hwnd).unwrap();
    assert!(commands::composing(draft) && visible() && !a.chat.tasks.open());
    assert_eq!(unsafe { GetFocus() },focus);
    assert!(a.chat.tasks.pending().is_some());
    unsafe { SendMessageW(draft,WM_IME_ENDCOMPOSITION,None,None); }
    a.draw(hwnd).unwrap();
    assert!(!commands::composing(draft) && !visible() && a.chat.tasks.inline());
    assert_eq!(a.draft.text(),"还在组字");
}

#[test]
fn narrow_question_leaves_history_searchable_and_long_review_keeps_controls() {
    for agent in ["Claude","Gemini","Codex"] {
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.switch(true);
        match agent {
            "Claude"=>assert!(a.create_project(Permission::Review)),
            "Gemini"=>assert!(a.new_gemini()),
            _=>a.review_thread(),
        }
        let scale=unsafe { GetDpiForWindow(hwnd) } as f32/96.;
        unsafe { SetWindowPos(hwnd,None,0,0,(472.*scale) as i32,(828.*scale) as i32,SWP_NOZORDER|SWP_NOMOVE|SWP_NOACTIVATE).unwrap(); }
        let mut history=History::default();
        history.begin("核对改动",agent);
        history.append("## 运行结果\n已核对 **三个文件** 和 `cargo test` 的结果。\n> 只修改测试目录。\n| 文件 | 结果 |\n| --- | --- |\n| sample.txt | 通过 |\n~~~diff\n- 旧内容\n+ 新内容\n~~~\n");
        for i in 0..5 {
            history.operation(crate::history::operation::Operation::local(&i.to_string(),"Bash",format!("检查第 {} 个文件 · {}",i+1,"长指令".repeat(15)),State::Passed,"pwd","ok"));
        }
        history.finish(false);
        a.reader=Reader::new(history);
        a.draft.replace("不要发送");
        a.paste_text("测试正文\n".repeat(20)).unwrap();
        let draft=a.draft.text();
        a.chat.busy=true;
        let (q,h)=question();
        a.chat.tasks.push(q.clone(),h);
        a.draw(hwnd).unwrap();
        assert!(a.chat.tasks.inline());
        let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
        let press=|a:&mut App,x:f32,y:f32|click(a,hwnd,(x*a.scale) as i32,(y*a.scale) as i32);
        a.show_search();
        a.search.replace("文件");
        a.event(hwnd,WM_KEYDOWN,WPARAM(13),LPARAM(0));
        while a.reader.searching() { a.reader.search_slice(); }
        assert_eq!(a.reader.selected(),"文件");
        let count=a.reader.search_count().unwrap();
        assert!(count.1>=5);
        a.draw(hwnd).unwrap();
        let (l,r)=a.search_buttons(w).unwrap();
        press(&mut a,r-12.,54.);
        assert_eq!(a.reader.search_count(),Some((2,count.1)));
        press(&mut a,l+12.,54.);
        assert_eq!(a.reader.search_count(),Some(count));
        a.draw(hwnd).unwrap();
        a.answer.replace("回答保留");
        a.event(hwnd,SUBMIT,WPARAM(0),LPARAM(0));
        assert!(!a.chat.tasks.queue[0].sending);
        let top=h-FOOT-COMPOSER;
        press(&mut a,w-68.,top-20.);
        a.draw(hwnd).unwrap();
        assert!(!a.chat.tasks.answering() && !a.files.empty());
        assert_eq!(a.draft.text(),draft);
        a.click_bar(40.,w);
        assert_eq!(a.answer.text(),"回答保留");
        assert!(a.chat.tasks.resolve(&q.key()));
        let mut preview=History::default();
        for i in 0..500 { preview.line(Kind::Add,&format!("+ 第 {i} 行修改")); }
        let req=Request::local_approval("7","file",true);
        a.chat.tasks.push(req,preview);
        a.click_bar(40.,w);
        a.draw(hwnd).unwrap();
        a.chat.tasks.reader().unwrap().tail();
        a.draw(hwnd).unwrap();
        press(&mut a,66.,top+18.);
        a.draw(hwnd).unwrap();
        assert!(matches!(a.chat.tasks.queue[0].reply(),Some(Reply::Accept)));
        assert!(!a.chat.tasks.queue[0].sending);
        press(&mut a,66.,top+55.);
        assert!(matches!(a.chat.tasks.queue[0].reply(),Some(Reply::Decline)));
        assert_eq!(a.draft.text(),draft);
        a.chat.tasks.finish();
        a.chat.busy=false;
        a.reader.jump(0);
        a.draw(hwnd).unwrap();
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
}

#[test]
fn gemini_native_approval_keeps_draft_and_stops_queue_on_decline() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    assert!(a.new_gemini());
    a.chat.busy=true;
    a.draft.replace("这条不要自动发出");
    a.toggle_queue();
    assert!(a.chat.queued());
    let r=Request::local_approval("7","cmd",false);
    let mut h=crate::protocol::Preview::default();
    h.line(crate::protocol::Line::Code,"pwd");
    let (rx,send)=a.chat.gemini.as_mut().unwrap().simulated_turn("输出代号");
    a.chat.last_reply=Some(String::new());
    send(crate::codex::Event::Request(r.clone(),h));
    a.poll(hwnd);
    assert!(!a.chat.queued() && a.chat.has_spare());
    a.draw(hwnd).unwrap();
    let y=(a.size.1 as f32/a.scale-FOOT-COMPOSER) as i32;
    let scale=a.scale;
    let w=a.size.0 as f32/scale;
    let top=a.size.1 as f32/scale-FOOT-a.composer(a.size.1 as f32/scale);
    let (_,area @ [x,t,width,height])=a.input_layout(w,top).buttons().find(|v|v.0==composer::Input::Main).unwrap();
    let (cx,cy)=(x+width/2.,t+height/2.);
    assert_eq!(a.control_at(w,a.size.1 as f32/scale,cx,cy),Some(area));
    click(&mut a,hwnd,(cx*scale) as i32,(cy*scale) as i32);
    assert!(a.chat.tasks.answering());
    a.draw(hwnd).unwrap();
    click(&mut a,hwnd,(80.*scale) as i32,((y+58) as f32*scale) as i32);
    assert_eq!(a.chat.tasks.queue[0].answers[0].choice,Some(1));
    a.event(hwnd,WM_KEYDOWN,WPARAM(13),LPARAM(0));
    assert!(rx.try_recv().is_err());
    a.reply(false);
    a.reply(false);
    let (tag,choice)=rx.try_recv().unwrap();
    assert!(r.matches(&tag) && matches!(choice,Reply::Decline) && rx.try_recv().is_err());
    send(crate::codex::Event::Denied("已拒绝".into()));
    send(crate::codex::Event::Resolved(r.key()));
    send(crate::codex::Event::Done);
    a.poll(hwnd);
    assert!(!a.chat.busy && !a.chat.tasks.can_continue() && a.chat.tasks.pending().is_none() && !a.chat.unread);
    assert!(a.chat.backup_drafts().any(|d|d.0=="这条不要自动发出"));
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn duplicate_and_expired_request_events_do_not_replace_a_new_answer() {
    let mut tasks=Tasks::default();
    let (old,h)=question();
    tasks.push(old.clone(),h);
    tasks.push(old.clone(),History::default());
    assert_eq!(tasks.items().count(),1);
    assert!(tasks.resolve(&old.key()));
    let (current,h)=question();
    tasks.push(current.clone(),h);
    tasks.queue[0].answers[0].text="新回答".into();
    assert!(!tasks.resolve(&old.key()));
    assert_eq!(tasks.items().next().unwrap().0,current.id);
    assert_eq!(tasks.queue[0].answers[0].text,"新回答");
    assert!(tasks.resolve(&current.clone().key()));
    assert!(!tasks.resolve(&current.key()));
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
        assert!(request.matches(&app.chat.tasks.queue[0].request.key()));
        assert_eq!(app.answer.text(),answer);
        assert!(!app.chat.tasks.queue[0].sending);
    }
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn approval_pages_read_in_english_too() {
    crate::language::set(true);
    let cases=[("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"pwd","cwd":"C:/","reason":"Check","networkApprovalContext":{"host":"example.com"}}"#),
        ("item/fileChange/requestApproval",r#"{"turnId":"t","itemId":"c","grantRoot":"C:/"}"#),
        ("item/permissions/requestApproval",r#"{"turnId":"t","itemId":"c","cwd":"C:/","permissions":{"network":{"enabled":true},"fileSystem":{"read":["C:/a"],"write":["C:/b"]}}}"#)];
    for (method,data) in cases {
        for row in sample_request(method,data).1.rows { assert!(!row.text.chars().any(|c|c>'\u{2fff}'),"{}",row.text); }
    }
    crate::language::set(false);
}

#[test]
fn approval_choices_stay_outside_long_diffs_and_respect_deny_only() {
    let mut tasks=Tasks::default();
    let mut history=History::default();
    for _ in 0..500 { history.line(Kind::Add,"新增一行"); }
    let req=Request::local_approval("7","file",true);
    tasks.push(req.clone(),history);
    tasks.view=View::Request;
    tasks.pick_approval(70.,20.,456.);
    assert!(matches!(tasks.queue[0].reply(),Some(Reply::Accept)));
    tasks.pick_approval(70.,58.,456.);
    assert!(matches!(tasks.queue[0].reply(),Some(Reply::Decline)));
    tasks.resolve(&req.key());
    let (req,h)=sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"x","command":"pwd","cwd":"C:/example","additionalPermissions":{}}"#);
    tasks.push(req,h);
    tasks.view=View::Request;
    tasks.pick_approval(70.,20.,456.);
    assert!(tasks.queue[0].reply().is_none());
    tasks.pick_approval(70.,58.,456.);
    assert!(matches!(tasks.queue[0].reply(),Some(Reply::Decline)));
}

#[test]
fn compact_task_labels_fit_the_same_bounds_as_their_hit_areas() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let mut clipped=Vec::new();
    for en in [false,true] {
        crate::language::set(en);
        for large in [false,true] {
            let m=Metrics::for_size(large);
            SIZE.set(m);
            a.fonts=Rc::new(Fonts::from_metrics(m).unwrap());
            for kind in 0..4 {
                let t=&mut a.chat.tasks;
                *t=Tasks::default();
                match kind {
                    0=>{ let (q,h)=question(); t.push(q,h); t.queue[0].index=1; }
                    1=>{ t.ask_relay(400,"说明".into(),"确认".into()); t.queue[0].cancel_until=Some(Instant::now()+std::time::Duration::from_secs(10)); }
                    2=>t.ask_edit(401,"a.txt".into(),History::default()),
                    _=>{ let (q,h)=approval(); t.push(q,h); },
                }
                let (q,h)=question();
                t.push(q,h);
                t.plan(Plan { steps:vec![("验证".into(),"inProgress".into())],explanation:String::new() });
                t.view=View::Request;
                if kind==2 {
                    t.queue[0].sending=true;
                    assert!(t.approvals(300.,0.).next().is_none());
                    t.queue[0].sending=false;
                }
                let t=&a.chat.tasks;
                for w in [300.,340.,375.,420.,464.,536.] {
                    let mut fit=|text:&str,width:f32,font|unsafe {
                        let layout=a.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),font,1000.,100.).unwrap();
                        let mut size=Default::default();
                        layout.GetMetrics(&mut size).unwrap();
                        if size.width+4.>width { clipped.push(format!("{text} ({:.0}/{width}) @ {w}",size.width)); }
                    };
                    let bar=t.bar_layout(w);
                    let width=bar.request.end-bar.request.start;
                    fit(&t.pending_label(width).unwrap(),width,&a.fonts.caption);
                    for (_,label,[_,_,width,_]) in t.approvals(w,0.) { fit(label,width-34.,&a.fonts.single_bold); }
                    for (hit,[_,_,width,_]) in a.input_layout(w,0.).buttons() {
                        fit(t.queue[0].action_label(hit,width).unwrap(),width,&a.fonts.action);
                    }
                }
            }
        }
    }
    crate::language::set(false);
    SIZE.set(METRICS);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
    clipped.sort();
    clipped.dedup();
    assert!(clipped.is_empty(),"{clipped:?}");
}

#[test]
fn narrow_task_bar_keeps_every_action_reachable() {
    let mut tasks=Tasks::default();
    let (q,h)=question();
    tasks.push(q,h);
    let (q,h)=approval();
    tasks.push(q,h);
    tasks.view=View::Request;
    for plan in [false,true] {
        if plan { tasks.plan(Plan { steps:vec![("验证".into(),"inProgress".into())],explanation:String::new() }); }
        for w in [300.,320.,350.,375.,420.,464.,530.,536.,750.] {
            let hit=tasks.bar_controls(w);
            assert_eq!(hit.len(),3+usize::from(plan),"{w} {hit:?}");
            let mut end=0.;
            for &[left,_,width,_] in &hit {
                assert!(width>=50. && left>=end && left+width<=w,"{w} {hit:?}");
                end=left+width+4.;
            }
        }
    }
}

#[test]
fn short_question_uses_only_its_rows_and_no_empty_heading_separator() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.review_thread();
    a.chat.busy=true;
    let (q,h)=sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","questions":[
        {"id":"pick","header":"  ","question":"选哪一个？","options":[{"label":"第一个"}]}]}"#);
    a.chat.tasks.push(q,h);
    a.draw(hwnd).unwrap();
    assert!(a.chat.tasks.inline());
    assert_eq!(a.chat.tasks.queue[0].reader.history.text(0),"问题 1 / 1");
    let h=a.size.1 as f32/a.scale;
    let height=a.chat.tasks.question_height();
    assert!((68. ..160.).contains(&height),"{height}");
    assert!(a.chat.tasks.queue[0].reader.following());
    let bottom=h-FOOT-a.composer(h)-BAR;
    let scale=a.scale;
    click(&mut a,hwnd,(80.*scale) as i32,((bottom-25.)*scale) as i32);
    assert_eq!(a.chat.tasks.queue[0].answers[0].choice,Some(0));
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn dragging_a_long_question_never_moves_the_chat_or_submits_an_answer() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.review_thread();
    a.chat.busy=true;
    a.reader=Reader::new(History::demo(30));
    a.chat.tasks.ask_relay(400,"请补充".into(),"长问题\n".repeat(100));
    a.draw(hwnd).unwrap();
    assert!(a.chat.tasks.inline());
    a.answer.replace("未提交的回答");
    let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
    let bottom=h-FOOT-a.composer(h)-BAR;
    let top=bottom-a.chat.tasks.question_height();
    let drag=|a:&mut App,msg,y:f32|{
        let lp=LPARAM((((y*a.scale) as i32)<<16 | ((w-6.)*a.scale) as i32) as isize);
        a.event(hwnd,msg,WPARAM(0),lp);
        a.draw(hwnd).unwrap();
    };
    let first=a.reader.top_row();
    assert_eq!(a.chat.tasks.queue[0].reader.top_row(),None);
    drag(&mut a,WM_LBUTTONDOWN,top+7.);
    drag(&mut a,WM_MOUSEMOVE,bottom+10.);
    assert!(a.chat.tasks.queue[0].reader.following());
    assert_eq!(a.reader.top_row(),first);
    drag(&mut a,WM_MOUSEMOVE,top-5.);
    assert_eq!(a.chat.tasks.queue[0].reader.top_row(),None);
    assert_eq!(a.answer.text(),"未提交的回答");
    assert!(!a.chat.tasks.queue[0].sending);
    a.chat.tasks.close();
    drag(&mut a,WM_MOUSEMOVE,bottom+10.);
    drag(&mut a,WM_LBUTTONUP,bottom+10.);
    assert_eq!(a.reader.top_row(),first);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn navigate_requests_without_sending_or_losing_the_draft() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.review_thread();
    assert_eq!(app.chat.access,Permission::Review);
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
    let top=y-BAR as i32-app.chat.tasks.question_height() as i32;
    press(&mut app,90,top+86);
    assert_eq!(app.chat.tasks.queue[0].answers[0].choice,Some(0));
    press(&mut app,w-190,y+20);
    app.draw(hwnd).unwrap();
    assert_eq!(app.chat.tasks.queue[0].index,1);
    app.answer.replace("中文和表情 😀");
    app.chat.tasks.edit_changed();
    press(&mut app,347,y-20);
    app.draw(hwnd).unwrap();
    assert!(cmd.matches(&app.chat.tasks.queue[0].request.key()));
    assert!(app.chat.tasks.queue[0].reply().is_none());
    assert!(app.chat.tasks.resolve(&cmd.key()));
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
    assert!(app.chat.tasks.resolve(&q.key()));
    app.chat.tasks.finish();
    app.chat.tasks.record(State::Declined);
    app.chat.tasks.record(State::Failed);
    assert!(app.chat.tasks.summary().contains("1 项失败 · 1 项已拒绝"));
    app.chat.busy=false;
    press(&mut app,w-68,y-20);
    app.draw(hwnd).unwrap();
    press(&mut app,w-190,y+20);
    assert_eq!(app.draft.text(),"下一条未发草稿");
    assert!(!app.chat.busy && !app.chat.tasks.open());
    app.fresh(false);
    assert!(app.chat.access==Permission::Read && !app.chat.tasks.available());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
