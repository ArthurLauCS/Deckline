//! 进度窗和左屏内侧的常驻进度用同一份快照。窗口不取焦点，点击事项才跳转。
use super::*;

pub(super) const WIDTH:f32=344.;
const HEAD:f32=79.;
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
        if self.animation.is_none() || width<12. { return }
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
    all:bool,
    max:usize,
    remainder:i32,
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
}

thread_local! {
    static FLOATING:RefCell<Option<Panel>>=const {RefCell::new(None)};
}

fn panel<T>(f:impl FnOnce(&mut Panel)->T) -> Option<T> {
    FLOATING.with(|cell|cell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn tasks(selected:&Path,all:bool)->Vec<Task> {
    let mut rows=Vec::new();
    DESKS.with_borrow(|ds|for (desk,d) in ds.iter().enumerate() {
        if !all && d.dir!=selected { continue }
        for cell in &d.apps {
            let Ok(a)=cell.try_borrow() else { continue };
            for slot in 0..=a.sessions.others.len() {
                let chat=a.slot(slot);
                if chat.relay.background() || chat.relay.worker(chat.key) || chat.marks.archived { continue }
                let mut emitted=false;
                let mut push=|state| {
                    emitted=true;
                    let request=if let Change::Request(k,_)=state { Some(k) } else { None };
                    rows.push(Task { target:Target::at(a.hwnd,chat,request),desk,side:a.side,slot,state });
                };
                task_states(chat,|state,_|push(if state==Change::Unread && chat.busy { Change::Running } else { state }));
                if !emitted && let Some(state @ (Change::Failed|Change::Closed|Change::Interrupted|Change::Partial))=chat.outcome {
                    rows.push(Task { target:Target::at(a.hwnd,chat,None),desk,side:a.side,slot,state });
                }
            }
        }
    });
    rows.sort_by_key(|r|{
        let rank=match r.state { Change::Request(..)|Change::RelayDecision=>0,Change::Running=>1,Change::Unread=>2,_=>3 };
        (rank,std::cmp::Reverse((r.target.turn,r.target.session)))
    });
    rows
}

// 状态按实际字宽靠右，项目名只使用剩余空间。
fn stamp_layout(fonts:&Fonts,x:f32,text:&str)->Result<(f32,windows::Win32::Graphics::DirectWrite::IDWriteTextLayout)> {
    unsafe {
        let layout=fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&fonts.small,WIDTH-80.,24.)?;
        let mut metrics=Default::default();
        layout.GetMetrics(&mut metrics)?;
        Ok((x+WIDTH-24.-metrics.width,layout))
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
    fn draw(&self,b:&Sidebar,p:&Paint,x:f32,y:f32,tickers:&mut HashMap<u64,Ticker>,height:f32) {
        DESKS.with_borrow(|ds| {
            let desk=&ds[self.desk];
            let Ok(app)=desk.apps[self.side].try_borrow() else { return };
            let chat=app.slot(self.slot);
            let (state,color)=self.state.label();
            let role=if self.side==0 { "左" } else { "右" };
            let fallback=projects::name(&desk.dir);
            let project=b.labels.get(&desk.dir).map_or(fallback.as_str(),|s|s.split(" · ").next().unwrap_or(s));
            p.round(x+12.,y,WIDTH-24.,height-5.,6.,PAL.bg);
            p.round(x+12.,y+9.,3.,height-23.,1.5,color);
            let marked=b.tree_index.get(&key(&desk.dir)).is_some_and(|&(i,_)|{
                let id=&b.shelf.ids[i];
                let tone=view::project_tone(id,b.shelf.colors.get(id));
                b.shelf.icons.get(id).is_some_and(|name|view::icons::draw(p,name,tone,x+22.,y+16.,b.scale))
            });
            let left=if marked { 52. } else { 24. };
            let running=self.state==Change::Running;
            let stamp=if running {
                let seconds=chat.started.map_or(0,|t|t.elapsed().as_secs());
                let label=if chat.stopping { "停止中" } else { state };
                format!("{label} {}:{:02}",seconds/60,seconds%60)
            } else { state.into() };
            if let Ok((sx,layout))=stamp_layout(p.fonts,x,&stamp) {
                p.layout(sx,y+6.,&layout,color);
                if running { b.spinner(p,sx-13.,y+16.); }
                let gap=if running { 29. } else { 8. };
                p.label(x+left,y+5.,sx-gap-x-left,project,&p.fonts.project,PAL.text);
            }
            let extra=row()-79.;
            p.label(x+24.,y+47.+extra,132.,&format!("{role} · {} #{}",chat.agent(),chat.number),&p.fonts.small,chat.provider().tone());
            if self.state==Change::Unread { b.marquee(p,x+12.,y,WIDTH-24.,height-5.); }
            let detail=if let Some(id)=self.target.request {
                chat.tasks.items().find(|r|r.0==id).map_or("",|r|r.2)
            } else if self.state==Change::Unread { &chat.subject } else { &chat.status };
            let summary=if running && !chat.stopping && let Some((n,total,current))=chat.tasks.progress() {
                p.fill(x+160.,y+56.,WIDTH-184.,3.,PAL.line);
                p.fill(x+160.,y+56.,(WIDTH-184.)*n as f32/total as f32,3.,PAL.pos);
                format!("{n} / {total}    {}",if current.is_empty() { detail } else { current })
            } else if self.state==Change::RelayDecision { chat.relay.status().unwrap_or_default() }
            else { detail.chars().take(96).collect() };
            if self.state==Change::Running && b.animation.is_some() {
                b.runner(p,x+24.,y+68.+extra,WIDTH-48.);
                let text=summary.replace(['\r','\n']," ");
                if tickers.get(&chat.key).is_none_or(|v|v.text!=text) && let Ok(ticker)=Ticker::new(p,&text) {
                    tickers.insert(chat.key,ticker);
                }
                if let Some(ticker)=tickers.get(&chat.key).filter(|v|v.text==text) {
                    ticker.draw(p,x+24.,y+26.+extra*0.5,WIDTH-44.);
                    return
                }
            }
            p.paragraph(rect(x+24.,y+26.+extra*0.5,WIDTH-44.,22.),&summary,&p.fonts.single,PAL.muted);
        });
    }
}

impl List {
    pub(super) fn refresh_at(&self,x:f32,y:f32)->bool {
        self.usage_top>0. && (231. ..328.).contains(&x) && (self.usage_top+4. ..self.usage_top+29.).contains(&y)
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
        if bell(x,y) { return Some([left+BELL[0],BELL[1],BELL[2],BELL[3]]) }
        if self.refresh_at(x,y) { return Some([left+231.,self.usage_top+4.,97.,25.]) }
        if (110. ..233.).contains(&x) && (6. ..36.).contains(&y) { return Some([left+110.,6.,123.,30.]) }
        self.shown.iter().find(|(a,b,_)|(*a..*b).contains(&y)).map(|(a,b,_)|[left+12.,*a,WIDTH-24.,b-a])
    }

    pub(super) fn target(&self,x:f32,y:f32) -> Option<Target> {
        if !(12. ..WIDTH-12.).contains(&x) { return None }
        self.shown.iter().find(|(a,b,_)|(*a..*b).contains(&y)).map(|t|t.2)
    }

    pub(super) fn toggle_at(&mut self,x:f32,y:f32)->bool {
        if (110. ..233.).contains(&x) && (6. ..36.).contains(&y) {
            self.all=x>=184.;
            self.top=0;
            return true
        }
        false
    }

    fn draw(&mut self,b:&Sidebar,p:&Paint,x:f32,h:f32,docked:bool) {
        let f=p.fonts;
        if self.selected!=b.selected { self.selected=b.selected.clone(); self.top=0; }
        let tasks=tasks(&b.selected,self.all);
        p.fill(x,0.,WIDTH,h,if docked { PAL.line } else { PAL.track });
        p.round(x+1.,1.,WIDTH-2.,h-2.,if docked { 0. } else { 8. },PAL.panel);
        p.fill(x+2.,2.,WIDTH-4.,40.,PAL.surface);
        if !docked {
            for i in 0..3 { p.fill(x+12.,15.+i as f32*5.,11.,1.,PAL.muted); }
            p.label(x+294.,11.,43.,"收起",&f.bold,PAL.text);
        }
        p.label(x+32.,10.,112.,"任务进度",&f.project,PAL.text);
        for (i,(dx,width,label)) in [(110.,74.,"当前项目"),(184.,49.,"全部")].into_iter().enumerate() {
            let active=(i==1)==self.all;
            if active { p.round(x+dx,7.,width,28.,5.,PAL.hover); }
            p.paragraph(rect(x+dx,7.,width,28.),label,&f.caption,if active { PAL.text } else { PAL.muted });
        }
        let [l,y,w,bh]=BELL;
        p.round(x+l,y,w,bh,5.,PAL.panel);
        p.paragraph(rect(x+l,y,w,bh),if b.shelf.reminders==Reminders::Mute { "\u{e7ed}" } else { "\u{ea8f}" },&f.icons,PAL.text);
        let running=tasks.iter().filter(|t|t.state==Change::Running).count();
        let pending=tasks.iter().filter(|r|matches!(r.state,Change::Request(..)|Change::RelayDecision)).count();
        let unread=tasks.iter().filter(|r|r.state==Change::Unread).count();
        let failed=tasks.len()-pending-running-unread;
        let step=if failed>0 { 81. } else { 110. };
        for (i,(n,label,color)) in [(pending,"待确认",PAL.gold),(running,"运行中",PAL.link),(unread,"未读",PAL.pos),(failed,"异常",PAL.neg)].into_iter().enumerate() {
            if i==3 && n==0 { continue }
            p.label(x+17.+i as f32*step,49.,step,&format!("{label}  {n}"),&f.bold,if n==0 { PAL.muted } else { color });
        }
        let usage=b.usage.height(h);
        self.usage_top=if usage>0. { h-28.-usage } else { 0. };
        let room=h-HEAD-28.-usage;
        let height=row();
        let cap=(room/height).floor().max(1.) as usize;
        self.max=tasks.len().saturating_sub(cap);
        self.top=self.top.min(self.max);
        self.shown.clear();
        let mut y=HEAD;
        for t in tasks.iter().skip(self.top).take(cap) {
            self.shown.push((y,y+height-5.,t.target));
            t.draw(b,p,x,y,&mut self.tickers,height);
            y+=height;
        }
        self.tickers.retain(|key,_|self.shown.iter().any(|t|t.2.session==*key));
        if tasks.is_empty() {
            p.label(x+18.,HEAD+13.,WIDTH-32.,"暂时没有进行中的任务",&f.body,PAL.text);
        }
        b.usage.draw(p,x,self.usage_top,usage);
        if self.max>0 { view::scrollbar(p,x+WIDTH,HEAD,row(),self.top,cap,tasks.len()); }
    }
}

pub(super) fn dock(b:&Sidebar,p:&Paint,x:f32,h:f32,mut list:List) -> List {
    list.draw(b,p,x,h,true);
    list
}

pub(super) fn sound() {
    access(|b|{ b.shelf.silent=!b.shelf.silent; b.save_later(); });
    redraw();
    invalidate();
}

const BELL:[f32;4]=[237.,7.,42.,28.];
pub(super) fn bell(x:f32,y:f32)->bool { tabs::inside(BELL,x,y) }

pub(super) fn reminder(mode:Reminders) {
    access(|b| {
        b.shelf.reminders=mode;
        b.feed.notices.clear();
        b.notice=match b.shelf.reminders { Reminders::Mute=>"已静默",Reminders::Important=>"仅重要提醒",Reminders::All=>"全部提醒" }.into();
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

pub(in crate::window::workspace) fn close() {
    if let Some(p)=FLOATING.with_borrow_mut(Option::take) {
        unsafe { let _=DestroyWindow(p.hwnd); }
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
        FLOATING.with_borrow_mut(|slot|*slot=Some(Panel { quota,hwnd,gfx,fonts,surface,size:(1,1),scale:1.,list:List::default(),dragging:None }));
        place(hwnd,None);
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
        let room=access(|b|if b.expanded() && !b.detached() { b.project_width()-8. } else { WIDTH }).unwrap_or(WIDTH);
        let w=((room.min(WIDTH)*scale).round() as i32).min(r.right);
        let fit=w as f32/WIDTH;
        let quota=panel(|p|p.quota).unwrap_or_default();
        let top=chrome::height(parent).min(r.bottom-1);
        let h=((if quota { 318. } else { 693. }*fit).round() as i32).min(r.bottom-top);
        round_window(hwnd,w,h,fit);
        let margin=(4.*scale) as i32;
        let pos=at.unwrap_or(POINT { x:margin,y:r.bottom-h-(56.*scale) as i32 });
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
        self.scale=size.0 as f32/WIDTH;
        let dpi=self.scale*96.;
        self.gfx.bind(&self.surface.swap,dpi)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.panel))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:None };
        access(|b|{
            if self.quota {
                p.fill(0.,0.,WIDTH,42.,PAL.surface);
                p.label(16.,10.,222.,"AI 额度",&p.fonts.project,PAL.text);
                p.label(294.,11.,43.,"收起",&p.fonts.bold,PAL.text);
                self.list.usage_top=43.;
                b.usage.draw(&p,0.,43.,264.);
            } else { self.list.draw(b,&p,0.,size.1 as f32/self.scale,false); }
        });
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }
}

extern "system" fn proc_monitor(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM) -> LRESULT {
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
                if panel(|p|!p.quota && p.list.toggle_at(x,y))==Some(true) { invalidate(); }
                else if y<42. {
                    if (284. ..WIDTH-3.).contains(&x) && (6. ..36.).contains(&y) { close(); }
                    else if bell(x,y) && panel(|p|!p.quota)==Some(true) { let _=menu::bell(); }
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
                }
            }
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
    for pane in [left,right] { pane.inspect(|a|a.preset()); }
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
    assert!(tasks(&root,true).is_empty());
    relay::sample_progress(left,right);
    assert!(tasks(&root,true).is_empty());
    right.inspect(|a|a.chat.busy=true);
    let rows=tasks(&root,false);
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].state,Change::Running);
    assert!(tasks(&root.join("src"),false).is_empty());
    right.inspect(|a|{ a.chat.busy=false; a.chat.outcome=Some(Change::Failed); });
    assert_eq!(tasks(&root,true)[0].state,Change::Failed);
}

