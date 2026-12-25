//! 同一账号的额度在各个项目间共享。只查询本机登录，无须创建对话或发送消息。
use super::*;
use crate::{clock,codex::{Event,usage::Limits},quota::{self,Fetch,Kind,Window}};
use std::time::Duration;

pub(super) const READY:u32=WM_APP+41;
pub(super) const TIMER:usize=25;
pub(super) const INTERVAL:i64=120;
const NAMES:[&str;3]=[Agent::Codex.name(),Agent::Claude.name(),Agent::Gemini.name()];
pub(super) const COMPACT:f32=146.;

/// 进度条底轨与热力图空格。浅色主题的分隔线太淡，向轨道色加深到一眼可辨。
pub(super) fn track()->u32 { if PAL.light { blend(PAL.line,PAL.track,0.42) } else { PAL.line } }

/// 剩余 ≤10% 红色、≤25% 琥珀预警，过期或未知灰色。
pub(super) fn remaining_tone(value:Option<f64>,stale:bool,tone:u32)->u32 {
    match value {
        _ if stale=>PAL.muted,
        None=>PAL.muted,
        Some(v) if v<=10.=>PAL.neg,
        Some(v) if v<=25.=>PAL.gold,
        Some(_)=>tone,
    }
}

type Format=windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
thread_local! { static TRAILING:RefCell<Vec<((u32,bool),Format)>>=const { RefCell::new(Vec::new()) }; }

/// 右对齐、单行、超宽省略的数字列格式。按字号与字重各建一次，换字号时只保留最近几份。
pub(super) fn trailing(f:&Fonts,size:f32,bold:bool)->Option<Format> {
    use windows::Win32::Graphics::DirectWrite::*;
    let key=(size.to_bits(),bold);
    if let Some(found)=TRAILING.with_borrow(|v|v.iter().find(|e|e.0==key).map(|e|e.1.clone())) { return Some(found) }
    let made=unsafe {
        let custom=crate::fonts::collection(&f.dw);
        let collection=if f.mono_face==crate::fonts::FAMILY { custom.as_ref() } else { None };
        let fmt=f.dw.CreateTextFormat(f.mono_face,collection,if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
            DWRITE_FONT_STYLE_NORMAL,DWRITE_FONT_STRETCH_NORMAL,size,windows::core::w!("zh-CN")).ok()?;
        fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING).ok()?;
        fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).ok()?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
        let sign=f.dw.CreateEllipsisTrimmingSign(&fmt).ok()?;
        fmt.SetTrimming(&DWRITE_TRIMMING { granularity:DWRITE_TRIMMING_GRANULARITY_CHARACTER,delimiter:0,delimiterCount:0 },&sign).ok()?;
        fmt
    };
    TRAILING.with_borrow_mut(|v|{ if v.len()>=4 { v.remove(0); } v.push((key,made.clone())); });
    Some(made)
}

#[derive(Default)]
struct Account {
    five:Option<Window>,
    week:Option<Window>,
    samples:Vec<(i64,f64)>,
    stamp:i64,
    periods:[u64;2],
    status:&'static str,
}

impl Account {
    fn receive(&mut self,result:Fetch,now:i64) {
        self.status=match &result {
            Fetch::Expired=>"登录过期",
            Fetch::NoLogin=>"未登录",
            Fetch::Changed(_)=>"未提供额度",
            Fetch::Err(s) if s=="HTTP 429"=>"查询受限",
            Fetch::Err(_)=>"查询失败",
            Fetch::Ok(_)=>"",
        };
        if matches!(result,Fetch::Err(_)|Fetch::Expired) && (self.five.is_some() || self.week.is_some()) {
            self.samples.clear();
            return
        }
        let five=result.window(&Kind::Session).cloned();
        let week=result.window(&Kind::Week).cloned();
        // 只有周额度的账号按周计算，周期切换、重置和用量回退后重新采样。
        let previous=self.five.as_ref().or(self.week.as_ref());
        if let Some(w)=five.as_ref().or(week.as_ref()) {
            if previous.is_none_or(|v|v.kind!=w.kind || v.resets!=w.resets || v.pct>w.pct) || now<self.stamp {
                self.samples.clear();
            }
            self.samples.retain(|&(t,_)|t<now && now-t<=1800);
            self.samples.push((now,w.pct));
        } else {
            self.samples.clear();
        }
        self.five=five;
        self.week=week;
        self.stamp=now;
    }

