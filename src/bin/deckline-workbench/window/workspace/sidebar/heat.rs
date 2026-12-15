//! 独立缓存历史汇总。增量扫描器每次启动都从空集开始，避免重启重复累加。
use super::*;
use crate::{clock,tokens};
use std::collections::BTreeMap;
use windows::Win32::System::Threading::{SetThreadPriority,GetCurrentThread,THREAD_MODE_BACKGROUND_BEGIN};

pub(super) const READY:u32=WM_APP+42;
const WEEKS:usize=16;
const FULL:f32=168.;
const FILTERS:[Option<Agent>;4]=[None,Some(Agent::Claude),Some(Agent::Codex),Some(Agent::Gemini)];
type Counts=[u64;3];
type Days=BTreeMap<i32,Counts>;

#[derive(Default)]
pub(super) struct Heat {
    days:Days,
    rx:Option<Receiver<Days>>,
    toggle:[Option<bool>;2],
    filter:usize,
    pub hover:Option<usize>,
}

fn totals(days:&tokens::Days)->Days {
    days.iter().map(|(&date,values)|{
        let mut counts=[0;3];
        for ((_,model),t) in values { counts[tokens::agent(model) as usize]+=t.iter().sum::<u64>(); }
        (date,counts)
    }).collect()
}

fn mixed(counts:Counts)->u32 {
    let total=counts.iter().sum::<u64>();
    if total==0 { return PAL.line }
    let mut color=0;
    for shift in [0,8,16] {
        let sum=Agent::ALL.iter().map(|&a|((a.tone()>>shift)&255u32) as f64*counts[a as usize] as f64).sum::<f64>();
        color|=((sum/total as f64).round() as u32)<<shift;
    }
    color
}

