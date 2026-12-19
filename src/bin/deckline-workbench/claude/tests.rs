use super::*;

#[test]
fn project_disables_default_attribution() {
    let mut p=Project::new(&std::env::temp_dir()).unwrap();
    for access in [Access::Read,Access::Review,Access::Full] {
        p.access=access;
        for resume in [false,true] {
            p.resume=resume;
            let hook=std::path::Path::new("C:/Deckline/deckline-host.exe");
            let cmd=command("claude.exe".into(),Some((&p,hook)),&Checks::default(),&Settings::default()).unwrap();
            let args=cmd.get_args().map(|s|s.to_str().unwrap()).collect::<Vec<_>>();
            assert!(args.windows(2).any(|a|a==["--setting-sources",""]));
            assert!(args.contains(&"--strict-mcp-config"));
            assert!(args.windows(2).any(|a|a[0]==(if resume { "--resume" } else { "--session-id" }) && a[1]==p.id));
            assert_eq!(args.contains(&"--restricted"),access!=Access::Full);
            let mode=match access { Access::Read=>"dontAsk",Access::Review=>"default",Access::Full=>"bypassPermissions" };
            assert!(args.windows(2).any(|a|a==["--permission-mode",mode]));
            assert_eq!(args.iter().filter(|a|**a=="--settings").count(),1);
            let settings=Json::parse(args.windows(2).find(|a|a[0]=="--settings").unwrap()[1]).unwrap();
            let attr=settings.get("attribution");
            assert_eq!(attr.get("commit").str(),Some(""));
            assert_eq!(attr.get("pr").str(),Some(""));
            assert_eq!(attr.get("sessionUrl"),&Json::Bool(false));
            assert!(!settings.get("hooks").get("PreToolUse").arr().is_empty());
            assert!(args.windows(2).any(|a|a[0]=="--system-prompt" && a[1].contains("禁止联合署名")));
        }
    }
}

