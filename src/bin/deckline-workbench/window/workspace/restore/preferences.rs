use super::*;
use crate::codex::usage::{Settings,Usage};

pub(super) fn meter(c:&chat::Chat)->String {
    let m=&c.meter;
    let settings=c.claude.as_ref().map(|s|s.settings.clone()).or_else(||c.gemini.as_ref().map(|s|s.settings())).unwrap_or_else(||m.last.settings.clone());
    let array=|s:&Settings|format!("[{},{}]",quote(&s.model),quote(&s.effort));
    let u=m.last.tokens.clone().unwrap_or_default();
    let tokens=[u.context,u.window,u.input,u.cached,u.output,u.reasoning,u.total,m.last.duration].map(|n|n.map_or_else(||"null".into(),|n|n.to_string())).join(",");
    format!(r#"{{"current":{},"next":{},"usage":[{tokens}]}}"#,array(&settings),m.next.as_ref().map_or_else(||"null".into(),array))
}

pub(super) fn load(c:&mut chat::Chat,j:&Json) {
    let settings=|name|->Option<Settings>{
        let [model,effort]=j.get(name).arr() else { return None };
        let s=Settings { model:model.str()?.into(),effort:effort.str()?.into() };
        (!s.model.is_empty() && s.model.len()<256 && s.effort.len()<64 && !s.model.starts_with('-') &&
            !s.model.contains(char::is_control) && !s.effort.contains(char::is_control)).then_some(s)
    };
    if let Some(s)=settings("current") {
        if let Some(session)=&mut c.claude { session.settings=s.clone(); }
        c.meter.last.settings=s;
    }
    c.meter.next=settings("next");
    if let [context,window,input,cached,output,reasoning,total,duration]=j.get("usage").arr() {
        let n=|v:&Json|v.num().map(|_|v.u64());
        let tokens=Usage { context:n(context),window:n(window),input:n(input),cached:n(cached),output:n(output),reasoning:n(reasoning),total:n(total) };
        if tokens!=Usage::default() { c.meter.last.tokens=Some(tokens); }
        c.meter.last.duration=n(duration);
    }
}

#[test]
fn usage_and_pending_model_round_trip() {
    let dir=std::env::current_dir().unwrap();
    let mut c=chat::Chat::new(&dir,0);
    c.meter.next=Some(Settings { model:"sample".into(),effort:"high".into() });
    c.meter.last.tokens=Some(Usage { context:Some(0),window:Some(200000),..Default::default() });
    let mut other=chat::Chat::new(&dir,1);
    load(&mut other,&Json::parse(&meter(&c)).unwrap());
    assert_eq!(c.meter.next,other.meter.next);
    assert_eq!(c.meter.last.tokens,other.meter.last.tokens);
}