    fn period(&self,i:usize)->String {
        use crate::language::tr;
        // 三家的写法一致：没给时长的按各家惯例，前一个是 5 小时，后一个是每周。
        match if self.periods[i]==0 { [300,10080][i] } else { self.periods[i] } {
            10080=>tr("每周","Week").into(),
            m if m%1440==0=>format!("{}{}",m/1440,tr(" 天","d")),
            m if m%60==0=>format!("{}{}",m/60,tr(" 小时","h")),
            m=>format!("{m}{}",tr(" 分钟","m"))
        }
    }
    fn pace(&self,now:i64)->String {
        if !self.status.is_empty() {
            use crate::language::tr;
            return match self.status {
                "登录过期"=>tr("登录过期","Login expired"),"未登录"=>tr("未登录","Signed out"),
                "未提供额度"=>tr("未提供额度","No quota data"),"查询受限"=>tr("查询受限","Rate limited"),
                _=>tr("查询失败","Query failed"),
            }.into()
        }
        let Some(w)=self.five.as_ref().or(self.week.as_ref()) else { return crate::language::tr("速率未知","Rate unknown").into() };
        if now-self.stamp>INTERVAL*2 || w.resets.is_some_and(|t|t<=now) { return crate::language::tr("等待刷新","Refresh pending").into() }
        let Some(rate)=quota::burn_rate(&self.samples,now) else { return crate::language::tr("速率采样中","Sampling").into() };
        format!("{} {:.1}%/{}",self.period(usize::from(w.kind!=Kind::Session)),rate*3600.,crate::language::tr("小时","h"))
    }
}

fn codex_limits(limits:Limits)->(Fetch,[u64;2]) {
    let mut data=[limits.primary,limits.secondary].into_iter().flatten().filter(|w|w.minutes.is_some_and(|n|n>0)).collect::<Vec<_>>();
    data.sort_by_key(|w|w.minutes);
    let mut periods=[0;2];
    let standalone=data.len()==1;
    let windows=data.into_iter().enumerate().map(|(i,w)|{
        let minutes=w.minutes.unwrap();
        let slot=if standalone && minutes>=10080 { 1 } else { i };
        periods[slot]=minutes;
        Window { kind:if slot==0 { Kind::Session } else { Kind::Week },pct:100.-w.remaining,resets:w.reset.and_then(|v|i64::try_from(v).ok()) }
    }).collect::<Vec<_>>();
    (if windows.is_empty() { Fetch::Changed(String::new()) } else { Fetch::Ok(windows) },periods)
}

fn codex(client:Option<Client>)->(Fetch,[u64;2]) {
    let Some(c)=client else { return (Fetch::Err(String::new()),[0;2]) };
    let deadline=Instant::now()+Duration::from_secs(35);
    if c.inspect() {
        while let Ok(event)=c.events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            #[cfg(not(test))]
            let crate::wire::Data::Event(event)=event else { continue };
            match event {
                Event::Limits(Some(data))=>return codex_limits(data),
                Event::Closed(_)|Event::Inspected|Event::Limits(None)=>break,
                _=>{}
            }
        }
    }
    (Fetch::Err(String::new()),[0;2])
}

fn gemini(mut query:impl FnMut()->Fetch,refresh:impl FnOnce())->Fetch {
    match query() {
        Fetch::Expired=>{ refresh(); query() }
        result=>result,
    }
}

#[test]
fn expired_quota_retries_only_once_and_errors_do_not_refresh() {
    let (mut requests,mut refreshes)=(0,0);
    let result=gemini(||{requests+=1; Fetch::Expired},||refreshes+=1);
    assert!(matches!(result,Fetch::Expired));
    assert_eq!((requests,refreshes),(2,1));
    let result=gemini(||Fetch::Err("HTTP 429".into()),||panic!("不应刷新"));
    assert!(matches!(result,Fetch::Err(_)));
}

#[derive(Default)]
pub(super) struct Usage {
    accounts:[Account;3],
    pending:Option<Receiver<(usize,Fetch,[u64;2])>>,
    last:Option<Instant>,
    remaining:usize,
    service:Option<Client>,
    /// 刚打开时等过后台连上。
    waited:bool,
}

impl Usage {
    pub(super) fn close(&mut self) {
        if let Some(c)=self.service.take() { c.shutdown_workspace(); }
    }

