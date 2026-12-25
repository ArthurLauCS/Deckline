//! 进度窗和左屏内侧的常驻进度用同一份快照。窗口不取焦点，点击事项才跳转。
use super::*;

pub(super) const WIDTH:f32=344.;
const HEAD:f32=79.;
const BAR:f32=42.;
const QUOTA_TOP:f32=43.;
fn row()->f32 { 79.+(SIZE.get().project-METRICS.project)*3. }

struct Task {
    target:Target,
    desk:usize,
    side:usize,
    slot:usize,
    state:Change,
}

impl Sidebar {
    fn phase(&self)->f32 { self.animation.map_or(0.,|t|t.elapsed().as_secs_f32()) }

    pub(super) fn spinner(&self,p:&Paint,x:f32,y:f32) {
        let phase=self.phase()*std::f32::consts::TAU;
        for i in 0..8 {
            let (sin,cos)=(phase-i as f32*std::f32::consts::FRAC_PI_4).sin_cos();
            p.round(x+6.*sin-1.5,y-6.*cos-1.5,3.,3.,1.5,blend(PAL.link,PAL.track,i as f32/8.));
        }
    }

    // 同一时钟驱动三处边框。静态描边也能区分未读，关掉动效后无需连续刷新。
    pub(super) fn marquee(&self,p:&Paint,x:f32,y:f32,w:f32,h:f32) {
        use windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT;
        use windows_numerics::Vector2;
        let (x,y,w,h)=(x+1.,y+1.,w-2.,h-2.);
        let edge=D2D1_ROUNDED_RECT { rect:rect(x,y,w,h),radiusX:5.,radiusY:5. };
        let dc=&p.gfx.dc;
        let brush=&p.gfx.brush;
        unsafe {
            brush.SetColor(&color(blend(PAL.panel,PAL.pos,0.62)));
            dc.DrawRoundedRectangle(&edge,brush,1.5,None);
        }
        if self.animation.is_none() { return }
        // 沿两条长边相对行进，越过圆角后在对边继续。
        let half=w+h-4.;
        let point=|s:f32| {
            let s=s.rem_euclid(half*2.);
            let d=s%half;
            let (u,v)=if d<w-10. { (5.+d,0.) }
                else if d<w-2. {
                    let a=(d-w+10.)*std::f32::consts::FRAC_PI_2/8.;
                    (w-5.+5.*a.sin(),5.-5.*a.cos())
                } else if d<half-8. { (w,d-w+7.) }
                else {
                    let a=(half-d)*std::f32::consts::FRAC_PI_2/8.;
                    (w-5.+5.*a.sin(),h-5.+5.*a.cos())
                };
            if s<half { Vector2 { X:x+u,Y:y+v } } else { Vector2 { X:x+w-u,Y:y+h-v } }
        };
        let head=self.phase()*half*0.78;
        unsafe {
            brush.SetColor(&color(PAL.pos));
            for i in 0..20 {
                let d=head-i as f32*5.;
                brush.SetOpacity(1.-(i as f32/20.).powi(2));
                for offset in [0.,half] {
                    dc.DrawLine(point(d+offset),point(d+offset-5.5),brush,3.5,None);
                }
            }
            brush.SetOpacity(1.);
        }
    }

    pub(super) fn runner(&self,p:&Paint,x:f32,y:f32,width:f32) {
        if width<12. { return }
        // 关了动画也要看得出在跑：留一条不动的亮线。
        if self.animation.is_none() { return p.round(x,y,width,3.,1.5,blend(PAL.line,PAL.link,0.6)) }
        let span=(width*0.34).clamp(10.,88.);
        let offset=(width-span)*(0.5-0.5*(self.phase()*3.8).cos());
        p.round(x,y,width,3.,1.5,blend(PAL.line,PAL.link,0.25));
        p.round(x+offset,y,span,3.,1.5,PAL.link);
    }
}

#[derive(Default)]
pub(super) struct List {
    tickers:HashMap<u64,Ticker>,
    usage_top:f32,
    top:usize,
    shown:Vec<(f32,f32,Target)>,
    selected:PathBuf,
    pub(super) all:bool,
    max:usize,
    remainder:i32,
    /// 上次绘制时的实际逻辑宽度；尚未绘制时按默认宽度命中。
    width:f32,

    head:Head,
}

/// 标题栏文字按当前字号与语言实测一次，换字号或语言才重测，绘制时不再创建排版。
#[derive(Default,Clone,Copy,PartialEq,Debug)]
struct Head { key:(u32,bool),title:f32,seg:[f32;2],stats:[f32;4],digit:f32 }

fn measure(f:&Fonts,fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,text:&str)->f32 {
    let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
    unsafe {
        let Ok(layout)=f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,4096.,64.) else { return 0. };
        if layout.GetMetrics(&mut m).is_err() { return 0. }
    }
    m.widthIncludingTrailingWhitespace.ceil()
}

fn stat_labels()->[&'static str;4] {
    use crate::language::tr;
    [tr("待确认","Review"),tr("运行中","Active"),tr("未读","New"),tr("异常","Errors")]
}

