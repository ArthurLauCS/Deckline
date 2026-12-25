use super::*;

#[test]
fn patch_uses_the_approved_snapshot_and_only_reports_successful_writes() {
    let input=Json::parse(r#"{"file_path":"C:/project/src/app.txt","old_string":"old","new_string":"new","replace_all":true}"#).unwrap();
    let diff=patch(Path::new("C:/project"),&input,Some("first\r\nold\r\nsame\r\nold\r\nlast\r\n")).unwrap();
    assert!(diff.contains("+++ b/src/app.txt\n@@ -2,3 +2,3 @@\n-old\n+new\n same\n-old\n+new\n"));
    for failed in [true,false] {
        let mut turn=review();
        let (write,_lines)=mpsc::channel();
        let (out,events)=Subscription::default().channel();
        let p=turn.project.as_ref().unwrap();
        let path=p.dir.join(format!("deckline-{}.txt",p.id));
        let input=format!(r#"{{"file_path":{},"content":"new"}}"#,quote(path.to_str().unwrap()));
        let (tool,ask)=call("Write",&input);
        turn.tool(&tool,&out).unwrap();
        turn.ask(&ask,&write,&out).unwrap();
        let request=turn.pending[0].request.clone();
        turn.answer(&request.key(),Reply::Accept,&write,&out).unwrap();
        let result=Json::parse(&format!(r#"{{"type":"tool_result","tool_use_id":"i","is_error":{failed}}}"#)).unwrap();
        turn.tool(&result,&out).unwrap();
        let patches=events.try_iter().filter_map(|e|if let Event::Patch(d)=e { Some(d) } else { None }).collect::<Vec<_>>();
        if failed { assert!(patches.is_empty()); }
        else { assert_eq!(patches.len(),1); assert!(patches[0].contains("--- /dev/null\n") && patches[0].contains("\n+new\n")); }
    }
}

#[test]
fn direct_write_matches_the_returned_file_before_counting_edits() {
    let mut turn=review();
    turn.project.as_mut().unwrap().access=Access::Full;
    let (out,events)=Subscription::default().channel();
    let (tool,_)=call("Write",r#"{"file_path":"file.txt","content":"new"}"#);
    turn.tool(&tool,&out).unwrap();
    let result=Json::parse(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"i"}]},"tool_use_result":{"filePath":"file.txt","type":"create","content":"new"}}"#).unwrap();
    turn.line(&result,&out).unwrap();
    assert!(events.try_iter().any(|e|matches!(e,Event::Tool(op) if op.edits.lines==Some((1,0)))));
}

fn review()->Turn {
    let mut p=Project::new(&std::env::temp_dir()).unwrap();
    p.access=Access::Review;
    Turn { project:Some(p),busy:true,..Default::default() }
}

fn call(tool:&str,input:&str)->(Json,Json) {
    let use_tool=format!(r#"{{"type":"tool_use","id":"i","name":"{tool}","input":{input}}}"#);
    let request=format!(r#"{{"type":"control_request","request_id":"ticket","request":{{"subtype":"can_use_tool","tool_name":"{tool}","tool_use_id":"i","input":{input}}}}}"#);
    (Json::parse(&use_tool).unwrap(),Json::parse(&request).unwrap())
}

#[test]
fn approval_titles_keep_command_spacing_intact() {
    use crate::protocol::Part;
    let p=Project::new(&std::env::temp_dir()).unwrap();
    let input=Json::parse(r#"{"command":"    echo  hello","timeout":1000}"#).unwrap();
    let h=preview(&p,"Bash",&input,None);
    assert!(matches!(&h.0[0],Part::Line(Kind::Heading,s) if s=="Claude / 运行命令"));
    assert!(matches!(&h.0[2],Part::Line(Kind::Label,s) if s==&format!("启动目录 {}",p.dir.display())));
    assert!(matches!(&h.0[3],Part::Line(Kind::Label,s) if s=="超时 1000 毫秒"));
    assert!(matches!(&h.0[4],Part::Line(Kind::Code,s) if s=="    echo  hello"));
}

// 英文界面里批准页也是英文，命令和文件内容原样。
#[test]
fn approval_pages_read_in_english_too() {
    use crate::protocol::Part;
    crate::language::set(true);
    let p=Project::new(Path::new("C:/")).unwrap();
    let cases=[("Bash",r#"{"command":"pwd","timeout":1000}"#,None),("Edit",r#"{"file_path":"a","old_string":"x","new_string":""}"#,Some("x")),
        ("Edit",r#"{"file_path":"a","old_string":"x","new_string":"y","replace_all":true}"#,Some("x")),("Write",r#"{"file_path":"a","content":"x"}"#,Some("y")),
        ("Write",r#"{"file_path":"a","content":"x"}"#,None),("ExitPlanMode",r#"{"plan":"go"}"#,None),("WebFetch",r#"{"url":"https://example.com"}"#,None)];
    for (tool,input,before) in cases {
        for part in &preview(&p,tool,&Json::parse(input).unwrap(),before).0 {
            if let Part::Line(_,s)=part { assert!(!s.chars().any(|c|c>'\u{2fff}'),"{tool}: {s}"); }
        }
    }
    crate::language::set(false);
}

#[test]
fn stale_or_repeated_choices_cannot_grant_permission() {
    let (write,lines)=mpsc::channel();
    let (out,_events)=Subscription::default().channel();
    let (tool,ask)=call("Bash",r#"{"command":"pwd"}"#);
    let mut turn=review();
    turn.tool(&tool,&out).unwrap();
    turn.ask(&ask,&write,&out).unwrap();
    let stale=Request::local_approval("ticket","i",false);
    turn.answer(&stale.key(),Reply::Accept,&write,&out).unwrap();
    assert!(lines.try_recv().is_err());
    let real=turn.pending[0].request.clone();
    turn.answer(&real.key(),Reply::Decline,&write,&out).unwrap();
    turn.answer(&real.key(),Reply::Accept,&write,&out).unwrap();
    assert!(lines.try_recv().unwrap().contains("\"deny\"") && lines.try_recv().is_err());
    assert_eq!(turn.tools["i"].approved,Some(false));
}

#[test]
fn late_prompt_after_stop_gets_a_denial_without_disconnect() {
    let (write,lines)=mpsc::channel();
    let (out,events)=Subscription::default().channel();
    let (_,ask)=call("Bash",r#"{"command":"pwd"}"#);
    let mut turn=review();
    turn.interrupted=Some(Instant::now());
    turn.ask(&ask,&write,&out).unwrap();
    assert!(lines.try_recv().unwrap().contains("\"deny\""));
    assert!(events.try_recv().is_err() && turn.pending.is_empty());
}

#[test]
fn stop_or_withdrawal_drops_the_prompt() {
    for cancel in [None,Some("ticket")] {
        let (write,lines)=mpsc::channel();
        let (out,_events)=Subscription::default().channel();
        let (tool,ask)=call("Bash",r#"{"command":"pwd"}"#);
        let mut turn=review();
        turn.tool(&tool,&out).unwrap();
        turn.ask(&ask,&write,&out).unwrap();
        let key=turn.pending[0].request.key();
        turn.cancel(cancel,&out);
        turn.answer(&key,Reply::Accept,&write,&out).unwrap();
        assert!(lines.try_recv().is_err());
    }
}

// 任何工具都能确认，参数原样交回；子代理的操作没有先报出来也一样。
#[test]
fn unknown_tools_can_be_approved_with_their_exact_input() {
    let (write,lines)=mpsc::channel();
    let (out,events)=Subscription::default().channel();
    let mut turn=review();
    let input=r#"{"path":"game","options":{"deep":true,"ids":[1,2.5]},"none":null}"#;
    let (_,ask)=call("mcp__studio__run",input);
    turn.ask(&ask,&write,&out).unwrap();
    let Ok(Event::Request(request,h))=events.try_recv() else { panic!() };
    assert!(h.0.iter().any(|p|matches!(p,crate::protocol::Part::Line(_,s) if s=="game")));
    turn.answer(&request.key(),Reply::Accept,&write,&out).unwrap();
    let reply=Json::parse(&lines.try_recv().unwrap()).unwrap();
    let body=reply.get("response").get("response");
    assert_eq!(body.get("behavior").str(),Some("allow"));
    assert_eq!(body.get("updatedInput"),&Json::parse(input).unwrap());
    // 不认识的请求如实回绝，不断开会话。
    turn.ask(&Json::parse(r#"{"type":"control_request","request_id":"r","request":{"subtype":"elicitation"}}"#).unwrap(),&write,&out).unwrap();
    assert!(lines.try_recv().unwrap().contains(r#""subtype":"error""#));
}

#[test]
fn questions_from_claude_use_the_answer_panel() {
    let (write,lines)=mpsc::channel();
    let (out,events)=Subscription::default().channel();
    let mut turn=review();
    turn.project.as_mut().unwrap().access=Access::Full;
    let (tool,ask)=call("AskUserQuestion",r#"{"questions":[{"question":"用哪个库？","header":"库","multiSelect":false,"options":[{"label":"甲","description":"快"},{"label":"乙","description":"小"}]}]}"#);
    turn.tool(&tool,&out).unwrap();
    turn.ask(&ask,&write,&out).unwrap();
    let request=events.try_iter().find_map(|e|if let Event::Request(r,_)=e { Some(r) } else { None }).unwrap();
    let RequestKind::Ask { questions,blocking:true }=&request.kind else { panic!() };
    assert!(questions[0].title=="库" && questions[0].options[1]==("乙".into(),"小".into()) && questions[0].custom);
    turn.answer(&request.key(),Reply::Answer(vec!["乙".into()]),&write,&out).unwrap();
    let reply=Json::parse(&lines.try_recv().unwrap()).unwrap();
    let input=reply.get("response").get("response").get("updatedInput");
    assert_eq!(input.get("answers").get("用哪个库？").str(),Some("乙"));
    assert_eq!(input.get("questions").arr().len(),1);
}