    pub(super) fn summary(&self,agent:&str)->String {
        let Some(i)=NAMES.iter().position(|s|*s==agent) else { return String::new() };
        let a=&self.accounts[i];
        let now=clock::now();
        let stale=!a.status.is_empty() || now-a.stamp>INTERVAL*2;
        let labels=[&a.five,&a.week].into_iter().flatten().map(|v|{
            let mark=if stale || v.resets.is_some_and(|t|t<=now) { crate::language::tr("过期 ","Stale ") } else { "" };
            format!("{mark}{:.0}%",100.-v.pct)
        }).collect::<Vec<_>>();
        if labels.is_empty() { self.readiness(agent).into() } else { labels.join(" / ") }
    }

    pub(super) fn signed_out(&self,i:usize)->bool { self.accounts[i].status=="未登录" }

    pub(super) fn readiness(&self,agent:&str)->&'static str {
        use crate::language::tr;
        let i=NAMES.iter().position(|&s|s==agent).unwrap_or(0);
        if !crate::members::installed(i) { return tr("未安装","Not installed") }
        let a=&self.accounts[i];
        match a.status {
            "未登录"|"登录过期"=>tr("需登录","Sign in"),
            "查询受限"=>tr("查询受限，请稍后刷新","Rate limited. Retry later"),
            "查询失败"=>tr("暂时无法读取额度","Quota unavailable"),
            "" if a.five.is_some() || a.week.is_some()=>tr("已就绪","Ready"),
            _=>tr("已安装，登录待确认","Installed, sign-in unverified"),
        }
    }

    // Codex 按回执中的真实周期展示。只返回周额度时，不为 5 小时预留一行。
    fn weekly_only(&self)->bool {
        self.accounts[0].five.is_none()
    }

    #[cfg(test)]
    pub(super) fn example(&mut self) {
        let now=clock::now();
        for (i,a) in self.accounts.iter_mut().enumerate() {
            let values=|pct|Fetch::Ok(vec![Window {kind:Kind::Session,pct,resets:Some(now+10800)},Window {kind:Kind::Week,pct:32.,resets:Some(now+213000)}]);
            if i==0 {
                for (at,pct) in [(now-600,30.),(now,32.)] {
                    a.receive(Fetch::Ok(vec![Window {kind:Kind::Week,pct,resets:Some(now+213000)}]),at);
                }
            } else if i==1 { a.receive(values(27.),now); }
        }
    }

    pub(super) fn refresh(&mut self,hwnd:HWND) {
        if self.pending.is_some() || self.last.is_some_and(|t|t.elapsed()<Duration::from_secs(15)) { return }
        // 后台还没连上时问不到 Codex。先等一次，连上会再叫，一直连不上就由定时刷新查另外两家。
        if !cfg!(test) && !crate::bridge::online() && !std::mem::replace(&mut self.waited,true) { return }
        let home=std::env::var_os("USERPROFILE").map(PathBuf::from);
        let dir=std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).filter(|p|p.is_absolute())
            .or_else(||home.map(|p|p.join(".claude")));
        let client=current().and_then(|d|shared_client(crate::projects::real(&d.dir))).or_else(||{
            self.close();
            let root=Client::launch(None);
            let child=std::env::current_dir().ok().and_then(|dir|root.fork_at(&dir));
            self.service=Some(root);
            child
        });
        let (tx,rx)=mpsc::channel();
        self.pending=Some(rx);
        self.last=Some(Instant::now());
        self.remaining=3;
        let h=hwnd.0 as usize;
        let mut client=client;
        for i in 0..3 {
            let tx=tx.clone();
            let dir=dir.clone();
            let lane=client.take();
            std::thread::spawn(move ||{
                let (result,periods)=match i {
                    0=>codex(lane),
                    1=>(crate::window::commands::native::claude_usage().unwrap_or_else(||{
                        dir.as_deref().map_or(Fetch::NoLogin,|d|quota::fetch(d,quota::proxy(d).as_deref()))
                    }),[0;2]),
                    _=>(crate::window::commands::native::gemini_usage().unwrap_or_else(||{
                        // 隔离工作台不回退到系统凭据，避免测试会话显示真实账号的额度。
                        if std::env::var_os("DECKLINE_DATA_DIR").is_some() { return Fetch::NoLogin }
                        gemini(||crate::agy::quota_summary(None),||crate::agy::refresh(None))
                    }),[0;2]),
                };
                if tx.send((i,result,periods)).is_ok() {
                    unsafe { let _=PostMessageW(Some(HWND(h as _)),READY,WPARAM(0),LPARAM(0)); }
                }
            });
        }
    }

    pub(super) fn receive(&mut self) {
        let Some(rx)=&self.pending else { return };
        while let Ok((i,result,periods))=rx.try_recv() {
            if matches!(result,Fetch::Ok(_)) && self.accounts[i].periods!=periods {
                self.accounts[i].samples.clear();
                self.accounts[i].periods=periods;
            }
            if let Fetch::Ok(windows)=&result { crate::members::reading(i,&windows.iter().filter(|w|matches!(w.kind,Kind::Session|Kind::Week)).map(|w|(w.pct,w.resets)).collect::<Vec<_>>()); }
            self.accounts[i].receive(result,clock::now());
            self.remaining-=1;
        }
        if self.remaining==0 {
            self.pending=None;
            if let Some(service)=self.service.take() { std::thread::spawn(move ||service.shutdown_workspace()); }
        }
    }

    /// 已读到结果却没有任何额度的账号只占一行状态。
    fn single(a:&Account)->bool { a.stamp>0 && a.five.is_none() && a.week.is_none() }

    fn account_height(&self,i:usize)->f32 {
        if Self::single(&self.accounts[i]) { 30. } else if i==0 && self.weekly_only() { 55. } else { 77. }
    }

    pub(super) fn full_height(&self)->f32 { 33.+(0..3).map(|i|self.account_height(i)).sum::<f32>() }

    pub(super) fn height(&self,h:f32)->f32 {
        let height=self.full_height();
        if h>=height+186. { height } else if h>=336. { height.min(COMPACT) } else { 0. }
    }

    /// 紧凑版只在分到的高度放不下完整版时使用；高度与绘制按同一个完整高度判断。
    pub(super) fn compact(&self,height:f32)->bool { height+0.5<self.full_height() }

    pub(super) fn draw(&self,p:&Paint,x:f32,w:f32,y:f32,height:f32) {
        use crate::language::tr;
        if height==0. { return }
        let now=clock::now();
        let f=p.fonts;
        let compact=self.compact(height);
        let right=x+w-12.;
        let line=|size:f32|(size*1.55).ceil();
        let (small,bold)=(line(f.metrics.small),line(f.metrics.action));
        let numbers=trailing(f,f.metrics.small,false);
        let numbers=numbers.as_ref().unwrap_or(&f.single);
        p.fill(x+13.,y,(w-26.).max(0.),1.,PAL.line);
        p.paragraph(rect(x+16.,y+5.,(w-16.-117.).max(0.),bold+4.),if compact { tr("剩余额度 · 短期 / 长期","Quota · Short / long") } else { tr("剩余 · 重置 · 速率","Remaining · Reset · Rate") },&f.single_bold,PAL.text);
        let label=if self.pending.is_some() { tr("刷新中…","Loading…") }
            else if self.last.is_some_and(|t|t.elapsed()<Duration::from_secs(15)) { tr("刚刚刷新","Updated") } else { tr("刷新额度 ↻","Refresh ↻") };
        p.paragraph(rect(x+w-113.,y+4.,97.,25.),label,&f.caption,PAL.link);
        let mut top=y+32.;
        for (i,a) in self.accounts.iter().enumerate() {
            let weekly=i==0 && self.weekly_only();
            let tone=Agent::ALL[i].tone();
            p.paragraph(rect(x+16.,top,76.,bold),NAMES[i],&f.single_bold,tone);
            let pace=if a.stamp>0 && (!a.status.is_empty() || now-a.stamp>INTERVAL*2) && (a.five.is_some() || a.week.is_some()) { tr("已过期 · 上次数据","Stale · last value").into() } else if a.stamp==0 { tr("等待读取","Waiting").into() } else { a.pace(now) };
            let single=Self::single(a);
            let pace_left=if compact && !single { (x+216.).min(right-90.) } else { x+96. };
            p.paragraph(rect(pace_left,top,(right-pace_left).max(0.),bold),&pace,numbers,if single && !a.status.is_empty() { PAL.gold } else { PAL.muted });
            if single {
                top+=if compact { 37. } else { 30. };
                continue
            }
            for (j,data) in [&a.five,&a.week].into_iter().enumerate() {
                if weekly && j==0 { continue }
                let name=&a.period(j);
                let valid=data.as_ref().filter(|v|v.resets.is_none_or(|t|t>now) && now-a.stamp<=INTERVAL*2);
                let value=data.as_ref().map(|v|(100.-v.pct).clamp(0.,100.));
                let remaining=value.map_or_else(||tr("未知","—").into(),|v|if v>0. && v<1. { "<1%".into() } else { format!("{v:.0}%") });
                let stale=value.is_some() && (valid.is_none() || !a.status.is_empty());
                let remaining=if stale { format!("~{remaining}") } else { remaining };
                let color=remaining_tone(value,stale,tone);
                if compact {
                    if weekly { p.paragraph(rect(x+96.,top,54.,small),name,&f.single,PAL.muted); }
                    p.paragraph(rect(x+96.+j as f32*60.,top,54.,small),&remaining,numbers,color);
                    continue
                }
                let row=top+22.+if weekly { 0. } else { 22.*j as f32 };
                // 列从右往左排：重置时间、剩余百分比都右对齐，进度条吃掉剩下的宽度。
                let reset_w=(w*0.34).clamp(84.,124.);
                let pct_right=right-reset_w-6.;
                let bar=(pct_right-48.-8.-(x+72.)).max(0.);
                p.paragraph(rect(x+16.,row,54.,small),name,&f.single,PAL.muted);
                p.round(x+72.,row+7.,bar,5.,2.5,track());
                if let Some(v)=value {
                    let width=bar*v as f32/100.;
                    if i==Agent::Codex as usize && width>0. {
                        p.round(x+71.,row+6.,width+2.,7.,3.5,blend(track(),tone,0.24));
                    }
                    p.round(x+72.,row+7.,width,5.,2.5,color);
                }
                p.paragraph(rect(pct_right-48.,row,48.,small),&remaining,numbers,color);
                let reset=valid.and_then(|v|v.resets).and_then(|t|u64::try_from(t).ok()).map(sessions::updated)
                    .and_then(|s|s.get(5..).map(|s|format!("↻ {}",s.split_whitespace().collect::<Vec<_>>().join(" ")))).unwrap_or_else(||tr("重置未知","Reset unknown").into());
                p.paragraph(rect(right-reset_w,row,reset_w,small),&reset,numbers,PAL.muted);
            }
            top+=if compact { 37. } else { self.account_height(i) };
        }
    }
}

