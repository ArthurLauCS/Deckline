use super::*;

#[test]
fn context_is_last_request_not_accumulated_or_cached_input() {
    let usage=Usage::parse(&Json::parse(r#"{"last":{"totalTokens":62000},"total":{"totalTokens":920000,"inputTokens":900000,"cachedInputTokens":810000,"outputTokens":20000,"reasoningOutputTokens":8000},"modelContextWindow":112000}"#).unwrap()).unwrap();
    assert_eq!(usage.context_percent(),Some(50));
    assert_eq!(usage.cache_percent(),Some(90));
    assert_eq!(usage.total,Some(920000));
    let history=crate::history::parse(br#"{"type":"turn_context","payload":{"model":"example","effort":"high"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":62000},"total_token_usage":{"total_tokens":920000,"input_tokens":900000,"cached_input_tokens":810000,"output_tokens":20000,"reasoning_output_tokens":8000},"model_context_window":112000}}}
{"type":"event_msg","payload":{"type":"token_count","info":null}}
{"type":"event_msg","payload":{"type":"task_complete","duration_ms":4521}}
{"role":"assistant","content":"answer"}"#.as_slice(),None).unwrap();
    assert_eq!(history.last.settings.model,"example");
    assert_eq!(history.last.settings.effort,"high");
    assert_eq!(history.last.duration,Some(4521));
    assert_eq!(history.last.tokens.as_ref(),Some(&usage));
    assert!(Usage::parse(&Json::Null).is_none());
    let missing=Usage { window:Some(0),input:Some(2),cached:Some(3),..Default::default() };
    assert_eq!((missing.context_percent(),missing.cache_percent()),(None,None));
}

#[test]
fn sparse_windows_preserve_other_periods_without_inventing_a_quota() {
    let mut limits=Limits::parse(&Json::parse(r#"{"ordinaryUsageAllowed":false,"rateLimitsByLimitId":{"codex":{"primary":{"windowDurationMins":10080,"usedPercent":25,"resetsAt":1797652921}}}}"#).unwrap()).unwrap();
    assert_eq!(limits.primary.as_ref().unwrap().remaining,75.);
    assert!(limits.secondary.is_none());
    let update=Json::parse(r#"{"rateLimits":{"limitId":"codex","primary":null,"secondary":{"usedPercent":100.1,"windowDurationMins":300}}}"#).unwrap();
    limits.merge(Limits::parse(&update).unwrap());
    assert_eq!(limits.primary.as_ref().unwrap().minutes,Some(10080));
    assert_eq!(limits.secondary.unwrap().remaining,0.);
    assert_eq!(limits.allowed,Some(false));
    assert!(Limits::parse(&Json::parse(r#"{"rateLimits":{"limitId":"other","primary":{"usedPercent":20}}}"#).unwrap()).is_none());
    assert!(Limits::parse(&Json::parse(r#"{"rateLimits":{"primary":{"usedPercent":null}}}"#).unwrap()).is_none());
}

#[test]
fn models_are_not_hard_coded_and_overrides_are_json_quoted() {
    let j=Json::parse(r#"{"model":"custom\"model","supportedReasoningEfforts":[{"reasoningEffort":"fast"},{"reasoningEffort":"fast"},{"reasoningEffort":"deep"}]}"#).unwrap();
    let model=Model::parse(&j).unwrap();
    assert_eq!(model.efforts,["fast","deep"]);
    let settings=Settings { model:model.id.clone(),effort:model.efforts[0].clone() };
    let wire=Json::parse(&format!(r#"{{"threadId":"a"{}}}"#,settings.overrides())).unwrap();
    assert_eq!(field(&wire,"model"),model.id);
    assert_eq!(field(&wire,"effort"),"fast");
    assert_eq!(Settings::default().overrides(),"");
    assert!(Model::parse(&Json::parse(r#"{"model":"hidden","hidden":true}"#).unwrap()).is_none());
}

#[test]
fn timeout_releases_pending_reads_without_erasing_successful_quota_reads() {
    use std::cell::RefCell;
    let mut lookup=Inspect::default();
    let results=RefCell::new(Vec::new());
    let emit=|e| results.borrow_mut().push(e);
    lookup.schedule();
    lookup.expire(&emit);
    assert!(lookup.deadline.is_none() && !lookup.requested);
    assert!(matches!(&results.borrow()[..],[Event::Limits(None),Event::Inspected]));
    results.borrow_mut().clear();
    lookup.config=Some(3);
    lookup.expire(&emit);
    assert!(matches!(&results.borrow()[..],[Event::Inspected]));
}

#[test]
fn stale_token_events_do_not_cross_turns() {
    let mut t=super::super::Turn { id:"b".into(),..Default::default() };
    let p=Json::parse(r#"{"turnId":"a","tokenUsage":{"last":{"totalTokens":42}}}"#).unwrap();
    assert!(t.notification("thread/tokenUsage/updated",&p).is_none());
    t.id="a".into();
    assert!(matches!(t.notification("thread/tokenUsage/updated",&p),Some(Event::Usage(_))));
}