fn segment_labels()->[&'static str;2] { [crate::language::tr("当前项目","Project"),crate::language::tr("全部","All")] }

impl Head {
    fn measure(f:&Fonts)->Self {
        let key=(f.metrics.body.to_bits(),crate::language::is_en());
        let labels=stat_labels();
        let segs=segment_labels();
        Self { key,title:measure(f,&f.project,crate::language::tr("任务进度","Tasks")),
            seg:[0,1].map(|i|measure(f,&f.caption,segs[i])+20.),
            stats:[0,1,2,3].map(|i|measure(f,&f.single_bold,labels[i])),digit:measure(f,&f.single_bold,"0") }
    }
}

/// 铃铛四态：全部提醒、仅重要、静默、静音。
#[derive(PartialEq,Eq,Debug,Clone,Copy)]
pub(super) struct BellLook { glyph:char,dim:bool,dot:bool,slash:bool }
pub(super) fn bell_look(mode:Reminders,silent:bool)->BellLook {
    let mute=mode==Reminders::Mute;
    BellLook { glyph:if mute { '\u{e7ed}' } else { '\u{ea8f}' },dim:mute,dot:mode==Reminders::Important,slash:silent && !mute }
}

struct Panel {
    quota:bool,
    hwnd:HWND,
    gfx:Rc<Gfx>,
    fonts:Rc<Fonts>,
    surface:Surface,
    size:(u32,u32),
    scale:f32,
    list:List,
    dragging:Option<(POINT,POINT)>,
    hover:Option<[f32;4]>,
}

thread_local! {
    static FLOATING:RefCell<Option<Panel>>=const {RefCell::new(None)};
}

fn panel<T>(f:impl FnOnce(&mut Panel)->T) -> Option<T> {
    FLOATING.with(|cell|cell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn tasks(near:impl Fn(&Path)->bool)->Vec<Task> {
    let mut rows=Vec::new();
    DESKS.with_borrow(|ds|for (desk,d) in ds.iter().enumerate() {
        if !near(&d.dir) { continue }
        for cell in &d.apps {
            let Ok(a)=cell.try_borrow() else { continue };
            for slot in 0..=a.sessions.others.len() {
                let chat=a.slot(slot);
                if chat.relay.background() || chat.relay.worker(chat.key) || chat.marks.archived { continue }
                if let Some(item)=chat.relay.attention(chat.key).filter(|_|chat.local_request().is_none()) {
                    let state=Change::Request(item.request,item.label);
                    rows.push(Task {target:Target::display(a.hwnd,chat,state),desk,side:a.side,slot,state});
                    continue
                }
                let count=rows.len();
                task_states(chat,|state,_|{
                    let request=if let Change::Request(k,_)=state { Some(k) } else { None };
                    rows.push(Task { target:Target::at(a.hwnd,chat,request),desk,side:a.side,slot,state });
                });
                // 队长派完活就停笔，队友还在做，这件事仍在进行。
                if rows.len()==count && chat.relay.underway(chat.key) {
                    rows.push(Task { target:Target::at(a.hwnd,chat,None),desk,side:a.side,slot,state:Change::Running });
                }
            }
        }
    });
    rows.sort_by_key(|r|{
        let rank=r.state.priority();
        (rank,std::cmp::Reverse((r.target.turn,r.target.session)))
    });
    rows
}

// 状态按实际字宽靠右，项目名只使用剩余空间。
// 状态单行、超宽省略，至少给项目名留出 72 DIP。
fn stamp_layout(fonts:&Fonts,x:f32,width:f32,text:&str)->Result<(f32,windows::Win32::Graphics::DirectWrite::IDWriteTextLayout)> {
    unsafe {
        let room=(width-24.-52.-29.-72.).max(36.);
        let layout=fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&fonts.single,room,24.)?;
        let mut metrics=Default::default();
        layout.GetMetrics(&mut metrics)?;
        Ok((x+width-24.-metrics.width,layout))
    }
}

// 仅缓存屏幕内仍在运行的任务。短状态留在原位，长命令先停一会，再向左滚到末尾。
struct Ticker {
    text:String,
    layout:windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
    width:f32,
    start:Instant,
}

impl Ticker {
    fn new(p:&Paint,text:&str)->Result<Self> {
        let mut metrics=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        unsafe {
            let layout=p.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&p.fonts.single,32768.,22.)?;
            layout.GetMetrics(&mut metrics)?;
            Ok(Self { text:text.into(),layout,width:metrics.width,start:Instant::now() })
        }
    }

    fn draw(&self,p:&Paint,x:f32,y:f32,width:f32) {
        let travel=(self.width-width).max(0.);
        // 两端都留阅读时间，平滑折返，不在尾端跳回首字。
        let leg=1.5+travel/36.;
        let time=self.start.elapsed().as_secs_f32()%(2.*leg);
        let offset=((leg-(time-leg).abs()-0.75)*36.).clamp(0.,travel);
        unsafe {
            p.gfx.dc.PushAxisAlignedClip(&rect(x,y,width,22.),D2D1_ANTIALIAS_MODE_ALIASED);
            p.gfx.brush.SetColor(&color(PAL.muted));
            p.gfx.dc.DrawTextLayout(windows_numerics::Vector2 { X:x-offset,Y:y },&self.layout,&p.gfx.brush,D2D1_DRAW_TEXT_OPTIONS_NO_SNAP);
            p.gfx.dc.PopAxisAlignedClip();
        }
    }
}

impl Task {
    fn draw(&self,b:&Sidebar,p:&Paint,x:f32,y:f32,width:f32,tickers:&mut HashMap<u64,Ticker>,height:f32) {
        DESKS.with_borrow(|ds| {
            let desk=&ds[self.desk];
            let Ok(app)=desk.apps[self.side].try_borrow() else { return };
            let chat=app.slot(self.slot);
            let (state,color)=self.state.label();
            let role=screens::seat(self.side," · ");
            let fallback=projects::name(&desk.dir);
            let project=b.labels.get(&desk.dir).map_or(fallback.as_str(),|s|s.split(" · ").next().unwrap_or(s));
            p.round(x+12.,y,width-24.,height-5.,6.,PAL.bg);
            p.round(x+12.,y+9.,3.,height-23.,1.5,color);
            let (tone,icon)=b.tree_index.get(&key(&desk.dir)).map_or((PAL.muted,None),|&(i,_)|{
                let id=&b.shelf.ids[i];
                (view::project_tone(id,b.shelf.colors.get(id)),b.shelf.icons.get(id))
            });
            // 没有自定义图标的项目补首字母徽章，所有标题左缘对齐。
            if !icon.is_some_and(|name|view::icons::draw(p,name,tone,x+22.,y+16.,b.scale)) {
                p.round(x+23.,y+5.,22.,22.,5.,blend(PAL.bg,tone,0.22));
                p.paragraph(rect(x+23.,y+5.,22.,22.),&initial(project),&p.fonts.caption,tone);
            }
            let left=52.;
            let running=self.state==Change::Running;
            let stamp=if running {
                let label=if chat.stopping { crate::language::tr("停止中","Stopping") } else { state };
                chat.started.map_or_else(||label.into(),|t|{
                    let seconds=t.elapsed().as_secs();
                    format!("{label} {}:{:02}",seconds/60,seconds%60)
                })
            } else { state.into() };
            if let Ok((sx,layout))=stamp_layout(p.fonts,x,width,&stamp) {
                p.layout(sx,y+4.,&layout,color);
                if running { b.spinner(p,sx-13.,y+16.); }
                let gap=if running { 29. } else { 8. };
                p.label(x+left,y+5.,(sx-gap-x-left).max(0.),project,&p.fonts.project,PAL.text);
            }
            let extra=row()-79.;
            p.line(x+24.,y+45.+extra,130.,&format!("{role}{} #{}",chat.agent(),chat.number),&p.fonts.single,chat.provider().tone());
            if self.state==Change::Unread { b.marquee(p,x+12.,y,width-24.,height-5.); }
            let detail=if let Some(id)=self.target.request {
                chat.tasks.items().find(|r|r.0==id).map_or("",|r|r.2)
            } else if self.state==Change::Unread || running && !chat.busy && chat.terminal.is_some() { &chat.subject }
                else if self.state==Change::Asking { chat.cli_note() } else { &chat.status };
            // 队长停笔等队友时，写队友做到哪一步。
            let waiting=running && !chat.busy && chat.terminal.is_none();
            let summary=if waiting || self.state==Change::RelayDecision { chat.relay.status().unwrap_or_default() }
            else if running && !chat.stopping && let Some((n,total,current))=chat.tasks.progress() {
                let bar=(width-184.).max(0.);
                p.fill(x+160.,y+56.,bar,3.,super::usage::track());
                p.fill(x+160.,y+56.,bar*n as f32/total as f32,3.,PAL.pos);
                format!("{n} / {total} · {}",if current.is_empty() { detail } else { current })
            } else { detail.chars().take(96).collect() };
            if self.state==Change::Running && b.animation.is_some() {
                b.runner(p,x+24.,y+68.+extra,width-48.);
                let text=summary.replace(['\r','\n']," ");
                if tickers.get(&chat.key).is_none_or(|v|v.text!=text) && let Ok(ticker)=Ticker::new(p,&text) {
                    tickers.insert(chat.key,ticker);
                }
                if let Some(ticker)=tickers.get(&chat.key).filter(|v|v.text==text) {
                    ticker.draw(p,x+24.,y+26.+extra*0.5,width-44.);
                    return
                }
            }
            p.paragraph(rect(x+24.,y+26.+extra*0.5,width-44.,22.),&summary,&p.fonts.single,PAL.muted);
        });
    }
}

fn initial(name:&str)->String {
    name.chars().find(|c|c.is_alphanumeric()).map_or('#',|c|c.to_uppercase().next().unwrap_or(c)).to_string()
}

impl List {
    fn span(&self)->f32 { if self.width>0. { self.width } else { WIDTH } }

    fn bell_rect(&self)->[f32;4] { [self.span()-50.,7.,42.,28.] }
    // 切换按钮贴着铃铛靠右，标题只用左侧剩余宽度，大字号和英文都不会互相盖住。
    fn segments(&self)->[[f32;4];2] {
        let [a,b]=if self.head.key.0==0 { [74.,49.] } else { self.head.seg };
        let end=self.bell_rect()[0]-6.;
        [[end-b-a,7.,a,28.],[end-b,7.,b,28.]]
    }
    fn refresh_rect(&self)->[f32;4] { [self.span()-113.,self.usage_top+4.,97.,25.] }
    pub(super) fn refresh_at(&self,x:f32,y:f32)->bool {
        self.usage_top>0. && tabs::inside(self.refresh_rect(),x,y)
    }
    pub(super) fn scroll(&mut self,delta:i32) -> bool {
        self.remainder+=delta;
        let steps=self.remainder/120;
        self.remainder%=120;
        let old=self.top;
        self.top=self.top.saturating_add_signed(steps as isize).min(self.max);
        old!=self.top
    }

    pub(super) fn control(&self,x:f32,y:f32,left:f32)->Option<[f32;4]> {
        let x=x-left;
        let shift=|[a,b,c,d]:[f32;4]|[a+left,b,c,d];

        if tabs::inside(self.bell_rect(),x,y) { return Some(shift(self.bell_rect())) }
        if self.refresh_at(x,y) { return Some(shift(self.refresh_rect())) }
        if let Some(r)=self.segments().into_iter().find(|&r|tabs::inside(r,x,y)) { return Some(shift(r)) }
        if !(12. ..self.span()-12.).contains(&x) { return None }
        self.shown.iter().find(|(a,b,_)|(*a..*b).contains(&y)).map(|(a,b,_)|[left+12.,*a,self.span()-24.,b-a])
    }

    pub(super) fn target(&self,x:f32,y:f32) -> Option<Target> {
        if !(12. ..self.span()-12.).contains(&x) { return None }
        self.shown.iter().find(|(a,b,_)|(*a..*b).contains(&y)).map(|t|t.2)
    }

    pub(super) fn toggle_at(&mut self,x:f32,y:f32)->bool {
        let Some(i)=self.segments().into_iter().position(|r|tabs::inside(r,x,y)) else { return false };
        self.all=i==1;
        self.top=0;
        true
    }

    fn draw(&mut self,b:&Sidebar,p:&Paint,x:f32,w:f32,h:f32,docked:bool) {
        let f=p.fonts;
        self.width=w;

        if self.head.key!=(f.metrics.body.to_bits(),crate::language::is_en()) { self.head=Head::measure(f); }
        if self.selected!=b.selected { self.selected=b.selected.clone(); self.top=0; }
        let tasks=tasks(|d|self.all || b.same_project(d));
        frame(p,x,w,h,docked);
        let segs=self.segments();
        p.label(x+16.,9.,(segs[0][0]-24.).max(0.),crate::language::tr("任务进度","Tasks"),&f.project,PAL.text);
        let labels=segment_labels();
        for (i,[dx,sy,width,sh]) in segs.into_iter().enumerate() {
            let active=(i==1)==self.all;
            if active { p.round(x+dx,sy,width,sh,5.,PAL.hover); }
            p.paragraph(rect(x+dx,sy,width,sh),labels[i],&f.caption,if active { PAL.text } else { PAL.muted });
        }
        let bell=self.bell_rect();
        if docked { DOCK_BELL.set(bell); }
        draw_bell(p,[x+bell[0],bell[1],bell[2],bell[3]],bell_look(b.shelf.reminders,b.shelf.silent));

        let running=tasks.iter().filter(|t|t.state==Change::Running).count();
        let pending=tasks.iter().filter(|r|matches!(r.state,Change::Request(..)|Change::RelayDecision|Change::Asking)).count();
        let unread=tasks.iter().filter(|r|r.state==Change::Unread).count();
        let failed=tasks.len()-pending-running-unread;
        let labels=stat_labels();
        let items=[(pending,PAL.gold),(running,PAL.link),(unread,PAL.pos),(failed,PAL.neg)].into_iter().enumerate()
            .filter(|&(i,(n,_))|i<3 || n>0).collect::<Vec<_>>();
        let step=(w-16.)/items.len() as f32;
        for (k,(i,(n,tone))) in items.into_iter().enumerate() {
            let tone=if n==0 { PAL.muted } else { tone };
            let (number,cell)=(n.to_string(),x+8.+k as f32*step);
            // 数字始终完整，标签按剩余宽度省略。
            let digits=self.head.digit*number.len() as f32+2.;
            let label=self.head.stats[i].min((step-digits-9.).max(0.));
            p.line(cell+2.,47.,label+1.,labels[i],&f.single_bold,tone);
            p.line(cell+2.+label+5.,47.,digits,&number,&f.single_bold,tone);
        }
        let usage=b.usage.height(h);
        self.usage_top=if usage>0. { h-8.-usage } else { 0. };
        let room=h-HEAD-8.-usage;
        let height=row();
        let cap=(room/height).floor().max(1.) as usize;
        self.max=tasks.len().saturating_sub(cap);
        self.top=self.top.min(self.max);
        self.shown.clear();
        let mut y=HEAD;
        for t in tasks.iter().skip(self.top).take(cap) {
            self.shown.push((y,y+height-5.,t.target));
            t.draw(b,p,x,y,w,&mut self.tickers,height);
            y+=height;
        }
        self.tickers.retain(|key,_|self.shown.iter().any(|t|t.2.session==*key));
        if tasks.is_empty() {
            p.label(x+18.,HEAD+13.,w-32.,crate::language::tr("暂时没有进行中的任务","No active tasks"),&f.body,PAL.text);
        }
        b.usage.draw(p,x,w,self.usage_top,usage);
        if self.max>0 { view::scrollbar(p,x+w,HEAD,row(),self.top,cap,tasks.len()); }
    }
}

// 停靠版和浮动版共用同一条 42 DIP 标题栏；浮动版顶栏随窗口圆角收边，不露直角。
fn frame(p:&Paint,x:f32,w:f32,h:f32,docked:bool) {
    let r=if docked { 0. } else { 8. };
    p.fill(x,0.,w,h,if docked { PAL.line } else { PAL.track });
    p.round(x+1.,1.,w-2.,h-2.,r,PAL.panel);
    p.round(x+1.,1.,w-2.,BAR,(r-1.).max(0.),PAL.surface);
    p.fill(x+1.,BAR*0.5,w-2.,BAR*0.5+1.,PAL.surface);
    p.fill(x+1.,BAR+1.,w-2.,1.,PAL.line);
}

fn draw_bell(p:&Paint,[l,y,w,h]:[f32;4],look:BellLook) {
    p.paragraph(rect(l,y,w,h),&look.glyph.to_string(),&p.fonts.icons,if look.dim { PAL.muted } else { PAL.text });
    if look.dot { p.round(l+w*0.5+4.,y+5.,6.,6.,3.,PAL.gold); }
    if look.slash {
        unsafe {
            p.gfx.brush.SetColor(&color(PAL.neg));
            p.gfx.dc.DrawLine(windows_numerics::Vector2 { X:l+w*0.5-9.,Y:y+h-7. },windows_numerics::Vector2 { X:l+w*0.5+9.,Y:y+7. },&p.gfx.brush,1.6,None);
        }
    }
}

pub(super) fn dock(b:&Sidebar,p:&Paint,x:f32,h:f32,mut list:List) -> List {
    let w=b.size.0 as f32/b.scale-x;
    let w=if w>=120. { w } else { WIDTH };
    list.draw(b,p,x,w,h,true);
    list
}

pub(super) fn sound() {
    access(|b|{ b.shelf.silent=!b.shelf.silent; b.save_later(); });
    redraw();
    invalidate();
}

thread_local! { static DOCK_BELL:std::cell::Cell<[f32;4]>=const { std::cell::Cell::new([WIDTH-50.,7.,42.,28.]) }; }
/// 停靠进度的铃铛位置随实际宽度，侧栏按上次绘制的位置命中。
pub(super) fn bell(x:f32,y:f32)->bool { tabs::inside(DOCK_BELL.get(),x,y) }

pub(super) fn reminder(mode:Reminders) {
    access(|b| {
        b.shelf.reminders=mode;
        b.feed.notices.clear();
        b.notice=match b.shelf.reminders { Reminders::Mute=>crate::language::tr("已静默","Muted"),Reminders::Important=>crate::language::tr("仅重要提醒","Important only"),Reminders::All=>crate::language::tr("全部提醒","All alerts") }.into();
        b.alert=None;
        b.save_later();
    });
    redraw();
    invalidate();
}

pub(super) fn restyle(fonts:&Rc<Fonts>) {
    access(|b|b.monitor.tickers.clear());
    panel(|p|{ p.fonts=fonts.clone(); p.list.tickers.clear(); });
    invalidate();
}

pub(in crate::window::workspace) fn invalidate() {
    if let Some(hwnd)=panel(|p|p.hwnd) { unsafe { let _=InvalidateRect(Some(hwnd),None,false); } }
}

pub(in crate::window::workspace) fn window() -> Option<HWND> { panel(|p|p.hwnd) }

/// 同一按钮的第二次点击交给 show_panel 处理，不能先按外部点击关闭再重开。
pub(in crate::window::workspace) fn outside(msg:&MSG) {
    if !matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_NCLBUTTONDOWN)
        || !window().is_some_and(|h|h!=msg.hwnd) { return }
    if msg.message==WM_LBUTTONDOWN && access(|b|{
        let x=msg.lParam.0 as i16 as f32/b.scale;
        let y=(msg.lParam.0>>16) as i16 as f32/b.scale;
        msg.hwnd==b.hwnd && matches!(b.footer_at(x,y),Some(Action::Monitor|Action::Quota))
    })==Some(true) { return }
    close();
}