#[test]
fn codex_shows_only_reported_periods_and_reflows_when_the_account_changes() {
    let mut usage=Usage::default();
    assert!(usage.weekly_only());
    let response=|minutes|crate::codex::usage::Window { minutes:Some(minutes),remaining:98.,reset:Some(20000) };
    for primary in [true,false] {
        let mut limits=Limits::default();
        if primary { limits.primary=Some(response(10080)); } else { limits.secondary=Some(response(10080)); }
        usage.accounts[0].receive(codex_limits(limits).0,1000);
        assert!(usage.weekly_only());
        assert_eq!(usage.height(890.),242.);
        assert_eq!(usage.accounts[0].week.as_ref().unwrap().pct,2.);
    }
    let both=Limits { primary:Some(response(300)),secondary:Some(response(10080)),allowed:None };
    usage.accounts[0].receive(codex_limits(both).0,1500);
    assert!(!usage.weekly_only());
    assert_eq!(usage.height(890.),264.);
    assert_eq!(usage.accounts[0].samples.len(),1);
    let (_,periods)=codex_limits(Limits { primary:Some(response(1440)),secondary:Some(response(60)),allowed:None });
    assert_eq!(periods,[60,1440]);
}

#[test]
fn samples_do_not_cross_resets_or_make_up_missing_periods() {
    let mut a=Account::default();
    let reading=|pct,reset|Fetch::Ok(vec![Window { kind:Kind::Session,pct,resets:Some(reset) }]);
    a.receive(reading(20.,8000),1200);
    assert!(a.week.is_none() && a.pace(1200).contains("采样"));
    a.receive(reading(22.,8000),1560);
    assert_eq!(a.pace(1560),"5 小时 20.0%/小时");
    a.receive(reading(0.,26000),8001);
    assert_eq!(a.samples.len(),1);
    a.receive(Fetch::Expired,8060);
    assert!(a.five.is_some() && a.samples.is_empty());
    assert_eq!(a.stamp,8001);
    for (at,pct) in [(8100,10.),(8460,11.)] {
        a.receive(Fetch::Ok(vec![Window {kind:Kind::Week,pct,resets:Some(9900)}]),at);
    }
    assert_eq!(a.pace(8460),"每周 10.0%/小时");
    // Codex 自己报时长，另两家不报，写出来是一样的。
    let mut told=Account { periods:[300,10080],..Default::default() };
    for (en,want) in [(false,["5 小时","每周"]),(true,["5h","Week"])] {
        crate::language::set(en);
        assert_eq!([0,1].map(|i|a.period(i)),want);
        assert_eq!([0,1].map(|i|told.period(i)),want);
    }
    told.periods=[1440,90];
    assert_eq!([0,1].map(|i|told.period(i)),["1d","90m"]);
    crate::language::set(false);
    assert_eq!([0,1].map(|i|told.period(i)),["1 天","90 分钟"]);
    assert!(a.five.is_none());
}

