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
fn stop_or_withdrawal_discards_late_success_from_guard() {
    for cancel in [None,Some("ticket")] {
        let (write,lines)=mpsc::channel();
        let (out,_events)=Subscription::default().channel();
        let (tool,ask)=call("Bash",r#"{"command":"pwd"}"#);
        let mut turn=review();
        turn.tool(&tool,&out).unwrap();
        turn.ask(&ask,&write,&out).unwrap();
        let r=turn.pending[0].request.clone();
        assert_eq!(turn.command_to_check(&r.key()).as_deref(),Some("pwd"));
        assert!(turn.command_to_check(&r.key()).is_none());
        turn.answer(&r.key(),Reply::Accept,&write,&out).unwrap();
        turn.cancel(cancel,&out);
        turn.checked(&r.key(),Ok(()),&write,&out).unwrap();
        assert!(lines.try_recv().is_err());
    }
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
fn different_commands_or_unpreviewed_options_cannot_be_approved() {
    let (write,lines)=mpsc::channel();
    let (out,_events)=Subscription::default().channel();
    for input in [r#"{"command":"echo other"}"#,r#"{"command":"pwd","run_in_background":true}"#,r#"{"command":"pwd","extra":1}"#] {
        let mut turn=review();
        let (tool,_)=call("Bash",r#"{"command":"pwd"}"#);
        let (_,ask)=call("Bash",input);
        turn.tool(&tool,&out).unwrap();
        turn.ask(&ask,&write,&out).unwrap();
        assert!(turn.pending.is_empty());
        assert!(lines.try_recv().unwrap().contains("\"deny\""));
    }
}

#[test]
fn changed_file_invalidates_the_original_click_and_keeps_reply_clean() {
    let (write,lines)=mpsc::channel();
    let (out,events)=Subscription::default().channel();
    let mut turn=review();
    let p=turn.project.as_ref().unwrap();
    let path=p.dir.join(format!("deckline-{}.txt",p.id));
    fs::File::create_new(&path).unwrap().write_all(b"before").unwrap();
    let input=format!(r#"{{"file_path":{},"old_string":"before","new_string":"after"}}"#,quote(path.to_str().unwrap()));
    let (tool,ask)=call("Edit",&input);
    turn.tool(&tool,&out).unwrap();
    turn.ask(&ask,&write,&out).unwrap();
    let request=turn.pending[0].request.clone();
    fs::write(&path,"someone else").unwrap();
    turn.answer(&request.key(),Reply::Accept,&write,&out).unwrap();
    let text=fs::read_to_string(&path).unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(text,"someone else");
    assert!(lines.try_recv().unwrap().contains("\"deny\""));
    assert!(!events.try_iter().any(|e|matches!(e,Event::Text(_))));
}

#[test]
fn explicit_null_does_not_turn_an_allow_into_a_denial() {
    let input=Json::parse(r#"{"command":"pwd","timeout":null}"#).unwrap();
    if supported(Path::new("."),"Bash",&input) {
        assert!(allow("a",&input).contains("\"allow\""));
    }
}
