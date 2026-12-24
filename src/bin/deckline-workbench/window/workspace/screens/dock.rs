//! 两窗共用可见边界。系统缩放边框可以互相覆盖，内容区永远只共用一条线。
use super::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute,DWMWA_EXTENDED_FRAME_BOUNDS};

#[derive(Clone,Copy,Debug,PartialEq)]
pub(in crate::window::workspace) struct Dock {
    pub enabled:bool,
    pub reopen:bool,
    // 距物理中线的距离，保留显示器缩放前的尺寸。
    outer:i32,
    seam:i32,
    inset:i32,
}

impl Default for Dock {
    fn default()->Self { Self { enabled:true,reopen:false,outer:626,seam:0,inset:0 } }
}

impl Dock {
    pub fn read(s:&str)->Option<Self> {
        let mut fields=s.split('|');
        let enabled=fields.next()?.parse().ok()?;
        let reopen=fields.next()?.parse().ok()?;
        let outer=fields.next()?.parse::<i32>().ok()?.clamp(0,32000);
        let seam=fields.next()?.parse::<i32>().ok()?.clamp(-32000,32000);
        let inset=fields.next().unwrap_or("0").parse::<i32>().ok()?.clamp(0,32000);
        Some(Self { enabled,reopen,outer,seam,inset })
    }
    pub fn line(self)->String { format!("dock|{}|{}|{}|{}|{}\n",self.enabled,self.reopen,self.outer,self.seam,self.inset) }
}

// 把副窗到主窗的方向映射到同一坐标轴，拖动、最小尺寸、保存偏移复用原计算。
#[derive(Clone,Copy,Default)]
struct Axis { vertical:bool, reverse:bool }

impl Axis {
    fn between(side:RECT,main:RECT)->Self {
        let vertical=side.bottom<=main.top || main.bottom<=side.top;
        Self { vertical,reverse:if vertical { side.top>main.top } else { side.left>main.left } }
    }
    fn transpose(r:RECT)->RECT { RECT { left:r.top,top:r.left,right:r.bottom,bottom:r.right } }
    fn mirror(r:RECT)->RECT { RECT { left:-r.right,right:-r.left,..r } }
    fn project(self,r:RECT)->RECT {
        let r=if self.vertical { Self::transpose(r) } else { r };
        if self.reverse { Self::mirror(r) } else { r }
    }
    fn screen(self,r:RECT)->RECT {
        let r=if self.reverse { Self::mirror(r) } else { r };
        if self.vertical { Self::transpose(r) } else { r }
    }
    fn edge(self,edge:u32)->u32 {
        let (a,b)=if self.vertical { (matches!(edge,WMSZ_TOP|WMSZ_TOPLEFT|WMSZ_TOPRIGHT),matches!(edge,WMSZ_BOTTOM|WMSZ_BOTTOMLEFT|WMSZ_BOTTOMRIGHT)) }
            else { (matches!(edge,WMSZ_LEFT|WMSZ_TOPLEFT|WMSZ_BOTTOMLEFT),matches!(edge,WMSZ_RIGHT|WMSZ_TOPRIGHT|WMSZ_BOTTOMRIGHT)) };
        if !a && !b { 0 } else if a!=self.reverse { WMSZ_LEFT } else { WMSZ_RIGHT }
    }
}

#[derive(Clone,Copy)]
struct Pair {
    axis:Axis,
    left:RECT,
    right:RECT,
    min:[i32;2],
    scale:f32,
    outer:i32,
    seam:i32,
    end:i32,
}