#[test]
#[ignore="需要本机 H12 检查和 DECKLINE_CLAUDE_TEST_BIN。只回放事件，不执行命令"]
fn project_checks_git_messages_independently_of_approval() {
    let dir=std::env::temp_dir();
    let p=Project::new(&dir).unwrap();
    let checks=Checks::load();
    let host=std::env::var_os("DECKLINE_CLAUDE_TEST_BIN").unwrap();
    let data=dir.join(&p.id);
    for (cmd,ok) in [
        (r#"git commit -m "修复 Claude Code 路径""#,true),
        (r#"git commit -m "修正" -m "Co-Authored-By: Claude""#,false),
        (r#"git merge topic -m "由 Gemini 生成""#,false),
        (r#"gh pr create --title "修正" --body "Generated with Claude Code""#,false),
        (r#"glab mr create --title "AI 协助" --description "修正""#,false),
    ] {
        // 逐次确认在同意后执行原有派单守卫。完整权限走真实 Host 的 PreToolUse 入口。
        assert_eq!(checks.guard(&dir,cmd).is_ok(),ok,"{cmd}");
        let event=format!(r#"{{"hook_event_name":"PreToolUse","session_id":{},"permission_mode":"bypassPermissions","tool_name":"Bash","cwd":{},"tool_input":{{"command":{}}}}}"#,
            quote(&p.id),quote(&dir.to_string_lossy()),quote(cmd));
        let mut child=Command::new(&host).arg("--claude-hook").current_dir(&dir).env("DECKLINE_DATA_DIR",&data)
            .env("DECKLINE_CLAUDE_DIR",&dir).env("DECKLINE_CLAUDE_MODE","full").env("DECKLINE_CLAUDE_ID",&p.id)
            .stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(event.as_bytes()).unwrap();
        let out=child.wait_with_output().unwrap();
        assert_eq!(out.status.code(),Some(if ok { 0 } else { 2 }),"{cmd}");
        if !ok { assert!(String::from_utf8_lossy(&out.stderr).contains("H12")); }
    }
    let logs=data.join("Deckline/Workbench/Claude");
    std::fs::remove_file(logs.join(format!("{}.hooks",p.id))).unwrap();
    for folder in logs.ancestors().take(4) { std::fs::remove_dir(folder).unwrap(); }
}

#[test]
fn full_access_rejects_a_mismatched_session_receipt() {
    let mut p=Project::new(&std::env::temp_dir()).unwrap();
    p.access=Access::Full;
    let mut turn=Turn { project:Some(p.clone()),busy:true,..Default::default() };
    let (tx,_rx)=Subscription::default().channel();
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
        // 规则 7：排版引导在系统提示层，不进用户消息。
        assert!(args.windows(2).any(|v|v[0]=="--system-prompt" && v[1].ends_with(crate::protocol::STYLE_GUIDE)));
    }
    // 项目会话三种权限的系统提示末尾同样带排版引导，权限说明本身不变。
    for access in [Access::Read,Access::Review,Access::Full] {
        let prompt=super::project::system_prompt(access);
        assert!(prompt.starts_with("你是 Deckline 里的项目") && prompt.ends_with(crate::protocol::STYLE_GUIDE),"{access:?} {prompt}");
    }
    assert!(super::project::system_prompt(Access::Review).contains("每次 Edit、Write、Bash 和 Agent 都要单独征得用户确认"));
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
                    let h=crate::history::History::from(h);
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
                    assert!(session.reply(request.key(),if i==3 {Reply::Decline} else {Reply::Accept}));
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
    assert!(saved[0].access==Access::Read && crate::history::History::project(&saved[0]).unwrap().questions.len()==4);
    fs::remove_file(path).unwrap();
    fs::remove_dir(project.dir).unwrap();
}

impl Session {
    pub(crate) fn inject(&mut self,events:Vec<Event>) {
        let (tx,_)=mpsc::channel();
        let (pipe,rx)=self.subscription.channel();
        for e in events { pipe.send(e).unwrap(); }
        self.worker=Some(Worker { tx,events:rx,thread:None });
    }
}

#[test]
fn hooks_and_session_start_are_not_replies() {
    let p=Project::new(&std::env::temp_dir()).unwrap();
    let (out,rx)=Subscription::default().channel();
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
        assert_eq!(crate::history::History::project(&project).unwrap().questions.len(),i+1);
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
    let (out,rx)=Subscription::default().channel();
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
        let (out,rx)=Subscription::default().channel();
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
    let (tx,rx)=Subscription::default().channel();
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
        let (out,rx)=Subscription::default().channel();
        let mut turn=Turn { busy:true,..Default::default() };
        let line=format!(r#"{{"type":"result","subtype":"success","stop_reason":"{reason}","result":"文字"}}"#);
        turn.line(&Json::parse(&line).unwrap(),&out).unwrap();
        let events=rx.try_iter().collect::<Vec<_>>();
        assert_eq!(matches!(events.last(),Some(Event::Done)),reason=="end_turn");
    }
}

#[test]
fn stage5_claude_distinguishes_quota_from_context_and_turn_limits() {
    for (message,quota) in [("quota exhausted",true),("You've hit your limit",true),("429 Too Many Requests",true),
        ("context window limit exceeded",false),("max turns limit reached",false)] {
        let (out,rx)=Subscription::default().channel();
        let mut turn=Turn { busy:true,..Default::default() };
        turn.line(&Json::parse(&format!(r#"{{"type":"result","is_error":true,"result":{}}}"#,quote(message))).unwrap(),&out).unwrap();
        let Event::Failed(reason)=rx.try_iter().find(|e|matches!(e,Event::Failed(_))).unwrap() else { panic!() };
        assert_eq!(reason.contains("用量受限"),quota,"{message} -> {reason}");
    }
}

#[test]
fn stop_and_failure_never_complete_a_queued_turn() {
    let (out,rx)=Subscription::default().channel();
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
    let (tx,rx)=Subscription::default().channel();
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
    let (out,rx)=Subscription::default().channel();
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

// 规则 13：本机 Claude Code 2.1.347 实测——stream-json 运行中写入的用户消息不会中断当前回合：
// 工具调用之间写入的并进本回合（只有一个 result），纯文字生成中写入的排在本回合之后（先后两个 result）。
// 开启 --replay-user-messages 后按编号回显，据此确认接收；两种情况都在同一个界面回合里收尾。
#[test]
fn running_steers_are_confirmed_by_their_echo_and_never_end_the_turn_early() {
    let command=command("claude.exe".into(),None,&Checks::default(),&Settings::default()).unwrap();
    assert!(command.get_args().any(|x|x=="--replay-user-messages"));
    let line=steer_message("补一句","u-1");
    assert_eq!(Json::parse(&line).unwrap().get("uuid").str(),Some("u-1"));
    let parse=|s:&str|Json::parse(s).unwrap();
    // 工具之间并入：回显后报接收，同一个 result 收尾。
    let (out,rx)=Subscription::default().channel();
    let mut turn=Turn { busy:true,question:"原问题".into(),steers:vec![("u-1".into(),7,"补一句".into())],..Default::default() };
    turn.line(&parse(r#"{"type":"user","isReplay":true,"uuid":"other","message":{"role":"user","content":"原问题"}}"#),&out).unwrap();
    assert!(rx.try_recv().is_err(),"自己的主消息回显不算追加");
    turn.line(&parse(r#"{"type":"user","isReplay":true,"uuid":"u-1","message":{"role":"user","content":"补一句"}}"#),&out).unwrap();
    assert!(matches!(rx.try_recv(),Ok(Event::Steered(7,true))));
    assert!(turn.question.contains("〔运行中追加〕\n补一句"));
    turn.line(&parse(r#"{"type":"result","subtype":"success","result":"完成"}"#),&out).unwrap();
    assert!(matches!(rx.try_iter().last(),Some(Event::Done)) && !turn.busy);
    // 文字生成中排到之后：第一段如实写出但不收尾，追加的部分回复完才 Done。
    let mut turn=Turn { busy:true,question:"原问题".into(),steers:vec![("u-2".into(),8,"再补".into())],..Default::default() };
    turn.line(&parse(r#"{"type":"result","subtype":"success","result":"第一段"}"#),&out).unwrap();
    let first=rx.try_iter().collect::<Vec<_>>();
    assert!(matches!(first.as_slice(),[Event::Running,Event::Text(t)] if t=="第一段"),"不发 Done");
    assert!(turn.busy && turn.question.is_empty());
    turn.line(&parse(r#"{"type":"user","isReplay":true,"uuid":"u-2","message":{"role":"user","content":"再补"}}"#),&out).unwrap();
    assert!(matches!(rx.try_recv(),Ok(Event::Steered(8,true))) && turn.question=="再补");
    turn.line(&parse(r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"第二段"}}}"#),&out).unwrap();
    turn.line(&parse(r#"{"type":"result","subtype":"success","result":"第二段"}"#),&out).unwrap();
    let rest=rx.try_iter().collect::<Vec<_>>();
    assert!(matches!(rest.as_slice(),[Event::Text(t),Event::Duration(_),Event::FinalText(f),Event::Done] if t=="第二段" && f=="第二段"),"{}",rest.len());
    // 停止时还有没处理的追加：如实报停止，再关闭本次连接，不让它在界面之外继续执行。
    let mut turn=Turn { busy:true,interrupted:Some(Instant::now()),steers:vec![("u-3".into(),9,"x".into())],..Default::default() };
    assert!(turn.line(&parse(r#"{"type":"result","subtype":"success","result":"半"}"#),&out).is_err());
    assert!(matches!(rx.try_iter().last(),Some(Event::Stopped)));
}

// 规则 15：顺便问用的 Claude 临时通道零工具、不持久化、没有派单管道；启动回执里出现任何工具或 MCP 都断开。
#[test]
fn btw_temporary_channel_is_tool_free_and_has_no_dispatch_pipe() {
    let mut cmd=command("claude.exe".into(),None,&Checks::default(),&Settings::default()).unwrap();
    crate::dispatch::Endpoint::configure(&mut cmd,None);
    let args=cmd.get_args().map(|x|x.to_str().unwrap()).collect::<Vec<_>>();
    assert!(args.windows(3).any(|v|v==["--safe-mode","--tools",""]));
    assert!(args.contains(&"--no-session-persistence") && args.contains(&"--strict-mcp-config"));
    assert!(cmd.get_envs().all(|(k,v)|!k.to_str().unwrap().starts_with("DECKLINE_") || v.is_none()),"没有派单管道");
    assert!(Session::new(Default::default()).dispatch.is_none());
    let (tx,_rx)=Subscription::default().channel();
    let init=|tools:&str,mcp:&str|Json::parse(&format!(r#"{{"type":"system","subtype":"init","session_id":"s","tools":{tools},"mcp_servers":{mcp}}}"#)).unwrap();
    assert!(Turn::default().line(&init("[]","[]"),&tx).is_ok());
    assert!(Turn::default().line(&init(r#"["Read"]"#,"[]"),&tx).is_err());
    assert!(Turn::default().line(&init("[]",r#"[{"name":"x"}]"#),&tx).is_err());
    assert!(Turn::default().line(&init("null","[]"),&tx).is_err(),"tools 不是数组不当作空");
    assert!(Turn::default().line(&Json::parse(r#"{"type":"system","subtype":"init","session_id":"s","mcp_servers":[]}"#).unwrap(),&tx).is_err(),"缺 tools");
}

// 规则 17：临时零工具通道在写入第一问之前，先用控制请求和零费用的本地探针拿到明确的证据：
// MCP 状态为空、上下文用量里没有工具，且启动回执里 `tools`、`mcp_servers` 都是明确存在的空数组。确认不了就不发出问题。
#[test]
fn temporary_channel_confirms_no_tools_and_no_mcp_before_the_first_question() {
    let free_ctx=r#"{"type":"control_response","response":{"subtype":"success","request_id":"deckline-gate-tools","response":{"categories":[{"id":"system_prompt","tokens":1746},{"id":"messages","tokens":10}],"mcpTools":[],"toolSearch":{"enabled":false,"reason":"no_tools_in_request"},"agents":[]}}}"#;
    let tool_ctx=r#"{"type":"control_response","response":{"subtype":"success","request_id":"deckline-gate-tools","response":{"categories":[{"id":"system_tools","tokens":1039}],"mcpTools":[],"toolSearch":{"enabled":false,"reason":"mcp_search_unavailable"},"agents":[]}}}"#;
    let free_mcp=r#"{"type":"control_response","response":{"subtype":"success","request_id":"deckline-gate-mcp","response":{"mcpServers":[]}}}"#;
    let busy_mcp=r#"{"type":"control_response","response":{"subtype":"success","request_id":"deckline-gate-mcp","response":{"mcpServers":[{"name":"x"}]}}}"#;
    let init_free=r#"{"type":"system","subtype":"init","session_id":"s","tools":[],"mcp_servers":[]}"#;
    let synthetic=r#"{"type":"assistant","message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"/context isn't available in this environment."}]}}"#;
    let result=r#"{"type":"result","subtype":"success","total_cost_usd":0,"num_turns":0}"#;
    let run=|lines:&[&str]|{
        let (tx,rx)=mpsc::channel();
        let (write,written)=mpsc::channel::<String>();
        let (out,events)=Subscription::default().channel();
        let callback=tx.clone();
        let worker=thread::spawn(move ||pump(rx,&write,&out,None,Arc::new(Checks::default()),callback));
        tx.send(Input::Send("问题正文".into(),"问题".into())).unwrap();
        let first=[0;3].map(|_|written.recv_timeout(Duration::from_secs(2)).unwrap());
        assert!(first[..2].iter().all(|l|l.contains("control_request")) && first[2]==GATE_PROBE && first.iter().all(|l|!l.contains("问题正文")),"先核对，问题暂不写入");
        for l in lines { tx.send(Input::Line(Ok((*l).into()))).unwrap(); }
        let sent=written.recv_timeout(Duration::from_millis(300)).ok();
        let _=tx.send(Input::Close);
        let result=worker.join().unwrap();
        let events=events.try_iter().collect::<Vec<_>>();
        // 核对期间探针的合成回复与结果不转给界面；只有通过时才报「已确认」。
        assert!(events.iter().all(|e|matches!(e,Event::Inspected)),"核对期间没有其他事件");
        assert_eq!(events.len(),usize::from(sent.is_some()));
        (sent,result)
    };
    let (sent,ok)=run(&[free_mcp,free_ctx,init_free,synthetic,result]);
    assert!(sent.is_some_and(|l|l.contains("问题正文")) && ok.is_ok(),"四项都确认后才发出");
    let (sent,_)=run(&[free_mcp,free_ctx,init_free]);
    assert!(sent.is_none(),"探针尚未结束：继续等，不发");
    let (sent,ok)=run(&[free_mcp,tool_ctx,init_free,result]);
    assert!(sent.is_none() && ok==Err(GATE_REFUSED),"有系统工具：不发出并断开");
    let (sent,ok)=run(&[busy_mcp,free_ctx,init_free,result]);
    assert!(sent.is_none() && ok==Err(GATE_REFUSED),"有 MCP：不发出并断开");
    // 启动回执的两项必须是明确存在的空数组：缺失、null、类型不对、非空都不放行。
    for init in [r#"{"type":"system","subtype":"init","mcp_servers":[]}"#,r#"{"type":"system","subtype":"init","tools":[]}"#,
        r#"{"type":"system","subtype":"init","tools":null,"mcp_servers":[]}"#,r#"{"type":"system","subtype":"init","tools":"","mcp_servers":[]}"#,
        r#"{"type":"system","subtype":"init","tools":[],"mcp_servers":{}}"#,r#"{"type":"system","subtype":"init","tools":["Read"],"mcp_servers":[]}"#] {
        let (sent,ok)=run(&[free_mcp,free_ctx,init,result]);
        assert!(sent.is_none() && ok==Err(GATE_REFUSED),"{init}");
    }
    let (sent,ok)=run(&[free_mcp,free_ctx,result]);
    assert!(sent.is_none() && ok==Err(GATE_REFUSED),"探针结束仍没有启动回执");
    let real=r#"{"type":"assistant","message":{"model":"claude-opus","content":[]}}"#;
    let (sent,ok)=run(&[free_mcp,free_ctx,init_free,real]);
    assert!(sent.is_none() && ok==Err(GATE_REFUSED),"探针被送进模型：不发");
    // 字段缺失也不能当作没有工具：工具分类缺计数、缺子代理列表、分类没有编号都不放行。
    let missing=Json::parse(r#"{"categories":[]}"#).unwrap();
    assert!(!tool_free_context(&missing) && !tool_free_mcp(&Json::Null));
    let ctx=|cats:&str,agents:&str|Json::parse(&format!(r#"{{"categories":{cats},"mcpTools":[],"toolSearch":{{"reason":"no_tools_in_request"}}{agents}}}"#)).unwrap();
    assert!(tool_free_context(&ctx(r#"[{"id":"messages","tokens":1}]"#,r#","agents":[]"#)));
    assert!(!tool_free_context(&ctx(r#"[{"id":"system_tools"}]"#,r#","agents":[]"#)),"工具分类缺计数");
    assert!(!tool_free_context(&ctx(r#"[{"id":"system_tools","tokens":"0"}]"#,r#","agents":[]"#)),"计数类型不对");
    assert!(!tool_free_context(&ctx(r#"[{"id":"messages","tokens":1}]"#,"")),"缺子代理列表");
    assert!(!tool_free_context(&ctx(r#"[{"id":"messages","tokens":1}]"#,r#","agents":null"#)));
    assert!(!tool_free_context(&ctx(r#"[{"tokens":1}]"#,r#","agents":[]"#)),"分类没有编号");
}
