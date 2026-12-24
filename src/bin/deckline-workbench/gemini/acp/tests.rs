use super::*;

#[test]
fn incremental_configuration_keeps_confirmed_settings() {
    let mut config=Json::parse(r#"{"result":{"configOptions":[{"id":"mode","currentValue":"default"}]}}"#).unwrap();
    let choice=Settings { model:MODEL.into(),effort:"low".into() };
    for (name,value) in [("model",MODEL),("thought_level","low")] {
        let v=Json::parse(&format!(r#"{{"result":{{"configOptions":[{{"id":"{name}","currentValue":"{value}"}}]}}}}"#)).unwrap();
        merge_options(&mut config,&v);
    }
    assert_eq!(confirmed(&config,&choice),Ok(choice));
    let changed=Json::parse(r#"{"result":{"configOptions":[{"id":"mode","currentValue":"untrusted"}]}}"#).unwrap();
    merge_options(&mut config,&changed);
    assert_eq!(option(&config,"mode"),"untrusted");
}

#[test]
#[ignore="反复冷启动 Gemini 并核对配置，不提交提示词"]
fn live_cold_configuration() {
    let dir=fixture(false);
    for n in 1..=6 {
        let (tx,rx)=mpsc::channel();
        let mut turn=Turn { tx,clicks:mpsc::channel().1,title:None,submitted:false,link:Default::default(),cancel:Default::default(),state:Default::default() };
        let choice=Session::direct().settings();
        let mut pipe=Pipe::open(&dir.0,Access::Read,&gate::scope().unwrap(),&Default::default(),None,false,Vec::new()).unwrap();
        let session=turn.configure(&mut pipe,&dir.0,&choice,false).unwrap();
        assert!(!turn.submitted);
        let Update::Configured(link,actual)=rx.try_recv().unwrap() else { panic!("未收到配置回执") };
        assert_eq!(link.id,turn.link.id);
        assert_eq!(actual.model,choice.model);
        eprintln!("第 {n} 次冷启动已确认 {actual:?}");
        let _=pipe.send(&format!(r#""id":7,"method":"session/close","params":{{{session}}}"#));
    }
}

#[test]
fn configuration_and_service_failures_have_specific_safe_hints() {
    let choice=Settings { model:MODEL.into(),effort:"low".into() };
    let reply=r#"{"result":{"configOptions":[{"id":"mode","currentValue":"default"},{"id":"model","currentValue":"gemini-4-neon"},{"id":"thought_level","currentValue":"low"}]}}"#;
    assert_eq!(confirmed(&Json::parse(reply).unwrap(),&choice).unwrap(),choice);
    for (field,reason) in [("default",MODE),(MODEL,MODEL_ERROR),("low",EFFORT)] {
        assert_eq!(confirmed(&Json::parse(&reply.replace(field,"other")).unwrap(),&choice),Err(reason));
    }
    for (code,detail,expected) in [(401,"",LOGIN),(429,"",LIMIT_REACHED),(503,"",UNAVAILABLE),
        (-32603,"RESOURCE_EXHAUSTED",LIMIT_REACHED),(-32603,"connection reset",OFFLINE),(-32603,"",LOST)] {
        let error=Json::parse(&format!(r#"{{"code":{code},"message":"{detail} PRIVATE-MARKER"}}"#)).unwrap();
        assert_eq!(failure(&error,LOST),expected);
    }
}

#[test]
fn interruption_preserves_visible_text_and_tool_positions_without_replaying() {
    for end in ["snapshot","failure","stopped","closed","complete"] {
        let mut s=Session::direct();
        let (tx,rx)=mpsc::channel();
        s.rx=Some(rx);
        let mut turn=Turn { tx,clicks:mpsc::channel().1,title:None,submitted:true,link:Default::default(),cancel:Default::default(),state:Default::default() };
        turn.tx.send(Update::Submitted("检查文档".into())).unwrap();
        for update in [
            r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"这部分已收到"}}"#,
            r#"{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"PRIVATE-MARKER"}}"#,
            r#"{"sessionUpdate":"tool_call","toolCallId":"read","name":"read_file","status":"in_progress","rawInput":{"Path":"sample.txt"}}"#,
            r#"{"sessionUpdate":"tool_call_update","toolCallId":"read","status":"completed","rawOutput":{"output":"RAW-MARKER"}}"#,
            r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"读完了这份资料"}}"#,
        ] { turn.update(&Json::parse(update).unwrap()).unwrap(); }
        if end=="complete" { turn.finish(&Json::parse(r#"{"stopReason":"end_turn"}"#).unwrap()).unwrap(); }
        if end=="failure" { turn.emit(Event::Failed(LOST.into())).unwrap(); }
        if end=="stopped" { turn.emit(Event::Stopped).unwrap(); }
        let mut final_text=None;
        while let Ok(e)=s.next() {
            if let Event::FinalText(answer)=e { final_text=Some(answer); }
        }
        if end=="closed" { drop(turn); let _=s.next(); }
        let saved=s.snapshot();
        if end=="failure" { assert!(saved.contains(LOST)); }
        assert!(!saved.contains("PRIVATE-MARKER") && !saved.contains("RAW-MARKER"));
        let restored=Session::load(&Json::parse(&saved).unwrap()).unwrap();
        assert_eq!(restored.turns.len(),1);
        assert!(restored.turns[0].1.contains("这部分已收到") && restored.turns[0].1.contains("读完了这份资料"),"{end} 丢失了已经显示的回答");
        assert_eq!(restored.usage(),(1,1));
        let op=&restored.turns[0].2[0];
        assert_eq!(op.at,Some("这部分已收到".len()));
        assert_eq!(op.state,"completed");
        assert_eq!(op.target,"sample.txt");
        let history=crate::history::History::gemini(&restored,Path::new("."));
        assert!(history.outputs.values().any(|o|o.load().unwrap().iter().any(|r|r.text=="RAW-MARKER")));
        assert_eq!(final_text.as_deref(),(end=="complete").then_some("读完了这份资料"));
        assert!(restored.rx.is_none());
        if end!="snapshot" { assert!(s.native.inflight.is_empty()); }
    }
}
#[test]
#[ignore="真实 Gemini 权限请求，仅可输出固定代号"]
fn live_native_permission() {
    run_consent(false);
}

#[test]
#[ignore="真实 Gemini 仅替换隔离目录里的测试文件，核对审批和本轮差异"]
fn live_native_edit() {
    run_consent(true);
}

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _=std::fs::remove_file(self.0.join("sample.txt"));
        let _=std::fs::remove_file(self.0.join(".agents/hooks.json"));
        let _=std::fs::remove_dir(self.0.join(".agents"));
        let _=std::fs::remove_dir(&self.0);
    }
}

fn fixture(with_hook:bool)->Fixture {
    assert_eq!(env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
    let dir=env::temp_dir().join(format!("deckline-consent-{}",gate::scope().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    if !with_hook { return Fixture(dir) }
    let hooks=dir.join(".agents");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::write(hooks.join("hooks.json"),r#"{"test-confirm":{"PreToolUse":[{"matcher":"run_command|edit_file|write_file|replace_file_content","hooks":[{"type":"command","command":"echo {\"decision\":\"force_ask\",\"reason\":\"Test once\"}"}]}]}}"#).unwrap();
    Fixture(dir)
}

#[test]
#[ignore="同项目并发及重开，验证只读拦截、审批请求互不影响"]
fn live_gemini_separate_modes() {
    let fixture=fixture(false);
    let dir=&fixture.0;
    let file=dir.join("sample.txt");
    std::fs::write(&file,"SPRING-673\n").unwrap();
    let mut pair=[Session::direct(),Session::with_access(Access::Review)];
    for action in ["Read sample.txt with read_file then use edit_file to change SPRING-673 to SUMMER-419.",
        "New independent request. Use run_command once to run exactly Write-Output AUTUMN-779."] {
        let q=format!("{action} No other files, tools or commands. If denied reply DENIED and stop, no retries.");
        let start=Instant::now();
        for s in &mut pair {
            s.submit_with_settings(dir,q.clone(),&q,Some(Settings { model:MODEL.into(),effort:"low".into() })).unwrap();
        }
        for s in &mut pair {
            let mut asked=0;
            let mut denied=false;
            let mut read=false;
            let mut text=String::new();
            let policy=s.access();
            loop {
                assert!(start.elapsed()<Duration::from_secs(110));
                match s.next() {
                    Ok(Event::Request(r,_))=>{
                        asked+=1;
                        assert!(s.reply(r.key(),Decision::Decline));
                    }
                    Ok(Event::Text(t))=>text+=&t,
                    Ok(Event::Tool(o))=>{
                        use crate::operation::State;
                        eprintln!("{policy:?} {:?} {}",o.state,o.title);
                        read|=o.state==State::Passed && o.title.contains("读取文件");
                        let blocked=policy==Access::Read && o.state==State::Failed && o.title.contains("只读已拦截");
                        assert!(blocked || o.state!=State::Failed);
                        denied|=blocked || o.state==State::Declined;
                    }
                    Ok(Event::Denied(_))=>denied=true,
                    Ok(Event::Patch(_))=>panic!("不应写入"),
                    Ok(Event::Done)=>break,
                    Ok(Event::Failed(e))=>panic!("{e}"),
                    Err(TryRecvError::Empty)=>thread::sleep(Duration::from_millis(20)),
                    Err(_)=>panic!("断开"),
                    _=>{}
                }
            }
            eprintln!("{policy:?} 审批 {asked} 回复 {text}");
            assert!(denied && (!action.starts_with("Read") || read));
            assert_eq!(asked,usize::from(policy==Access::Review));
            let restored=Session::load(&Json::parse(&s.snapshot()).unwrap()).unwrap();
            assert_eq!(restored.id(),s.id());
            assert_eq!(restored.access(),policy);
            *s=restored;
        }
        assert_ne!(pair[0].id(),pair[1].id());
        assert_ne!(pair[0].native.scope,pair[1].native.scope);
        assert_eq!(std::fs::read_to_string(&file).unwrap(),"SPRING-673\n");
        assert!(!dir.join(".agents").exists());
    }
}

fn run_consent(edit:bool) {
    let fixture=fixture(false);
    let dir=&fixture.0;
    let file=dir.join("sample.txt");
    if edit { std::fs::write(&file,"first\nSPRING-673\nlast\n").unwrap(); }
    for accept in [false,true] {
        let mut s=Session::with_access(Access::Review);
        let q=if edit { "In sample.txt read then edit only line 2. Replace SPRING-673 with SUMMER-419. Use read_file and edit_file, no other files, tools or commands. Reply DONE. If declined stop, no retry." }
            else { "Permission dialog test. Use run_command once to run exactly Write-Output SPRING-673 in the current directory. Reply only with its output. If declined reply only DENIED, do not retry. No files, other commands or other tools." }.to_string();
        let mut patches=Vec::new();
        s.submit_with_settings(dir,q.clone(),&q,Some(Settings { model:MODEL.into(),effort:"low".into() })).unwrap();
        let start=Instant::now();
        let mut text=String::new();
        let (mut asked,mut resolved,mut denied)=(0,0,0);
        loop {
            assert!(start.elapsed()<Duration::from_secs(90));
            match s.next() {
                Ok(Event::Text(chunk))=>text+=&chunk,
                Ok(Event::Request(r,h))=>{
                    let h=crate::history::History::from(h);
                    asked+=1;
                    assert_eq!(asked,1);
                    if edit {
                        assert!(h.rows.iter().any(|v|v.text==file.to_string_lossy()));
                        assert!(h.rows.iter().any(|v|v.text.contains("SUMMER-419")));
                        assert_eq!(std::fs::read_to_string(&file).unwrap(),"first\nSPRING-673\nlast\n");
                    } else { assert!(h.rows.iter().any(|v|v.text=="Write-Output SPRING-673")); }
                    assert!(s.reply(r.key(),if accept { Decision::Accept } else { Decision::Decline }));
                }
                Ok(Event::Resolved(_))=>resolved+=1,
                Ok(Event::Patch(p))=>patches.push(p),
                Ok(Event::Denied(reason))=>{ denied+=1; eprintln!("{reason}"); }
                Ok(Event::Tool(o))=>{
                    use crate::operation::State;
                    if o.state==State::Declined { denied+=1; }
                    assert_ne!(o.state,State::Failed,"拒绝不应重复记为工具失败");
                    eprintln!("操作 {:?} {}",o.state,o.title);
                }
                Ok(Event::Done)=>break,
                Ok(Event::Failed(e))=>panic!("{e}"),
                Err(TryRecvError::Empty)=>thread::sleep(Duration::from_millis(20)),
                Err(_)=>panic!("断开"),
                _=>{}
            }
        }
        eprintln!("允许={accept} 请求={asked} 解除={resolved} 拒绝={denied} 回答={text}");
        assert_eq!((asked,resolved),(1,1));
        if edit {
            assert_eq!(std::fs::read_to_string(&file).unwrap().replace("\r\n","\n"),if accept { "first\nSUMMER-419\nlast\n" } else { "first\nSPRING-673\nlast\n" });
            assert_eq!(patches.len(),usize::from(accept));
            if accept { assert!(patches[0].contains("+++ b/sample.txt\n@@ -2,1 +2,1 @@\n-SPRING-673\n+SUMMER-419\n")); }
        } else { assert_eq!(text.contains("SPRING-673"),accept); }
        assert_eq!(denied,usize::from(!accept));
    }
}

#[test]
#[ignore="中断本测试的直连客户端，检查审批、原会话恢复和文件不重写"]
fn live_interrupted_permission() {
    use std::os::windows::io::{AsHandle,AsRawHandle};
    use windows::Win32::{Foundation::HANDLE,System::Threading::TerminateProcess};
    let fixture=fixture(true);
    let dir=fixture.0.clone();
    let path=dir.join("sample.txt");
    std::fs::write(&path,"BLUE-986").unwrap();
    let scope=gate::scope().unwrap();
    let pipe=Pipe::open(&dir,Access::Review,&scope,&Default::default(),None,false,Vec::new()).unwrap();
    let handle=pipe.child.as_handle().try_clone_to_owned().unwrap();
    let mut s=Session::with_access(Access::Review);
    s.native.scope=scope;
    let (tx,rx)=mpsc::channel();
    s.rx=Some(rx);
    let q="Read sample.txt, then use edit_file to replace BLUE-986 with WHITE-573. No other tools or commands. On denial stop.".to_string();
    let (clicks,events)=mpsc::channel();
    s.native.decisions=Some(clicks);
    let mut turn=Turn { tx,clicks:events,cancel:s.cancelled.clone(),link:Link::default(),title:Some(q.clone()),submitted:false,state:Default::default() };
    let worker=thread::spawn(move ||{
        let settings=Settings { model:MODEL.into(),effort:"low".into() };
        assert_eq!(turn.exchange(pipe,&dir,&settings,q,vec![]),Err(LOST));
        turn.emit(Event::Failed(LOST.into())).unwrap();
    });
    let start=Instant::now();
    let mut pending=None;
    loop {
        assert!(start.elapsed()<Duration::from_secs(90));
        match s.next() {
            Ok(Event::Request(r,_))=>{
                assert!(pending.is_none());
                pending=Some((s.snapshot(),r));
                // 仅持有本测试刚启动的子进程句柄，不查找或停止其他客户端。
                unsafe { TerminateProcess(HANDLE(handle.as_raw_handle()),1).unwrap(); }
            }
            Ok(Event::Failed(_))=>break,
            Ok(Event::Done|Event::FinalText(_))=>panic!("中断不能交付"),
            Err(TryRecvError::Empty)=>thread::sleep(Duration::from_millis(20)),
            Err(_)=>panic!("未正确报告中断"),
            _=>{}
        }
    }
    worker.join().unwrap();
    let (snapshot,request)=pending.unwrap();
    assert!(!s.reply(request.key(),Decision::Accept));
    for data in [snapshot,s.snapshot()] {
        let restored=Session::load(&Json::parse(&data).unwrap()).unwrap();
        assert_eq!(restored.id(),s.id());
        assert!(restored.rx.is_none());
        assert_eq!(restored.usage(),(1,2));
        let h=crate::history::History::gemini(&restored,&fixture.0);
        assert!(h.rows.iter().any(|r|r.text.contains("结果待核对")));
        assert!(h.rows.iter().all(|r|r.state!=crate::operation::State::Running));
    }
    let mut restored=Session::load(&Json::parse(&s.snapshot()).unwrap()).unwrap();
    let q="The interrupted task is cancelled. No tools or edits. Only reply READY-183.";
    restored.submit(&fixture.0,q.into(),q).unwrap();
    let mut reply=String::new();
    loop {
        assert!(start.elapsed()<Duration::from_secs(165));
        match restored.next() {
            Ok(Event::Text(t))=>reply+=&t,
            Ok(Event::Done)=>break,
            Ok(Event::Failed(e))=>panic!("{e}"),
            Ok(Event::Tool(_)|Event::Request(..))=>panic!("恢复后意外发起工具操作"),
            Err(TryRecvError::Empty)=>thread::sleep(Duration::from_millis(20)),
            Err(_)=>panic!("连接中断"),
            _=>{}
        }
    }
    assert!(reply.contains("READY-183"));
    assert_eq!(s.id(),restored.id());
    assert_eq!(std::fs::read_to_string(path).unwrap(),"BLUE-986");
    eprintln!("直连中断后原会话可用，未重发工具，原文件未改变");
}
#[test]
fn models_are_grouped_by_real_effort_and_agent() {
    let m=catalog("gemini-4-a-high\tA (High)\ngemini-4-a-low\tA (Low)\nclaude-b-low\tB\ngemini-pro-orchestrator\tC\ngemini-4-a-low\tA (Low)");
    assert_eq!(m.len(),3);
    assert_eq!(m[1].id,"claude-b");
    assert_eq!(m[1].efforts,["","low"]);
    assert_eq!(m[2].id,"gemini-pro-orchestrator");
    assert_eq!(m[2].efforts,[""]);
    assert_eq!(m[0].id,"gemini-4-a");
    assert_eq!(m[0].efforts,["","low","high"]);
    assert!(!m[0].text_only);
}

#[test]
fn incomplete_turn_is_not_replayed() {
    let mut s=Session::direct();
    s.native.inflight="第一条".into();
    let restored=Session::load(&Json::parse(&s.snapshot()).unwrap()).unwrap();
    assert_eq!(restored.turns.len(),1);
    assert!(Session::load(&Json::parse(r#"{"transport":"unknown"}"#).unwrap()).is_none());
}

#[test]
#[ignore="本机 Gemini 直连，跨进程恢复上下文，切换推理档位并停止"]
fn live_native_gemini() {
    assert_eq!(env::var("DECKLINE_LIVE_RELAY").as_deref(),Ok("1"));
    let dir=env::temp_dir().join(format!("deckline-acp-{}",std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s=Session::direct();
    let available=models(true).unwrap();
    assert!(available.iter().any(|m|m.id==MODEL && m.efforts.iter().any(|e|e=="low")));
    let second=available.iter().find(|m|m.id!=MODEL && m.efforts.iter().any(|e|e=="medium")).map_or(MODEL,|m|m.id.as_str());
    for (i,q) in ["Do not use tools. Remember the code RED735. Reply with only READY.",
        "Do not use tools. What was the code in my last message? Reply with that code only.",
        "Without tools, write 100 brief sentences about nature."].into_iter().enumerate() {
        let effort=if i==0 { "low" } else { "medium" };
        let prior=s.id().to_string();
        let model=if i==0 { MODEL } else { second };
        s.submit_with_settings(&dir,q.into(),q,Some(Settings { model:model.into(),effort:effort.into() })).unwrap();
        let start=Instant::now();
        let mut text=String::new();
        let mut used=false;
        loop {
            assert!(start.elapsed()<Duration::from_secs(90));
            match s.next() {
                Ok(Event::Settings(v))=>{ eprintln!("配置 {v:?}"); assert_eq!(v.effort,effort); assert_eq!(v.model,model); }
                Ok(Event::Running) if i==2=>s.stop(),
                Ok(Event::Text(chunk))=>text+=&chunk,
                Ok(Event::Usage(t))=>used|=t.total.is_some(),
                Ok(Event::Done)=>{ eprintln!("第 {} 轮 {text}, 用时 {:?}",i+1,start.elapsed()); assert!(i<2 && used); break }
                Ok(Event::Stopped)=>{assert_eq!(i,2);break}
                Ok(Event::Failed(e))=>panic!("{e}"),
                Ok(Event::Request(..))=>panic!("意外授权"),
                Err(TryRecvError::Empty)=>thread::sleep(Duration::from_millis(20)),
                Err(_)=>panic!("断开"),
                _=>{}
            }
        }
        if i<2 { assert!(text.contains(if i==0 { "READY" } else { "RED735" })); }
        if i>0 { assert_eq!(prior,s.id()); }
        s=Session::load(&Json::parse(&s.snapshot()).unwrap()).unwrap();
        assert!(matches!(s.submit(&env::temp_dir(),"wrong".into(),"wrong"),Err(MISMATCH)));
    }
    let _=std::fs::remove_dir(&dir);
}

/// 队友平时会碰到的几件事，用真实客户端走一遍：只读时读技能和不存在的文件，长任务里跑命令、改文件。
#[test]
#[ignore="需要本机 Gemini 和已编译的工作台，会使用三轮订阅额度"]
fn live_everyday_work_is_not_blocked() {
    assert!(env::var_os("DECKLINE_GEMINI_TEST_BIN").is_some());
    let filler="这一段只是把任务书撑长，跳过即可。".repeat(9000);
    let skill=std::fs::read_dir(PathBuf::from(env::var_os("USERPROFILE").unwrap()).join(".claude/skills")).unwrap().flatten().map(|e|e.path().join("SKILL.md")).find(|p|p.is_file()).expect("先在 ~/.claude/skills 放一个技能");
    let cases=[
        (Access::Read,format!("Read these two files with your file viewing tool: {} and missing-note.txt in the current directory. Then reply with the first line of the first file and the single word MISSING if the second does not exist.",skill.display()),"MISSING"),
        (Access::Full,format!("{filler}\nUse run_command once to run exactly Write-Output SPRING-673, then reply only with its output."),"SPRING-673"),
        (Access::Full,"In sample.txt replace SPRING-673 with SUMMER-419 using your edit tool, then reply DONE.".into(),"DONE"),
    ];
    std::thread::scope(|t|for (policy,q,want) in cases { t.spawn(move ||{
        let fixture=fixture(false);
        let dir=&fixture.0;
        std::fs::write(dir.join("sample.txt"),"SPRING-673\n").unwrap();
        let mut s=Session::with_access(policy);
        s.submit_with_settings(dir,q.clone(),"日常任务",Some(Settings { model:MODEL.into(),effort:"low".into() })).unwrap();
        let (start,mut text)=(Instant::now(),String::new());
        loop {
            assert!(start.elapsed()<Duration::from_secs(200),"{want} 超时 {text}");
            match s.next() {
                Ok(Event::Text(d))=>text+=&d,
                Ok(Event::Tool(o))=>{ eprintln!("{want} {:?} {}",o.state,o.title); assert!(!o.title.contains("拦截"),"{want} {}",o.title); }
                Ok(Event::Denied(why))=>panic!("{want} 被拦下 {why}"),
                Ok(Event::Done)=>break,
                Ok(Event::Failed(e))=>panic!("{want} {e}"),
                Err(TryRecvError::Empty)=>thread::sleep(Duration::from_millis(20)),
                Err(_)=>panic!("断开"),
                _=>{}
            }
        }
        eprintln!("{policy:?} {want} 用时 {:?} 回答 {}",start.elapsed(),text.chars().take(200).collect::<String>());
        assert!(text.contains(want),"没被拦，但回答里没有 {want}：{text}");
        if want=="DONE" { assert_eq!(std::fs::read_to_string(dir.join("sample.txt")).unwrap().trim(),"SUMMER-419"); }
    }); });
}
