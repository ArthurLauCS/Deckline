//! 同一账号的额度在各个项目间共享。只查询本机登录，无须创建对话或发送消息。
use super::*;
use crate::{clock,codex::{Client,Event,usage::Limits},quota::{self,Fetch,Kind,Window}};
use std::time::Duration;

pub(super) const READY:u32=WM_APP+41;
pub(super) const TIMER:usize=25;
pub(super) const INTERVAL:i64=120;
const NAMES:[&str;3]=[Agent::Codex.name(),Agent::Claude.name(),Agent::Gemini.name()];

#[derive(Default)]
struct Account {
    five:Option<Window>,
    week:Option<Window>,
    samples:Vec<(i64,f64)>,
    stamp:i64,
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

    fn pace(&self,now:i64)->String {
        if !self.status.is_empty() { return self.status.into() }
        let Some(w)=self.five.as_ref().or(self.week.as_ref()) else { return "速率未知".into() };
        if now-self.stamp>INTERVAL*2 || w.resets.is_some_and(|t|t<=now) { return "等待刷新".into() }
        let Some(rate)=quota::burn_rate(&self.samples,now) else { return crate::language::tr("速率采样中","Sampling").into() };
        format!("{} {:.1}%/小时",if w.kind==Kind::Session { "5h" } else { "周" },rate*3600.)
    }
}

fn codex_limits(limits:Limits)->Fetch {
    let windows=[limits.primary,limits.secondary].into_iter().flatten().filter_map(|w|{
        let kind=match w.minutes? { 300=>Kind::Session,10080=>Kind::Week,_=>return None };
        Some(Window { kind,pct:100.-w.remaining,resets:w.reset.and_then(|v|i64::try_from(v).ok()) })
    }).collect::<Vec<_>>();
    if windows.is_empty() { Fetch::Changed(String::new()) } else { Fetch::Ok(windows) }
}

fn codex(client:Option<Client>)->Fetch {
    let c=client.unwrap_or_else(||Client::launch(None));
    let deadline=Instant::now()+Duration::from_secs(35);
    if c.inspect() {
        while let Ok(event)=c.events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            match event {
                Event::Limits(Some(data))=>return codex_limits(data),
                Event::Closed(_)|Event::Inspected|Event::Limits(None)=>break,
                _=>{}
            }
        }
    }
    Fetch::Err(String::new())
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
    pending:Option<Receiver<(usize,Fetch)>>,
    last:Option<Instant>,
    remaining:usize,
}

