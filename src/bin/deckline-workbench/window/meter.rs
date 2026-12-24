//! 三种会话共用模型和推理面板。选择只在下次发送时交给当前会话，不修改账号设置。
use super::*;
use crate::codex::usage::{LastTurn,Limits,Model,Settings,Window};

const TOP:f32=HEADER+48.;
const ROW:f32=56.;
const STAT:f32=42.;
mod picker;
pub(super) mod task;
#[cfg(test)]
mod tests;

#[derive(Clone,Copy,Default,PartialEq)]
pub(super) enum Tab {
    #[default]
    Closed,
    Models,
    Effort(usize),
    Usage,
}

#[derive(Default)]
pub(super) struct Meter {
    pub report:task::Report,
    pub step:Option<usize>,
    pub expanded:bool,
    pub missing_baseline:bool,
    pub claude:Option<crate::claude::usage::Stats>,
    pub claude_turn:Option<crate::claude::usage::Tokens>,
    /// 运行中最近一次模型请求的上下文占用和窗口，窗口未知时为 0。
    pub claude_live:Option<(u64,u64)>,
    pub sample:resources::Sample,
    pub tab: Tab,
    pub loading: bool,
    pub models: Vec<Model>,
    pub defaults: Settings,
    pub limits: Limits,
    pub stale: bool,
    pub last: LastTurn,
    pub next: Option<Settings>,
    pub routed: String,
    pub(super) gemini:Option<(usize,usize)>,
    catalog:Option<Receiver<std::result::Result<Vec<Model>,&'static str>>>,
    catalog_error:Option<&'static str>,
    locked:Option<&'static str>,
    checking: Option<Settings>,
    start: Option<Instant>,
    seconds: u64,
    pub(super) top: usize,
    /// 同一个后台只预读一次，换了后台且还没有拿到配置时可以补读。
    primed_by:u32,
    pub(super) waiting:bool,
    /// 阶段 1 规则 8：面板是为首条消息打开的。首轮不给空的「默认」档，有具体档位的模型直接选具体档位。
    pub(super) first:bool,
}

pub(super) fn effort(id:&str) -> &str {
    match id {
        // 阶段 1 规则 8：空档只用于本身没有档位列表的模型，或之后各轮沿用本机会话设置，统一写作「标准/默认」。
        "" => crate::language::tr("标准/默认","Standard/default"),
        "none" => crate::language::tr("关闭","Off"),
        "minimal" => crate::language::tr("极低","Minimal"),
        "low" => crate::language::tr("低","Low"),
        "medium" => crate::language::tr("中","Medium"),
        "high" => crate::language::tr("高","High"),
        "xhigh" => crate::language::tr("超高","Extra high"),
        "max" => crate::language::tr("极限","Max"),
        "ultra" => crate::language::tr("极高","Extra high"),
        "persistent" => crate::language::tr("持续","Persistent"),
        _ => id,
    }
}

fn period(minutes: Option<u64>) -> String {
    match minutes {
        Some(10080) => crate::language::tr("每周","Week").into(),
        Some(n) if n%1440==0 => format!("{}{}",n/1440,crate::language::tr(" 天","d")),
        Some(n) if n%60==0 => format!("{}{}",n/60,crate::language::tr(" 小时","h")),
        Some(n) => format!("{n}{}",crate::language::tr(" 分钟","m")),
        None => crate::language::tr("额度","Quota").into(),
    }
}

fn duration(ms:u64) -> String {
    if ms>=60_000 { format!("{}{}{:02}{}",ms/60_000,crate::language::tr("分","m "),ms/1000%60,crate::language::tr("秒","s")) }
    else if ms<1000 { format!("{ms}{}",crate::language::tr(" 毫秒","ms")) }
    else { format!("{:.1}{}",ms as f64/1000.,crate::language::tr(" 秒","s")) }
}

fn count(n:Option<u64>) -> String {
    n.map_or_else(||"—".into(),|v| {
        let s=v.to_string();
        let mut value=String::new();
        for (i,c) in s.chars().enumerate() {
            if i>0 && (s.len()-i)%3==0 { value.push(','); }
            value.push(c);
        }
        value
    })
}

fn percent(n:Option<u64>) -> String { n.map_or_else(||"—".into(),|v|format!("{v}%")) }

fn remaining(window:&Window) -> String {
    if window.remaining>0. && window.remaining<1. { "<1%".into() }
    else { format!("{:.0}%",window.remaining) }
}

fn capacity(h:f32,row:f32) -> usize { ((h-COMPOSER-FOOT-TOP)/row).max(1.) as usize }

/// 用量入口宽度：窄窗和中等宽度按当前字号实测「圆环 + 上下文 100% + 用量 ›」，偏大字号也不截成「用…」。
pub(super) fn usage_width(w:f32) -> f32 {
    if w>=850. { return 360. }
    let small=crate::style::SIZE.get().small;
    let entry=if w>=600. { crate::language::tr("用量 ›","Usage ›") } else { crate::language::tr("用量","Usage") };
    let need=26.+mono_width(&context_label(w,Some(100)),small).ceil()+6.+6.+mono_width(entry,small)+12.+4.;
    need.max(if w>=600. { 154. } else { 122. }).ceil()
}
/// 模型按钮优先于中间的提示文字：中等宽度下最多 280，宽窗 330，推理档位与下拉箭头能完整显示。
pub(super) fn model_end(w:f32)->f32 { (w-usage_width(w)-toolbar::access_width(w)-team::width(w)-if w>=600. { 84. } else { 18. }).clamp(88.,if w>=1100. { 330. } else { 280. }) }

/// 上下文圆环旁的文字：前缀标签加百分比，未知时显示破折号。一栏很窄时只留百分比，给单人和团队的按钮腾地方。
pub(super) fn context_label(w:f32,value:Option<u64>)->String {
    let value=value.map_or_else(||"—".into(),|v|format!("{v}%"));
    if w<380. { value } else { format!("{} {value}",crate::language::tr("上下文","Ctx")) }
}