pub(super) fn selected(quota:bool)->bool { panel(|p|p.quota)==Some(quota) }

pub(in crate::window::workspace) fn close() {
    if let Some(p)=FLOATING.with_borrow_mut(Option::take) {
        unsafe { let _=DestroyWindow(p.hwnd); }
        redraw();
    }
}

pub(in crate::window::workspace) fn escape() -> bool {
    let Some((hwnd,drag))=panel(|p|(p.hwnd,p.dragging.take())) else { return false };
    if let Some((_,origin))=drag {
        unsafe { let _=ReleaseCapture(); }
        place(hwnd,Some(origin));
    } else { close(); }
    true
}

pub(super) fn toggle() -> Result<()> {
    if access(|b|b.docked())==Some(true) {
        close();
        access(|b|{
            b.monitor.top=0;
            unsafe { let _=InvalidateRect(Some(b.hwnd),None,false); }
        });
        return Ok(())
    }
    show_panel(false)
}

pub(super) fn show_panel(quota:bool)->Result<()> {
    if let Some(old)=panel(|p|p.quota) { close(); if old==quota { return Ok(()) } }
    let Some((parent,gfx,fonts))=access(|b|(unsafe { GetAncestor(b.hwnd,GA_ROOT) },b.gfx.clone(),b.fonts.clone())) else { return Ok(()) };
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(proc_monitor),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_ARROW)?,
            lpszClassName:w!("DecklineProgress"),..Default::default() };
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,if quota { w!("AI 额度") } else { w!("任务进度") },WS_CHILD|WS_CLIPSIBLINGS,
            0,0,1,1,Some(parent),None,Some(wc.hInstance),None)?;
        let surface=match gfx.surface_at(hwnd,1,1,false) {
            Ok(surface)=>surface,
            Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) }
        };
        let all=access(|b|b.monitor.all).unwrap_or(false);
        FLOATING.with_borrow_mut(|slot|*slot=Some(Panel { quota,hwnd,gfx,fonts,surface,size:(1,1),scale:1.,list:List { all,..Default::default() },dragging:None,hover:None }));
        place(hwnd,None);
        redraw();
    }
    Ok(())
}

