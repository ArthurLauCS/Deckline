//! 短过渡只在状态变化时启动。结束后停止定时器，静置时不刷新。
use super::*;

pub(super) const TICK:usize=19;
const DURATION:f32=0.205;

#[test]
fn press_has_depth_a_minimum_hold_rebound_and_respects_reduced_motion() {
    use std::time::Duration;
    let mut m=Motion::default();
    enable(true);
    m.press=Some(([12.,7.,94.,31.],Instant::now(),None));
    m.release();
    assert_eq!(m.depth().unwrap().1,1.);
    m.press.as_mut().unwrap().2=Some(Instant::now()-Duration::from_millis(90));
    assert!(m.depth().unwrap().1<0.);
    m.press.as_mut().unwrap().2=Some(Instant::now()-Duration::from_millis(200));
    assert!(m.depth().is_none());
    m.press.as_mut().unwrap().2=None;
    enable(false);
    assert!(m.depth().is_none());
    enable(true);
}

thread_local! { static ENABLED:std::cell::Cell<bool>=const { std::cell::Cell::new(true) }; }

pub(super) fn enable(on:bool) {
    let mut animate=1i32;
    unsafe { let _=SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION,0,Some((&mut animate as *mut i32).cast()),Default::default()); }
    ENABLED.set(on && animate!=0);
}
pub(super) fn enabled() -> bool { ENABLED.get() }

#[derive(Default)]
pub(super) struct Motion {
    press:Option<([f32;4],Instant,Option<Instant>)>,
    started:Option<Instant>,
    hovered:Option<[f32;4]>,
    hover_only:bool,
    duration:f32,
    page:bool,
}

impl Motion {
    pub(super) fn push(&mut self,hwnd:HWND,area:Option<[f32;4]>) {
        self.press=None;
        let Some(area)=area else { return };
        if !enabled() { return }
        let mut animate=0i32;
        unsafe {
            let _=SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION,0,Some((&mut animate as *mut i32).cast()),Default::default());
            if animate!=0 && SetTimer(Some(hwnd),TICK,16,None)!=0 {
                self.press=Some((area,Instant::now(),None));
                let _=InvalidateRect(Some(hwnd),None,false);
            }
        }
    }

    pub(super) fn release(&mut self) {
        if let Some((_,at,up))=&mut self.press {
            up.get_or_insert(Instant::now().max(*at+std::time::Duration::from_millis(60)));
        }
    }

    pub(super) fn depth(&self)->Option<([f32;4],f32)> {
        let (area,_,up)=self.press?;
        let t=up.map_or(0.,|at|at.elapsed().as_secs_f32()/0.16);
        // 按下立即下沉，短按至少显示一拍，放开后轻微回弹。
        (enabled() && t<1.).then_some((area,(1.-t).powi(2)*(1.-3.3*t)))
    }

    pub(super) fn start(&mut self,hwnd:HWND) {
        self.duration=DURATION;
        self.page=false;
        if !enabled() { return }
        self.hover_only=false;
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(GetAncestor(hwnd,GA_ROOT)).as_bool() { return }
            let mut enabled=0i32;
            let _=SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION,0,Some((&mut enabled as *mut i32).cast()),Default::default());
            if enabled!=0 && (self.started.is_some() || SetTimer(Some(hwnd),TICK,16,None)!=0) {
                self.started=Some(Instant::now());
            }
        }
    }

    pub(super) fn tick(&mut self,hwnd:HWND) -> bool {
        let visible=unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(GetAncestor(hwnd,GA_ROOT)).as_bool() };
        if self.press.is_some() && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32)>=0 } { self.release(); }
        if !visible || self.depth().is_none() { self.press=None; }
        if !visible || !enabled() || self.progress()>=1. && self.press.is_none() {
            self.started=None;
            unsafe { let _=KillTimer(Some(hwnd),TICK); }
        }
        visible
    }

    pub(super) fn progress(&self) -> f32 {
        if !enabled() { return 1. }
        self.started.map_or(1.,|at|(at.elapsed().as_secs_f32()/self.duration).min(1.))
    }

    pub(super) fn ease(&self) -> f32 { 1.-(1.-self.progress()).powi(3) }

    pub(super) fn reflow(&mut self,hwnd:HWND) {
        self.start(hwnd);
        self.duration=0.32;
    }

    pub(super) fn retract(&mut self,hwnd:HWND) {
        self.start(hwnd);
        self.duration=0.14;
    }

    pub(super) fn change_page(&mut self,hwnd:HWND) {
        self.start(hwnd);
        self.page=true;
        self.duration=0.24;
    }

    pub(super) fn page_offset(&self)->f32 {
        if self.page { 1.-self.ease() } else { 0. }
    }

    pub(super) fn hover(&mut self,hwnd:HWND,target:Option<[f32;4]>) -> bool {
        if self.hovered==target { return false }
        if target.is_some() {
            if self.hovered.is_none() {
                let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:hwnd,..Default::default() };
                unsafe { let _=TrackMouseEvent(&mut track); }
            }
            if self.started.is_none() || self.hover_only {
                self.start(hwnd);
                self.hover_only=true;
                self.duration=0.12;
            }
        }
        self.hovered=target;
        true
    }

    pub(super) fn hover_ease(&self)->f32 {
        if self.hover_only { self.ease() } else { 1. }
    }

    pub(super) fn menu_color(&self,selected:bool,hot:bool)->u32 {
        let base=if selected { PAL.hover } else { PAL.popup };
        if hot { blend(base,PAL.menu_hover,self.hover_ease()) } else { base }
    }

    /// 按压的内阴影。浅色主题用暖棕阴影，不显脏黑。
    pub(super) fn paint_press(&self,p:&Paint)->bool {
        let Some(([x,y,width,height],t))=self.depth() else { return false };
        let p=Paint { gfx:p.gfx,fonts:p.fonts,press:None };
        let k=if PAL.light { 0.55 } else { 1. };
        p.veil(x,y,width,height,6.,PAL.shade,0.26*t*k);
        p.veil(x+2.,y,width-4.,3.,1.5,PAL.shade,0.58*t*k);
        p.veil(x+4.,y+height-2.,width-8.,1.5,0.75,if PAL.light { PAL.surface } else { PAL.text },0.42*t);
        true
    }

    pub(super) fn paint_hover(&self,p:&Paint) {
        if self.paint_press(p) { return }
        if let Some([x,y,width,height])=self.hovered {
            let t=self.hover_ease();
            p.veil(x,y,width,height,6.,if PAL.light { PAL.link } else { PAL.text },t*0.085);
        }
    }

    pub(super) fn hovered(&self)->Option<[f32;4]> { self.hovered }

    pub(super) fn focus(&self,p:&Paint,x:f32,y:f32,w:f32) {
        let inset=if self.hover_only { 0. } else { w*0.46*(1.-self.ease()) };
        p.fill(x+inset,y,w-2.*inset,1.,PAL.muted);
    }
}