#[test]
fn warning_tones_and_single_line_accounts() {
    let tone=Agent::Claude.tone();
    assert_eq!(remaining_tone(Some(8.),false,tone),PAL.neg);
    assert_eq!(remaining_tone(Some(10.),false,tone),PAL.neg);
    assert_eq!(remaining_tone(Some(18.),false,tone),PAL.gold);
    assert_eq!(remaining_tone(Some(25.),false,tone),PAL.gold);
    assert_eq!(remaining_tone(Some(26.),false,tone),tone);
    assert_eq!(remaining_tone(Some(5.),true,tone),PAL.muted);
    assert_eq!(remaining_tone(None,false,tone),PAL.muted);
    let mut usage=Usage::default();
    assert_eq!(usage.full_height(),242.);
    usage.accounts[2].receive(Fetch::NoLogin,100);
    assert_eq!(usage.full_height(),242.-77.+30.);
    assert_eq!(usage.accounts[2].pace(100),crate::language::tr("未登录","Signed out"));
    // 两家无额度、一家有额度：面板够高时走完整版，画出进度条与重置时间。
    usage.accounts[1].receive(Fetch::NoLogin,100);
    let full=usage.full_height();
    assert!(full<200.);
    for h in [full+186.,600.] { assert_eq!(usage.height(h),full); assert!(!usage.compact(usage.height(h))); }
    // 三家都只有一行时完整版比紧凑版还矮，不再按 37 的紧凑行距排到框外。
    usage.accounts[0].receive(Fetch::NoLogin,100);
    let full=usage.full_height();
    assert!(full<COMPACT);
    for h in [340.,full+186.] { assert_eq!(usage.height(h),full); assert!(!usage.compact(usage.height(h))); }
    // 默认三家都有额度窗口、侧栏不够高时才退回紧凑版。
    let usage=Usage::default();
    assert!(usage.compact(usage.height(400.)) && usage.height(400.)==COMPACT);
}

