//! 独立缓存历史汇总。增量扫描器每次启动都从空集开始，避免重启重复累加。
use super::*;
use crate::{clock,tokens};
use std::collections::BTreeMap;
use windows::Win32::System::Threading::{SetThreadPriority,GetCurrentThread,THREAD_MODE_BACKGROUND_BEGIN};

pub(super) const READY:u32=WM_APP+42;
const WEEKS:usize=16;
const FULL:f32=190.;
/// 周几标签列；网格、筛选栏与底行都从这里左对齐，宽侧栏不再孤悬居中。
const LEFT:f32=10.;
const DAYS:f32=28.;
const MONTHS:f32=30.;
const CELLS:f32=48.;
const FOOT:f32=164.;
/// 悬停编号：小于它的是日期格，往上依次是 4 个筛选和折叠按钮。
pub(super) const CHROME:usize=1<<20;
const FILTERS:[Option<Agent>;4]=[None,Some(Agent::Claude),Some(Agent::Codex),Some(Agent::Gemini)];
type Counts=[u64;3];
type Days=BTreeMap<i32,Counts>;

#[derive(Default)]
pub(super) struct Heat {
    days:Days,
    rx:Option<Receiver<Days>>,
    pub(super) toggle:[Option<bool>;2],
    filter:usize,
    pub hover:Option<usize>,
    loaded:bool,
    legend:std::cell::Cell<((u32,bool),[f32;2])>,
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
        let Some(rx)=self.rx.as_ref() else { return };
        loop {
            match rx.try_recv() {
                Ok(days)=>{ self.days=days; self.loaded=true; }
                Err(mpsc::TryRecvError::Empty)=>break,
                Err(mpsc::TryRecvError::Disconnected)=>{ self.loaded=true; break }
            }
        }
    }

    fn scanning(&self)->bool { self.rx.is_some() && !self.loaded }

    pub fn height(&self,h:f32,dual:bool)->f32 {
        if h<490. { 0. } else if h>=660. && self.toggle[dual as usize].unwrap_or(dual) { FULL } else { 30. }
    }

    fn grid(w:f32)->(f32,f32) {
        let left=LEFT+DAYS;
        (left,((w-left-12.)/WEEKS as f32).floor().clamp(6.,16.))
    }

    pub fn hit(x:f32,y:f32,w:f32,height:f32)->Option<usize> {
        if x<0. || y<0. || x>=w || y>=height { return None }
        if y<32. {
            let (left,width)=Self::filters(w);
            if height<FULL || x<left { return Some(CHROME+4) }
            let i=((x-left)/width) as usize;
            return (i<4).then_some(CHROME+i)
        }
        let (left,pitch)=Self::grid(w);
        if height<FULL || x<left || y<CELLS { return None }
        let (col,row)=(((x-left)/pitch) as usize,((y-CELLS)/pitch) as usize);
        let index=col*7+row;
        (col<WEEKS && row<7 && index<=(WEEKS-1)*7+clock::weekday(clock::today()) as usize).then_some(index)
    }

    /// 筛选栏与网格同宽，右端对齐网格最后一列。
    fn filters(w:f32)->(f32,f32) {
        let (left,pitch)=Self::grid(w);
        (left,pitch*WEEKS as f32/4.)
    }

    pub fn click(&mut self,x:f32,y:f32,w:f32,height:f32,dual:bool) {
        if y>=32. { return }
        let (left,width)=Self::filters(w);
        if height<FULL || x<left { self.toggle[dual as usize]=Some(height<FULL); }
        else if x<left+4.*width { self.filter=(((x-left)/width) as usize).min(3); }
        self.hover=None;
    }

    fn day(&self)->Option<usize> { self.hover.filter(|&i|i<CHROME) }

    /// 「少」「多」两个图例字只在字号或语言变化时测一次。
    fn legend_words(&self,p:&Paint)->[f32;2] {
        let key=(p.fonts.metrics.small.to_bits(),crate::language::is_en());
        let (old,widths)=self.legend.get();
        if old==key { return widths }
        let measure=|text:&str|unsafe {
            let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
            p.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&p.fonts.single,512.,32.)
                .and_then(|l|l.GetMetrics(&mut m)).map_or(0.,|_|m.width.ceil())
        };
        let [less,more]=legend_labels();
        let widths=[measure(less),measure(more)];
        self.legend.set((key,widths));
        widths
    }

    pub fn draw(&self,p:&Paint,top:f32,w:f32,h:f32) {
        use crate::language::tr;
        if h<=0. { return }
        let f=p.fonts;
        p.fill(0.,top,w,h,PAL.panel);
        p.fill(10.,top,w-20.,1.,PAL.line);
        let chrome=self.hover.filter(|&i|i>=CHROME).map(|i|i-CHROME);
        if h<FULL {
            if chrome.is_some() { p.round(4.,top+3.,w-8.,26.,5.,PAL.hover); }
            p.chevron(21.,top+15.,0.,PAL.muted);
            p.line(38.,top+4.,w-48.,tr("用量热力图 · 近 16 周","Usage heatmap · last 16 weeks"),&f.single,PAL.muted);
            return
        }
        if chrome==Some(4) { p.round(8.,top+4.,26.,24.,5.,PAL.hover); }
        p.chevron(21.,top+15.,1.,PAL.muted);
        let (left,width)=Self::filters(w);
        for (i,a) in FILTERS.iter().enumerate() {
            let x=left+i as f32*width;
            if i==self.filter {
                p.round(x,top+4.,width,24.,5.,PAL.line);
                p.round(x+1.,top+5.,width-2.,22.,4.,PAL.surface);
            } else if chrome==Some(i) { p.round(x,top+4.,width,24.,5.,PAL.hover); }
            p.paragraph(rect(x,top+4.,width,24.),a.map_or(tr("融合","All"),Agent::name),&f.caption,a.map_or(PAL.text,Agent::tone));
        }
        let today=clock::today();
        let start=today-clock::weekday(today) as i32-7*(WEEKS as i32-1);
        let values=|day|self.days.get(&day).copied().unwrap_or_default();
        let filter=FILTERS[self.filter];
        let count=|v:Counts|filter.map_or_else(||v.iter().sum::<u64>(),|a|v[a as usize]);
        let q=tokens::quartiles((start..=today).map(|d|count(values(d))));
        let (left,pitch)=Self::grid(w);
        let grid_right=left+pitch*WEEKS as f32;
        for (col,label) in month_marks(start) {
            let x=left+col as f32*pitch;
            p.paragraph(rect(x,top+MONTHS,(grid_right-x).min(44.),17.),&label,&f.single,PAL.muted);
        }
        for (row,label) in weekday_marks() {
            p.paragraph(rect(LEFT,top+CELLS+row as f32*pitch-2.,DAYS-2.,pitch+1.),label,&f.single,PAL.muted);
        }
        let ramp=filter.map_or(PAL.muted,Agent::tone);
        for date in start..=today {
            let i=(date-start) as usize;
            let (x,y)=(left+(i/7) as f32*pitch,top+CELLS+(i%7) as f32*pitch);
            let v=values(date);
            let tone=filter.map_or_else(||mixed(v),Agent::tone);
            let level=tokens::level(count(v),&q);
            if self.day()==Some(i) { p.round(x-1.,y-1.,pitch-1.,pitch-1.,3.,PAL.text); }
            p.round(x,y,pitch-3.,pitch-3.,2.,cell(level,tone));
        }
        if (start..=today).all(|d|count(values(d))==0) {
            let gy=top+CELLS+pitch*2.5;
            p.round(left+8.,gy,(grid_right-left-16.).max(0.),26.,6.,PAL.panel);
            let text=if self.scanning() { tr("正在扫描用量…","Scanning usage…") } else { tr("暂无用量数据","No usage yet") };
            p.paragraph(rect(left+8.,gy,(grid_right-left-16.).max(0.),26.),text,&f.caption,PAL.muted);
        }
        // 底行：左侧日期与筛选口径一致的用量，右侧 5 阶图例，与网格右缘对齐。
        let fy=top+FOOT;
        let words=self.legend_words(p);
        let show_words=grid_right-LEFT>=280.;
        let swatches=5.*11.-2.;
        let legend=swatches+if show_words { words[0]+words[1]+12. } else { 0. };
        let mut lx=grid_right-legend;
        let [less,more]=legend_labels();
        if show_words { p.paragraph(rect(lx,fy,words[0]+2.,22.),less,&f.single,PAL.muted); lx+=words[0]+6.; }
        for level in 0..5 { p.round(lx+level as f32*11.,fy+6.,9.,9.,2.,cell(level,ramp)); }
        if show_words { p.paragraph(rect(lx+swatches+6.,fy,words[1]+2.,22.),more,&f.single,PAL.muted); }
        let date=self.day().map_or(today,|i|(start+i as i32).min(today));
        let v=values(date);
        let room=(grid_right-legend-LEFT-10.).max(0.);
        p.paragraph(rect(LEFT+2.,fy,room,22.),&fit_footer(date,filter,count(v),room,f.metrics.small),&f.single,PAL.text);
        if self.day().is_some() {
            let sum=v.iter().sum::<u64>();
            let (cx,cw)=(LEFT-2.,(grid_right-LEFT+4.).max(0.));
            let (row,card)=(22.,4.*22.+12.);
            let cy=top-card-4.;
            p.round(cx,cy,cw,card,6.,PAL.edge);
            p.round(cx+1.,cy+1.,cw-2.,card-2.,5.,PAL.popup);
            let numbers=super::usage::trailing(f,f.metrics.small,false);
            let numbers=numbers.as_ref().unwrap_or(&f.single);
            let bold=super::usage::trailing(f,f.metrics.action,true);
            let bold=bold.as_ref().unwrap_or(&f.single_bold);
            let (y0,m,d)=clock::civil(date);
            p.paragraph(rect(cx+12.,cy+6.,cw-24.,row),&format!("{y0}-{m:02}-{d:02} {}",weekday_word(date)),&f.single_bold,PAL.text);
            p.paragraph(rect(cx+12.,cy+6.,cw-24.,row),&tokens::fmt(sum),bold,PAL.text);
            for (i,a) in Agent::ALL.iter().enumerate() {
                let n=v[*a as usize];
                let y=cy+6.+(i+1) as f32*row;
                p.paragraph(rect(cx+12.,y,cw*0.4,row),a.name(),&f.single,a.tone());
                p.paragraph(rect(cx+12.,y,cw-24.-64.,row),&tokens::fmt(n),numbers,a.tone());
                p.paragraph(rect(cx+12.,y,cw-24.,row),&format!("{:.1}%",100.*n as f64/sum.max(1) as f64),numbers,PAL.muted);
            }
        }
    }
}