#[test]
fn status_right_edge_is_stable_at_both_sizes() {
    for large in [false,true] {
        let fonts=Fonts::from_metrics(Metrics::for_size(large)).unwrap();
        for text in ["运行中 1:09","停止中 1234:56","新回复","本轮失败","待确认"] {
            let (left,layout)=stamp_layout(&fonts,37.,text).unwrap();
            let mut metrics=Default::default();
            unsafe { layout.GetMetrics(&mut metrics).unwrap(); }
            assert!((left+metrics.width-(37.+WIDTH-24.)).abs()<0.01);
            assert_eq!(metrics.lineCount,1);
        }
    }
}

#[test]
fn current_filter_and_all_keep_unread_until_opened() {
    let (frame,[left,_])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let root=current().unwrap().dir.clone();
    left.inspect(|a|a.chat.unread=true);
    let mut list=List::default();
    assert!(list.toggle_at(200.,20.) && list.all);
    assert_eq!(tasks(&root.join("src"),list.all).len(),1);
    assert!(list.toggle_at(130.,20.) && !list.all);
    assert!(tasks(&root.join("src"),list.all).is_empty());
    let rows=tasks(&root,false);
    assert_eq!(rows[0].state,Change::Unread);
    run_action(Action::Visit(rows[0].target));
    assert!(tasks(&root,false).is_empty());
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