impl Pair {
    fn layout(l:RECT,r:RECT,min:[i32;2],scale:f32,s:Dock)->Option<Self> {
        if l.right!=r.left || l.right-l.left<min[0] || r.right-r.left<min[1] || l.top.max(r.top)>=l.bottom.min(r.bottom) { return None }
        let outer=(r.left-(s.outer as f32*scale).round() as i32).clamp(l.left,l.right-min[0]);
        let end=(r.right-(s.inset as f32*scale).round() as i32).clamp(r.left+min[1],r.right);
        let mut pair=Self { axis:Axis::default(),left:l,right:r,min,scale,outer,seam:r.left,end };
        pair.split(r.left+(s.seam as f32*scale).round() as i32);
        Some(pair)
    }
    fn split(&mut self,x:i32) {
        let center=self.right.left;
        let target=if (x-center).abs()<=(10.*self.scale) as i32 { center } else { x };
        self.seam=target.clamp(self.outer+self.min[0],self.end-self.min[1]);
    }
    fn translate(&mut self,dx:i32) {
        // 标题栏拖动整对窗口。每一侧都保留足够宽的部分在自己的屏幕上。
        let lo=(self.left.left-self.outer).max(self.right.left+self.min[1]-self.end);
        let hi=(self.right.right-self.end).min(self.left.right-self.min[0]-self.outer);
        let dx=dx.clamp(lo,hi);
        self.outer+=dx;
        self.seam+=dx;
        self.end+=dx;
    }
    fn adjust(&mut self,side:usize,edge:u32,r:RECT) {
        match (side,edge) {
            (0,WMSZ_LEFT|WMSZ_TOPLEFT|WMSZ_BOTTOMLEFT)=>self.outer=r.left.clamp(self.left.left,self.seam.min(self.left.right)-self.min[0]),
            (0,WMSZ_RIGHT|WMSZ_TOPRIGHT|WMSZ_BOTTOMRIGHT)=>self.split(r.right),
            (1,WMSZ_LEFT|WMSZ_TOPLEFT|WMSZ_BOTTOMLEFT)=>self.split(r.left),
            (1,WMSZ_RIGHT|WMSZ_TOPRIGHT|WMSZ_BOTTOMRIGHT)=>self.end=r.right.clamp(self.seam.max(self.right.left)+self.min[1],self.right.right),
            _=>{}
        }
    }
    fn visible(self,side:usize)->RECT {
        self.axis.screen(if side==0 { RECT { left:self.outer,right:self.seam,..self.left } } else { RECT { left:self.seam,right:self.end,..self.right } })
    }
    fn settings(self)->Dock {
        let dip=|v:i32|(v as f32/self.scale).round() as i32;
        Dock { outer:dip(self.right.left-self.outer),seam:dip(self.seam-self.right.left),inset:dip(self.right.right-self.end),..Default::default() }
    }
}

thread_local! {
    static PREF:Cell<Dock>=Cell::new(Dock::default());
    static PAIR:Cell<Option<Pair>>=const { Cell::new(None) };
    static DRAG:Cell<Option<Pair>>=const { Cell::new(None) };
    static EXPANDING:Cell<Option<HWND>>=const { Cell::new(None) };
    static PREVIOUS:Cell<Option<WINDOWPLACEMENT>>=const { Cell::new(None) };
    static UPDATING:Cell<bool>=const { Cell::new(false) };
}

pub(in crate::window::workspace) fn init(pref:Dock) {
    PREF.set(pref);
    PAIR.set(None);
    PREVIOUS.set(None);
    DRAG.set(None);
    EXPANDING.set(None);
    UPDATING.set(false);
}

pub(in crate::window::workspace) fn locked()->bool { PAIR.get().is_some() }
pub(in crate::window::workspace) fn reopen()->bool { PREF.get().reopen && PREF.get().enabled && available().is_some() }
fn available()->Option<Pair> {
    let main=HOSTS.get().main;
    // 中缝可以跨屏，主窗大半移到左屏后仍沿用原来的显示器对。
    let screen=unsafe {
        if let Some(p)=PAIR.get() {
            let area=p.axis.screen(p.right);
            MonitorFromPoint(POINT { x:(area.left+area.right)/2,y:(area.top+area.bottom)/2 },MONITOR_DEFAULTTONEAREST)
        } else { MonitorFromWindow(main,MONITOR_DEFAULTTONEAREST) }
    };
    let home=work_area(screen)?;
    let other=neighbor(screen)?.0;
    let axis=Axis::between(other,home);
    let (left,right)=(axis.project(other),axis.project(home));
    let second=HOSTS.get().second;
    let dpi=|h|unsafe { GetDpiForWindow(h).max(1) } as f32/96.;
    let scale=dpi(main);
    let size=|hwnd|if axis.vertical { minimum(hwnd).y } else { minimum(hwnd).x };
    let sidebar=if second.is_invalid() { (320.*scale).ceil() as i32 } else { size(second) };
    let mut pair=Pair::layout(left,right,[sidebar,size(main)],scale,PREF.get())?;
    pair.axis=axis;
    Some(pair)
}

fn windows()->[HWND;2] { let hosts=HOSTS.get(); [hosts.second,hosts.main] }

fn raw(hwnd:HWND)->RECT {
    let mut r=RECT::default();
    unsafe { let _=GetWindowRect(hwnd,&mut r); }
    r
}