/// 面板顶栏按钮按全等宽字宽留位：标签宽加 12 的内边距，至少 46。
fn label_width(labels:&[&str])->f32 {
    labels.iter().map(|s|mono_width(s,crate::style::SIZE.get().action)).fold(0.,f32::max).ceil()+12.
}

fn tabs(w:f32) -> [(std::ops::Range<f32>,&'static str);3] {
    if w<462. {
        // 窄面板依次排开，不写死 56 宽：偏大字号与英文都不截断，也给右侧刷新按钮留出位置。
        let names=[crate::language::tr("模型","Model"),crate::language::tr("用量","Usage"),crate::language::tr("撤销","Undo")];
        let mut x=10.;
        names.map(|name|{
            let width=label_width(&[name]).max(46.);
            let range=x..x+width;
            x+=width+4.;
            (range,name)
        })
    } else if w<560. {
        [(16. ..94.,crate::language::tr("模型","Model")),(102. ..180.,crate::language::tr("用量","Usage")),(188. ..254.,crate::language::tr("撤销","Undo"))]
    } else {
        [(16. ..128.,crate::language::tr("模型与推理","Model")),(136. ..236.,crate::language::tr("用量与额度","Usage")),(244. ..338.,crate::language::tr("撤销选择","Reset"))]
    }
}

impl Meter {
    pub fn claude_caption(&self,w:f32)->String {
        if w>=850. && let Some(s)=&self.claude && s.counted>0 {
            let label=if s.missing>0 { crate::language::tr("已统计","Counted") } else { crate::language::tr("会话","Chats") };
            format!("{} · {label} {} Token ›",self.time(),count(Some(s.total)))
        } else if w>=850. && self.start.is_some() { format!("{} · {}",self.time(),crate::language::tr("用量 ›","Usage ›")) } else { crate::language::tr("用量 ›","Usage ›").into() }
    }

    /// 失败或停止的轮次没有回复可保存，但已消耗的 Token 仍计入本会话合计。
    pub fn count_claude(&mut self) {
        if let Some(stats)=&mut self.claude && let Some(t)=self.claude_turn.take() { stats.add(Some(t)); }
    }

    pub fn open(&self) -> bool { self.tab!=Tab::Closed }
    pub fn close(&mut self) {
        if self.release() { unsafe { let _=ReleaseCapture(); } }
        self.tab=Tab::Closed;
        self.top=0;
    }

    pub fn reset(&mut self,mut last:LastTurn,model:String,next:Option<Settings>) {
        if !model.is_empty() { last.settings.model=model; }
        self.last=last;
        self.report=Default::default();
        self.step=None;
        self.expanded=false;
        self.missing_baseline=false;
        self.next=next;
        self.routed.clear();
        self.checking=None;
        self.start=None;
        self.close();
    }

    pub fn begin(&mut self) { self.begin_at(Instant::now()); }
    /// 阶段 1 规则 8：首轮自动带上的默认配置与手选一样进入核对，服务端回报不同设置时照样提醒。
    /// 测试用：将要实发或刚随首轮发出、等服务回报核对的模型与档位。
    #[cfg(test)]
    pub(super) fn chosen_for_test(&self)->Option<&Settings> { self.next.as_ref().or(self.checking.as_ref()) }

    pub(super) fn expect(&mut self,s:Settings) { if self.checking.is_none() { self.checking=Some(s); } }

    pub fn begin_at(&mut self,start:Instant) {
        self.claude_turn=None;
        self.start=Some(start);
        self.seconds=0;
        self.last.duration=None;
        self.routed.clear();
        if self.next.is_some() { self.checking=self.next.take(); }
        self.close();
    }

    pub fn tick(&mut self) -> bool {
        let Some(start)=self.start else { return false };
        let elapsed=start.elapsed().as_secs();
        if elapsed==self.seconds { return false }
        self.seconds=elapsed;
        true
    }

    pub fn finish(&mut self) {
        if let Some(start)=self.start.take() { self.last.duration.get_or_insert(start.elapsed().as_millis() as u64); }
    }

    // Gemini 在提交问题前先核对设置。核对前中断时，保留所选档位和用户后来做的选择。
    pub fn restore_unconfirmed(&mut self) {
        let pending=self.checking.take();
        if self.next.is_none() { self.next=pending; }
    }

    pub fn confirm(&mut self,actual:Settings) -> bool {
        if actual.model.is_empty() { return false }
        let mismatch=self.checking.take().is_some_and(|requested| requested.model!=actual.model
            || !requested.effort.is_empty() && requested.effort!=actual.effort);
        self.last.settings=actual;
        mismatch
    }

    fn pending(&self) -> Option<(&'static str,&Settings)> {
        if let Some(s)=&self.next { return Some((crate::language::tr("下轮","Next"),s)) }
        self.checking.as_ref().map(|s|(if self.start.is_some() { crate::language::tr("核对中","Checking") } else { crate::language::tr("未确认","Unconfirmed") },s))
    }

    fn time(&self) -> String {
        if self.start.is_some() {
            if self.seconds>=60 { format!("{}{}{:02}{}",self.seconds/60,crate::language::tr("分","m "),self.seconds%60,crate::language::tr("秒","s")) }
            else { format!("{}{}",self.seconds,crate::language::tr(" 秒","s")) }
        } else { self.last.duration.map_or_else(||"—".into(),duration) }
    }

    pub fn text_only(&self) -> bool {
        let model=&self.next.as_ref().unwrap_or_else(||self.current()).model;
        self.models.iter().any(|m|m.id==*model && m.text_only)
    }

    fn current(&self) -> &Settings {
        if self.last.settings.model.is_empty() { &self.defaults } else { &self.last.settings }
    }

    fn effort_for<'a>(&'a self,base:&'a Settings)->&'a str {
        if !base.effort.is_empty() { return &base.effort }
        self.models.iter().find(|m|m.id==base.model).map_or("",|m|m.default.as_str())
    }

    /// 阶段 1 规则 8：推理档位留空表示沿用模型默认档。模型列表已读到时换成具体档位，底栏显示的就是实际生效的档位。
    pub(super) fn effective(&self,base:&Settings)->Settings {
        Settings { model:base.model.clone(), effort:self.effort_for(base).into() }
    }

    fn model_name<'a>(&'a self,id:&'a str)->&'a str {
        self.models.iter().find(|m|m.id==id && (m.name.starts_with("Opus ") || m.name.starts_with("Sonnet ") ||
            m.name.starts_with("Haiku ") || m.name.starts_with("Fable ") || m.name.ends_with(" · agy"))).map_or(id,|m|m.name.as_str())
    }

    fn caption(&self) -> String {
        let (prefix,selected)=self.pending().unwrap_or(("",self.current()));
        if selected.model.is_empty() {
            // 首条消息前正在读取本机配置：写明在读取，不显示空泛占位。
            return if self.loading { crate::language::tr("正在读取模型… ▾","Loading model… ▾") } else { crate::language::tr("模型与推理 ▾","Model ▾") }.into()
        }
        let selected=self.effective(selected);
        format!("{prefix} {} · {} ▾",self.model_name(&selected.model),effort(&selected.effort)).trim_start().to_owned()
    }

    pub(super) fn context(&self)->Option<(u64,u64,u64)> {
        let (used,size)=if let Some(stats)=&self.claude {
            self.claude_live.filter(|l|l.1>0).or_else(||stats.last.and_then(|t|t.context))?
        }
        else {
            let t=self.last.tokens.as_ref()?;
            if self.gemini.is_none() && let Some(percent)=t.context_percent() { return Some((t.context?,t.window?,percent)) }
            (t.context?,t.window?)
        };
        if size==0 { return None }
        Some((used,size,(used.min(size) as f64*100./size as f64).round() as u64))
    }

    /// #7：Claude、Codex 用量页的模型与档位行，与底栏同一口径。首轮显示将要实发的配置（手选的直接算首发值，不另列「下轮」），
    /// 留空的档位按模型目录补成具体档位，确认不了的写明待选；之后的轮次显示当前配置，选了下轮设置时另列一行。
    fn identity_rows(&self) -> Vec<(String,String,u32,Option<f32>)> {
        use crate::language::tr;
        if self.first {
            let shown=self.effective(self.next.as_ref().unwrap_or_else(||self.current()));
            let no_model=shown.model.is_empty() || shown.model.eq_ignore_ascii_case("default");
            let pick=no_model || shown.effort.is_empty();
            return vec![(tr("当前模型","Model").into(),if no_model { tr("请选择模型","Pick a model").into() } else { shown.model.clone() },if no_model { PAL.accent } else { PAL.text },None),
                (tr("推理档位","Effort").into(),if pick { tr("请选档位","Pick a level") } else { effort(&shown.effort) }.into(),if pick { PAL.accent } else { PAL.text },None)]
        }
        let current=self.effective(self.current());
        let mut rows=vec![(tr("当前模型","Model").into(),if current.model.is_empty() { tr("等待服务返回","Waiting").into() }
            else { format!("{} · {} {}",current.model,tr("推理","Effort"),effort(&current.effort)) },PAL.text,None)];
        if let Some((label,next))=self.pending() {
            rows.push((label.into(),format!("{} · {}",next.model,effort(&self.effective(next).effort)),PAL.muted,None));
        }
        rows
    }

    fn overview(&self)->Vec<(String,String,u32,Option<f32>)> {
        let mut rows=self.report.rows(self.expanded);
        rows.extend(self.account_rows());
        rows
    }

    fn account_rows(&self) -> Vec<(String,String,u32,Option<f32>)> {
        let context=if let Some((used,size,n))=self.context() {
            let label=if self.claude.is_some() { crate::language::tr("当前上下文","Context") } else { crate::language::tr("上下文占用","Context") };
            (label.into(),format!("{n}% · {} / {} Token",count(Some(used)),count(Some(size))),PAL.link,Some(n as f32/100.))
        } else if self.claude.is_some() && let Some((used,_))=self.claude_live {
            (crate::language::tr("当前上下文","Context").into(),format!("{} Token · {}",count(Some(used)),crate::language::tr("窗口大小待本轮结束后确认","Window size pending")),PAL.link,None)
        } else { (crate::language::tr("上下文占用","Context").into(),crate::language::tr("未知 · 未收到完整数据","Waiting for usage data").into(),PAL.muted,None) };
        if let Some((turns,tools))=self.gemini {
            // 阶段 1 规则 8：与底栏、模型面板同一口径。首轮按将要实发的配置显示；有具体档位的模型还没选时写明待选，
            // 不把空档显示成「标准/默认」，只有本身没有档位列表的模型才是「标准/默认」。
            let shown=if self.first { self.effective(self.next.as_ref().unwrap_or_else(||self.current())) } else { self.current().clone() };
            let pick=self.first && shown.effort.is_empty() && !self.models.iter().find(|m|m.id==shown.model).is_some_and(|m|m.efforts.iter().all(String::is_empty));
            let level=if pick { crate::language::tr("请选档位","Pick a level") } else { effort(&shown.effort) };
            let mut rows=vec![(crate::language::tr("当前模型","Model").into(),shown.model.clone(),PAL.text,None),
                (crate::language::tr("推理档位","Effort").into(),level.into(),if pick { PAL.accent } else { PAL.text },None),
                context,(crate::language::tr("本轮耗时","Duration").into(),self.time(),PAL.text,None),
                (crate::language::tr("会话记录","History").into(),format!("{turns} {} · {tools} {}",crate::language::tr("轮","turns"),crate::language::tr("次工具调用","tool calls")),PAL.link,None)];
            rows.push((crate::language::tr("剩余额度","Quota left").into(),workspace::quota_summary("Gemini"),PAL.text,None));
            if let Some(t)=&self.last.tokens {
                rows.push((crate::language::tr("缓存命中率","Cache hit rate").into(),percent(t.cache_percent()),PAL.link,None));
                rows.push((crate::language::tr("本轮合计","Turn total").into(),format!("{} Token",count(t.total)),PAL.text,None));
                for (label,n) in [(crate::language::tr("输入","Input"),t.input),(crate::language::tr("读取缓存","Cache read"),t.cached),(crate::language::tr("输出","Output"),t.output),(crate::language::tr("推理","Reasoning"),t.reasoning)] {
                    if let Some(value)=n {
                        rows.push((label.into(),count(n),PAL.link,t.total.filter(|v|*v>0).map(|v|(value as f32/v as f32).min(1.))));
                    }
                }
            } else { rows.push((crate::language::tr("统计范围","Coverage").into(),crate::language::tr("仅统计本会话轮次和工具调用","Turns and tool calls for this chat only").into(),PAL.muted,None)); }
            return rows
        }
        if let Some(stats)=&self.claude {
            let mut rows=vec![context,(crate::language::tr("已统计轮数","Turns counted").into(),format!("{} {}",stats.counted,crate::language::tr("轮","turns")),PAL.text,None),
                (if stats.missing>0 { crate::language::tr("已统计","Counted") } else { crate::language::tr("会话合计","Chat total") }.into(),if stats.counted==0 { "—".into() } else { format!("{} Token",count(Some(stats.total))) },PAL.link,None)];
            if !self.routed.is_empty() { rows.push((crate::language::tr("实际模型","Actual model").into(),self.routed.clone(),PAL.text,None)); }
            if self.start.is_some() { rows.push((crate::language::tr("正在生成","Generating").into(),self.time(),PAL.link,None)); }
            rows.push((crate::language::tr("剩余额度","Quota left").into(),workspace::quota_summary("Claude"),PAL.text,None));
            if let Some(t)=stats.last {
                let input=t.input.saturating_add(t.read).saturating_add(t.write);
                rows.push((crate::language::tr("缓存命中率","Cache hit rate").into(),percent((input>0).then(||t.read.saturating_mul(100)/input)),PAL.link,None));
                rows.push((crate::language::tr("上次完成","Last turn").into(),format!("{} Token · {}",count(Some(t.total())),duration(t.duration)),PAL.text,None));
                for (label,n) in [(crate::language::tr("普通输入","New input"),t.input),(crate::language::tr("读取缓存","Cache read"),t.read),(crate::language::tr("写入缓存","Cache write"),t.write),(crate::language::tr("输出","Output"),t.output)] {
                    rows.push((label.into(),count(Some(n)),PAL.link,(t.total()>0).then(||n as f32/t.total() as f32)));
                }
            }
            // #7：Claude 用量页同样写明将要实发的模型与档位，与底栏、模型面板同一口径。
            for (i,row) in self.identity_rows().into_iter().enumerate() { rows.insert(1+i,row); }
            if stats.missing>0 { rows.push((crate::language::tr("缺少数据","Unavailable").into(),format!("{} {}",stats.missing,crate::language::tr("轮没有用量数据，未计入合计","turns excluded due to missing usage")),PAL.accent,None)); }
            rows.push((crate::language::tr("统计范围","Coverage").into(),crate::language::tr("统计已收到的用量，含缓存","Reported usage including cache").into(),PAL.muted,None));
            return rows
        }
        let mut rows=vec![context];
        rows.extend(self.identity_rows());
        if !self.routed.is_empty() { rows.push((crate::language::tr("本轮实际路由","Routed to").into(),self.routed.clone(),PAL.muted,None)); }
        rows.push((crate::language::tr("本轮耗时","Duration").into(),self.time(),PAL.text,None));
        if let Some(report)=&self.sample.result {
            rows.push((crate::language::tr("工作台","Workbench").into(),report.app.clone(),PAL.text,None));
            rows.push((crate::language::tr("Codex 合计","Codex total").into(),report.service.clone(),PAL.pos,None));
            rows.push((crate::language::tr("资源采样","Sampling").into(),crate::language::tr("私有工作集 · 最近 1 秒 CPU · 点刷新重新采样","Private memory and CPU over 1s. Refresh to sample again.").into(),PAL.muted,None));
        } else {
            rows.push((crate::language::tr("资源占用","Resources").into(),if self.sample.pending() { crate::language::tr("正在采样…","Sampling…") } else { crate::language::tr("无法读取，请刷新重试","Unavailable. Refresh to retry.") }.into(),PAL.muted,None));
        }
        if let Some(u)=&self.last.tokens {
            rows.push((crate::language::tr("输入缓存命中","Cache hits").into(),format!("{} · {} / {} Token",percent(u.cache_percent()),count(u.cached),count(u.input)),PAL.pos,u.cache_percent().map(|n|n as f32/100.)));
            rows.push((crate::language::tr("会话累计","Chat total").into(),format!("{} Token · {} {} · {} {}",count(u.total),crate::language::tr("输出","output"),count(u.output),crate::language::tr("含推理","incl. reasoning"),count(u.reasoning)),PAL.text,None));
            rows.push((crate::language::tr("统计口径","Calculation").into(),crate::language::tr("上下文比例按 CLI 预留 12,000 Token，数量为原值。","Context reserves 12,000 tokens. Counts are raw.").into(),PAL.muted,None));
        } else { rows.push((crate::language::tr("会话用量","Usage").into(),crate::language::tr("还没有收到 Token 统计","No token data yet").into(),PAL.muted,None)); }
        if self.limits.allowed==Some(false) { rows.push((crate::language::tr("账号提示","Account").into(),crate::language::tr("服务报告常规用量暂不可用","Regular usage is unavailable").into(),PAL.neg,None)); }
        for item in [&self.limits.primary,&self.limits.secondary].into_iter().flatten() {
            let reset=item.reset.map(sessions::updated).filter(|s|!s.is_empty()).unwrap_or_else(||crate::language::tr("未知","—").into());
            rows.push((period(item.minutes),format!("{} {} · {} {reset}{}",crate::language::tr("剩余","Left"),remaining(item),crate::language::tr("重置","Reset"),crate::language::tr("（本机时间）"," (local)")),if item.remaining<=10. { PAL.accent } else { PAL.pos },Some(item.remaining as f32/100.)));
        }
        if self.loading { rows.push((crate::language::tr("额度","Quota").into(),crate::language::tr("正在读取…","Loading…").into(),PAL.muted,None)); }
        else if self.stale { rows.push((crate::language::tr("额度","Quota").into(),crate::language::tr("未能刷新，已有数值仅供参考","Refresh failed. Values may be stale.").into(),PAL.accent,None)); }
        else if self.limits.primary.is_none() && self.limits.secondary.is_none() {
            rows.push((crate::language::tr("额度","Quota").into(),crate::language::tr("服务未提供当前账号的额度窗口","No quota windows reported").into(),PAL.muted,None));
        }
        rows
    }

    /// left 是中间那行提示从哪里开始写。
    fn footer(&self,p:&Paint,w:f32,h:f32,left:f32,tip:&str,color:u32,caption:&str,summary:&str) {
        let y=h-FOOT;
        let f=&p.fonts;
        let right=usage_width(w);
        let end=model_end(w);
        p.button(12.,y+4.,end-12.,24.,self.open() && self.tab!=Tab::Usage);
        // 待生效的模型切换用强调色提示，不再变灰像是失效。
        if self.pending().is_some() { p.round(14.,y+7.,3.,18.,1.5,PAL.link); }
        p.paragraph(rect(18.,y+4.,end-22.,24.),if end<150. { crate::language::tr("模型 ▾","Model ▾") } else { caption },&f.caption,if self.pending().is_some() { PAL.link } else { PAL.text });
        let limit=w-right-6.;
        if limit>left { p.line(left,y+4.,limit-left,tip,&f.single,color); }
        p.button(w-right,y+4.,right-12.,24.,self.tab==Tab::Usage);
        let value=self.context().map(|v|v.2);
        p.context_ring(w-right+15.,y+16.,value);
        let label=context_label(w,value);
        let span=mono_width(&label,f.metrics.small).ceil()+6.;
        p.paragraph(rect(w-right+26.,y+4.,span,24.),&label,&f.single,if value.is_some() { PAL.link } else { PAL.muted });
        let rest=right-12.-26.-span-6.;
        if rest>=mono_width(crate::language::tr("用量","Usage"),f.metrics.small) {
            p.paragraph(rect(w-right+26.+span,y+4.,rest,24.),if w<600. { crate::language::tr("用量","Usage") } else { summary },&f.single,if self.stale { PAL.accent } else { PAL.text });
        }
    }

    fn codex_caption(&self,w:f32)->String {
        if w>=850. {
            let u=self.last.tokens.as_ref();
            let cache=percent(u.and_then(|t|t.cache_percent()));
            let left=self.limits.primary.as_ref().or(self.limits.secondary.as_ref()).map_or_else(||crate::language::tr("额度","Quota").into(),|v|format!("{}{} {}",period(v.minutes),crate::language::tr("余"," left"),remaining(v)));
            format!("{} · {} {cache} · {left} ›",self.time(),crate::language::tr("缓存","Cache"))
        } else { crate::language::tr("用量 ›","Usage ›").into() }
    }

    // 只有可用于 Codex 首发的配置才能在页签间共享，旧后台留下的半份结果不占用新后台的读取机会。
    fn defaults_ready(&self)->bool {
        let name=&self.defaults.model;
        !name.is_empty() && !name.eq_ignore_ascii_case("default") && !self.effort_for(&self.defaults).is_empty()
    }

    /// 型号或默认配置还在读取。
    pub(super) fn waiting_models(&self)->bool { self.catalog.is_some() || self.reading_defaults() }

    // 模型、档位确认之后，单独等待额度不影响发送。
    fn reading_defaults(&self)->bool {
        self.waiting || self.loading && (self.defaults.model.is_empty() || self.defaults.effort.is_empty() && self.models.is_empty())
    }

    pub(super) fn cancel_inspection(&mut self) {
        if self.reading_defaults() {
            self.primed_by=0;
            self.defaults=Settings::default();
        }
        self.waiting=false;
        self.loading=false;
    }

    fn query_catalog(&mut self,hwnd:HWND,claude:bool,refresh:bool) {
        let handle=hwnd.0 as usize;
        let (tx,rx)=mpsc::channel();
        self.catalog_error=None;
        self.models.clear();
        self.catalog=Some(rx);
        std::thread::spawn(move || {
            let result=if claude { commands::native::claude_models(refresh) } else { crate::bridge::models(refresh) };
            if tx.send(result).is_ok() {
                unsafe { let _=PostMessageW(Some(HWND(handle as _)),MEASURED,WPARAM(0),LPARAM(0)); }
            }
        });
    }

    fn finish_catalog(&mut self)->bool {
        let Some(rx)=&self.catalog else { return false };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty)=>return false,
            Ok(Ok(models))=>self.models=models,
            Ok(Err(e))=>self.catalog_error=Some(e),
            Err(_)=>self.catalog_error=Some(crate::language::tr("读取模型失败，请刷新重试","Unable to load models. Refresh to retry.")),
        }
        self.catalog=None;
        self.open()
    }
}