fn position(hwnd:HWND) -> POINT {
    let mut pos=POINT::default();
    unsafe { MapWindowPoints(Some(hwnd),GetParent(hwnd).ok(),std::slice::from_mut(&mut pos)); }
    pos
}

pub(in crate::window::workspace) fn align() {
    if let Some(hwnd)=window() { place(hwnd,Some(position(hwnd))); }
}

fn place(hwnd:HWND,at:Option<POINT>) {
    unsafe {
        let Ok(parent)=GetParent(hwnd) else { return };
        let mut r=RECT::default();
        if GetClientRect(parent,&mut r).is_err() || r.right<=0 || r.bottom<=0 { return }
        let scale=GetDpiForWindow(parent) as f32/96.;
        let w=((WIDTH*scale).round() as i32).min(r.right);
        let quota=panel(|p|p.quota).unwrap_or_default();
        let top=chrome::height(parent).min(r.bottom-1);
        let tall=if quota { QUOTA_TOP+access(|b|b.usage.full_height()).unwrap_or(264.)+8. } else { 693. };
        let h=((tall*scale).round() as i32).min((r.bottom-top-(84.*scale) as i32).max(1));
        // 子窗口不受 DWM 圆角属性影响，直接按区域收角，内容另画抗锯齿描边。
        {
            use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn,SetWindowRgn,DeleteObject};
            let d=(16.*scale) as i32;
            let region=CreateRoundRectRgn(0,0,w+1,h+1,d,d);
            if !region.is_invalid() && SetWindowRgn(hwnd,Some(region),true)==0 { let _=DeleteObject(region.into()); }
        }
        let margin=(4.*scale) as i32;
        let pos=at.unwrap_or(POINT { x:margin,y:r.bottom-h-(84.*scale) as i32 });
        let _=SetWindowPos(hwnd,Some(HWND_TOP),pos.x.clamp(0,r.right-w),pos.y.clamp(top,r.bottom-h),w,h,SWP_NOACTIVATE|SWP_SHOWWINDOW);
    }
}

