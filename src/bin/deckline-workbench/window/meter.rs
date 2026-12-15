//! 三种会话共用模型和推理面板。选择只在下次发送时交给当前会话，不修改账号设置。
use super::*;
use crate::codex::usage::{LastTurn,Limits,Model,Settings,Window};

const TOP:f32=HEADER+48.;
const ROW:f32=56.;
const STAT:f32=42.;
mod picker;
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
}

fn effort(id:&str) -> &str {
    match id {
        "" => crate::language::tr("默认","Default"),
        "none" => crate::language::tr("关闭","Close"),
        "minimal" => crate::language::tr("极低","Minimal"),
        "low" => crate::language::tr("低","Low"),
        "medium" => crate::language::tr("中","Medium"),
        "high" => crate::language::tr("高","High"),
        "xhigh" => "超高",
        "max" => "极限",
        "ultra" => crate::language::tr("极高","Extra high"),
        "persistent" => "持续",
        _ => id,
    }
}

fn period(minutes: Option<u64>) -> String {
    match minutes {
        Some(10080) => crate::language::tr("每周","Week").into(),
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

fn capacity(h:f32,row:f32) -> usize { ((h-COMPOSER-FOOT-TOP)/row).max(1.) as usize }

pub(super) fn usage_width(w:f32) -> f32 { if w>=850. { 360. } else if w>=600. { 154. } else { 122. } }
pub(super) fn model_end(w:f32)->f32 { (w-usage_width(w)-196.).clamp(88.,214.) }

fn tabs(w:f32) -> [(std::ops::Range<f32>,&'static str);3] {
    if w<462. {
        [(10. ..66.,crate::language::tr("模型","Model")),(70. ..126.,crate::language::tr("用量","Usage")),(130. ..186.,crate::language::tr("撤销","Undo"))]
    } else if w<560. {
        [(16. ..94.,crate::language::tr("模型","Model")),(102. ..180.,crate::language::tr("用量","Usage")),(188. ..254.,crate::language::tr("撤销","Undo"))]
    } else {
        [(16. ..128.,crate::language::tr("模型与推理","Model")),(136. ..236.,crate::language::tr("用量与额度","Usage")),(244. ..338.,crate::language::tr("撤销选择","Reset"))]
    }
}

impl Meter {
    pub fn claude_caption(&self,w:f32)->String {
        if w>=850. && let Some(s)=&self.claude && s.counted>0 {
            let label=if s.missing>0 { "已统计" } else { crate::language::tr("会话","Chats") };
            format!("{}   {label} {} Token   ›",self.time(),count(Some(s.total)))
        } else if w>=850. && self.start.is_some() { format!("{}   用量 ›",self.time()) } else { crate::language::tr("用量 ›","Usage ›").into() }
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
        self.next=next;
        self.routed.clear();
        self.checking=None;
        self.start=None;
        self.close();
    }

    pub fn begin(&mut self) {
        self.claude_turn=None;
        if self.gemini.is_some() { self.last.tokens=None; }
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
        if selected.model.is_empty() { return crate::language::tr("模型与推理  ▾","Model  ▾").into() }
        format!("{prefix} {} · {}  ▾",selected.model,effort(&selected.effort))
    }

    pub(super) fn context(&self)->Option<(u64,u64,u64)> {
        let (used,size)=if let Some(stats)=&self.claude {
            self.claude_live.filter(|l|l.1>0).or_else(||stats.last.and_then(|t|t.context))?
        }
        else {
            let t=self.last.tokens.as_ref()?;
            if self.gemini.is_none() { return Some((t.context?,t.window?,t.context_percent()?)) }
            (t.context?,t.window?)
        };
        if size==0 { return None }
        Some((used,size,(used.min(size) as f64*100./size as f64).round() as u64))
    }

    fn overview(&self) -> Vec<(String,String,u32,Option<f32>)> {
        let context=if let Some((used,size,n))=self.context() {
            let label=if self.claude.is_some() { "当前上下文" } else { crate::language::tr("上下文占用","Context") };
            (label.into(),format!("{n}%    ·    {} / {} Token",count(Some(used)),count(Some(size))),PAL.link,Some(n as f32/100.))
        } else if self.claude.is_some() && let Some((used,_))=self.claude_live {
            ("当前上下文".into(),format!("{} Token    ·    窗口大小待本轮结束后确认",count(Some(used))),PAL.link,None)
        } else { (crate::language::tr("上下文占用","Context").into(),crate::language::tr("未知 · 未收到完整数据","Waiting for usage data").into(),PAL.muted,None) };
        if let Some((turns,tools))=self.gemini {
            let mut rows=vec![(crate::language::tr("当前模型","Model").into(),self.current().model.clone(),PAL.text,None),
                ("推理档位".into(),effort(&self.current().effort).into(),PAL.text,None),
                context,("本轮耗时".into(),self.time(),PAL.text,None),
                ("会话记录".into(),format!("{turns} 轮   ·   {tools} 次工具调用"),PAL.link,None)];
            if let Some(t)=&self.last.tokens {
                rows.push(("本轮合计".into(),format!("{} Token",count(t.total)),PAL.text,None));
                for (label,n) in [("输入",t.input),("读取缓存",t.cached),("输出",t.output),("推理",t.reasoning)] {
                    if let Some(value)=n {
                        rows.push((label.into(),count(n),PAL.link,t.total.filter(|v|*v>0).map(|v|(value as f32/v as f32).min(1.))));
                    }
                }
            } else { rows.push(("统计范围".into(),"仅统计本会话轮次和工具调用".into(),PAL.muted,None)); }
            return rows
        }
        if let Some(stats)=&self.claude {
            let mut rows=vec![context,("已统计轮数".into(),format!("{} 轮",stats.counted),PAL.text,None),
                (if stats.missing>0 { "已统计" } else { "会话合计" }.into(),if stats.counted==0 { "—".into() } else { format!("{} Token",count(Some(stats.total))) },PAL.link,None)];
            if !self.routed.is_empty() { rows.push((crate::language::tr("实际模型","Actual model").into(),self.routed.clone(),PAL.text,None)); }
            if self.start.is_some() { rows.push(("正在生成".into(),self.time(),PAL.link,None)); }
            if let Some(t)=stats.last {
                rows.push(("上次完成".into(),format!("{} Token    ·    {}",count(Some(t.total())),duration(t.duration)),PAL.text,None));
                for (label,n) in [("普通输入",t.input),("读取缓存",t.read),("写入缓存",t.write),("输出",t.output)] {
                    rows.push((label.into(),count(Some(n)),PAL.link,(t.total()>0).then(||n as f32/t.total() as f32)));
                }
            }
            if stats.missing>0 { rows.push(("缺少数据".into(),format!("{} 轮没有用量数据，未计入合计",stats.missing),PAL.accent,None)); }
            rows.push(("统计范围".into(),"统计本会话已结束的轮次，含缓存；失败和停止的轮次重开后不保留。".into(),PAL.muted,None));
            return rows
        }
        let current=self.current();
        let mut rows=vec![context,(crate::language::tr("当前模型","Model").into(),if current.model.is_empty() { crate::language::tr("等待服务返回","Waiting").into() }
            else { format!("{}    ·    推理 {}",current.model,effort(&current.effort)) },PAL.text,None)];
        if let Some((label,next))=self.pending() {
            rows.push((label.into(),format!("{}    ·    {}",next.model,effort(&next.effort)),PAL.muted,None));
        }
        if !self.routed.is_empty() { rows.push(("本轮实际路由".into(),self.routed.clone(),PAL.muted,None)); }
        rows.push(("本轮耗时".into(),self.time(),PAL.text,None));
        if let Some(report)=&self.sample.result {
            rows.push(("工作台".into(),report.app.clone(),PAL.text,None));
            rows.push(("Codex 合计".into(),report.service.clone(),PAL.pos,None));
            rows.push(("资源采样".into(),"私有工作集 · 最近 1 秒 CPU · 点刷新重新采样".into(),PAL.muted,None));
        } else {
            rows.push(("资源占用".into(),if self.sample.pending() { "正在采样…" } else { "无法读取，请刷新重试" }.into(),PAL.muted,None));
        }
        if let Some(u)=&self.last.tokens {
            rows.push(("输入缓存命中".into(),format!("{}    ·    {} / {} Token",percent(u.cache_percent()),count(u.cached),count(u.input)),PAL.pos,u.cache_percent().map(|n|n as f32/100.)));
            rows.push(("会话累计".into(),format!("{} Token    ·    输出 {}    含推理 {}",count(u.total),count(u.output),count(u.reasoning)),PAL.text,None));
            rows.push(("统计口径".into(),"上下文比例按 CLI 预留 12,000 Token，数量为原值。".into(),PAL.muted,None));
        } else { rows.push((crate::language::tr("会话用量","Usage").into(),crate::language::tr("还没有收到 Token 统计","No token data yet").into(),PAL.muted,None)); }
        if self.limits.allowed==Some(false) { rows.push(("账号提示".into(),"服务报告常规用量暂不可用".into(),PAL.neg,None)); }
        for item in [&self.limits.primary,&self.limits.secondary].into_iter().flatten() {
            let reset=item.reset.map(sessions::updated).filter(|s|!s.is_empty()).unwrap_or_else(||crate::language::tr("未知","—").into());
            rows.push((period(item.minutes),format!("剩余 {}    ·    重置 {reset}（本机时间）",remaining(item)),if item.remaining<=10. { PAL.accent } else { PAL.pos },Some(item.remaining as f32/100.)));
        }
        if self.loading { rows.push(("额度".into(),"正在读取…".into(),PAL.muted,None)); }
        else if self.stale { rows.push(("额度".into(),"未能刷新，已有数值仅供参考".into(),PAL.accent,None)); }
        else if self.limits.primary.is_none() && self.limits.secondary.is_none() {
            rows.push(("额度".into(),"服务未提供当前账号的额度窗口".into(),PAL.muted,None));
        }
        rows
    }

    fn footer(&self,p:&Paint,w:f32,h:f32,tip:&str,color:u32,mode:&str,caption:&str,summary:&str) {
        let y=h-FOOT;
        let f=&p.fonts;
        let right=usage_width(w);
        let end=model_end(w);
        p.button(12.,y+4.,end-12.,24.,self.open() && self.tab!=Tab::Usage);
        p.paragraph(rect(16.,y+4.,end-20.,24.),if end<150. { "模型 ▾" } else { caption },&f.caption,if self.pending().is_some() { PAL.muted } else { PAL.text });
        let left=if !mode.is_empty() && w-right>=400. {
            p.label(224.,y+6.,76.,mode,&f.small,PAL.muted);
            306.
        } else { end+10. };
        p.label(left,y+6.,w-right-left-8.,tip,&f.small,color);
        p.button(w-right,y+4.,right-12.,24.,self.tab==Tab::Usage);
        let value=self.context().map(|v|v.2);
        p.context_ring(w-right+15.,y+16.,value);
        let label=value.map_or_else(||crate::language::tr("未知","—").into(),|v|format!("{v}%"));
        p.paragraph(rect(w-right+26.,y+4.,40.,24.),&label,&f.caption,if value.is_some() { PAL.link } else { PAL.muted });
        p.paragraph(rect(w-right+66.,y+4.,right-80.,24.),if w<600. { crate::language::tr("用量","Usage") } else { summary },&f.caption,if self.stale { PAL.accent } else { PAL.text });
    }

    fn codex_caption(&self,w:f32)->String {
        if w>=850. {
            let u=self.last.tokens.as_ref();
            let cache=percent(u.and_then(|t|t.cache_percent()));
            let left=self.limits.primary.as_ref().or(self.limits.secondary.as_ref()).map_or_else(||"额度".into(),|v|format!("{}余 {}",period(v.minutes),remaining(v)));
            format!("{}   缓存 {cache}   {left}  ›",self.time())
        } else { crate::language::tr("用量 ›","Usage ›").into() }
    }

    fn finish_catalog(&mut self)->bool {
        let Some(rx)=&self.catalog else { return false };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty)=>return false,
            Ok(Ok(models))=>self.models=models,
            Ok(Err(e))=>self.catalog_error=Some(e),
            Err(_)=>self.catalog_error=Some("读取模型失败，请刷新重试"),
        }
        self.catalog=None;
        self.open()
    }
}

impl chat::Chat {
    fn sync_meter(&mut self) {
        if let Some(session)=&self.claude {
            self.meter.locked=(!session.can_switch()).then_some(if session.project.is_none() {
                "临时对话不保存记录，请新建会话切换模型"
            } else { "项目会话成功保存一轮后可切换模型" });
        }
        if let Some(session)=&self.gemini {
            self.meter.finish_catalog();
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
            dc.PushAxisAlignedClip(&rect(0.,HEADER,w,y+height+6.-HEADER),D2D1_ANTIALIAS_MODE_ALIASED);
            dc.SetTransform(&windows_numerics::Matrix3x2::translation(x,y-HEADER+offset));
        }
        let press=p.press.map(|([l,t,w,h],v)|([l-x,t-y+HEADER,w,h],v));
        let p=Paint { gfx:p.gfx,fonts:p.fonts,press };
        p.veil(-4.,HEADER-3.,width+8.,height+10.,12.,0,0.34);
        p.round(0.,HEADER,width,height,10.,PAL.track);
        p.round(1.,HEADER+1.,width-2.,height-2.,9.,PAL.panel);
        self.chat.meter.draw(&p,width,panel.viewport(),self.chat.busy);
        if closing { self.chat.meter.tab=Tab::Closed; self.chat.meter.top=0; }
        unsafe { dc.SetTransform(&windows_numerics::Matrix3x2::identity()); dc.PopAxisAlignedClip(); }
    }

    pub(super) fn meter_footer(&self,p:&Paint,w:f32,h:f32,tip:&str,color:u32,mode:&str) {
        let m=&self.chat.meter;
        let mut caption=m.caption();
        let summary=if let Some(session)=&self.chat.gemini {
            let s=session.settings();
            if m.next.is_none() { caption=format!("{} · {}  ▾",s.model,effort(&s.effort)); }
            if w>=850. { format!("{} {}",m.time(),crate::language::tr("用量 ›","Usage ›")) } else { crate::language::tr("用量 ›","Usage ›").into() }
        } else if let Some(session)=&self.chat.claude {
            if m.next.is_none() && session.settings.model.is_empty() {
                caption=if session.model.is_empty() { crate::language::tr("Claude · 模型与推理  ▾","Claude · Model ▾").into() } else { format!("{}  ▾",session.model) };
            }
            m.claude_caption(w)
        } else { m.codex_caption(w) };
        m.footer(p,w,h,tip,color,mode,&caption,&summary);
    }

    pub(super) fn meter_submitted(&mut self) {
        let m=&mut self.chat.meter;
        if let Some(session)=&self.chat.claude {
            m.last.settings=session.settings.clone();
            m.routed=session.model.clone();
        } else { return }
        m.checking=None;
    }

    pub(super) fn finish_catalog(&mut self)->bool {
        for chat in &mut self.sessions.others { chat.meter.finish_catalog(); }
        self.chat.meter.finish_catalog() && self.chat.active
    }

    pub(super) fn open_meter(&mut self,hwnd:HWND,tab:Tab,refresh:bool) {
        if self.chat.menu || self.chat.loading { return }
        self.closing_panel=None;
        unsafe { let _=SetFocus(Some(hwnd)); }
        self.files.close();
        self.chat.tasks.save_answer(&self.answer);
        self.chat.tasks.close();
        self.chat.meter.tab=tab;
        self.chat.meter.top=0;
        self.chat.sync_meter();
        let meter=&mut self.chat.meter;
        if self.chat.claude.is_some() {
            if tab==Tab::Models && meter.models.is_empty() { meter.models=crate::claude::models(); }
            return
        }
        if let Some(session)=&self.chat.gemini {
            meter.defaults=session.settings();
            if tab==Tab::Usage || meter.locked.is_some() || meter.catalog.is_some() || !refresh && !meter.models.is_empty() { return }
            let handle=hwnd.0 as usize;
            let (tx,rx)=mpsc::channel();
            meter.catalog_error=None;
            meter.models.clear();
            meter.catalog=Some(rx);
            std::thread::spawn(move || {
                if tx.send(crate::gemini::acp::models(refresh)).is_ok() {
                    unsafe { let _=PostMessageW(Some(HWND(handle as _)),MEASURED,WPARAM(0),LPARAM(0)); }
                }
            });
            return
        }
        self.connect();
        let chat=&mut self.chat;
        let meter=&mut chat.meter;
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
}