impl chat::Chat {
    fn sync_meter(&mut self) {
        self.meter.finish_catalog();
        if let Some(session)=&self.claude {
            self.meter.locked=(!session.can_switch()).then_some(if session.project.is_none() {
                crate::language::tr("临时对话不保存记录，请新建会话切换模型","Start a saved chat to switch models.")
            } else { crate::language::tr("项目会话成功保存一轮后可切换模型","Save the first turn to switch models.") });
        }
        if let Some(session)=&self.gemini {
            if self.meter.tab==Tab::Usage || self.meter.gemini.is_none() { self.meter.gemini=Some(session.usage()); }
            self.meter.locked=None;
        }
    }

}

impl App {
    pub(super) fn draw_meter(&mut self,p:&Paint,w:f32,h:f32) {
        let closing=!self.chat.meter.open();
        if closing {
            let Some((tab,top,key))=self.closing_panel else { return };
            if self.motion.progress()>=1. || key!=self.chat.key || self.chat.menu {
                self.closing_panel=None;
                return
            }
            self.chat.meter.tab=tab;
            self.chat.meter.top=top;
        } else { self.chat.sync_meter(); }
        let panel=self.meter_panel(w,h);
        let (x,y,width,height)=(panel.x,panel.y,panel.width,panel.height);
        let travel=if closing { self.motion.progress().powi(2) } else { self.motion.page_offset() };
        let offset=(travel*(height+8.)).round();
        let dc=&p.gfx.dc;
        unsafe {
            let top=self.header_height();
            dc.PushAxisAlignedClip(&rect(0.,top,w,y+height+6.-top),D2D1_ANTIALIAS_MODE_ALIASED);
            dc.SetTransform(&windows_numerics::Matrix3x2::translation(x,y-HEADER+offset));
        }
        let press=p.press.map(|([l,t,w,h],v)|([l-x,t-y+HEADER,w,h],v));
        let p=Paint { gfx:p.gfx,fonts:p.fonts,press };
        p.veil(-4.,HEADER-3.,width+8.,height+10.,12.,PAL.shade,if PAL.light { 0.14 } else { 0.34 });
        p.round(0.,HEADER,width,height,10.,PAL.frame);
        p.round(1.,HEADER+1.,width-2.,height-2.,9.,PAL.panel);
        self.chat.meter.draw(&p,width,panel.viewport(),self.chat.busy);
        if closing { self.chat.meter.tab=Tab::Closed; self.chat.meter.top=0; }
        unsafe { dc.SetTransform(&windows_numerics::Matrix3x2::identity()); dc.PopAxisAlignedClip(); }
    }

