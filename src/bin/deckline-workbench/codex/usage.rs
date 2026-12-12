//! 同一份服务端用量，实时事件用驼峰字段，本地记录用下划线。最近一次请求和会话累计分开保存。
use super::{Event,field,request};
use crate::json::{Json,quote};
use std::{collections::HashSet,process::ChildStdin,time::{Duration,Instant}};
#[cfg(test)]
mod tests;

#[derive(Clone,Default,PartialEq,Debug)]
pub struct Settings {
    pub model: String,
    pub effort: String,
}

impl Settings {
    pub fn from_thread(v:&Json) -> Self {
        Self { model:field(v,"model").into(),effort:v.get("reasoningEffort").str().unwrap_or_else(||field(v,"effort")).into() }
    }

    pub fn overrides(&self) -> String {
        if self.model.is_empty() { return String::new() }
        let mut fields=format!(r#","model":{}"#,quote(&self.model));
        if !self.effort.is_empty() { fields+=&format!(r#","effort":{}"#,quote(&self.effort)); }
        fields
    }
}

#[derive(Clone,Debug)]
pub struct Model {
    pub text_only: bool,
    pub name: String,
    pub id: String,
    pub efforts: Vec<String>,
    pub default: String,
}

impl Model {
    fn parse(v:&Json) -> Option<Self> {
        let id=field(v,"model");
        if id.is_empty() || v.get("hidden").bool() { return None }
        let name=field(v,"displayName");
        let mut efforts=Vec::new();
        for entry in v.get("supportedReasoningEfforts").arr() {
            let value=field(entry,"reasoningEffort");
            if !value.is_empty() && !efforts.iter().any(|e|e==value) { efforts.push(value.to_owned()); }
        }
        let default=field(v,"defaultReasoningEffort");
        let modes=v.get("inputModalities").arr();
        let text_only=!modes.is_empty() && modes.iter().all(|m|m.str()==Some("text"));
        Some(Self { text_only,id:id.into(),name:if name.is_empty() { id } else { name }.into(),efforts,default:default.into() })
    }
}

#[derive(Default,Clone,Debug,PartialEq)]
pub struct Usage {
    pub context: Option<u64>,
    pub window: Option<u64>,
    pub input: Option<u64>,
    pub cached: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub total: Option<u64>,
}

fn number(v:&Json) -> Option<u64> {
    v.num().filter(|n|n.is_finite() && *n>=0. && n.fract()==0.).map(|n|n as u64)
}

impl Usage {
    pub fn parse(v:&Json) -> Option<Self> {
        let get=|v:&Json,live:&str,saved:&str| number(v.get(live)).or_else(||number(v.get(saved)));
        let total=if v.get("total")==&Json::Null { v.get("total_token_usage") } else { v.get("total") };
        let last=if v.get("last")==&Json::Null { v.get("last_token_usage") } else { v.get("last") };
        let usage=Self {
            context:get(last,"totalTokens","total_tokens"),window:get(v,"modelContextWindow","model_context_window").filter(|n|*n>0),
            input:get(total,"inputTokens","input_tokens"),cached:get(total,"cachedInputTokens","cached_input_tokens"),
            output:get(total,"outputTokens","output_tokens"),reasoning:get(total,"reasoningOutputTokens","reasoning_output_tokens"),
            total:get(total,"totalTokens","total_tokens"),
        };
        (usage!=Self::default()).then_some(usage)
    }

    pub fn context_percent(&self) -> Option<u64> {
        // 和本机 Codex TUI 的 context_remaining_percent 一致，原始数量单独显示。
        const BASE:u64=12_000;
        let window=self.window?;
        let used=self.context?;
        if window<=BASE { return None }
        let remaining=window.saturating_sub(used.max(BASE));
        Some(100-(remaining as f64*100./(window-BASE) as f64).round() as u64)
    }

    pub fn cache_percent(&self) -> Option<u64> {
        let (input,cached)=(self.input?,self.cached?);
        (input>0 && cached<=input).then(||(cached as f64*100./input as f64).round() as u64)
    }
}

#[derive(Clone,Debug,PartialEq)]
pub struct Window {
    pub minutes: Option<u64>,
    pub remaining: f64,
    pub reset: Option<u64>,
}

impl Window {
    fn parse(v:&Json) -> Option<Self> {
        let used=v.get("usedPercent").num().filter(|n|n.is_finite() && *n>=0.)?;
        Some(Self { minutes:number(v.get("windowDurationMins")).filter(|n|*n>0),remaining:(100.-used).max(0.),
            reset:number(v.get("resetsAt")).filter(|n|*n>0) })
    }
}

#[derive(Default,Debug,Clone)]
pub struct Limits {
    pub primary: Option<Window>,
    pub secondary: Option<Window>,
    pub allowed: Option<bool>,
}

impl Limits {
    pub fn parse(result:&Json) -> Option<Self> {
        let codex=result.get("rateLimitsByLimitId").get("codex");
        let v=if matches!(codex,Json::Obj(_)) { codex } else { result.get("rateLimits") };
        if !matches!(field(v,"limitId"),"codex"|"") { return None }
        let allowed=match result.get("ordinaryUsageAllowed") { Json::Bool(b)=>Some(*b),_=>None };
        let (primary,secondary)=(Window::parse(v.get("primary")),Window::parse(v.get("secondary")));
        if primary.is_none() && secondary.is_none() && allowed.is_none() { return None }
        Some(Self { primary,secondary,allowed })
    }

    pub fn merge(&mut self,update: Self) {
        if update.primary.is_some() { self.primary=update.primary; }
        if update.secondary.is_some() { self.secondary=update.secondary; }
        if update.allowed.is_some() { self.allowed=update.allowed; }
    }
}

#[derive(Default)]
pub struct LastTurn {
    pub settings: Settings,
    pub tokens: Option<Usage>,
    pub duration: Option<u64>,
}

impl LastTurn {
    pub fn record(&mut self,obj:&Json) {
        let p=obj.get("payload");
        match (field(obj,"type"),field(p,"type")) {
            ("turn_context",_) => {
                let settings=Settings::from_thread(p);
                if !settings.model.is_empty() { self.settings=settings; }
            }
            ("event_msg","token_count") => if let Some(u)=Usage::parse(p.get("info")) { self.tokens=Some(u); },
            ("event_msg","task_started") => self.duration=None,
            ("event_msg","task_complete") => self.duration=number(p.get("duration_ms")),
            _ => {}
        }
    }
}

// 只有打开面板或手动刷新时才查询。三项分别返回，不让额度接口阻塞模型选择或发送。
#[derive(Default)]
pub(super) struct Inspect {
    pub requested: bool,
    pub deadline: Option<Instant>,
    models: Option<usize>,
    config: Option<usize>,
    limits: Option<usize>,
    rows: Vec<Model>,
    cursors: HashSet<String>,
}

impl Inspect {
    pub fn schedule(&mut self) {
        self.requested=true;
        self.deadline=Some(Instant::now()+Duration::from_secs(30));
    }

    // 接口无响应时只结束这一次查询，保留正在运行的会话和已收到的数据。
    pub fn expire(&mut self,emit:&impl Fn(Event)) {
        if self.requested || self.limits.is_some() { emit(Event::Limits(None)); }
        *self=Self::default();
        emit(Event::Inspected);
    }

    pub fn start(&mut self,out:&mut ChildStdin,seq:&mut usize,cwd:&str) -> Result<(),String> {
        self.requested=false;
        self.cursors.clear();
        self.rows.clear();
        *seq+=1;
        self.config=Some(*seq);
        request(out,*seq,"config/read",&format!(r#"{{"includeLayers":false,"cwd":{}}}"#,quote(cwd)))?;
        *seq+=1;
        self.models=Some(*seq);
        request(out,*seq,"model/list",r#"{"includeHidden":false,"limit":100}"#)?;
        *seq+=1;
        self.limits=Some(*seq);
        request(out,*seq,"account/rateLimits/read",r#"{"excludeResetCreditDetails":true}"#)
    }

    pub fn handle(&mut self,out:&mut ChildStdin,seq:&mut usize,id:usize,result:&Json,error:bool,emit:&impl Fn(Event)) -> Result<bool,String> {
        if self.config==Some(id) {
            self.config=None;
            let cfg=result.get("config");
            emit(Event::Defaults(Settings { model:field(cfg,"model").into(),effort:field(cfg,"model_reasoning_effort").into() }));
        } else if self.limits==Some(id) {
            self.limits=None;
            emit(Event::Limits(Limits::parse(result)));
        } else if self.models==Some(id) {
            for model in result.get("data").arr().iter().filter_map(Model::parse) {
                if !self.rows.iter().any(|old|old.id==model.id) { self.rows.push(model); }
            }
            let next=field(result,"nextCursor");
            if !error && !next.is_empty() && self.cursors.insert(next.to_owned()) {
                *seq+=1;
                self.models=Some(*seq);
                request(out,*seq,"model/list",&format!(r#"{{"cursor":{},"includeHidden":false,"limit":100}}"#,quote(next)))?;
            } else {
                self.models=None;
                emit(Event::Models(std::mem::take(&mut self.rows)));
            }
        } else { return Ok(false) }
        if self.models.is_none() && self.config.is_none() && self.limits.is_none() {
            self.deadline=None;
            emit(Event::Inspected);
        }
        Ok(true)
    }
}