impl Panel {
    fn draw(&mut self) -> Result<()> {
        let mut r=RECT::default();
        unsafe { GetClientRect(self.hwnd,&mut r)?; }
        if r.right<=0 || r.bottom<=0 { return Ok(()) }
        let size=(r.right as u32,r.bottom as u32);
        if size!=self.size {
            self.gfx.resize(&self.surface.swap,size.0,size.1)?;
            self.size=size;
        }
        // 只按系统缩放换算，内容按窗口实际宽度排版，不再整体缩小。
        self.scale=(unsafe { GetDpiForWindow(self.hwnd) } as f32/96.).max(0.5);
        let dpi=self.scale*96.;
        self.gfx.bind(&self.surface.swap,dpi)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.panel))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:None };
        let (w,h)=(size.0 as f32/self.scale,size.1 as f32/self.scale);
        access(|b|{
            if self.quota {
                frame(&p,0.,w,h,false);
                self.list.width=w;

                p.label(16.,9.,(w-74.).max(0.),crate::language::tr("AI 额度","AI quota"),&p.fonts.project,PAL.text);

                self.list.usage_top=QUOTA_TOP;
                let full=b.usage.full_height();
                b.usage.draw(&p,0.,w,QUOTA_TOP,if h-QUOTA_TOP>=full { full } else { full.min(super::usage::COMPACT) });
            } else { self.list.draw(b,&p,0.,w,h,false); }
        });
        if let Some([x,y,hw,hh])=self.hover { p.veil(x,y,hw,hh,5.,PAL.text,if PAL.light { 0.06 } else { 0.08 }); }
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }

    fn hovered(&self,x:f32,y:f32)->Option<[f32;4]> {
        if self.quota {
            return self.list.refresh_at(x,y).then(||self.list.refresh_rect())
        }
        self.list.control(x,y,0.)
    }
}