impl Usage {
    pub(super) fn readiness(&self,agent:&str)->&'static str {
        use crate::language::tr;
        let installed=match agent {
            "Claude"=>crate::claude_exe::find().is_some(),
            "Gemini"=>crate::gemini::acp::executable().is_some(),
            _=>crate::codex::executable().is_some(),
        };
        if !installed { return tr("未安装","Not installed") }
        let a=&self.accounts[NAMES.iter().position(|&s|s==agent).unwrap_or(0)];
        match a.status {
            "未登录"|"登录过期"=>tr("需登录","Sign in"),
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
        let home=std::env::var_os("USERPROFILE").map(PathBuf::from);
        let dir=std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).filter(|p|p.is_absolute())
            .or_else(||home.map(|p|p.join(".claude")));
        let client=current().and_then(|d|shared_client(&d.dir));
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
                let result=if i==0 { codex(lane) } else {
                    let proxy=dir.as_deref().and_then(quota::proxy);
                    if i==1 { dir.as_deref().map_or(Fetch::NoLogin,|d|quota::fetch(d,proxy.as_deref())) }
                    else {
                        let proxy=proxy.as_deref();
                        gemini(||crate::agy::quota_summary(proxy),||crate::agy::refresh(proxy))
                    }
                };
                if tx.send((i,result)).is_ok() {
                    unsafe { let _=PostMessageW(Some(HWND(h as _)),READY,WPARAM(0),LPARAM(0)); }
                }
            });
        }
    }

    pub(super) fn receive(&mut self) {
        let Some(rx)=&self.pending else { return };
        while let Ok((i,result))=rx.try_recv() {
            self.accounts[i].receive(result,clock::now());
            self.remaining-=1;
        }
        if self.remaining==0 { self.pending=None; }
    }

    pub(super) fn height(&self,h:f32)->f32 {
        let height=if self.weekly_only() { 242. } else { 264. };
        if h>=height+186. { height } else if h>=336. { 146. } else { 0. }
    }

    pub(super) fn draw(&self,p:&Paint,x:f32,y:f32,height:f32) {
        if height==0. { return }
        let now=clock::now();
        let f=p.fonts;
        let compact=height<200.;
        p.fill(x+13.,y,318.,1.,PAL.line);
        p.label(x+16.,y+7.,210.,if compact { crate::language::tr("剩余额度 · 5 小时 / 每周","Remaining · 5h / week") } else { crate::language::tr("剩余 · 重置 · 速率","Remaining · Reset · Rate") },&f.bold,PAL.text);
        let label=if self.pending.is_some() { crate::language::tr("刷新中…","Loading…") }
            else if self.last.is_some_and(|t|t.elapsed()<Duration::from_secs(15)) { crate::language::tr("刚刚刷新","Updated") } else { crate::language::tr("刷新额度 ↻","Refresh ↻") };
        p.paragraph(rect(x+231.,y+4.,97.,25.),label,&f.caption,PAL.link);
        let mut top=y+32.;
        for (i,a) in self.accounts.iter().enumerate() {
            let weekly=i==0 && self.weekly_only();
            let tone=Agent::ALL[i].tone();
            p.label(x+16.,top,84.,NAMES[i],&f.bold,tone);
            let pace=if a.stamp==0 { crate::language::tr("等待读取","Waiting").into() } else { a.pace(now) };
            p.paragraph(rect(x+211.,top,123.,20.),&pace,&f.caption,PAL.muted);
            for (j,(name,data)) in [(crate::language::tr("5 小时","5h"),&a.five),(crate::language::tr("每周","Week"),&a.week)].into_iter().enumerate() {
                if weekly && j==0 { continue }
                let valid=data.as_ref().filter(|v|v.resets.is_none_or(|t|t>now) && now-a.stamp<=INTERVAL*2);
                let value=valid.map(|v|(100.-v.pct).clamp(0.,100.));
                let remaining=value.map_or_else(||crate::language::tr("未知","—").into(),|v|if v>0. && v<1. { "<1%".into() } else { format!("{v:.0}%") });
                let color=if value.is_some_and(|v|v<=10.) { PAL.neg } else if value.is_some() { tone } else { PAL.muted };
                if compact {
                    if weekly { p.label(x+95.,top,55.,crate::language::tr("每周","Week"),&f.small,PAL.muted); }
                    p.label(x+95.+j as f32*60.,top,57.,&remaining,&f.small,color);
                    continue
                }
                let row=top+22.+if weekly { 0. } else { 22.*j as f32 };
                p.label(x+16.,row,54.,name,&f.small,PAL.muted);
                p.round(x+72.,row+7.,60.,5.,2.5,PAL.line);
                if let Some(v)=value {
                    let width=0.60*v as f32;
                    if i==Agent::Codex as usize && width>0. {
                        p.round(x+71.,row+6.,width+2.,7.,3.5,blend(PAL.line,tone,0.24));
                    }
                    p.round(x+72.,row+7.,width,5.,2.5,color);
                }
                p.label(x+140.,row,47.,&remaining,&f.small,color);
                let reset=valid.and_then(|v|v.resets).and_then(|t|u64::try_from(t).ok()).map(sessions::updated)
                    .and_then(|s|s.get(5..).map(|s|format!("{s} 重置"))).unwrap_or_else(||"重置时间未知".into());
                p.label(x+190.,row,142.,&reset,&f.small,PAL.muted);
            }
            top+=if compact { 37. } else if weekly { 55. } else { 77. };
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
        usage.accounts[0].receive(codex_limits(limits),1000);
        assert!(usage.weekly_only());
        assert_eq!(usage.height(890.),242.);
        assert_eq!(usage.accounts[0].week.as_ref().unwrap().pct,2.);
    }
    let both=Limits { primary:Some(response(300)),secondary:Some(response(10080)),allowed:None };
    usage.accounts[0].receive(codex_limits(both),1500);
    assert!(!usage.weekly_only());
    assert_eq!(usage.height(890.),264.);
    assert_eq!(usage.accounts[0].samples.len(),1);
}

#[test]
fn samples_do_not_cross_resets_or_make_up_missing_periods() {
    let mut a=Account::default();
    let reading=|pct,reset|Fetch::Ok(vec![Window { kind:Kind::Session,pct,resets:Some(reset) }]);
    a.receive(reading(20.,8000),1200);
    assert!(a.week.is_none() && a.pace(1200).contains("采样"));
    a.receive(reading(22.,8000),1560);
    assert_eq!(a.pace(1560),"5h 20.0%/小时");
    a.receive(reading(0.,26000),8001);
    assert_eq!(a.samples.len(),1);
    a.receive(Fetch::Expired,8060);
    assert!(a.five.is_none() && a.samples.is_empty());
    for (at,pct) in [(8100,10.),(8460,11.)] {
        a.receive(Fetch::Ok(vec![Window {kind:Kind::Week,pct,resets:Some(9900)}]),at);
    }
    assert_eq!(a.pace(8460),"周 10.0%/小时");
    assert!(a.five.is_none());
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
