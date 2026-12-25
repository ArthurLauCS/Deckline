use super::*;

fn last_fake()->std::rc::Rc<RefCell<Fake>> { FAKES.with_borrow(|f|f.last().unwrap().clone()) }
fn fakes()->usize { FAKES.with_borrow(Vec::len) }
fn feed(events:Vec<Event>) { let f=last_fake(); f.borrow_mut().events.extend(events); }

// 仅显式授权的三家连通性测试。每家只问一个固定代号，独立临时目录，不读工作台现场，不启用派单。
#[test]
#[ignore="调用三个本机账号，各一次固定代号，需设置 DECKLINE_LIVE_THREE 和 DECKLINE_GEMINI_TEST_BIN"]
fn live_three_read_only_codes() {
    use std::time::{Duration,Instant};
    assert_eq!(std::env::var("DECKLINE_LIVE_THREE").as_deref(),Ok("1"));
    assert!(std::env::var_os("DECKLINE_GEMINI_TEST_BIN").is_some_and(|v|std::path::Path::new(&v).is_file()));
    let scratch=crate::config::TempDir(crate::config::temp_path());
    let mut logs=Vec::new();
    let start=Instant::now();
    for (agent,model,effort,code) in [("Codex","gpt-6.3-astra","low","LAKE371"),("Claude","haiku","","PINE642"),("Gemini","gemini-4-neon","low","REEF825")] {
        let dir=scratch.0.join(agent);
        std::fs::create_dir_all(&dir).unwrap();
        let settings=Settings { model:model.into(),effort:effort.into() };
        let mut log=Log::new();
        log.configure(agent,&dir,settings.clone());
        log.channel=Some(Channel::connect(agent,&dir,&settings).unwrap());
        log.ask(format!("仅做连通性测试。不要使用任何工具，只回复 {code}，不加任何标点。"),String::new).unwrap();
        logs.push((log,code,None));
    }
    while start.elapsed()<Duration::from_secs(100) && logs.iter().any(|(log,..)|log.busy()) {
        for (log,_,elapsed) in &mut logs {
            if log.busy() { log.poll(); }
            if !log.busy() && elapsed.is_none() { *elapsed=Some(start.elapsed()); }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let mut passed=true;
    for (mut log,code,elapsed) in logs {
        let result=log.exchanges.last().unwrap();
        let ok=result.state==State::Done && result.answer.trim()==code;
        eprintln!("{} 匹配={} 耗时={:?} 状态={:?}",log.agent,ok,elapsed,result.state);
        passed&=ok;
        if let Some(channel)=log.channel.take() {
            match channel {
                Channel::Codex(c)=>c.shutdown(),
                Channel::Claude(mut c)=>c.shutdown(),
                Channel::Gemini(mut g,_)=>g.shutdown(Instant::now()+Duration::from_secs(3)),
                Channel::Fake(_)=>panic!("未经过本机客户端"),
            }
        }
    }
    assert!(passed);
}

fn app()->(HWND,App) {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    (hwnd,a)
}

fn close(hwnd:HWND,a:App) {
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn review_running_btw_survives_automatic_archive_and_bulk_close() {
    let (hwnd,mut a)=app();
    a.reader.begin("旧会话","Codex");
    a.chat.id="saved".into();
    a.chat.activity.set(1);
    let key=a.chat.key;
    a.open_btw_panel(None,false);
    a.btw_ask("还在回答".into()).unwrap();
    assert!(a.create_slot());
    let keep=a.chat.key;
    assert_eq!(a.auto_archive(1,200_000),0,"顺便问还在回答时不可自动归档");
    a.close_group(keep,sessions::Close::Others);
    assert!(a.info.contains("顺便问"));
    assert_eq!(a.slot(0).key,key);
    a.close_slot(0);
    assert!(a.info.contains("顺便问"));
    assert!(!last_fake().borrow().closed);
    feed(vec![Event::Done]);
    a.btw_poll();
    assert_eq!(a.auto_archive(1,200_000),1);
    close(hwnd,a);
}

#[test]
fn review_btw_drafts_stay_bound_to_the_selected_thread() {
    let (hwnd,mut a)=app();
    a.change_thread("one".into(),String::new(),History::demo(1),false);
    a.chat.btw_draft="第一条的旁聊".into();
    a.change_thread("two".into(),String::new(),History::demo(1),false);
    assert!(a.chat.btw_draft.is_empty(),"不能把上一条会话的旁聊带到新会话");
    a.open_btw_panel(None,false);
    a.draw(hwnd).unwrap();
    a.btw_edit.replace("第二条的旁聊");
    a.change_thread("one".into(),String::new(),History::demo(1),false);
    assert_eq!(a.chat.btw_draft,"第一条的旁聊");
    a.change_thread("two".into(),String::new(),History::demo(1),false);
    assert_eq!(a.chat.btw_draft,"第二条的旁聊");
    close(hwnd,a);
}

#[test]
fn review_close_releases_btw_and_undo_restores_only_its_draft() {
    let (hwnd,mut a)=app();
    let key=a.chat.key;
    a.open_btw_panel(None,false);
    a.draw(hwnd).unwrap();
    a.btw_ask("第一问".into()).unwrap();
    let channel=last_fake();
    feed(vec![Event::Done]);
    a.btw_poll();
    a.btw_edit.replace("第一条未发的旁聊");
    a.close_slot(0);
    a.close_slot(0);
    assert_ne!(a.chat.key,key);
    let released=channel.borrow().closed;
    a.open_btw_panel(None,false);
    a.draw(hwnd).unwrap();
    a.btw_edit.replace("第二条未发的旁聊");
    a.reopen_tab();
    assert_eq!(a.chat.key,key);
    a.open_btw_panel(None,false);
    a.draw(hwnd).unwrap();
    assert_eq!((released,a.btw_edit.text()),(true,"第一条未发的旁聊".into()));
    assert!(a.draft.text().is_empty());
    a.select_slot(0);
    a.open_btw_panel(None,false);
    a.draw(hwnd).unwrap();
    assert_eq!(a.btw_edit.text(),"第二条未发的旁聊");
    close(hwnd,a);
}

fn chat_history()->History {
    let mut h=History::default();
    for n in 0..6 {
        h.begin(&format!("第 {n} 问"),"Codex");
        h.append(&format!("第 {n} 答结论。\n{}\n",format!("细节 {n} ").repeat(400)));
        h.finish(false);
    }
    h
}

// BTW 只经自己的只读通道。主会话的运行、轮次、排队、草稿与正文都不变；首问带快照，追问只发问题，
// 新选区附在下一问前。
#[test]
fn btw_asks_through_its_own_channel_and_leaves_the_main_chat_untouched() {
    let (hwnd,mut a)=app();
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    a.chat.redirect=Some(false);
    a.reader=Reader::new(chat_history());
    a.chat.subject="整理战斗配置".into();
    a.draft.replace("排队的话");
    a.toggle_queue();
    assert!(a.chat.queued());
    a.draft.replace("主草稿");
    let before=(a.chat.turn,a.chat.busy,a.chat.queued(),a.reader.history.rows.len(),a.reader.history.questions.len(),a.chat.relay.live());

    a.open_btw_panel(None,true);
    let d=a.drawer.as_ref().unwrap();
    assert!(d.section==drawer::Section::Btw && !d.relay,"没有协作时只开 BTW 分区");
    a.btw_ask("这段什么意思".into()).unwrap();
    let first=last_fake().borrow().sent[0].clone();
    assert!(first.starts_with(PREAMBLE) && first.contains("当前任务：整理战斗配置") && first.ends_with("问题：这段什么意思"),"{first}");
    assert!(first.contains("第 5 问") && !first.contains("第 2 问"),"只带最近三轮");
    assert!(a.btw[&a.chat.key].busy());
    feed(vec![Event::Running,Event::Text("结论：".into()),Event::Text("是配置表。".into()),Event::Done]);
    assert!(a.btw_poll());
    let log=&a.btw[&a.chat.key];
    assert_eq!((log.exchanges[0].answer.as_str(),&log.exchanges[0].state),("结论：是配置表。",&State::Done));

    // 连续追问：同一条通道，只发问题。
    a.btw_ask("再追问一句".into()).unwrap();
    assert_eq!(fakes(),1);
    assert_eq!(last_fake().borrow().sent[1],"再追问一句");
    feed(vec![Event::FinalText("补充回答".into()),Event::Done]);
    a.btw_poll();
    // 正文新选区附在下一问前。
    a.open_btw_panel(Some("选中的段落".into()),true);
    assert_eq!(a.btw[&a.chat.key].selection.as_deref(),Some("选中的段落"));
    a.btw_ask("它指什么".into()).unwrap();
    assert_eq!(last_fake().borrow().sent[2],"\n选中文字：\n选中的段落\n\n问题：它指什么");
    assert!(a.btw[&a.chat.key].selection.is_none());

    let after=(a.chat.turn,a.chat.busy,a.chat.queued(),a.reader.history.rows.len(),a.reader.history.questions.len(),a.chat.relay.live());
    assert_eq!(before,after,"主会话的轮次、运行、排队与正文不变");
    assert_eq!(a.draft.text(),"主草稿");
    assert!(sent().is_none(),"没有任何消息进主会话");
    // 记录只在内存里：重建抽屉时三问都在，可收起后重看。
    a.close_drawer();
    a.open_btw_panel(None,false);
    let d=a.drawer.as_ref().unwrap();
    let rows=(0..d.btw.history.rows.len()).map(|i|d.btw.history.rows[i].text.clone()).collect::<Vec<_>>().join("\n");
    assert!(rows.contains("这段什么意思") && rows.contains("再追问一句") && rows.contains("它指什么"),"{rows}");
    close(hwnd,a);
}

// 回答一旦调用工具或请求审批就中止并关闭通道，请求一律拒绝；协议行只当文字，不派单。
#[test]
fn tools_and_requests_stop_the_reply_and_dispatch_lines_stay_text() {
    let (hwnd,mut a)=app();
    a.open_btw_panel(None,false);
    a.btw_ask("问一".into()).unwrap();
    let op=crate::history::operation::Operation::local("1","Bash","运行 dir".into(),crate::history::operation::State::Running,"","");
    feed(vec![Event::Text("我先看看".into()),Event::Tool(op)]);
    a.btw_poll();
    let log=&a.btw[&a.chat.key];
    assert!(matches!(&log.exchanges[0].state,State::Blocked(m) if m.contains("中止")),"{:?}",log.exchanges[0].state);
    assert!(last_fake().borrow().closed && !log.busy());
    // 审批请求：拒绝，不执行，再关闭新通道。
    a.btw_ask("问二".into()).unwrap();
    assert_eq!(fakes(),2,"中止后下一问重开通道");
    assert!(last_fake().borrow().sent[0].starts_with(PREAMBLE),"新通道重新带上只读说明与快照");
    let (request,_)=crate::codex::sample_request("item/commandExecution/requestApproval",r#"{"turnId":"t","itemId":"c","command":"del a.txt","cwd":"C:/example"}"#);
    feed(vec![Event::Request(request,crate::protocol::Preview(Vec::new()))]);
    a.btw_poll();
    assert_eq!(last_fake().borrow().refused,1);
    assert!(last_fake().borrow().closed);
    assert!(matches!(&a.btw[&a.chat.key].exchanges[1].state,State::Blocked(_)));
    // 协议行只是文字：抽屉里不出现原样的派单标记，主会话也没有协作。
    a.btw_ask("问三".into()).unwrap();
    feed(vec![Event::FinalText("DECKLINE_DISPATCH 1234 Codex\n请执行".into()),Event::Done]);
    a.btw_poll();
    a.sync_btw();
    let d=a.drawer.as_ref().unwrap();
    assert!((0..d.btw.history.rows.len()).all(|i|!d.btw.history.rows[i].text.contains("DECKLINE_DISPATCH")));
    assert!(!a.chat.relay.live() && !a.chat.busy);
    close(hwnd,a);
}

// 快照带任务主题和最近问答摘要，超出上限截断并注明；选区单独设上限。
#[test]
fn snapshot_is_bounded_and_marks_truncation() {
    let mut h=chat_history();
    let s=snapshot("整理战斗配置",&mut h);
    assert!(s.len()<=LIMIT && s.contains("最近问答摘要") && s.contains("第 5 答结论") && !s.contains("第 1 问"));
    assert!(s.contains("已截断"),"较长回答被截断时注明");
    let huge="长".repeat(20_000);
    let mut h=History::default();
    h.begin(&huge,"Claude");
    h.append(&huge);
    h.finish(false);
    let s=snapshot(&huge,&mut h);
    assert!(s.len()<=LIMIT,"{}",s.len());
    let sel=selection(&"选".repeat(5000));
    assert!(sel.len()<=SELECTION_LIMIT+64 && sel.ends_with("〔选中文字已截断〕"));
    assert!(neutralize("DECKLINE_DISPATCH x").starts_with("DECKLINE·DISPATCH"));
    let mut empty=History::default();
    assert!(snapshot("",&mut empty).starts_with("当前任务：（未命名）"));
}

// 正文选区右键是三项轻量菜单；顺便问带入选区并聚焦 BTW，引用到草稿只追加不发送。
#[test]
fn selection_menu_asks_btw_copies_and_quotes_without_sending() {
    let (hwnd,mut a)=app();
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.reader=Reader::new(chat_history());
    a.draw(hwnd).unwrap();
    let rows=workspace::text_menu_rows(hwnd,a.chat.key,"x");
    assert_eq!(rows.iter().map(|r|r.1).collect::<Vec<_>>(),vec![TextAction::Btw,TextAction::Copy,TextAction::Quote]);
    assert!(rows[0].0.contains("BTW"));
    // 没有选区或点在输入框区域都不弹。
    let body=a.reader.header+40.;
    assert!(a.selection_at(100.,body).is_none());
    a.reader.select_all();
    assert!(a.selection_at(100.,body).is_some_and(|(k,t)|k==a.chat.key && t.contains("第 0 问")));
    let h=a.size.1 as f32/a.scale;
    assert!(a.selection_at(100.,h-10.).is_none());
    a.draft.replace("已有草稿");
    a.text_action(TextAction::Quote,"第一行\n第二行".into());
    assert_eq!(a.draft.text().replace("\r\n","\n"),"已有草稿\n\n> 第一行\n> 第二行\n");
    a.text_action(TextAction::Btw,"选中段落".into());
    assert!(a.drawer.as_ref().is_some_and(|d|d.section==drawer::Section::Btw) && a.btw_focus);
    assert_eq!(a.btw[&a.chat.key].selection.as_deref(),Some("选中段落"));
    a.text_action(TextAction::Copy,"复制的话".into());
    assert!(!a.info.is_empty());
    assert!(sent().is_none() && !a.chat.busy,"三项都不发消息");
    close(hwnd,a);
}

// 带回主对话草稿只追加到主发送方式的草稿，不发送；顺便问模式下先回到主发送方式，BTW 草稿保留。
#[test]
fn bringing_an_answer_back_fills_the_main_draft_only() {
    let (hwnd,mut a)=app();
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    a.chat.redirect=Some(true);
    a.draft.replace("我的改向");
    a.set_mode(steer::Mode::Btw);
    a.draft.replace("还没发的顺便问");
    a.open_btw_panel(None,false);
    a.btw_ask("怎么改".into()).unwrap();
    feed(vec![Event::FinalText("先改配置表".into()),Event::Done]);
    a.btw_poll();
    a.btw_bring_back(0);
    assert_eq!(a.chat.send_mode(),steer::Mode::Steer);
    assert_eq!(a.draft.text().replace("\r\n","\n"),"我的改向\n\n先改配置表");
    assert_eq!(a.chat.compose.drafts[steer::Mode::Btw as usize].0,"还没发的顺便问");
    assert!(sent().is_none() && !a.chat.queued());
    // 未答完的不能带回。
    a.btw_ask("再问".into()).unwrap();
    a.btw_bring_back(1);
    assert_eq!(a.draft.text().replace("\r\n","\n"),"我的改向\n\n先改配置表");
    close(hwnd,a);
}

// 主输入框选「顺便问」发送 → 打开 BTW 并发出，主会话收不到。
#[test]
fn composer_btw_mode_opens_the_panel_and_asks_there() {
    let (hwnd,mut a)=app();
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    a.set_mode(steer::Mode::Btw);
    a.draft.replace("顺便问一下进度");
    a.send_compose();
    assert!(a.draft.text().is_empty());
    assert!(a.drawer.as_ref().is_some_and(|d|d.section==drawer::Section::Btw));
    assert!(last_fake().borrow().sent[0].ends_with("问题：顺便问一下进度"));
    assert!(sent().is_none());
    close(hwnd,a);
}

// Esc 只收起抽屉：主排队与主草稿都不动，BTW 输入框的文字留到下次；点 BTW 输入框不收起覆盖抽屉，点主输入框才收起。
#[test]
fn escape_closes_only_the_drawer_and_the_btw_input_keeps_its_own_draft() {
    let (hwnd,mut a)=app();
    let (client,_emit,_sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    a.chat.redirect=Some(false);
    a.draft.replace("排队的话");
    a.toggle_queue();
    a.draft.replace("主草稿");
    a.open_btw_panel(None,true);
    a.draw(hwnd).unwrap();
    a.btw_edit.replace("BTW 草稿");
    assert!(!a.event(hwnd,EDIT_PRESS,WPARAM(0),LPARAM(a.btw_edit.hwnd.0 as isize)),"点 BTW 输入框不收起");
    assert!(a.drawer.is_some());
    assert!(a.event(hwnd,WM_KEYDOWN,WPARAM(27),LPARAM(0)));
    assert!(a.drawer.is_none());
    assert!(a.chat.queued(),"Esc 不撤回主排队");
    assert_eq!(a.draft.text(),"主草稿");
    assert_eq!(a.btw[&a.chat.key].draft,"BTW 草稿");
    // BTW 的 Enter 只发 BTW。
    a.open_btw_panel(None,true);
    a.draw(hwnd).unwrap();
    assert_eq!(a.btw_edit.text(),"BTW 草稿");
    a.event(hwnd,BTW_SUBMIT,WPARAM(0),LPARAM(0));
    assert!(a.btw_edit.text().is_empty() && a.btw[&a.chat.key].exchanges.len()==1);
    assert_eq!(a.draft.text(),"主草稿");
    assert!(a.chat.queued());
    // Ctrl+B 切换。
    a.toggle_btw();
    assert!(a.drawer.is_none());
    a.toggle_btw();
    assert!(a.drawer.as_ref().is_some_and(|d|d.section==drawer::Section::Btw));
    close(hwnd,a);
}

// Claude 发问前核对零工具，未安装时原样保留问题。
// 通道断开后重开时重新带上只读说明、快照与已有问答。
#[test]
fn claude_checks_tools_and_missing_claude_keeps_the_question() {
    let (hwnd,mut a)=app();
    a.init_claude(None,History::claude());
    let (client,_emit,sent)=crate::codex::Client::local_queue();
    a.chat.client=Some(client);
    a.open_btw_panel(None,true);
    a.draw(hwnd).unwrap();
    NO_CLAUDE.set(true);
    let before=fakes();
    a.btw_edit.replace("没装也别丢");
    a.btw_submit();
    assert_eq!(a.btw_edit.text(),"没装也别丢","发不出时问题保留在 BTW 输入框");
    assert!(a.info.contains("Claude") && fakes()==before && a.btw[&a.chat.key].exchanges.is_empty());
    // 主输入框的顺便问同样保留。
    a.chat.busy=true;
    a.set_mode(steer::Mode::Btw);
    a.draft.replace("主框里的顺便问");
    a.send_compose();
    assert_eq!(a.draft.text(),"主框里的顺便问");
    assert!(a.info.contains("Claude") && sent().is_none());
    NO_CLAUDE.set(false);
    let mut log=Log::new();
    log.ask("q".into(),String::new).unwrap();
    // 通道核对通过之前写着「待确认」。
    assert!(!log.verified && note(false).contains("待确认") && !note(true).contains("待确认"));
    feed(vec![Event::Inspected]);
    assert!(log.poll() && log.verified);
    log.exchanges[0].state=State::Done;
    log.exchanges[0].answer="a".into();
    // 通道断开：下一问重开并补回已有问答，重开的通道回到未确认。
    feed(vec![Event::Closed("断开".into())]);
    log.poll();
    assert!(last_fake().borrow().closed && !log.verified,"断开后不沿用上一条通道的核对结论");
    log.ask("q2".into(),String::new).unwrap();
    assert!(!log.verified);
    let f=last_fake();
    assert!(f.borrow().sent[0].starts_with(PREAMBLE) && f.borrow().sent[0].contains("此前的顺便问：\n问：q\n答：a"),"重开后补回已有问答");
    assert!(note(false).contains("Claude"));
    close(hwnd,a);
}

// 英文界面里发给 AI 的说明、上下文标签和截断说明都是英文，长度仍在上限内。
#[test]
fn english_side_questions_carry_no_chinese_labels() {
    let chinese=|s:&str|s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c));
    crate::language::set(true);
    let mut h=History::default();
    for i in 0..5 {
        h.begin(&format!("question {i}"),"Claude");
        h.append(&"answer ".repeat(400));
        h.finish(false);
    }
    let s=snapshot("",&mut h);
    let mut log=Log::new();
    log.selection=Some(selection(&"picked ".repeat(1000)));
    log.exchanges.push(Exchange { question:"earlier".into(),answer:"DECKLINE_DISPATCH ".repeat(400),state:State::Done });
    let carried=log.carried();
    log.ask("What is this?".into(),||s.clone()).unwrap();
    let sent=last_fake().borrow().sent[0].clone();
    let (first,again)=(pack(Some(preamble()),&s,None,&carried,"q").unwrap(),selection("short"));
    crate::language::set(false);
    assert!(sent.len()<=LIMIT && sent.starts_with(PREAMBLE_EN) && sent.ends_with("\nQuestion: What is this?"),"{sent}");
    for part in ["Current task: (untitled)","question 4\nA: answer","Selected text:\npicked","〔Selected text was cut〕","〔The context above was cut to fit the 12 KB limit〕"] { assert!(sent.contains(part),"{part}\n{sent}"); }
    for part in ["Earlier side questions:\n","(BTW does not dispatch)"] { assert!(first.contains(part),"{part}\n{first}"); }
    assert_eq!(again,"short");
    for text in [sent,first] { assert!(!chinese(&text),"{text}"); }
}

// 最终合包统一不超过 12 KB；问题完整保留，截断处可辨认。
#[test]
fn the_whole_btw_package_stays_within_twelve_kilobytes_and_keeps_the_question() {
    let snapshot="摘".repeat(4000);
    let selection=self::selection(&"选".repeat(5000));
    let carried="旁".repeat(1500);
    let question="这个问题必须完整保留".repeat(20);
    let text=pack(Some(preamble()),&snapshot,Some(&selection),&carried,&question).unwrap();
    assert!(text.len()<=LIMIT,"{}",text.len());
    assert!(text.starts_with(PREAMBLE) && text.ends_with(&format!("问题：{question}")));
    assert!(text.contains(pack_cut()) && text.contains("选中文字："),"截断说明在问题之前");
    assert!(text.find(pack_cut()).unwrap()<text.find("问题：").unwrap());
    // 换通道后补回的旧问答与快照合计也不超。
    let text=pack(Some(preamble()),&"x".repeat(12*1024),None,&"y".repeat(4*1024),"q").unwrap();
    assert!(text.len()<=LIMIT && text.contains(pack_cut()));
    // 追问带新选区同样受限。
    let text=pack(None,"",Some(&"选".repeat(5000)),"","追问").unwrap();
    assert!(text.len()<=LIMIT && text.ends_with("问题：追问"));
    // 放得下时不加截断说明；问题本身过长时不发出。
    let small=pack(Some(preamble()),"当前任务：x\n",Some("一段"),"","q").unwrap();
    assert!(!small.contains(pack_cut()));
    assert!(pack(Some(preamble()),"",None,"",&"长".repeat(5000)).is_err());
    // 首问经 Log 发出时也走同一合包。
    let mut log=Log::new();
    log.selection=Some(selection);
    log.ask(question.clone(),||snapshot.clone()).unwrap();
    let sent=last_fake().borrow().sent[0].clone();
    assert!(sent.len()<=LIMIT && sent.ends_with(&question));
}

// 抽屉宽窗停靠 360–440 DIP，窄窗或双栏覆盖；BTW 的分区、通道名与输入框都在抽屉里，不越界。
#[test]
fn btw_follows_the_active_agent_and_only_overrides_the_side_model() {
    let (hwnd,mut a)=app();
    a.chat.meter.defaults=Settings { model:"host".into(),effort:"high".into() };
    a.chat.meter.models=vec![crate::codex::usage::Model { id:"light".into(),name:"light".into(),efforts:vec!["low".into()],default:"low".into(),text_only:true }];
    a.reader.begin("任务","Codex");
    a.open_btw_panel(None,false);
    a.draw(hwnd).unwrap();
    a.drawer.as_mut().unwrap().settle();
    let key=a.chat.key;
    assert_eq!(a.btw[&key].agent,"Codex");
    assert_eq!(a.btw[&key].settings.model,"host");
    a.btw_ask("问题一".into()).unwrap();
    feed(vec![Event::Inspected,Event::Text("保留的回答".into()),Event::Done]);
    a.btw_poll();
    assert!(!a.btw[&key].verified);
    let frame=a.drawer_frame(a.size.0 as f32/a.scale,a.drawer_bottom(a.size.1 as f32/a.scale)).unwrap();
    let click=|a:&mut App,x:f32,y:f32|{
        let lp=LPARAM((((y*a.scale) as isize)<<16)|(x*a.scale) as isize);
        assert!(a.drawer_pointer(hwnd,WM_LBUTTONDOWN,lp));
        a.drawer_pointer(hwnd,WM_LBUTTONUP,lp);
    };
    let [x,y,..]=frame.families()[0];
    click(&mut a,x+10.,y+8.);
    a.draw(hwnd).unwrap();
    click(&mut a,x+10.,frame.top+40.+drawer::BAR+44.);
    assert_eq!(a.btw[&key].settings.model,"light");
    assert!(last_fake().borrow().closed);
    assert_eq!(a.send_settings().model,"host");
    a.btw_ask("追问".into()).unwrap();
    assert!(last_fake().borrow().sent[0].contains("保留的回答"));
    feed(vec![Event::Done]);
    a.btw_poll();
    a.close_drawer();
    assert!(a.new_gemini());
    assert_ne!(a.chat.key,key);
    a.open_btw_panel(None,false);
    assert_eq!(a.btw[&a.chat.key].agent,"Gemini");
    a.btw_ask("测试".into()).unwrap();
    feed(vec![Event::Denied("blocked".into())]);
    a.btw_poll();
    assert!(last_fake().borrow().closed);
    assert!(matches!(a.btw[&a.chat.key].exchanges[0].state,State::Blocked(_)));
    close(hwnd,a);
}

#[test]
fn btw_controls_fit_docked_and_overlay_drawers() {
    for (w,paired) in [(1040.,false),(1600.,false),(1600.,true),(640.,false),(320.,false)] {
        let f=drawer::frame(w,72.,700.,paired);
        assert_eq!(f.docked,w>=drawer::DOCK && !paired);
        if f.docked { assert!((360. ..=440.).contains(&f.width)); }
        let inside=|r:[f32;4]|r[0]>=f.x && r[0]+r[2]<=f.x+f.width && r[1]>=f.top && r[1]+r[3]<=f.bottom;
        for relay in [false,true] {
            let s=f.sections(relay);
            assert_eq!(s.len(),if relay { 3 } else { 1 });
            assert!(s.iter().all(|(r,_)|inside(*r) && r[0]+r[2]<=f.close()[0]));
            assert!(s.windows(2).all(|p|p[0].0[0]+p[0].0[2]<=p[1].0[0]),"{w}");
        }
        assert!(f.families().into_iter().all(inside));
        let input=f.btw_input();
        assert!(inside(input) && input[2]>=60. && input[1]>f.top+40.+drawer::BAR);
    }
}