    pub(super) fn footer_identity(&self,w:f32)->String {
        let [x,_,width,_]=self.team_area(w,0.);
        let room=w-usage_width(w)-x-width-18.;
        if room<30. { return String::new() }
        let number=format!("#{}",self.chat.number);
        if room<105. { return number }
        let name=crate::projects::name(&self.directory);
        let mut free=room-40.-number.len() as f32*8.;
        for (i,c) in name.char_indices() {
            free-=if c.is_ascii() { 8. } else { 15. };
            if free<0. { return format!("{}… · {number}",&name[..i]) }
        }
        format!("{name} · {number}")
    }

    /// 阶段 1 规则 8：这条会话还没发出第一条消息（新建会话的首屏）。
    pub(super) fn first_turn(&self)->bool {
        let c=&self.chat;
        let reader=if c.active { &self.reader } else { &c.parked };
        c.turn==0 && c.id.is_empty() && !c.cold && c.last_reply.is_none() && reader.history.questions.is_empty()
            && !c.project().is_some_and(|p|p.resume)
            && c.gemini.as_ref().is_none_or(|g|g.id().is_empty() && g.usage().0==0)
    }

    /// 阶段 1 规则 8：首轮将实际使用的模型与推理档位。手选优先；否则为本机读到的真实默认值（Codex 读本机配置，
    /// Claude 读本机 Claude 设置，Gemini 为工作台建会话时设定的模型），推理档位按模型目录补成具体档位。
    /// 底栏显示与首发都用这一份，首发时显式带上。缺模型或缺具体档位时返回原因，发送前要求用户选定，绝不拿泛称或猜测值发送。
    pub(super) fn first_settings(&self)->std::result::Result<Settings,&'static str> {
        use crate::language::tr;
        let m=&self.chat.meter;
        let base=if let Some(next)=&m.next { next.clone() }
            else if let Some(s)=&self.chat.claude { s.settings.clone() }
            else if let Some(g)=&self.chat.gemini { g.settings() }
            else {
                if m.reading_defaults() {
                    return Err(tr("正在读取本机模型配置，读完自动发送","Reading the local model settings. Sends when ready."))
                }
                m.defaults.clone()
            };
        let s=m.effective(&base);
        // 「default」之类的泛称不是具体型号，与读不到同样处理。
        if s.model.is_empty() || s.model.eq_ignore_ascii_case("default") {
            return Err(tr("未能确认默认模型，请先在底栏选择模型与推理档位，再发送","Couldn't confirm the default model. Pick a model and effort below before sending."))
        }
        if let Some(model)=m.models.iter().find(|x|x.id==s.model) && (self.chat.claude.is_some() || self.chat.gemini.is_some()) {
            if model.efforts.iter().all(String::is_empty) && s.effort.is_empty() { return Ok(s) }
            if !s.effort.is_empty() && !model.efforts.contains(&s.effort) {
                return Err(tr("当前型号不支持这个档位，请重新选择","Pick a supported effort for this model."))
            }
        }
        if s.effort.is_empty() && self.chat.gemini.is_some() {
            // Gemini 按模型目录区分：本身没有档位列表的模型按「标准/默认」放行；有具体档位的要选定其中一档。
            return match m.models.iter().find(|x|x.id==s.model) {
                Some(x) if x.efforts.iter().all(String::is_empty)=>Ok(s),
                None if m.models.is_empty() && m.catalog.is_some()=>Err(tr("正在读取 Gemini 模型列表，读完自动发送","Reading the Gemini model list. Sends when ready.")),
                Some(_)=>Err(tr("该模型有具体推理档位，请先在底栏选定一档，再发送","This model has effort levels. Pick one below before sending.")),
                None=>Err(tr("未能确认该模型的推理档位，请先在底栏选定模型与档位，再发送","Couldn't confirm this model's effort. Pick a model and effort below before sending.")),
            }
        }
        if s.effort.is_empty() {
            return Err(tr("未能确认该模型的默认推理档位，请先在底栏选定具体档位，再发送","Couldn't confirm this model's default effort. Pick an effort below before sending."))
        }
        Ok(s)
    }

    // 点击发送可能先于模型列表的窗口通知。这里只取已经到达的结果，不等、不代发。
    pub(super) fn first_problem(&mut self)->Option<&'static str> {
        if !self.first_turn() { return None }
        // 新建后还没来得及画出底栏就点了发送：现在就去读默认配置，读完自动发出，不让用户白选一次。
        if self.chat.meter.next.is_none() { self.prime_settings(); }
        self.chat.meter.finish_catalog();
        self.first_settings().err()
    }

    pub(super) fn explain_first_problem(&mut self,reason:&str) {
        self.info=reason.into();
        let m=&self.chat.meter;
        if m.waiting_models() {
            self.show_header_info();
            self.info.clear();
        } else { self.open_meter(self.hwnd,Tab::Models,false); }
    }

    /// 阶段 1 规则 8：核对第 n 个页签的首条消息。不在前台的页签临时换到当前位置，只接收已返回的配置。
    /// 已不是首轮、或首轮配置已确认时返回 None。
    pub(super) fn slot_first_gate(&mut self,n:usize)->Option<&'static str> {
        let other=(n!=self.sessions.active).then(||n-usize::from(n>self.sessions.active));
        if let Some(i)=other { std::mem::swap(&mut self.chat,&mut self.sessions.others[i]); }
        let reason=self.first_problem();
        if let Some(i)=other { std::mem::swap(&mut self.chat,&mut self.sessions.others[i]); }
        reason
    }

    /// 第 n 个页签下一条消息实际会用的模型与档位（#2：换页接替时原样带过去）。不在前台的页签临时换到当前位置读取。
    pub(super) fn slot_send_settings(&mut self,n:usize)->Settings {
        let other=(n!=self.sessions.active).then(||n-usize::from(n>self.sessions.active));
        if let Some(i)=other { std::mem::swap(&mut self.chat,&mut self.sessions.others[i]); }
        let s=self.send_settings();
        if let Some(i)=other { std::mem::swap(&mut self.chat,&mut self.sessions.others[i]); }
        s
    }

    /// 阶段 1 规则 8：这一页下一条消息实际会用的模型与档位。首轮为已确认的首发配置，之后为所选或沿用的配置。
    /// 单文件协作换新的只读发起页时原样带过去，底栏所见即实发。
    pub(super) fn send_settings(&self)->Settings {
        if self.first_turn() && let Ok(s)=self.first_settings() { return s }
        let m=&self.chat.meter;
        let base=m.next.clone().or_else(||self.chat.claude.as_ref().map(|s|s.settings.clone()))
            .or_else(||self.chat.gemini.as_ref().map(|g|g.settings())).unwrap_or_else(||m.current().clone());
        m.effective(&base)
    }

    /// 阶段 1 规则 8：底栏模型按钮上的文字。首轮显示将实际发送的模型与具体档位；读不到准确默认值时明确写出待选，
    /// 不显示「默认」「账号默认模型」这类泛称。之后的轮次照旧：选了下轮设置时显示所选。
    pub(super) fn model_caption(&self)->String {
        use crate::language::tr;
        let m=&self.chat.meter;
        if self.first_turn() {
            return match self.first_settings() {
                Ok(s)=>format!("{} · {} ▾",m.model_name(&s.model),effort(&s.effort)),
                Err(_) if m.next.is_none() && (m.catalog.is_some() || m.reading_defaults() && self.chat.claude.is_none() && self.chat.gemini.is_none())=>tr("正在读取模型… ▾","Loading model… ▾").into(),
                Err(_)=>{
                    let base=m.next.clone().or_else(||self.chat.claude.as_ref().map(|s|s.settings.clone())).or_else(||self.chat.gemini.as_ref().map(|g|g.settings())).unwrap_or_else(||m.defaults.clone());
                    if base.model.is_empty() || base.model.eq_ignore_ascii_case("default") { tr("请选择模型与推理档位 ▾","Pick model & effort ▾").into() }
                    else { format!("{} · {} ▾",m.model_name(&base.model),tr("请选推理档位","pick effort")) }
                }
            }
        }
        if m.next.is_some() { return m.caption() }
        if let Some(session)=&self.chat.gemini {
            let s=m.effective(&session.settings());
            return format!("{} · {} ▾",m.model_name(&s.model),effort(&s.effort))
        }
        if let Some(session)=&self.chat.claude {
            // 首轮按会话里的设置（本机 Claude 设置里的模型与推理档位）启动，底栏显示同一份。
            let s=&session.settings;
            if !s.model.is_empty() { return format!("{} · {} ▾",m.model_name(&s.model),effort(m.effort_for(s))) }
            if !s.effort.is_empty() { return format!("{} · {} ▾",crate::language::tr("Claude 账号默认模型","Claude default model"),effort(&s.effort)) }
            return if session.model.is_empty() { crate::language::tr("Claude · 模型与推理 ▾","Claude · Model ▾").into() } else { format!("{} ▾",session.model) }
        }
        m.caption()
    }

    pub(super) fn meter_footer(&self,p:&Paint,w:f32,h:f32,tip:&str,color:u32) {
        let m=&self.chat.meter;
        let caption=self.model_caption();
        let summary=if self.chat.gemini.is_some() {
            if w>=850. { format!("{} {}",m.time(),crate::language::tr("用量 ›","Usage ›")) } else { crate::language::tr("用量 ›","Usage ›").into() }
        } else if self.chat.claude.is_some() { m.claude_caption(w) } else { m.codex_caption(w) };
        let identity;
        let tip=if tip.is_empty() {
            identity=self.footer_identity(w);
            &identity
        } else { tip };
        let [x,_,width,_]=self.team_area(w,h);
        m.footer(p,w,h,x+width+10.,tip,color,&caption,&summary);
        self.draw_access(p,w,h);
        self.draw_team(p,w,h);
    }

    pub(super) fn meter_submitted(&mut self) {
        let m=&mut self.chat.meter;
        if let Some(session)=&self.chat.claude {
            m.last.settings=session.settings.clone();
            m.routed=session.model.clone();
        } else { return }
        m.checking=None;
    }

    /// 阶段 1 规则 8：新建会话首条消息前备好将实际使用的模型与推理档位，底栏不再停在空占位。
    /// Codex 先借用同一目录下已读到的本机配置，没有时连上服务读一次配置与模型列表（与发送时同一份配置）；
    /// Gemini 预读模型列表，把「沿用模型默认档」换成具体档位。Claude 在建会话时已读本机设置。
    pub(super) fn prime_settings(&mut self) {
        // 首屏可能早于 Host 握手。离线时不消耗首轮预读机会，接回通知会安排重画。
        self.chat.meter.waiting=false;
        let host=crate::bridge::host_pid();
        if cfg!(test) || !crate::bridge::ready() || !self.chat.active || self.chat.menu || self.chat.loading || self.chat.busy || self.chat.meter.primed_by==host || !workspace::foreground(self.hwnd) { return }
        if self.chat.claude.is_some() || self.chat.gemini.is_some() {
            let meter=&mut self.chat.meter;
            if !meter.models.is_empty() || meter.catalog.is_some() { return }
            meter.primed_by=host;
            meter.query_catalog(self.hwnd,self.chat.claude.is_some(),false);
            return
        }
        if !self.chat.id.is_empty() || self.chat.meter.loading || self.chat.meter.defaults_ready() { return }
        let (mut pending,mut incomplete)=(false,false);
        let mut known=|a:&App|std::iter::once(&a.chat).chain(&a.sessions.others).filter(|c|c.claude.is_none() && c.gemini.is_none())
            .map(|c|&c.meter).find_map(|m|{
                if m.primed_by==host && m.reading_defaults() { pending=true; return None }
                if m.defaults_ready() { return Some((m.defaults.clone(),m.models.clone())) }
                incomplete|=m.primed_by==host;
                None
            });
        // 只借用同一目录下读到的本机配置（项目级配置可能不同），别的目录的值不冒充本会话的默认值。
        let dir=crate::projects::key(&self.directory);
        if let Some((defaults,models))=known(self).or_else(||other_pane(self.hwnd,|a|if crate::projects::key(&a.directory)==dir { known(a) } else { None }).flatten()) {
            self.chat.meter.primed_by=host;
            self.chat.meter.defaults=defaults;
            if self.chat.meter.models.is_empty() { self.chat.meter.models=models; }
            return
        }
        // 另一个页签正在读同一项目。只在这段时间等它，页签关闭后下一次检查自行接手。
        if pending && unsafe { SetTimer(Some(self.hwnd),PRIME_MODELS,100,None) }!=0 {
            self.chat.meter.waiting=true;
            return
        }
        // 同一后台已答复但缺少默认配置。其他页不自动重复查询，仍可手动选择或刷新。
        if incomplete { self.chat.meter.primed_by=host; return }
        self.connect();
        let Some(client)=&self.chat.client else { return };
        if unsafe { SetTimer(Some(self.hwnd),chat::POLL,16,None) }==0 { return }
        self.chat.meter.loading=client.inspect();
        if self.chat.meter.loading { self.chat.meter.primed_by=host; }
        else { self.chat.client=None; }
    }

    pub(super) fn finish_catalog(&mut self)->bool {
        for chat in &mut self.sessions.others { chat.meter.finish_catalog(); }
        // 预读的模型列表到达时底栏档位文字会变，面板没开也要重画。
        let pending=self.chat.meter.catalog.is_some();
        let open=self.chat.meter.finish_catalog();
        (open || pending && self.chat.meter.catalog.is_none()) && self.chat.active
    }

    pub(super) fn open_meter(&mut self,hwnd:HWND,tab:Tab,refresh:bool) {
        if self.chat.menu || self.chat.loading { return }
        self.closing_panel=None;
        unsafe { let _=SetFocus(Some(hwnd)); }
        self.files.close();
        self.chat.tasks.save_answer(&self.answer);
        self.chat.tasks.close();
        if refresh && tab==Tab::Usage { workspace::refresh_usage(); }
        self.chat.meter.tab=tab;
        self.chat.meter.top=0;
        self.chat.meter.first=self.first_turn();
        self.chat.sync_meter();
        let meter=&mut self.chat.meter;
        if let Some(session)=&self.chat.claude {
            // 阶段 1 规则 8：还没有服务回报时，面板按会话里将要实发的设置定位当前项，与底栏同步。
            if meter.last.settings.model.is_empty() { meter.defaults=session.settings.clone(); }
            if tab==Tab::Models && meter.catalog.is_none() && (refresh || meter.models.is_empty()) {
                if cfg!(test) { meter.models=crate::claude::models(); }
                else { meter.query_catalog(hwnd,true,refresh); }
            }
            // 配置指定了目录之外的完整型号时，只展示该型号已知的档位。
            let shown=meter.next.as_ref().unwrap_or_else(||meter.current()).clone();
            if !meter.models.is_empty() && !shown.model.is_empty() && !shown.model.eq_ignore_ascii_case("default") &&
                !meter.models.iter().any(|m|m.id==shown.model) {
                meter.models.insert(0,Model { id:shown.model.clone(),name:shown.model,text_only:true,
                    default:shown.effort.clone(),efforts:vec![shown.effort] });
            }
            return
        }
        if let Some(session)=&self.chat.gemini {
            meter.defaults=session.settings();
            if tab==Tab::Usage || meter.locked.is_some() || meter.catalog.is_some() || !refresh && !meter.models.is_empty() { return }
            meter.query_catalog(hwnd,false,refresh);
            return
        }
        self.connect();
        let chat=&mut self.chat;
        let meter=&mut chat.meter;
        if tab==Tab::Usage && !meter.sample.pending() {
            meter.sample.request(hwnd,chat.client.as_ref().unwrap().process());
        }
        if meter.loading || !refresh && !meter.models.is_empty() && tab!=Tab::Usage { return }
        if unsafe { SetTimer(Some(hwnd),chat::POLL,16,None) }==0 { self.info=crate::language::tr("无法刷新，请重试","Could not refresh. Try again.").into(); return }
        let client=chat.client.as_ref().unwrap();
        meter.loading=client.inspect();
        if !meter.loading {
            self.info=crate::language::tr("服务已断开，无法读取模型和额度","Disconnected. Models and quota are unavailable.").into();
            if !chat.busy {
                chat.client=None;
                chat.listing=false;
                chat.disconnected = !chat.id.is_empty();
                meter.stale=true;
            }
        }
    }
}
