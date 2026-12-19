//! 分隔线命中按客户区计算，拖动距离始终按屏幕坐标计算。移动时不重建会话，也不切焦点。
use super::*;

#[derive(Clone,Copy,Debug,PartialEq)]
pub(in crate::window) struct Layout {
    pub width:f32,
    pub rows:usize,
    pub ratio:f32,
    pub inputs:[f32;2],
}

impl Default for Layout {
    fn default() -> Self { Self { width:0.,rows:0,ratio:0.5,inputs:[COMPOSER;2] } }
}

impl Layout {
    pub(super) fn encode(self,index:usize) -> String {
        format!("layout|{index}|{}|{}|{}|{}|{}\n",self.width,self.rows,self.ratio,self.inputs[0],self.inputs[1])
    }

    pub(super) fn decode(text:&str) -> Option<(usize,Self)> {
        let mut v=text.split('|');
        let index=v.next()?.parse::<usize>().ok()?;
        let width=v.next()?.parse::<f32>().ok()?;
        let rows=v.next()?.parse::<usize>().ok()?;
        let ratio=v.next()?.parse::<f32>().ok()?;
        let inputs=[v.next()?.parse::<f32>().ok()?,v.next()?.parse::<f32>().ok()?];
        (index<3 && (0. ..=1600.).contains(&width) && rows<=128 && (0. ..=1.).contains(&ratio) &&
            inputs.iter().all(|v|(COMPOSER..=2400.).contains(v))).then_some((index,Self { width,rows,ratio,inputs }))
    }
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub(in crate::window) enum Handle { Sidebar,Projects,Middle,Input(usize) }

#[derive(Clone,Copy)]
struct Drag {
    hwnd:HWND,
    kind:Handle,
    initial:Layout,
    at:POINT,
    start:f32,
    span:f32,
    scale:f32,
}

thread_local! {
    static LAYOUTS:Cell<[Layout;3]>=Cell::new(Default::default());
    static DRAG:Cell<Option<Drag>>=const { Cell::new(None) };
}

pub(super) fn init(layouts:[Layout;3]) { LAYOUTS.set(layouts); DRAG.set(None); }
pub(super) fn current_layout() -> Layout { LAYOUTS.get()[screens::mode() as usize] }

pub(super) fn reset() {
    cancel();
    set(Layout::default());
    sidebar::save_layouts(LAYOUTS.get());
    let _=screens::resize();
    sidebar::redraw();
    if let Some(pair)=panes::visible() {
        for pane in pair { unsafe { let _=InvalidateRect(Some(pane.hwnd),None,false); } }
    }
}

fn set(layout:Layout) {
    let mut all=LAYOUTS.get();
    all[screens::mode() as usize]=layout;
    LAYOUTS.set(all);
}

pub(in crate::window) fn active(kind:Handle) -> bool { DRAG.get().is_some_and(|d|d.kind==kind) }
pub(in crate::window) fn paired() -> bool { screens::mode()!=screens::Mode::Chats }

pub(in crate::window) fn height(side:usize,h:f32) -> f32 {
    current_layout().inputs[side].clamp(COMPOSER,max_input(h))
}

fn max_input(h:f32) -> f32 { (h*0.43).clamp(COMPOSER,2400.) }

pub(super) const MIN_PANE:f32=448.;

pub(in crate::window) fn mid(span:i32,scale:f32) -> i32 {
    let min=((MIN_PANE*scale).ceil() as i32).min(span/2);
    ((span as f32*current_layout().ratio) as i32).clamp(min,span-min)
}

fn hit(hwnd:HWND,x:f32,y:f32) -> Option<(Handle,f32,f32)> {
    if sidebar::window()==Some(hwnd) { return sidebar::split_hit(x,y) }
    let (desk,side)=owner(hwnd)?;
    let a=desk.apps[side].try_borrow().ok()?;
    if a.selecting || a.seeking || a.nav_drag || a.chat.meter.open() { return None }
    let (w,h)=(a.size.0 as f32/a.scale,a.size.1 as f32/a.scale);
    if x<=7. && side==1 && paired() {
        let visible=current()?;
        let left=visible.apps[0].try_borrow().ok()?;
        let start=left.size.0 as f32/left.scale;
        return Some((Handle::Middle,start,start+w))
    }
    if x<=6. && side==0 && screens::mode()!=screens::Mode::Overview {
        return sidebar::split_hit(f32::MAX,y)
    }
    if a.adjustable() {
        let input=height(side,h);
        if (y-(h-FOOT-input)).abs()<=5. && (12. ..w-18.).contains(&x) {
            return Some((Handle::Input(side),input,h))
        }
    }
    None
}

fn render(kind:Handle,hwnd:HWND) {
    match kind {
        Handle::Sidebar=>{ let _=screens::resize(); sidebar::redraw(); }
        Handle::Middle=>{ let _=screens::resize_pair(); }
        Handle::Projects=>sidebar::redraw(),
        Handle::Input(_)=>{}
    }
    unsafe {
        if matches!(kind,Handle::Middle|Handle::Sidebar) {
            if kind==Handle::Sidebar && let Some(side)=sidebar::window() { let _=UpdateWindow(side); }
            // 鼠标消息比 WM_PAINT 优先；连续拖动时两边都要提交当前尺寸的画面。
            if let Some(pair)=panes::visible() {
                for pane in pair {
                    let _=InvalidateRect(Some(pane.hwnd),None,false);
                    let _=UpdateWindow(pane.hwnd);
                }
            }
        } else { let _=InvalidateRect(Some(hwnd),None,false); }
    }
}

impl Drag {
    fn resize(self,point:POINT) {
        let dx=(point.x-self.at.x) as f32/self.scale;
        let dy=(point.y-self.at.y) as f32/self.scale;
        let mut layout=self.initial;
        match self.kind {
            Handle::Sidebar=>layout.width=(self.start+dx).clamp(sidebar::WIDTH,self.span),
            Handle::Projects=>layout.rows=((self.start+dy)/self.span).round().clamp(1.,128.) as usize,
            Handle::Middle=>{
                if self.span<=0. { return }
                let min=MIN_PANE.min(self.span/2.);
                layout.ratio=(self.start+dx).clamp(min,self.span-min)/self.span;
            }
            Handle::Input(i)=>layout.inputs[i]=(self.start-dy).clamp(COMPOSER,max_input(self.span)),
        }
        if layout!=current_layout() {
            set(layout);
            render(self.kind,self.hwnd);
        }
    }
}

fn finish(cancel:bool) -> bool {
    let Some(drag)=DRAG.take() else { return false };
    unsafe { if GetCapture()==drag.hwnd { let _=ReleaseCapture(); } }
    if cancel { set(drag.initial); }
    else if current_layout()!=drag.initial { sidebar::save_layouts(LAYOUTS.get()); }
    render(drag.kind,drag.hwnd);
    true
}

pub(super) fn cancel() -> bool { finish(true) }

fn cursor(kind:Handle) {
    unsafe {
        let id=if matches!(kind,Handle::Input(_)|Handle::Projects) { IDC_SIZENS } else { IDC_SIZEWE };
        if let Ok(icon)=LoadCursorW(None,id) { SetCursor(Some(icon)); }
    }
}

pub(in crate::window) fn event(hwnd:HWND,msg:u32,lp:LPARAM) -> bool {
    if !matches!(msg,WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_MOUSEMOVE|WM_LBUTTONUP|WM_CAPTURECHANGED|WM_SETCURSOR|WM_CANCELMODE) { return false }
    unsafe {
        if let Some(drag)=DRAG.get() {
            if drag.hwnd!=hwnd { return false }
            match msg {
                WM_CAPTURECHANGED|WM_CANCELMODE=>return cancel(),
                WM_LBUTTONUP=>return finish(false),
                WM_MOUSEMOVE=>{
                    let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
                    if ClientToScreen(hwnd,&mut pt).as_bool() { drag.resize(pt); }
                    cursor(drag.kind);
                }
                _=>{}
            }
            return true
        }
        if !matches!(msg,WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_SETCURSOR) || !GetCapture().is_invalid() { return false }
        let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
        if msg==WM_SETCURSOR {
            if lp.0 as u16!=HTCLIENT as u16 || GetCursorPos(&mut pt).is_err() || !ScreenToClient(hwnd,&mut pt).as_bool() { return false }
        }
        let scale=GetDpiForWindow(hwnd).max(1) as f32/96.;
        let Some((kind,start,span))=hit(hwnd,pt.x as f32/scale,pt.y as f32/scale) else { return false };
        cursor(kind);
        if msg==WM_SETCURSOR { return true }
        let initial=current_layout();
        if msg==WM_LBUTTONDBLCLK {
            let mut layout=initial;
            match kind {
                Handle::Sidebar=>layout.width=0.,
                Handle::Projects=>layout.rows=0,
                Handle::Middle=>layout.ratio=0.5,
                Handle::Input(i)=>layout.inputs[i]=COMPOSER,
            }
            set(layout);
            sidebar::save_layouts(LAYOUTS.get());
        } else {
            if !ClientToScreen(hwnd,&mut pt).as_bool() { return true }
            SetCapture(hwnd);
            if GetCapture()!=hwnd { return true }
            DRAG.set(Some(Drag { hwnd,kind,initial,at:pt,start,span,scale }));
        }
        render(kind,hwnd);
    }
    true
}