#[test]
fn tracks_stay_visible_on_every_theme() {
    fn luminance(rgb:u32)->f64 {
        let channel=|shift:u32|{ let x=((rgb>>shift)&255) as f64/255.; if x<=0.04045 { x/12.92 } else { ((x+0.055)/1.055).powf(2.4) } };
        channel(16)*0.2126+channel(8)*0.7152+channel(0)*0.0722
    }
    let ratio=|a:u32,b:u32|{ let (x,y)=(luminance(a),luminance(b)); (x.max(y)+0.05)/(x.min(y)+0.05) };
    for theme in [crate::style::Theme::Warm,crate::style::Theme::Ink,crate::style::Theme::Paper] {
        PAL.set(theme);
        for bg in [PAL.panel] { assert!(ratio(track(),bg)>=1.5,"{theme:?} {:06X}/{bg:06X}",track()); }
        assert!(ratio(PAL.gold,PAL.panel)>=4.5 && ratio(PAL.neg,PAL.panel)>=4.5);
    }
    PAL.set(crate::style::Theme::Warm);
}

#[test]
#[ignore="仅查询三个本机账号的额度，不发送对话或输出身份"]
fn live_sidebar_limits() {
    let mut usage=Usage::default();
    usage.refresh(HWND::default());
    let start=Instant::now();
    while usage.pending.is_some() {
        assert!(start.elapsed()<Duration::from_secs(70));
        std::thread::sleep(Duration::from_millis(50));
        usage.receive();
    }
    for (name,account) in NAMES.iter().zip(usage.accounts) {
        assert!(account.five.is_some() || account.week.is_some(),"{name} {}",account.status);
        let found=|v:Option<Window>|v.map(|w|(w.pct.round(),w.resets.is_some()));
        eprintln!("{name} {} 5h {:?} 周 {:?}",account.status,found(account.five),found(account.week));
    }
}