/// 5 阶强度：0 级用加深过的空格色，其余按比例混入主色。
fn cell(level:usize,tone:u32)->u32 {
    if level==0 { super::usage::track() } else { blend(PAL.panel,tone,[0.,0.38,0.58,0.78,1.][level.min(4)]) }
}

fn weekday_word(day:i32)->&'static str {
    const ZH:[&str;7]=["周一","周二","周三","周四","周五","周六","周日"];
    const EN:[&str;7]=["Mon","Tue","Wed","Thu","Fri","Sat","Sun"];
    let i=clock::weekday(day) as usize;
    if crate::language::is_en() { EN[i] } else { ZH[i] }
}

fn legend_labels()->[&'static str;2] { [crate::language::tr("少","Less"),crate::language::tr("多","More")] }

/// 一、三、五（周一为第 0 行）。
fn weekday_marks()->[(usize,&'static str);3] {
    use crate::language::tr;
    [(0,tr("一","Mon")),(2,tr("三","Wed")),(4,tr("五","Fri"))]
}

/// 每列首日换月时标月份；首列的月份若紧接着又换月就省掉，避免两个标签重叠。
fn month_marks(start:i32)->Vec<(usize,String)> {
    const EN:[&str;12]=["Jan","Feb","Mar","Apr","May","Jun","Jul","Aug","Sep","Oct","Nov","Dec"];
    let month=|col:usize|clock::civil(start+7*col as i32).1;
    let mut marks=Vec::new();
    for col in 0..WEEKS {
        let m=month(col);
        if col>0 && m==month(col-1) { continue }
        if col==0 && (1..4).any(|c|month(c)!=m) { continue }
        marks.push((col,if crate::language::is_en() { EN[(m as usize+11)%12].into() } else { format!("{m}月") }));
    }
    marks
}

/// 底行与悬停卡同一口径：筛选单家时只算这一家并标出名字。
#[cfg(test)]
fn footer(date:i32,filter:Option<Agent>,n:u64)->String { footer_forms(date,filter,n)[0].clone() }

/// 由长到短的底行写法：先省年份和名称，再省日期，用量数字与单位始终保留。
fn footer_forms(date:i32,filter:Option<Agent>,n:u64)->Vec<String> {
    let (y,m,d)=clock::civil(date);
    let amount=tokens::fmt(n);
    match filter {
        Some(a)=>vec![format!("{y}-{m:02}-{d:02} · {} {amount}",a.name()),format!("{m:02}-{d:02} · {} {amount}",a.name()),
            format!("{y}-{m:02}-{d:02} · {amount}"),format!("{m:02}-{d:02} · {amount}"),amount],
        None=>vec![format!("{y}-{m:02}-{d:02} · {amount} tokens"),format!("{m:02}-{d:02} · {amount} tokens"),format!("{m:02}-{d:02} · {amount}"),amount],
    }
}

/// 取放得下的最长写法；全等宽字体按字宽估算，不必每帧排版测量。
fn fit_footer(date:i32,filter:Option<Agent>,n:u64,room:f32,size:f32)->String {
    let forms=footer_forms(date,filter,n);
    let last=forms.len()-1;
    forms.into_iter().enumerate().find(|(i,s)|*i==last || crate::style::mono_width(s,size)<=room-2.).map(|(_,s)|s).unwrap_or_default()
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

#[test]
fn grid_filters_and_footer_share_left_and_right_edges() {
    for w in [278.,312.,420.,540.] {
        let (left,pitch)=Heat::grid(w);
        let (fl,fw)=Heat::filters(w);
        assert_eq!(left,LEFT+DAYS);
        assert_eq!(fl,left);
        assert!((fl+4.*fw-(left+pitch*WEEKS as f32)).abs()<0.01);
        // 宽侧栏也从左边开始，不再居中悬空；窄侧栏右侧留白不少于 12。
        assert!(left+pitch*WEEKS as f32<=w-12.);
        // 最底行与底部日期之间留出可见间距。
        assert!(CELLS+7.*pitch+4.<=FOOT,"{w}");
        assert!(FOOT+22.<=FULL);
    }
    // 宽于 312 时网格到达满尺寸 16。
    assert_eq!(Heat::grid(312.).1,16.);
}

#[test]
fn hover_reports_filters_fold_and_days_separately() {
    let (left,width)=Heat::filters(312.);
    assert_eq!(Heat::hit(16.,12.,312.,FULL),Some(CHROME+4));
    assert_eq!(Heat::hit(left+width*1.5,12.,312.,FULL),Some(CHROME+1));
    assert_eq!(Heat::hit(100.,12.,312.,30.),Some(CHROME+4));
    assert_eq!(Heat::hit(100.,-4.,312.,FULL),None);
    assert_eq!(Heat::hit(left+1.,CELLS+1.,312.,FULL),Some(0));
    assert_eq!(Heat::hit(left+1.,FOOT+4.,312.,FULL),None);
    let mut heat=Heat::default();
    heat.hover=Some(CHROME+2);
    assert_eq!(heat.day(),None);
    heat.click(290.,12.,312.,FULL,false);
    assert_eq!(heat.filter,3);
    heat.click(left+4.*width+2.,12.,600.,FULL,false);
    assert_eq!(heat.filter,3);
}

#[test]
fn legend_months_weekdays_and_footer_use_one_scope() {
    assert_eq!(weekday_marks().map(|m|m.0),[0,2,4]);
    for k in 0..4 { assert_ne!(cell(k,Agent::Claude.tone()),cell(k+1,Agent::Claude.tone())); }
    // 2026-08-31 是周一；首列紧接着换月时不标，之后每次换月各标一次。
    let start=20696;
    assert_eq!(clock::weekday(start),0);
    let marks=month_marks(start);
    assert!(marks.windows(2).all(|m|m[1].0>=m[0].0+3));
    assert_eq!(marks.first().map(|m|m.1.as_str()),Some("9月"));
    assert!(footer(start,Some(Agent::Claude),1500).contains("Claude 1.5K"));
    // 312 宽、英文偏大、单选 Claude：放不下全称时先省年份与名称，用量数字始终完整。
    for room in [60.,120.,150.,190.,260.] {
        let s=fit_footer(start,Some(Agent::Claude),1_234_567,room,13.);
        assert!(s.ends_with(&tokens::fmt(1_234_567)),"{room} {s}");
        assert!(crate::style::mono_width(&s,13.)<=room-2. || s==tokens::fmt(1_234_567),"{room} {s}");
    }
    assert_eq!(fit_footer(start,Some(Agent::Claude),1500,400.,13.),footer(start,Some(Agent::Claude),1500));
    assert!(footer(start,None,1500).starts_with("2026-08-31 · 1.5K"));
    let mut heat=Heat { rx:Some(mpsc::channel().1),..Default::default() };
    assert!(heat.scanning());
    heat.receive();
    assert!(!heat.scanning());
}