fn border(hwnd:HWND)->RECT {
    let r=raw(hwnd);
    let mut v=RECT::default();
    let ok=unsafe { DwmGetWindowAttribute(hwnd,DWMWA_EXTENDED_FRAME_BOUNDS,(&mut v as *mut RECT).cast(),size_of::<RECT>() as u32) };
    if ok.is_ok() && v.right>v.left && v.left>=r.left && v.right<=r.right && (v.left-r.left)<48 && (r.right-v.right)<48 && (v.top-r.top).abs()<48 && (r.bottom-v.bottom).abs()<48 {
        RECT {left:v.left-r.left,top:v.top-r.top,right:r.right-v.right,bottom:r.bottom-v.bottom}
    } else {
        let dpi=unsafe { GetDpiForWindow(hwnd) };
        let pad=unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME,dpi)+GetSystemMetricsForDpi(SM_CXPADDEDBORDER,dpi) }-1;
        RECT { left:pad,top:0,right:pad,bottom:pad }
    }
}

fn frame(r:RECT,b:RECT)->RECT { RECT {left:r.left-b.left,top:r.top-b.top,right:r.right+b.right,bottom:r.bottom+b.bottom} }

fn put(pair:Pair,side:usize) {
    let h=windows()[side];
    if h.is_invalid() || unsafe { IsIconic(h).as_bool() } { return }
    let r=frame(pair.visible(side),border(h));
    if raw(h)!=r {
        unsafe { let _=SetWindowPos(h,None,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOACTIVATE|SWP_NOZORDER); }
    }
}

fn align(pair:Pair) {
    if UPDATING.replace(true) { return }
    PAIR.set(Some(pair));
    put(pair,0);
    put(pair,1);
    UPDATING.set(false);
}

pub(super) fn detach(restore:bool) {
    PAIR.set(None);
    DRAG.set(None);
    EXPANDING.set(None);
    if let Some(place)=PREVIOUS.take() && restore {
        unsafe { let _=SetWindowPlacement(HOSTS.get().main,&place); }
    }
}

pub(super) fn attach() {
    if mode()!=Mode::Overview || !PREF.get().enabled { return }
    let Some(pair)=available() else { detach(true); return };
    let mut placement=WINDOWPLACEMENT { length:size_of::<WINDOWPLACEMENT>() as u32,..Default::default() };
    let main=HOSTS.get().main;
    unsafe {
        if PREVIOUS.get().is_none() && GetWindowPlacement(main,&mut placement).is_ok() { PREVIOUS.set(Some(placement)); }
        for h in windows() {
            if IsZoomed(h).as_bool() || IsIconic(h).as_bool() { let _=ShowWindow(h,SW_RESTORE); }
        }
    }
    align(pair);
}

pub(super) fn restored() {
    if !SWITCHING.get() && !UPDATING.get() && let Some(pair)=PAIR.get() { align(pair); }
}

pub(super) fn refresh() {
    if SWITCHING.get() || UPDATING.get() || DRAG.get().is_some() { return }
    if let Some(pair)=available() { align(pair); }
    else { detach(false); }
}

fn save(pref:Dock) {
    PREF.set(pref);
    sidebar::save_dock(pref);
}

/// 下次不自动占用第二块屏幕。
pub(super) fn forget() { save(Dock { reopen:false,..PREF.get() }); }

pub(super) fn remember() { save(Dock { reopen:locked(),..PREF.get() }); }

pub(in crate::window::workspace) fn toggle() {
    if locked() {
        detach(false);
        save(Dock { enabled:false,reopen:false,..PREF.get() });
    } else {
        PREF.set(Dock { enabled:true,..PREF.get() });
        attach();
        if !locked() { sidebar::error(crate::language::tr("请将两块屏幕的工作区相邻排列","Place the two work areas next to each other")); }
        remember();
    }
    sidebar::changed();
}

pub(in crate::window::workspace) fn reset() {
    if !locked() { return }
    PREF.set(Dock::default());
    attach();
    remember();
}

