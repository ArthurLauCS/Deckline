//! 复用当前窗口的 app-server。模型和额度按需读取，切换只随下一次发送交给当前会话。
use super::*;
use crate::codex::usage::{LastTurn,Limits,Model,Settings,Window};

const TOP:f32=HEADER+48.;
const ROW:f32=36.;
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
    checking: Option<Settings>,
    start: Option<Instant>,
    seconds: u64,
    top: usize,
}

fn effort(id:&str) -> &str {
    match id {
        "" => "默认",
        "none" => "关闭",
        "minimal" => "极低",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "超高",
        "max" => "极限",
        "ultra" => "极高",
        "persistent" => "持续",
        _ => id,
    }
}

fn period(minutes: Option<u64>) -> String {
    match minutes {
        Some(10080) => "每周".into(),
        Some(n) if n%1440==0 => format!("{} 天",n/1440),
        Some(n) if n%60==0 => format!("{} 小时",n/60),
        Some(n) => format!("{n} 分钟"),
        None => "额度".into(),
    }
}

fn duration(ms:u64) -> String {
    if ms>=60_000 { format!("{}分{:02}秒",ms/60_000,ms/1000%60) }
    else if ms<1000 { format!("{ms} 毫秒") }
    else { format!("{:.1} 秒",ms as f64/1000.) }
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

fn capacity(h:f32) -> usize { ((h-COMPOSER-FOOT-TOP)/ROW).max(1.) as usize }

pub(super) fn usage_width(w:f32) -> f32 { if w>=850. { 344. } else { 126. } }

impl Meter {
    pub fn open(&self) -> bool { self.tab!=Tab::Closed }
    pub fn close(&mut self) { self.tab=Tab::Closed; self.top=0; }

    pub fn reset(&mut self,mut last:LastTurn,model:String,next:Option<Settings>) {
        if !model.is_empty() { last.settings.model=model; }
        self.last=last;
        self.next=next;
        self.routed.clear();
        self.checking=None;
        self.start=None;
        self.close();
    }

    pub fn begin(&mut self) {
        self.start=Some(Instant::now());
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

    pub fn confirm(&mut self,actual:Settings) -> bool {
        if actual.model.is_empty() { return false }
        let mismatch=self.checking.take().is_some_and(|requested| requested.model!=actual.model
            || !requested.effort.is_empty() && requested.effort!=actual.effort);
        self.last.settings=actual;
        mismatch
    }

    fn pending(&self) -> Option<(&'static str,&Settings)> {
        if let Some(s)=&self.next { return Some(("下轮",s)) }
        self.checking.as_ref().map(|s|(if self.start.is_some() { "核对中" } else { "未确认" },s))
    }

    fn time(&self) -> String {
        if self.start.is_some() {
            if self.seconds>=60 { format!("{}分{:02}秒",self.seconds/60,self.seconds%60) }
            else { format!("{} 秒",self.seconds) }
        } else { self.last.duration.map_or_else(||"—".into(),duration) }
    }

    pub fn text_only(&self) -> bool {
        let model=&self.next.as_ref().unwrap_or_else(||self.current()).model;
        self.models.iter().any(|m|m.id==*model && m.text_only)
    }

    fn current(&self) -> &Settings {
        if self.last.settings.model.is_empty() { &self.defaults } else { &self.last.settings }
    }

    fn caption(&self) -> String {
        let (prefix,selected)=self.pending().unwrap_or(("",self.current()));
        if selected.model.is_empty() { return "模型与推理  ▾".into() }
        format!("{prefix} {} · {}  ▾",selected.model,effort(&selected.effort))
    }

    fn overview(&self) -> Vec<(String,String,u32)> {
        let current=self.current();
        let mut rows=vec![("当前模型".into(),if current.model.is_empty() { "等待服务返回".into() }
            else { format!("{}    ·    推理 {}",current.model,effort(&current.effort)) },TEXT)];
        if let Some((label,next))=self.pending() {
            rows.push((label.into(),format!("{}    ·    {}",next.model,effort(&next.effort)),ACCENT));
        }
        if !self.routed.is_empty() { rows.push(("本轮实际路由".into(),self.routed.clone(),ACCENT)); }
        rows.push(("本轮耗时".into(),self.time(),TEXT));
        if let Some(report)=&self.sample.result {
            rows.push(("工作台".into(),report.app.clone(),TEXT));
            rows.push(("Codex 合计".into(),report.service.clone(),POS));
            rows.push(("资源采样".into(),"私有工作集 · 最近 1 秒 CPU · 点刷新重新采样".into(),MUTED));
        } else {
            rows.push(("资源占用".into(),if self.sample.pending() { "正在采样…" } else { "无法读取，请刷新重试" }.into(),MUTED));
        }
        if let Some(u)=&self.last.tokens {
            rows.push(("上下文占用".into(),format!("{}    ·    {} / {} Token",percent(u.context_percent()),count(u.context),count(u.window)),LINK));
            rows.push(("输入缓存命中".into(),format!("{}    ·    {} / {} Token",percent(u.cache_percent()),count(u.cached),count(u.input)),POS));
            rows.push(("会话累计".into(),format!("{} Token    ·    输出 {}    含推理 {}",count(u.total),count(u.output),count(u.reasoning)),TEXT));
            rows.push(("统计口径".into(),"上下文比例按 CLI 预留 12,000 Token，数量为原值。".into(),MUTED));
        } else { rows.push(("会话用量".into(),"还没有收到 Token 统计".into(),MUTED)); }
        if self.limits.allowed==Some(false) { rows.push(("账号提示".into(),"服务报告常规用量暂不可用".into(),NEG)); }
        for item in [&self.limits.primary,&self.limits.secondary].into_iter().flatten() {
            let reset=item.reset.map(sessions::updated).filter(|s|!s.is_empty()).unwrap_or_else(||"未知".into());
            rows.push((period(item.minutes),format!("剩余 {}    ·    重置 {reset}（本机时间）",remaining(item)),if item.remaining<=10. { ACCENT } else { POS }));
        }
        if self.loading { rows.push(("额度".into(),"正在读取…".into(),MUTED)); }
        else if self.stale { rows.push(("额度".into(),"未能刷新，已有数值仅供参考".into(),ACCENT)); }
        else if self.limits.primary.is_none() && self.limits.secondary.is_none() {
            rows.push(("额度".into(),"服务未提供当前账号的额度窗口".into(),MUTED));
        }
        rows
    }

    fn list(&self,busy:bool) -> Vec<(String,String,u32)> {
        if self.tab==Tab::Usage { return self.overview() }
        if self.models.is_empty() {
            return vec![("模型".into(),if self.loading { "正在从 Codex 读取…" } else { "没有可用模型，请点刷新重试" }.into(),MUTED)]
        }
        let current=self.next.as_ref().unwrap_or_else(||self.current());
        let mut rows=Vec::new();
        match self.tab {
            Tab::Models => {
                for model in &self.models {
                    let selected=current.model==model.id;
                    let name=if selected { format!("●  {}",model.name) } else { model.name.clone() };
                    let msg=if selected { format!("推理 {}   ·   点击更改档位",effort(&current.effort)) }
                        else { format!("{} 种档位   ·   默认 {}",model.efforts.len(),effort(&model.default)) };
                    rows.push((name,msg,if selected { ACCENT } else { TEXT }));
                }
            }
            Tab::Effort(index) => {
                let model=&self.models[index];
                for e in &model.efforts {
                    let selected=current.model==model.id && current.effort==*e;
                    let note=if selected { "已选择" } else if *e==model.default { "模型默认" } else { "" };
                    rows.push((format!("{}   /   {e}",effort(e)),format!("{}    {note}",model.name),if selected { ACCENT } else { TEXT }));
                }
            }
            _ => {}
        }
        if busy { for row in &mut rows { row.2=MUTED; } }
        rows
    }

    pub fn scroll(&mut self,h:f32,by:isize,busy:bool) {
        self.top=self.top.saturating_add_signed(by).min(self.list(busy).len().saturating_sub(capacity(h)));
    }

    pub fn draw(&mut self,p:&Paint,w:f32,h:f32,busy:bool) {
        let f=p.fonts;
        for (x,width,label,active) in [(16.,112.,"模型与推理",self.tab!=Tab::Usage),(136.,100.,"用量与额度",self.tab==Tab::Usage),
            (w-196.,68.,if self.loading { "读取中" } else { "刷新" },false),(w-120.,104.,"返回对话",false)] {
            p.fill(x,HEADER+8.,width,31.,if active { QUESTION } else { SURFACE });
            p.fill(x,HEADER+38.,width,1.,if active { ACCENT } else { LINE });
            p.label(x+10.,HEADER+13.,width-16.,label,&f.bold,if active { ACCENT } else { TEXT });
        }
        if !busy && self.next.is_some() {
            p.fill(244.,HEADER+8.,94.,31.,SURFACE);
            p.label(254.,HEADER+13.,80.,"撤销选择",&f.bold,ACCENT);
        } else if self.tab!=Tab::Usage {
            let hint=if busy { "本轮结束后可切换" } else if matches!(self.tab,Tab::Effort(_)) { "点档位，下轮生效" } else { "仅更改当前会话" };
            p.label(246.,HEADER+14.,w-448.,hint,&f.small,MUTED);
        }
        let rows=self.list(busy);
        let cap=capacity(h);
        self.top=self.top.min(rows.len().saturating_sub(cap));
        let top=self.top;
        let split=if self.tab==Tab::Usage { 148. } else { 212. };
        for (n,(name,detail,color)) in rows.iter().skip(top).take(cap).enumerate() {
            let y=TOP+n as f32*ROW;
            if *color==ACCENT && self.tab!=Tab::Usage { p.fill(16.,y,w-32.,ROW,QUESTION); }
            p.fill(16.,y+ROW-1.,w-32.,1.,LINE);
            p.label(26.,y+7.,split-32.,name,&f.bold,*color);
            p.label(split,y+7.,w-split-38.,detail,&f.small,if self.tab==Tab::Usage { *color } else { MUTED });
            if self.tab!=Tab::Usage && !busy { p.label(w-34.,y+6.,16.,"›",&f.bold,MUTED); }
        }
        if rows.len()>cap {
            let span=cap as f32*ROW;
            p.fill(w-9.,TOP+span*top as f32/rows.len() as f32,5.,span*cap as f32/rows.len() as f32,TRACK);
        }
    }

    pub fn footer(&self,p:&Paint,w:f32,h:f32,tip:&str,color:u32,mode:&str) {
        let y=h-FOOT;
        let f=&p.fonts;
        let wide=w>=850.;
        let right=usage_width(w);
        p.fill(12.,y+4.,202.,24.,SURFACE);
        p.label(20.,y+6.,188.,&self.caption(),&f.small,if self.pending().is_some() { ACCENT } else { TEXT });
        p.label(224.,y+6.,66.,mode,&f.small,MUTED);
        p.label(292.,y+6.,w-right-302.,tip,&f.small,color);
        p.fill(w-right,y+4.,right-12.,24.,SURFACE);
        let summary=if wide {
            let u=self.last.tokens.as_ref();
            let ctx=percent(u.and_then(|t|t.context_percent()));
            let cache=percent(u.and_then(|t|t.cache_percent()));
            let left=self.limits.primary.as_ref().or(self.limits.secondary.as_ref()).map_or_else(||"额度".into(),|v|format!("{}余 {}",period(v.minutes),remaining(v)));
            format!("{}   上下文 {ctx}   缓存 {cache}   {left}  ›",self.time())
        } else { format!("{}  用量 ›",self.time()) };
        p.label(w-right+8.,y+6.,right-24.,&summary,&f.small,if self.stale { ACCENT } else { TEXT });
    }
}

impl App {
    pub(super) fn open_meter(&mut self,hwnd:HWND,tab:Tab,refresh:bool) {
        if self.chat.menu || self.chat.loading { return }
        self.files.close();
        self.chat.tasks.save_answer(&self.answer);
        self.chat.tasks.close();
        self.connect();
        let chat=&mut self.chat;
        let meter=&mut chat.meter;
        meter.tab=tab;
        meter.top=0;
        if tab==Tab::Usage && !meter.sample.pending() {
            meter.sample.request(hwnd,chat.client.as_ref().unwrap().process());
        }
        if meter.loading || !refresh && !meter.models.is_empty() && tab!=Tab::Usage { return }
        if unsafe { SetTimer(Some(hwnd),chat::POLL,16,None) }==0 { self.info="无法刷新，请重试".into(); return }
        let client=chat.client.as_ref().unwrap();
        meter.loading=client.inspect();
        if !meter.loading {
            self.info="服务已断开，无法读取模型和额度".into();
            if !chat.busy {
                chat.client=None;
                chat.listing=false;
                chat.disconnected=!chat.id.is_empty();
                meter.stale=true;
            }
        }
    }

    pub(super) fn pick_meter(&mut self,hwnd:HWND,x:f32,y:f32,w:f32,h:f32) {
        let tab=self.chat.meter.tab;
        if (HEADER+8. ..HEADER+39.).contains(&y) {
            if (16. ..128.).contains(&x) { self.open_meter(hwnd,Tab::Models,false); }
            if (136. ..236.).contains(&x) { self.open_meter(hwnd,Tab::Usage,false); }
            if !self.chat.busy && (244. ..338.).contains(&x) { self.chat.meter.next=None; }
            if (w-196. ..w-128.).contains(&x) { self.open_meter(hwnd,if tab==Tab::Usage { tab } else { Tab::Models },true); }
            if (w-120. ..w-16.).contains(&x) { self.chat.meter.close(); }
            return
        }
        if self.chat.busy || tab==Tab::Usage || y<TOP || x<16. || x>w-16. { return }
        let meter=&mut self.chat.meter;
        let pos=((y-TOP)/ROW) as usize;
        if pos>=capacity(h) { return }
        meter.scroll(h,0,false);
        let n=meter.top+pos;
        match tab {
            Tab::Models if n<meter.models.len() => {
                if !meter.models[n].efforts.is_empty() {
                    meter.tab=Tab::Effort(n);
                    meter.top=0;
                    return
                }
                meter.next=Some(Settings { model:meter.models[n].id.clone(),effort:String::new() });
            }
            Tab::Effort(i) => {
                let m=&meter.models[i];
                let Some(e)=m.efforts.get(n) else { return };
                meter.next=Some(Settings { model:m.id.clone(),effort:e.clone() });
            }
            _ => return,
        }
        meter.close();
        self.info="已选择，下次发送时切换".into();
        self.draft.focus(false);
    }
}
