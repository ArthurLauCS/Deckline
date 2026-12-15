use super::*;

#[test]
fn full_access_rejects_a_mismatched_session_receipt() {
    let mut p=Project::new(&std::env::temp_dir()).unwrap();
    p.access=Access::Full;
    let mut turn=Turn { project:Some(p.clone()),busy:true,..Default::default() };
    let (tx,_rx)=mpsc::channel();
    for mode in ["default","dontAsk","bypassPermissions"] {
        let j=Json::parse(&format!(r#"{{"type":"system","subtype":"init","session_id":"{}","permissionMode":"{mode}","tools":["Read","Glob","Grep","Write","Edit","Bash","WebFetch","WebSearch"]}}"#,p.id)).unwrap();
        assert_eq!(turn.line(&j,&tx).is_ok(),mode=="bypassPermissions");
    }
    // Claude Code 2.1.347 may omit optional web tools (WebFetch / WebSearch) in Full mode
    for tools in [
        r#"["Task","Bash","Edit","Glob","Grep","Read","WebSearch","Write"]"#,
        r#"["Agent","Bash","Edit","Glob","Grep","Read","Write"]"#,
    ] {
        let j=Json::parse(&format!(r#"{{"type":"system","subtype":"init","session_id":"{}","permissionMode":"bypassPermissions","tools":{tools}}}"#,p.id)).unwrap();
        assert!(turn.line(&j,&tx).is_ok(),"{tools}");
    }
    // Still rejects unauthorized or duplicate tools, and Review mode still rejects WebSearch
    for bad in [
        r#"["Task","Bash","Edit","Glob","Grep","Read","Write","Unexpected"]"#,
        r#"["Task","Agent","Bash","Edit","Glob","Grep","Read","Write"]"#,
        r#"["Read","Read","Glob","Grep","Write","Edit","Bash"]"#,
    ] {
        let j=Json::parse(&format!(r#"{{"type":"system","subtype":"init","session_id":"{}","permissionMode":"bypassPermissions","tools":{bad}}}"#,p.id)).unwrap();
        assert!(turn.line(&j,&tx).is_err(),"{bad}");
    }
    turn.project.as_mut().unwrap().access=Access::Review;
    let j=Json::parse(&format!(r#"{{"type":"system","subtype":"init","session_id":"{}","tools":["Read","Glob","Grep","Write","Edit","Bash","WebSearch"]}}"#,p.id)).unwrap();
    assert!(turn.line(&j,&tx).is_err());
}

#[test]
fn cli_model_and_effort_leave_permissions_and_persistence_alone() {
    for model in models() {
        let choice=Settings { model:model.id.clone(),effort:model.efforts.last().unwrap().clone() };
        let command=command("claude.exe".into(),None,&Checks::default(),&choice).unwrap();
        let args=command.get_args().map(|x|x.to_str().unwrap()).collect::<Vec<_>>();
        assert!(args.windows(4).any(|v|v==["--model",&choice.model,"--effort","max"]));
        assert!(args.windows(3).any(|v|v==["--safe-mode","--tools",""]));
        assert!(args.contains(&"--no-session-persistence"));
    }
    let mut session=Session::default();
    assert!(session.submit_with_settings("测试".into(),"测试",Some(Settings {model:"--model".into(),effort:"high".into()})).is_err());
    assert!(!session.started());
}

#[test]
#[ignore="真实 Claude，仅允许在新建测试目录写入指定文件和执行 pwd"]
fn live_claude_approval() {
    use std::{path::PathBuf,fs};
    let root=PathBuf::from(std::env::var_os("DECKLINE_CLAUDE_FIXTURE").unwrap());
    let mut project=Project::new(&root).unwrap();
    project.dir=root.join(&project.id);
    project.access=Access::Review;
    fs::create_dir(&project.dir).unwrap();
    let path=project.dir.join("sample.txt");
    let mut session=Session::default();
    session.project=Some(project.clone());
    for (i,prompt) in [
        "只用 Write 在当前项目新建 sample.txt，内容只有 ALPHA，不加换行。不要运行命令。完成后只回复 OK。",
        "先 Read 读取 sample.txt，再只用 Edit 把 ALPHA 改为 BRAVO，不加换行。成功后只回复 OK。",
        "仅用 Bash 运行一次 pwd，不加任何其他参数。成功后只回复 OK。",
        "只用 Bash 运行 pwd 一次。如果拒绝就停下，只回复已拒绝。",
    ].into_iter().enumerate() {
        session.send(prompt.into()).unwrap();
        let limit=Instant::now()+Duration::from_secs(75);
        let mut asked=0;
        let mut confirmed=0;
        let mut finished=false;
        let mut diffs=Vec::new();
        loop {
            assert!(Instant::now()<limit);
            match session.next() {
                Ok(Event::Request(request,h))=>{
                    asked+=1;
                    assert_eq!(asked,1);
                    let values=|kind|h.rows.iter().filter(|r|r.kind==kind).map(|r|r.text.as_str()).collect::<Vec<_>>();
                    use crate::history::Kind;
                    if i<2 {
                        assert_eq!(values(Kind::Code),[path.to_str().unwrap()]);
                        assert_eq!(values(Kind::Add),[if i==0 { "ALPHA" } else { "BRAVO" }]);
                        if i==0 { assert!(!path.exists()); }
                        else { assert_eq!(values(Kind::Remove),["ALPHA"]); assert_eq!(fs::read_to_string(&path).unwrap(),"ALPHA"); }
                    } else { assert_eq!(values(Kind::Code),["pwd"]); }
                    println!("{} {}",i+1,request.label());
                    assert!(session.reply(request,if i==3 {Reply::Decline} else {Reply::Accept}));
                }
                Ok(Event::Resolved(_))=>confirmed+=1,
                Ok(Event::Patch(diff))=>diffs.push(diff),
                Ok(Event::Tool(op))=>{
                    println!("{:?} {}",op.state,op.title);
                    if !op.title.starts_with("读取文件") && op.state!=State::Running {
                        assert_eq!(op.state,if i==3 { State::Declined } else { State::Passed });
                        finished=true;
                    }
                }
                Ok(Event::Done)=>break,
                Ok(Event::Closed(e)|Event::Failed(e))=>panic!("{e}"),
                Err(TryRecvError::Disconnected)=>panic!("Claude 意外退出"),
                _=>thread::sleep(Duration::from_millis(12)),
            }
        }
        assert_eq!((asked,confirmed,finished),(1,1,true));
        if i<2 {
            assert_eq!(diffs.len(),1);
            assert!(diffs[0].contains("sample.txt") && diffs[0].contains(if i==0 { "+ALPHA" } else { "+BRAVO" }));
        } else { assert!(diffs.is_empty()); }
        assert_eq!(fs::read_to_string(&path).unwrap(),if i==0 { "ALPHA" } else { "BRAVO" });
        if i==0 { session.sleep(); assert!(session.asleep()); }
    }
    session.shutdown();
    let saved=Project::list(&project.dir);
    assert_eq!(saved.len(),1);
    assert!(saved[0].access==Access::Read && saved[0].history().unwrap().questions.len()==4);
    fs::remove_file(path).unwrap();
    fs::remove_dir(project.dir).unwrap();
}

impl Session {
    pub(crate) fn inject(&mut self,events:Vec<Event>) {
        let (tx,_)=mpsc::channel();
        let (pipe,rx)=mpsc::channel();
        for e in events { pipe.send(e).unwrap(); }
        self.worker=Some(Worker { tx,events:rx,thread:None });
    }
}

#[test]
fn hooks_and_session_start_are_not_replies() {
    let p=Project::new(&std::env::temp_dir()).unwrap();
    let (out,rx)=mpsc::channel();
    let mut turn=Turn { busy:true,project:Some(p.clone()),..Default::default() };
    let init=|id:&str|Json::parse(&format!(r#"{{"type":"system","subtype":"init","session_id":"{id}","tools":["Read","Glob","Grep"]}}"#)).unwrap();
    assert!(turn.line(&init("wrong"),&out).is_err());
    turn.line(&init(&p.id),&out).unwrap();
    for name in ["SessionStart","Stop","SessionEnd","Notification","PermissionRequest"] {
        let line=format!(r#"{{"type":"system","subtype":"hook_response","hook_event":"{name}","outcome":"success"}}"#);
        turn.line(&Json::parse(&line).unwrap(),&out).unwrap();
    }
    assert!(rx.try_recv().is_err() && turn.busy);
    let failed=Json::parse(r#"{"type":"system","subtype":"hook_response","outcome":"error","hook_event":"PreToolUse"}"#).unwrap();
    assert!(turn.line(&failed,&out).is_err());
    assert!(rx.try_recv().is_err());
}

#[test]
#[ignore="真实 Claude，仅读取专用样本，核对钩子、会话休眠与恢复"]
fn live_claude_project() {
    let dir=std::path::PathBuf::from(std::env::var_os("DECKLINE_CLAUDE_FIXTURE").unwrap());
    assert!(std::fs::read_to_string(dir.join("proof.txt")).unwrap().contains("CEDAR-473"));
    let project=Project::new(&dir).unwrap();
    let mut session=Session::default();
    session.project=Some(project.clone());
    let mut tools=Vec::new();
    for (i,prompt) in [
        "请依次使用 Glob 查找 *.txt、Grep 搜索「测试代号」、Read 读取 proof.txt。仅回复文件中的代号。",
        "不要使用任何工具。刚才的代号是什么？只回答代号。"
    ].into_iter().enumerate() {
        session.send(prompt.into()).unwrap();
        let limit=Instant::now()+Duration::from_secs(90);
        let mut reply=String::new();
        loop {
            assert!(Instant::now()<limit);
            match session.next() {
                Ok(Event::Text(t))=>reply+=&t,
                Ok(Event::Tool(op))=>{ println!("{:?} {}",op.state,op.title); if op.state==State::Passed { tools.push(op.title); } },
                Ok(Event::Done)=>break,
                Ok(Event::Closed(e)|Event::Failed(e))=>panic!("{e}"),
                Err(TryRecvError::Disconnected)=>panic!("Claude 意外退出"),
                _=>thread::sleep(Duration::from_millis(10)),
            }
        }
        assert!(reply.contains("CEDAR-473"),"第 {} 轮没有答对代号",i+1);
        assert_eq!(project.history().unwrap().questions.len(),i+1);
        session.sleep();
        assert!(session.asleep() && session.next().is_err());
    }
    session.shutdown();
    let hooks=std::fs::read_to_string(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("Deckline/Workbench/Claude").join(format!("{}.hooks",project.id))).unwrap();
    println!("{hooks}");
    for event in ["SessionStart","UserPromptSubmit","Stop","SessionEnd"] {
        assert_eq!(hooks.lines().filter(|s|s.trim()==event).count(),2,"{event}");
    }
    for name in ["Read","Glob","Grep"] {
        assert!(hooks.contains(&format!("PreToolUse {name}")) && !hooks.contains("PostToolUse"));
    }
    assert!(tools.len()>=3);
}

#[test]
fn prompt_is_one_data_line_even_with_quotes_and_newlines() {
    let text="中文\n\"}\\\r\n--tools";
    let line=message(text);
    assert_eq!(line.lines().count(),1);
    assert_eq!(Json::parse(&line).unwrap().get("message").get("content").str(),Some(text));
}

#[test]
fn only_text_is_visible_and_final_results_do_not_repeat() {
    let mut turn=Turn { busy:true,..Default::default() };
    let (out,rx)=mpsc::channel();
    for line in [
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hidden"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"你好"}}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"你好"}]}}"#,
        r#"{"type":"result","subtype":"success","result":"你好"}"#,
    ] { turn.line(&Json::parse(line).unwrap(),&out).unwrap(); }
    let events=rx.try_iter().collect::<Vec<_>>();
    assert!(matches!(events.as_slice(),[Event::Running,Event::Text(s),Event::Duration(_),Event::FinalText(full),Event::Done] if s=="你好" && full==s));
    assert!(!turn.busy);
    turn.busy=true;
    turn.line(&Json::parse(r#"{"type":"result","subtype":"success","result":"仅最终消息"}"#).unwrap(),&out).unwrap();
    assert!(matches!(rx.try_iter().collect::<Vec<_>>().as_slice(),[Event::Running,Event::Text(s),Event::Duration(_),Event::FinalText(full),Event::Done] if s=="仅最终消息" && full==s));
}

#[test]
fn mode_header_is_hidden_even_across_chunks_and_literal_tags_are_preserved() {
    for (chunks,full,expected) in [
        (&["<think","ing_mode>disabled</thinking_mode>IR","IS"][..],"<thinking_mode>disabled</thinking_mode>IRIS","IRIS"),
        (&[][..],"<thinking_mode>disabled</thinking_mode>完成","完成"),
        (&["<","thing>"][..],"<thing>","<thing>"),
        (&["正文"][..],"正文<thinking_mode>disabled</thinking_mode>","正文<thinking_mode>disabled</thinking_mode>"),
        (&["<think"][..],"<think","<think"),
    ] {
        let mut turn=Turn { busy:true,..Default::default() };
        let (out,rx)=mpsc::channel();
        for s in chunks {
            let line=r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"CHUNK"}}}"#.replace("CHUNK",s);
            turn.line(&Json::parse(&line).unwrap(),&out).unwrap();
        }
        let result=r#"{"type":"result","subtype":"success","result":"FULL"}"#.replace("FULL",full);
        turn.line(&Json::parse(&result).unwrap(),&out).unwrap();
        let mut events=rx.try_iter().collect::<Vec<_>>();
        assert!(matches!(events.pop(),Some(Event::Done)));
        let text=events.into_iter().filter_map(|e|if let Event::Text(s)=e {Some(s)} else {None}).collect::<String>();
        assert_eq!(text,expected);
    }
}

#[test]
fn authoritative_claude_result_survives_changed_stream() {
    let (tx,rx)=mpsc::channel();
    let mut state=Turn { busy:true,running:true,streamed:"前".into(),..Default::default() };
    let result=Json::parse(r#"{"type":"result","subtype":"success","result":"前后"}"#).unwrap();
    state.line(&result,&tx).unwrap();
    assert!(matches!(rx.try_iter().collect::<Vec<_>>().as_slice(),[Event::Text(t),Event::Duration(_),Event::FinalText(full),Event::Done] if t=="后" && full=="前后"));
    let mut state=Turn { busy:true,running:true,streamed:"不同".into(),..Default::default() };
    state.line(&result,&tx).unwrap();
    assert!(matches!(rx.try_iter().collect::<Vec<_>>().as_slice(),[Event::Text(t),Event::Duration(_),Event::FinalText(full),Event::Done] if t.contains("前后") && full=="前后"));
}

#[test]
fn explicit_stop_reason_requires_a_complete_result() {
    for reason in ["end_turn","max_tokens","tool_use","refusal"] {
        let (out,rx)=mpsc::channel();
        let mut turn=Turn { busy:true,..Default::default() };
        let line=format!(r#"{{"type":"result","subtype":"success","stop_reason":"{reason}","result":"文字"}}"#);
        turn.line(&Json::parse(&line).unwrap(),&out).unwrap();
        let events=rx.try_iter().collect::<Vec<_>>();
        assert_eq!(matches!(events.last(),Some(Event::Done)),reason=="end_turn");
    }
}

#[test]
fn stop_and_failure_never_complete_a_queued_turn() {
    let (out,rx)=mpsc::channel();
    let mut turn=Turn { busy:true,interrupted:Some(Instant::now()),..Default::default() };
    let result=Json::parse(r#"{"type":"result","subtype":"success","result":"late"}"#).unwrap();
    turn.line(&result,&out).unwrap();
    turn.line(&result,&out).unwrap();
    assert!(matches!(rx.try_iter().collect::<Vec<_>>().as_slice(),[Event::Stopped]));
    turn.busy=true;
    turn.line(&Json::parse(r#"{"type":"result","subtype":"success","is_error":true,"result":"auth failed"}"#).unwrap(),&out).unwrap();
    assert!(matches!(rx.try_recv(),Ok(Event::Failed(s)) if s.contains("登录")));
    assert!(turn.line(&Json::parse(r#"{"type":"system","subtype":"init","tools":["Read"]}"#).unwrap(),&out).is_err());
}

#[test]
#[ignore="真实 Claude Code，只用固定文字，停止后在原会话发送第二轮"]
fn live_claude_interrupt() {
    let mut session=Session::default();
    session.send("请从一数到一百，每行一个中文数字。".into()).unwrap();
    let mut stopped=false;
    let limit=Instant::now()+Duration::from_secs(60);
    while !stopped {
        let event=session.worker.as_ref().unwrap().events.recv_timeout(limit.saturating_duration_since(Instant::now())).unwrap();
        match event {
            Event::Rerouted(_)=>session.stop(),
            Event::Stopped=>stopped=true,
            Event::Closed(e)|Event::Failed(e)=>panic!("{e}"),
            Event::Done=>panic!("中止请求没有生效"),
            _=>{}
        }
    }
    session.send("只回复 READY-7。".into()).unwrap();
    let mut reply=String::new();
    loop {
        match session.worker.as_ref().unwrap().events.recv_timeout(limit.saturating_duration_since(Instant::now())).unwrap() {
            Event::Text(t)=>reply+=&t,
            Event::Done=>break,
            Event::Closed(e)|Event::Failed(e)=>panic!("{e}"),
            _=>{}
        }
    }
    assert!(reply.contains("READY-7"));
    session.shutdown();
}

#[test]
#[ignore="真实 Claude Code，仅固定测试文字，验证同一临时会话的两轮上下文"]
fn live_claude_two_turns() {
    let mut session=Session::default();
    for (prompt,expected) in [("记住代号 LIME-493。只回复 OK。","OK"),("刚才的代号是什么？只回答代号。","LIME-493")] {
        session.send(prompt.into()).unwrap();
        let mut text=String::new();
        let deadline=Instant::now()+Duration::from_secs(75);
        loop {
            let event=session.worker.as_ref().unwrap().events.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
            match event {
                Event::Text(s)=>text+=&s,
                Event::Done=>break,
                Event::Closed(e)|Event::Failed(e)=>panic!("{e}"),
                _=>{}
            }
        }
        assert!(text.contains(expected),"没有得到预定回复");
    }
    session.shutdown();
}


#[test]
fn native_agent_receipts_and_results_keep_the_requested_scope() {
    let (tx,rx)=mpsc::channel();
    for name in ["Agent","Task"] {
        let mut p=Project::new(&std::env::temp_dir()).unwrap();
        p.access=Access::Full;
        let mut t=Turn { project:Some(p.clone()),busy:true,..Default::default() };
        let init=format!(r#"{{"type":"system","subtype":"init","session_id":"{}","permissionMode":"bypassPermissions","tools":["Read","Glob","Grep","Write","Edit","Bash","WebFetch","WebSearch","{name}"]}}"#,p.id);
        t.line(&Json::parse(&init).unwrap(),&tx).unwrap();
        assert!(t.line(&Json::parse(&init.replace(name,"Unexpected")).unwrap(),&tx).is_err());
        let tool=format!(r#"{{"type":"tool_use","name":"{name}","id":"child","input":{{"subagent_type":"explore","description":"查找调用方","prompt":"检查引用"}}}}"#);
        let tool=Json::parse(&tool).unwrap();
        assert!(approval::supported(&p.dir,name,tool.get("input")));
        t.tool(&tool,&tx).unwrap();
        t.tool(&Json::parse(r#"{"type":"tool_result","tool_use_id":"child","content":[{"text":"找到三处"}]}"#).unwrap(),&tx).unwrap();
        let ops=rx.try_iter().filter_map(|e|if let Event::Tool(op)=e { Some(op) } else { None }).collect::<Vec<_>>();
        assert_eq!(ops.len(),2);
        let mut h=crate::history::History::default();
        for op in ops { assert!(op.title.contains("explore") && op.title.contains("查找调用方")); h.operation(op); }
        let details=h.outputs[&0].load().unwrap();
        for expected in ["检查引用","找到三处"] { assert!(details.iter().any(|r|r.text==expected)); }
        assert!(h.agents.is_empty());
        t.project.as_mut().unwrap().access=Access::Read;
        assert!(t.tool(&tool,&tx).is_err());
    }
}

#[test]
fn context_is_reported_while_running_and_usage_survives_failure() {
    let (out,rx)=mpsc::channel();
    let mut turn=Turn { busy:true,..Default::default() };
    let start=|model:&str,parent:&str|Json::parse(&format!(r#"{{"type":"stream_event","parent_tool_use_id":{parent},"event":{{"type":"message_start","message":{{"model":"{model}","usage":{{"input_tokens":2,"cache_read_input_tokens":30,"cache_creation_input_tokens":8}}}}}}}}"#)).unwrap();
    turn.line(&start("deckline-test-sub",r#""toolu_1""#),&out).unwrap();
    assert!(rx.try_recv().is_err(),"子代理的请求不算主对话上下文");
    turn.line(&start("deckline-test-model","null"),&out).unwrap();
    assert!(matches!(rx.try_recv(),Ok(Event::ClaudeContext(40,0))));
    let failed=r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom","usage":{"input_tokens":2,"output_tokens":5},"modelUsage":{"deckline-test-model":{"contextWindow":1000}}}"#;
    turn.line(&Json::parse(failed).unwrap(),&out).unwrap();
    let events=rx.try_iter().collect::<Vec<_>>();
    assert!(matches!(events.as_slice(),[Event::ClaudeUsage(t),Event::Failed(_)] if t.output==5 && t.context==Some((40,1000))));
    // 窗口大小记住后，下一轮运行中就能算出占比。
    turn.busy=true;
    turn.line(&start("deckline-test-model","null"),&out).unwrap();
    assert!(matches!(rx.try_recv(),Ok(Event::ClaudeContext(40,1000))));
}

#[test]
fn user_defaults_only_take_safe_model_and_known_effort() {
    let pick=|s:&str|user_defaults(&Json::parse(s).unwrap());
    assert_eq!(pick(r#"{"model":"opus","effortLevel":"xhigh"}"#),Settings { model:"opus".into(),effort:"xhigh".into() });
    assert_eq!(pick(r#"{"model":"claude-opus-5-5[1m]"}"#).model,"claude-opus-5-5[1m]");
    assert_eq!(pick(r#"{"model":"--tools","effortLevel":"turbo"}"#),Settings::default());
    assert_eq!(pick(r#"{"model":"opus x"}"#).model,"");
}