extern "system" fn proc_monitor(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,monitor_event) }

fn monitor_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        let mut point=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
        match msg {
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                panel(|p|{ let _=p.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_SIZE=>invalidate(),
            WM_MOUSEWHEEL=>if panel(|p|p.list.scroll(-((wp.0>>16) as i16 as i32)))==Some(true) { invalidate(); },
            WM_LBUTTONDOWN=>{
                let Some(scale)=panel(|p|p.scale) else { return LRESULT(0) };
                let (x,y)=(point.x as f32/scale,point.y as f32/scale);
                if panel(|p|!p.quota && p.list.toggle_at(x,y))==Some(true) {
                    if let Some(all)=panel(|p|p.list.all) {
                        access(|b|{ b.monitor.all=all; b.shelf.reserved.insert("monitor_all".into(),all.to_string()); b.save_later(); });
                    }
                    invalidate();
                }
                else if y<BAR {
                    if panel(|p|!p.quota && tabs::inside(p.list.bell_rect(),x,y))==Some(true) { let _=menu::bell(); }
                    else {
                        let _=ClientToScreen(hwnd,&mut point);
                        panel(|p|p.dragging=Some((point,position(hwnd))));
                        SetCapture(hwnd);
                    }
                } else if panel(|p|p.list.refresh_at(x,y))==Some(true) {
                    refresh_usage();
                } else if let Some(t)=panel(|p|p.list.target(x,y)).flatten() {
                    close();
                    run_action(Action::Visit(t));
                }
            }
            WM_MOUSEMOVE=>{
                if let Some((start,origin))=panel(|p|p.dragging).flatten() {
                    let _=ClientToScreen(hwnd,&mut point);
                    place(hwnd,Some(POINT { x:origin.x+point.x-start.x,y:origin.y+point.y-start.y }));
                } else if panel(|p|{
                    let next=p.hovered(point.x as f32/p.scale,point.y as f32/p.scale);
                    if next.is_some() && p.hover.is_none() {
                        use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent,TRACKMOUSEEVENT,TME_LEAVE};
                        let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:hwnd,..Default::default() };
                        let _=TrackMouseEvent(&mut track);
                    }
                    std::mem::replace(&mut p.hover,next)!=next
                })==Some(true) { invalidate(); }
            }
            0x02a3=>if panel(|p|p.hover.take().is_some())==Some(true) { invalidate(); },
            WM_LBUTTONUP=>{ if GetCapture()==hwnd { let _=ReleaseCapture(); } }
            WM_CAPTURECHANGED=>{ panel(|p|p.dragging=None); }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
        LRESULT(0)
    }
}

