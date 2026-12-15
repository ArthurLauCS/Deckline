//! 自绘标题栏保留系统缩放、贴靠、拖动和窗口菜单。
use super::*;
mod time;
const CLOCK_SPAN:WINDOW_LONG_PTR_INDEX=WINDOW_LONG_PTR_INDEX(std::mem::size_of::<isize>() as i32);
use windows::core::PCWSTR;

pub(super) fn height(hwnd:HWND)->i32 {
    let dpi=unsafe { GetDpiForWindow(hwnd) };
    (34.*dpi as f32/96.).round() as i32
}

pub(super) fn install(hwnd:HWND) {
    unsafe {
        let Ok(instance)=GetModuleHandleW(None) else { return };
        let wc=WNDCLASSW { cbWndExtra:2*CLOCK_SPAN.0,lpfnWndProc:Some(title_proc),hInstance:instance.into(),hCursor:LoadCursorW(None,IDC_ARROW).unwrap_or_default(),
            lpszClassName:w!("DecklineTitle"),..Default::default() };
        RegisterClassW(&wc);
        let Ok(bar)=CreateWindowExW(WS_EX_LAYERED,wc.lpszClassName,w!("Deckline"),WS_CHILD|WS_CLIPSIBLINGS,
            0,0,1,1,Some(hwnd),None,Some(wc.hInstance),None) else { return };
        let _=SetLayeredWindowAttributes(bar,COLORREF(0),255,LWA_ALPHA);
        let _=SetWindowPos(hwnd,None,0,0,0,0,SWP_NOACTIVATE|SWP_NOSIZE|SWP_NOMOVE|SWP_NOZORDER|SWP_FRAMECHANGED);
        time::arm(bar);
        resize(hwnd);
    }
}

pub(super) fn resize(hwnd:HWND) {
    unsafe {
        let mut rc=RECT::default();
        if GetClientRect(hwnd,&mut rc).is_err() { return }
        if let Ok(bar)=FindWindowExW(Some(hwnd),None,w!("DecklineTitle"),PCWSTR::null()) {
            let _=SetWindowPos(bar,None,0,0,rc.right,height(hwnd),SWP_NOACTIVATE|SWP_NOZORDER|SWP_SHOWWINDOW);
            let _=InvalidateRect(Some(bar),None,false);
        }
    }
}

fn paint(bar:HWND,dc:HDC) {
    unsafe {
        let Ok(hwnd)=GetParent(bar) else { return };
        let mut rc=RECT::default();
        if GetClientRect(bar,&mut rc).is_err() { return }
        let width=rc.right;
        let (top,bottom,inset)=(0,rc.bottom,0);
        let scale=GetDpiForWindow(hwnd) as f32/96.;
        let px=|n:f32|(n*scale).round() as i32;
        let native=|rgb|COLORREF(bgr(rgb));
        let fill=|l:i32,t:i32,w:i32,h:i32,c:u32|{
            let brush=CreateSolidBrush(native(c));
            FillRect(dc,&RECT { left:l,top:t,right:l+w,bottom:t+h },brush);
            let _=DeleteObject(brush.into());
        };
        fill(0,top,width,bottom-top,PAL.panel);
        fill(inset,bottom-1,width,1,PAL.line);
        let mid=(top+bottom)/2;
        let active=GetForegroundWindow()==hwnd;
        for n in 0..3 {
            let h=px([10.,16.,12.][n]);
            fill(inset+px(14.+n as f32*5.),mid-h/2,px(3.),h,if active { PAL.text } else { PAL.muted });
        }
        let label=|x:i32,width:i32,text:&str,face:windows::core::PCWSTR,size:f32,c:u32,align:DRAW_TEXT_FORMAT|{
            let font=CreateFontW(-px(size),0,0,0,FW_NORMAL.0 as i32,0,0,0,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,DEFAULT_PITCH.0 as u32,face);
            let old=SelectObject(dc,font.into());
            SetBkMode(dc,TRANSPARENT);
            SetTextColor(dc,native(c));
            let mut r=RECT {left:x,top,right:x+width,bottom};
            DrawTextW(dc,&mut text.encode_utf16().collect::<Vec<_>>(),&mut r,DT_SINGLELINE|DT_VCENTER|DT_NOPREFIX|DT_END_ELLIPSIS|align);
            SelectObject(dc,old);
            let _=DeleteObject(font.into());
        };
        let tree=current().map(|d|sidebar::context(&d.dir).unwrap_or_else(||projects::name(&d.dir)));
        let title=match tree {
            Some(name) if name=="Deckline" || name.starts_with("Deckline / ") || name.starts_with("Deckline · ")=>name,
            Some(name)=>format!("Deckline    /    {name}"),
            None=>"Deckline".to_owned(),
        };
        let (short,hint)=time::display();
        let hot=GetWindowLongPtrW(bar,GWLP_USERDATA)==4;
        let span=px(clock_width(short.contains('·')));
        SetWindowLongPtrW(bar,CLOCK_SPAN,span as isize);
        let left=width-px(138.)-span;
        label(inset+px(36.),(left-px(44.)).max(0),if hot { &hint } else { &title },crate::fonts::FAMILY,SIZE.get().action,if active || hot { PAL.text } else { PAL.muted },DT_LEFT);
        if hot { fill(left,0,span,bottom-1,PAL.hover); }
        label(left,span,&short,crate::fonts::FAMILY,SIZE.get().project,PAL.text,DT_CENTER);
        for (i,glyph) in ["\u{e8bb}",if IsZoomed(hwnd).as_bool() { "\u{e923}" } else { "\u{e922}" },"\u{e921}"].iter().enumerate() {
            let x=width-px(46.*(i+1) as f32);
            let span=width-px(46.*i as f32)-x;
            let over=GetWindowLongPtrW(bar,GWLP_USERDATA)==i as isize+1;
            if over {
                fill(x,0,span,bottom-1,if i==0 { PAL.danger } else { PAL.hover });
            }
            label(x,span,glyph,w!("Segoe MDL2 Assets"),11.,if over && i==0 && PAL.light { PAL.bg } else { PAL.text },DT_CENTER);
        }
    }
}