// 增宽的一侧先占住中缝。当前窗由系统调整，等它实际到位再收窄相邻窗。
pub(in crate::window::workspace) fn event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->Option<LRESULT> {
    let mut pair=PAIR.get()?;
    if UPDATING.get() || SWITCHING.get() || DIFF_PLACEMENT.get().is_some() { return None }
    let side=windows().iter().position(|&h|h==hwnd)?;
    match msg {
        WM_DPICHANGED=>{
            // 使用两窗共用的边界重新布局，避免系统推荐矩形盖住邻窗。
            if DRAG.get().is_none() { refresh(); }
            let _=resize();
            return Some(LRESULT(0))
        }
        WM_ENTERSIZEMOVE=>DRAG.set(Some(pair)),
        WM_SIZING=>{
            let r=unsafe { &mut *(lp.0 as *mut RECT) };
            let b=border(hwnd);
            let old=pair.seam;
            let mut inner=*r;
            inner.left+=b.left;
            inner.right-=b.right;
            inner.top+=b.top;
            inner.bottom-=b.bottom;
            pair.adjust(side,pair.axis.edge(wp.0 as u32),pair.axis.project(inner));
            *r=frame(pair.visible(side),b);
            PAIR.set(Some(pair));
            if pair.seam!=old {
                let expanding=if pair.seam>old { 0 } else { 1 };
                EXPANDING.set((side==expanding).then_some(hwnd));
                if side!=expanding { put(pair,expanding); }
            }
            return Some(LRESULT(1))
        }
        WM_WINDOWPOSCHANGED if EXPANDING.get()==Some(hwnd)=>{
            EXPANDING.set(None);
            UPDATING.set(true);
            put(pair,1-side);
            UPDATING.set(false);
        }
        WM_MOVING=>{
            let r=unsafe { &mut *(lp.0 as *mut RECT) };
            let b=border(hwnd);
            let inner=RECT { left:r.left+b.left,top:r.top+b.top,right:r.right-b.right,bottom:r.bottom-b.bottom };
            pair.translate(pair.axis.project(inner).left-pair.axis.project(pair.visible(side)).left);
            *r=frame(pair.visible(side),b);
            PAIR.set(Some(pair));
            put(pair,1-side);
            return Some(LRESULT(1))
        }
        WM_EXITSIZEMOVE=>{
            EXPANDING.set(None);
            if let Some(before)=DRAG.take() {
                let now=raw(hwnd);
                let original=frame(before.visible(side),border(hwnd));
                if now==original { pair=before; }
                align(pair);
                save(pair.settings());
                refresh();
            }
        }
        WM_SYSCOMMAND if wp.0 as u32&0xfff0==SC_MAXIMIZE=>{
            reset();
            return Some(LRESULT(0))
        }
        _=>{}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair()->Pair {
        Pair::layout(RECT { left:-1920,top:0,right:0,bottom:1032 },RECT { left:0,top:0,right:1920,bottom:1032 },[320,960],1.,Dock::default()).unwrap()
    }
    #[test]
    fn moving_a_locked_pair_keeps_widths_and_restores_offsets() {
        let mut p=pair();
        p.translate(-240);
        assert_eq!((p.outer,p.seam,p.end),(-866,-240,1680));
        let q=Pair::layout(p.left,p.right,p.min,p.scale,p.settings()).unwrap();
        assert_eq!(p.visible(0),q.visible(0));
        assert_eq!(p.visible(1),q.visible(1));
        p.translate(10000);
        assert_eq!((p.outer,p.seam,p.end),(-626,0,1920));
        p.adjust(1,WMSZ_RIGHT,RECT { right:1100,..Default::default() });
        p.split(900);
        assert_eq!(p.seam,140);
        assert_eq!(p.visible(1).right,1100);
    }
    #[test]
    fn reversed_and_vertical_axes_keep_the_shared_edge() {
        let main=RECT { left:0,right:1200,top:0,bottom:900 };
        for other in [RECT {left:1200,right:2400,..main},RECT {top:-900,bottom:0,..main},RECT {top:900,bottom:1800,..main}] {
            let axis=Axis::between(other,main);
            assert_eq!(axis.screen(axis.project(other)),other);
            let mut pair=Pair::layout(axis.project(other),axis.project(main),[280,600],1.,Dock::default()).unwrap();
            pair.axis=axis;
            pair.split(pair.seam+40);
            assert_eq!(axis.project(pair.visible(0)).right,axis.project(pair.visible(1)).left);
        }
    }

    #[test]
    fn outside_and_either_side_of_the_shared_edge() {
        let mut p=pair();
        assert_eq!((p.outer,p.seam),(-626,0));
        p.adjust(0,WMSZ_LEFT,RECT { left:-850,..Default::default() });
        assert_eq!((p.outer,p.seam),(-850,0));
        for (side,edge) in [(0,WMSZ_RIGHT),(1,WMSZ_LEFT)] {
            p.adjust(side,edge,RECT {left:210,right:210,..Default::default()});
            assert_eq!((p.outer,p.seam),( -850,210));
            assert_eq!(p.visible(0).right,p.visible(1).left);
            p.adjust(side,edge,RECT { left:7,right:7,..Default::default() });
            assert_eq!(p.seam,0);
        }
        p.split(-1600);
        assert_eq!(p.seam,-530);
        p.split(1700);
        assert_eq!(p.seam,960);
        let saved=p.settings();
        assert_eq!(Dock::read(saved.line().trim().strip_prefix("dock|").unwrap()),Some(saved));
    }
}