impl Heat {
    pub fn start(hwnd:HWND)->Self {
        if cfg!(test) { return Self::default() }
        let (tx,rx)=mpsc::channel();
        let handle=hwnd.0 as usize;
        std::thread::spawn(move ||{
            unsafe { let _=SetThreadPriority(GetCurrentThread(),THREAD_MODE_BACKGROUND_BEGIN); }
            let Some(home)=std::env::var_os("USERPROFILE").map(PathBuf::from) else { return };
            let Some(base)=std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return };
            let cache=base.join("Deckline/Workbench/tokens-v1.txt");
            let mut days=tokens::from_text(&std::fs::read_to_string(&cache).unwrap_or_default());
            let notify=|days:&tokens::Days|tx.send(totals(days)).is_ok() && unsafe {
                PostMessageW(Some(HWND(handle as _)),READY,WPARAM(0),LPARAM(0)).is_ok()
            };
            if !notify(&days) { return }
            let mut scanner=tokens::Scanner::new(home.join(".claude/projects"),crate::agy::dir(&home));
            scanner.codex_dir=Some(std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(||home.join(".codex")));
            loop {
                if scanner.scan() {
                    tokens::merge_max(&mut days,&scanner.days);
                    let _=std::fs::create_dir_all(cache.parent().unwrap());
                    let tmp=cache.with_extension(format!("{}.tmp",std::process::id()));
                    if std::fs::write(&tmp,tokens::to_text(&days)).is_ok() { let _=std::fs::rename(tmp,&cache); }
                }
                if !notify(&days) { break }
                std::thread::sleep(std::time::Duration::from_secs(120));
            }
        });
        Self { rx:Some(rx),..Self::default() }
    }

    pub fn receive(&mut self) {
        if let Some(days)=self.rx.as_ref().and_then(|rx|rx.try_iter().last()) { self.days=days; }
    }

    pub fn height(&self,h:f32,dual:bool)->f32 {
        if h<490. { 0. } else if h>=660. && self.toggle[dual as usize].unwrap_or(dual) { FULL } else { 30. }
    }

    fn grid(w:f32)->(f32,f32) {
        let pitch=((w-24.)/WEEKS as f32).floor().min(16.);
        ((w-pitch*WEEKS as f32)/2.,pitch)
    }

    pub fn hit(x:f32,y:f32,w:f32,height:f32)->Option<usize> {
        let (left,pitch)=Self::grid(w);
        if height<FULL || x<left || y<34. { return None }
        let (col,row)=(((x-left)/pitch) as usize,((y-34.)/pitch) as usize);
        let index=col*7+row;
        (col<WEEKS && row<7 && index<=(WEEKS-1)*7+clock::weekday(clock::today()) as usize).then_some(index)
    }

    fn filters(w:f32)->(f32,f32) {
        let inset=(SIZE.get().project-METRICS.project)*3.;
        (42.-inset,(w-48.)/4.)
    }

    pub fn click(&mut self,x:f32,y:f32,w:f32,height:f32,dual:bool) {
        if y>=32. { return }
        let (left,width)=Self::filters(w);
        if height<FULL || x<left { self.toggle[dual as usize]=Some(height<FULL); }
        else { self.filter=(((x-left)/width) as usize).min(3); }
        self.hover=None;
    }

    pub fn draw(&self,p:&Paint,top:f32,w:f32,h:f32) {
        if h<=0. { return }
        p.fill(0.,top,w,h,PAL.panel);
        p.fill(10.,top,w-20.,1.,PAL.line);
        p.chevron(21.,top+15.,if h<FULL { 0. } else { 1. },PAL.muted);
        if h<FULL {
            p.label(38.,top+5.,w-48.,"用量热力图   ·   近 16 周",&p.fonts.small,PAL.muted);
            return
        }
        let (left,width)=Self::filters(w);
        for (i,a) in FILTERS.iter().enumerate() {
            let x=left+i as f32*width;
            if i==self.filter { p.round(x,top+4.,width,24.,5.,PAL.surface); }
            p.paragraph(rect(x,top+4.,width,24.),a.map_or("融合",Agent::name),&p.fonts.caption,a.map_or(PAL.text,Agent::tone));
        }
        let today=clock::today();
        let start=today-clock::weekday(today) as i32-7*(WEEKS as i32-1);
        let values=|day|self.days.get(&day).copied().unwrap_or_default();
        let filter=FILTERS[self.filter];
        let count=|v:Counts|filter.map_or_else(||v.iter().sum::<u64>(),|a|v[a as usize]);
        let q=tokens::quartiles((start..=today).map(|d|count(values(d))));
        let (left,pitch)=Self::grid(w);
        for date in start..=today {
            let i=(date-start) as usize;
            let (x,y)=(left+(i/7) as f32*pitch,top+34.+(i%7) as f32*pitch);
            let v=values(date);
            let tone=filter.map_or_else(||mixed(v),Agent::tone);
            let level=tokens::level(count(v),&q);
            let col=if level==0 { PAL.line } else { blend(PAL.panel,tone,[0.,0.38,0.58,0.78,1.][level]) };
            if self.hover==Some(i) { p.round(x-1.,y-1.,pitch-1.,pitch-1.,3.,PAL.text); }
            p.round(x,y,pitch-3.,pitch-3.,2.,col);
        }
        let date=self.hover.map_or(today,|i|(start+i as i32).min(today));
        let v=values(date);
        let sum=v.iter().sum::<u64>();
        let (year,m,d)=clock::civil(date);
        p.label(12.,top+h-23.,w-24.,&format!("{year}/{m:02}/{d:02}  ·  {} tokens",tokens::fmt(if self.hover.is_some() { sum } else { count(v) })),&p.fonts.small,PAL.text);
        if self.hover.is_some() {
            p.round(8.,top-91.,w-16.,89.,6.,PAL.edge);
            p.round(9.,top-90.,w-18.,87.,5.,PAL.popup);
            for (i,a) in Agent::ALL.iter().enumerate() {
                let n=v[*a as usize];
                p.label(20.,top-84.+i as f32*26.,w-40.,&format!("{:<8}   {}    {:.1}%",a.name(),tokens::fmt(n),100.*n as f64/sum.max(1) as f64),&p.fonts.single,a.tone());
            }
        }
    }
}

#[test]
fn large_heat_filters_keep_their_right_inset_and_click_targets() {
    SIZE.set(Metrics::for_size(true));
    let (left,width)=Heat::filters(WIDTH);
    assert!(WIDTH-left-4.*width>=12.);
    let mut heat=Heat::default();
    for i in 0..4 {
        heat.click(left+(i as f32+0.5)*width,12.,WIDTH,FULL,true);
        assert_eq!(heat.filter,i);
    }
    SIZE.set(METRICS);
}

#[test]
fn heat_weights_and_auto_fold() {
    assert_eq!(mixed([0,1,0]),Agent::Claude.tone());
    assert_eq!(mixed([1,0,1]),blend(Agent::Codex.tone(),Agent::Gemini.tone(),0.5));
    let mut heat=Heat::default();
    assert_eq!(heat.height(800.,false),30.);
    assert_eq!(heat.height(800.,true),FULL);
    assert_eq!(heat.height(600.,true),30.);
    heat.click(16.,12.,278.,FULL,true);
    assert_eq!(heat.height(800.,true),30.);
    heat.click(16.,12.,278.,30.,false);
    assert_eq!(heat.height(800.,false),FULL);
    for (i,x) in [58.,121.,184.,244.].into_iter().enumerate() {
        heat.click(x,12.,278.,FULL,false);
        assert_eq!(heat.filter,i);
    }
}