fn clock_width(dual:bool)->f32 {
    if dual { 148.+(SIZE.get().project-METRICS.project)*12. } else { 68. }
}

fn hit(bar:HWND,x:i32)->isize {
    let mut rc=RECT::default();
    unsafe {
        let _=GetClientRect(bar,&mut rc);
        let scale=GetDpiForWindow(bar) as f32/96.;
        hit_from_right(rc.right-x,scale,GetWindowLongPtrW(bar,CLOCK_SPAN) as i32)
    }
}

fn hit_from_right(distance:i32,scale:f32,span:i32)->isize {
    if distance<=0 { return 0 }
    for i in 1..=3 {
        if distance<=(46.*i as f32*scale).round() as i32 { return i }
    }
    if distance<=(138.*scale).round() as i32+span { 4 } else { 0 }
}

#[test]
fn clock_hit_matches_painted_pixels() {
    for scale in [1.,1.25,1.5,1.75] {
        for dual in [false,true] {
            let span=(clock_width(dual)*scale).round() as i32;
            let edge=(138.*scale).round() as i32;
            assert_eq!(hit_from_right(edge,scale,span),3);
            assert_eq!(hit_from_right(edge+1,scale,span),4);
            assert_eq!(hit_from_right(edge+span,scale,span),4);
            assert_eq!(hit_from_right(edge+span+1,scale,span),0);
        }
    }
}

extern "system" fn title_proc(bar:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_TIMER|WM_TIMECHANGE=>{ time::arm(bar); let _=InvalidateRect(Some(bar),None,false); }
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                let dc=BeginPaint(bar,&mut ps);
                paint(bar,dc);
                let _=EndPaint(bar,&ps);
            }
            WM_PRINTCLIENT=>paint(bar,HDC(wp.0 as _)),
            WM_NCHITTEST=>{
                let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
                let _=ScreenToClient(bar,&mut pt);
                return LRESULT(if hit(bar,pt.x)==0 || pt.y<4 { HTTRANSPARENT as i32 as isize } else { HTCLIENT as isize })
            }
            WM_MOUSEMOVE|0x02a3=>{
                let target=if msg==WM_MOUSEMOVE { hit(bar,lp.0 as i16 as i32) } else { 0 };
                if SetWindowLongPtrW(bar,GWLP_USERDATA,target)!=target {
                    let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:bar,..Default::default() };
                    let _=TrackMouseEvent(&mut track);
                    let _=InvalidateRect(Some(bar),None,false);
                }
            }
            WM_LBUTTONDOWN=>{
                SetWindowLongPtrW(bar,WINDOW_LONG_PTR_INDEX(0),hit(bar,lp.0 as i16 as i32));
                SetCapture(bar);
            }
            WM_CAPTURECHANGED=>{ SetWindowLongPtrW(bar,WINDOW_LONG_PTR_INDEX(0),0); }
            WM_LBUTTONUP if GetCapture()==bar=>{
                let pressed=GetWindowLongPtrW(bar,WINDOW_LONG_PTR_INDEX(0));
                let _=ReleaseCapture();
                let Ok(hwnd)=GetParent(bar) else { return LRESULT(0) };
                let mut r=RECT::default();
                let _=GetClientRect(bar,&mut r);
                let (x,y)=(lp.0 as i16 as i32,(lp.0>>16) as i16 as i32);
                if !(0..r.bottom).contains(&y) || !(0..r.right).contains(&x) { return LRESULT(0) }
                if hit(bar,x)!=pressed { return LRESULT(0) }
                if pressed==4 { time::choose(bar); return LRESULT(0) }
                let cmd=match pressed {
                    1=>SC_CLOSE,2 if IsZoomed(hwnd).as_bool()=>SC_RESTORE,2=>SC_MAXIMIZE,3=>SC_MINIMIZE,
                    _=>return LRESULT(0)
                };
                let _=PostMessageW(Some(hwnd),WM_SYSCOMMAND,WPARAM(cmd as usize),LPARAM(0));
            }
            _=>return DefWindowProcW(bar,msg,wp,lp)
        }
    }
    LRESULT(0)
}

pub(super) fn event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->Option<LRESULT> {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0!=0=>{
                let params=lp.0 as *mut NCCALCSIZE_PARAMS;
                let top=(*params).rgrc[0].top;
                let left=(*params).rgrc[0].left;
                DefWindowProcW(hwnd,msg,wp,lp);
                let area=&mut (*params).rgrc[0];
                area.top=top+if IsZoomed(hwnd).as_bool() { (area.left-left).max(0) } else { 0 };
                return Some(LRESULT(0))
            }
            WM_NCHITTEST=>{
                let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
                let _=ScreenToClient(hwnd,&mut pt);
                let mut rc=RECT::default();
                let _=GetClientRect(hwnd,&mut rc);
                if (0..height(hwnd)).contains(&pt.y) && (0..rc.right).contains(&pt.x) {
                    return Some(LRESULT(if pt.y<4 && !IsZoomed(hwnd).as_bool() { HTTOP } else { HTCAPTION } as isize))
                }
            }
            WM_SIZE|WM_ACTIVATE if !IsIconic(hwnd).as_bool()=>resize(hwnd),
            _=>{}
        }
    }
    None
}