#[cfg(test)]
fn sample_workflow(left:Pane,right:Pane) {
    use crate::json::Json;
    for (pane,list) in [(left,&["Claude","Codex"][..]),(right,&["Gemini"][..])] { pane.inspect(|a|a.preset(list,false)); }
    left.inspect(|a|{
        for (i,n) in [(0,21),(1,20)] {
            let c=a.slot_mut(i);
            c.number=n;
            c.relay=relay::Ticket::load(&Json::parse(r#"{"title":"协作 · 检查","dedicated":true,"latest":"A17","ended":1800000000000}"#).unwrap());
        }
    });
    right.inspect(|a|{
        a.chat.number=4;
        a.chat.relay=relay::Ticket::load(&Json::parse(r#"{"title":"派单 · 检查","history":[{"id":"A17","task":"核对工作台交互与用量统计","ended":1797333300000,"parallel":true,"answers":[[0,20,"Codex","通过"],[0,21,"Claude","通过"]],"delivered":true}]}"#).unwrap());
    });
}

#[test]
fn main_tasks_skip_dispatch_history_and_background_workers() {
    let (frame,[left,right])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    let root=current().unwrap().dir.clone();
    sample_workflow(left,right);
    left.inspect(|a|{ a.slot_mut(0).busy=true; a.slot_mut(1).unread=true; });
    assert!(tasks(|_|true).is_empty());
    // 队长派完活自己停笔，队友还在做：列一条队长的，不列两位队友。
    relay::sample_progress(left,right);
    let rows=tasks(|_|true);
    assert_eq!(rows.iter().map(|r|(r.side,r.slot,r.state)).collect::<Vec<_>>(),[(1,0,Change::Running)]);
    right.inspect(|a|a.chat.busy=true);
    let rows=tasks(|d|d==root);
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].state,Change::Running);
    assert!(tasks(|d|d==root.join("src")).is_empty());
    right.inspect(|a|{ a.chat.busy=false; a.chat.outcome=Some(Change::Failed); });
    assert_eq!(tasks(|_|true)[0].state,Change::Failed);
}

#[test]
fn status_right_edge_is_stable_at_both_sizes() {
    for large in [false,true] {
        let fonts=Fonts::from_metrics(Metrics::for_size(large)).unwrap();
        for width in [WIDTH,300.,460.] {
            for text in ["运行中 1:09","停止中 1234:56","新回复","本轮失败","Running 12:34","Awaiting reply"] {
                let (left,layout)=stamp_layout(&fonts,37.,width,text).unwrap();
                let mut metrics=Default::default();
                unsafe { layout.GetMetrics(&mut metrics).unwrap(); }
                assert!((left+metrics.width-(37.+width-24.)).abs()<0.01);
                assert_eq!(metrics.lineCount,1);
                // 转圈和间隙之后，项目名至少还剩 72 DIP。
                assert!(left-29.-(37.+52.)>=72.-0.5,"{text} {width} {large}");
            }
        }
    }
}

#[test]
fn header_and_stats_fit_large_english_and_chinese_at_real_widths() {
    for en in [false,true] {
        crate::language::set(en);
        for large in [false,true] {
            let fonts=Fonts::from_metrics(Metrics::for_size(large)).unwrap();
            for width in [WIDTH,300.,480.] {
                let list=List { width,head:Head::measure(&fonts),..Default::default() };
                let [current,all]=list.segments();
                let bell=list.bell_rect();
                // 切换按钮和铃铛互不重叠。
                assert!(current[0]+current[2]<=all[0]+0.01 && all[0]+all[2]<bell[0]);

                assert!(bell[0]+bell[2]<=width);
                // 标题宽度不足时省略，不会压到切换按钮。
                assert!(current[0]-24.>=0.,"{en} {large} {width}");
                for (i,&w) in list.head.seg.iter().enumerate() { assert!(w>=list.head.seg[i]-0.01 && w>20.); }
                // 四项统计数字始终完整：每格的数字宽度放得下。
                let step=(width-16.)/4.;
                assert!(list.head.digit*3.+2.+9.<step);
                let fits=list.head.stats.iter().all(|&w|w+list.head.digit*2.+2.+9.<=step);
                if width>=WIDTH { assert!(fits,"{en} {large} {width} {:?}",list.head); }
            }
        }
    }
    crate::language::set(false);
}

#[test]
fn bell_shows_four_distinct_states() {
    let looks=[bell_look(Reminders::All,false),bell_look(Reminders::Important,false),bell_look(Reminders::Mute,false),bell_look(Reminders::All,true)];
    for (i,a) in looks.iter().enumerate() { for b in &looks[i+1..] { assert_ne!(a,b); } }
    assert!(looks[1].dot && looks[2].dim && looks[3].slash && !looks[0].dot);
}

#[test]
fn initials_fill_missing_project_icons() {
    assert_eq!(initial("deckline"),"D");
    assert_eq!(initial("_工作台"),"工");
    assert_eq!(initial(""),"#");
}

#[test]
fn current_filter_and_all_keep_unread_until_opened() {
    let (frame,[left,_])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let root=current().unwrap().dir.clone();
    left.inspect(|a|a.chat.unread=true);
    let mut list=List::default();
    let [current,all]=list.segments();
    assert!(list.toggle_at(all[0]+4.,20.) && list.all);
    assert_eq!(tasks(|d|list.all || d==root.join("src")).len(),1);
    assert!(list.toggle_at(current[0]+4.,20.) && !list.all);
    assert!(!list.toggle_at(20.,20.));
    assert!(tasks(|d|list.all || d==root.join("src")).is_empty());
    let rows=tasks(|d|d==root);
    assert_eq!(rows[0].state,Change::Unread);
    run_action(Action::Visit(rows[0].target));
    assert!(tasks(|d|d==root).is_empty());
}

#[test]
fn smooth_wheel_accumulates_and_stops_at_last_row() {
    let mut list=List { max:1,..Default::default() };
    for _ in 0..3 { assert!(!list.scroll(30)); }
    assert!(list.scroll(30));
    assert_eq!(list.top,1);
    assert!(!list.scroll(120));
    assert!(list.scroll(-120));
    assert_eq!(list.top,0);
}

#[cfg(test)]
pub(super) fn checks_usage_area()->bool {
    panel(|p|{
        let y=p.list.usage_top+15.;
        p.list.refresh_at(260.,y) && p.list.target(260.,y).is_none()
    })==Some(true)
}
