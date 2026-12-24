//! 自绘标题栏保留系统缩放、贴靠、拖动和窗口菜单。
use super::*;
mod time;
pub(super) fn common_zones()->(Vec<(String,String,bool)>,Option<String>) { time::picks() }
pub(super) fn choose_zone() { time::choose_here(center::owner()); }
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

#[derive(Default)]
struct CaptionFonts(Vec<(usize,i32,HFONT)>);
impl Drop for CaptionFonts {
    fn drop(&mut self) {
        for (_,_,font) in self.0.drain(..) { unsafe { let _=DeleteObject(font.into()); } }
    }
}
thread_local! { static CAPTION_FONTS:RefCell<CaptionFonts>=RefCell::new(CaptionFonts::default()); }

fn caption_font(face:PCWSTR,height:i32)->HFONT {
    unsafe {
        CAPTION_FONTS.with_borrow_mut(|fonts|{
            let id=face.as_ptr() as usize;
            if let Some(&(_,_,f))=fonts.0.iter().find(|&&(k,s,_)|k==id && s==height) { return f }
            let f=CreateFontW(-height,0,0,0,FW_NORMAL.0 as i32,0,0,0,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,DEFAULT_PITCH.0 as u32,face);
            if fonts.0.len()>=24 { let _=DeleteObject(fonts.0.remove(0).2.into()); }
            if !f.is_invalid() { fonts.0.push((id,height,f)); }
            f
        })
    }
}

thread_local! { static ICON_FACE:std::cell::Cell<Option<PCWSTR>>=const { std::cell::Cell::new(None) }; }

/// 标题按钮与工作台图标同源：优先 Segoe Fluent Icons，旧系统退回 MDL2。
fn icon_face()->PCWSTR {
    ICON_FACE.with(|cell|*cell.get().get_or_insert_with(||{
        use windows::Win32::Graphics::DirectWrite::*;
        unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) }.map_or(w!("Segoe MDL2 Assets"),|dw|crate::style::icon_face(&dw))
    }))
}

thread_local! {
    static TIP:std::cell::Cell<Option<HWND>>=const { std::cell::Cell::new(None) };
    /// 浮层说明的是哪个标题栏。
    static OWNER:std::cell::Cell<Option<HWND>>=const { std::cell::Cell::new(None) };
}
const TIP_PAD:f32=10.;

fn hide_tip() {
    if let Some(tip)=TIP.take() { unsafe { let _=DestroyWindow(tip); } }
}

/// 标题栏右侧图标按钮的宽度。
const TOOL:f32=34.;
/// 「± 改动」按钮。
const DIFF:isize=7;
/// 齿轮按钮，打开设置页。
const SETTINGS:isize=8;
/// 放大镜按钮，全部会话。标题栏一直在，标签和侧栏都看不到会话时也能从这里找回。
const FIND:isize=9;

/// 窗口很窄时「± 改动」只留符号，把地方让给项目名。
fn brief(width:i32,scale:f32)->bool { (width as f32)<760.*scale }

/// 悬停的那一项在标题栏里的左边界和宽度：4 是时钟，5 是布局，6 是侧边栏，7 是改动，8 是设置，9 是全部会话。
fn slot(hwnd:HWND,width:i32,scale:f32,span:i32,target:isize)->(i32,i32) {
    let mut left=width-(138.*scale).round() as i32-span;
    if target==4 { return (left,span) }
    for &id in tools(hwnd) {
        let en=crate::language::is_en();
        let w=(match id { DIFF if !brief(width,scale)=>if en { 88. } else { 70. },_=>TOOL }*scale).round() as i32;
        left-=w;
        if id==target { return (left,w) }
    }
    (left,0)
}

/// 这个标题栏上从右往左有哪些工具按钮。侧边栏放到副屏后，主窗口就不用管它的收放；左右分窗时两个窗口各看各的改动。
fn tools(hwnd:HWND)->&'static [isize] {
    match (hwnd==screens::frame(),screens::mode()) {
        (true,screens::Mode::Overview)=>&[SETTINGS,FIND,5,DIFF],
        (true,_)=>&[SETTINGS,FIND,5,DIFF,6],
        (false,screens::Mode::Chats)=>&[FIND,DIFF],
        _=>&[],
    }
}

thread_local! { static BUTTONS:RefCell<Vec<(HWND,changes::Button)>>=const { RefCell::new(Vec::new()) }; }

fn button(hwnd:HWND)->changes::Button { BUTTONS.with_borrow(|v|v.iter().find(|b|b.0==hwnd).map(|b|b.1).unwrap_or_default()) }

/// 改动栏开合、换了会话或有新改动后，标题栏上的按钮跟着变。会话正被占用时留到下次。
pub(super) fn refresh() {
    let (main,second)=(screens::frame(),screens::diff_host());
    for hwnd in [main,second].into_iter().take(if main==second { 1 } else { 2 }) {
        let Some((_,now))=changes::button(hwnd) else { continue };
        if button(hwnd)==now { continue }
        BUTTONS.with_borrow_mut(|v|{ v.retain(|b|b.0!=hwnd); v.push((hwnd,now)); });
        unsafe { if let Ok(bar)=FindWindowExW(Some(hwnd),None,w!("DecklineTitle"),PCWSTR::null()) { let _=InvalidateRect(Some(bar),None,false); } }
    }
}

/// 设置页开合后，两个窗口的标题栏都跟着变。
pub(super) fn redraw() {
    for hwnd in [screens::frame(),screens::diff_host()] {
        unsafe { if let Ok(bar)=FindWindowExW(Some(hwnd),None,w!("DecklineTitle"),PCWSTR::null()) { let _=InvalidateRect(Some(bar),None,false); } }
    }
}

/// 改动来源菜单贴着按钮下边打开。
pub(super) fn changes_corner(hwnd:HWND,scale:f32)->(f32,f32) {
    let mut rc=RECT::default();
    let left=unsafe { FindWindowExW(Some(hwnd),None,w!("DecklineTitle"),PCWSTR::null()).map_or(0,|bar|{
        let _=GetClientRect(bar,&mut rc);
        slot(hwnd,rc.right,scale,GetWindowLongPtrW(bar,CLOCK_SPAN) as i32,DIFF).0
    }) };
    (left as f32/scale,height(hwnd) as f32/scale)
}

fn tip_lines(bar:HWND)->[String;2] {
    use crate::language::tr;
    match unsafe { GetWindowLongPtrW(bar,GWLP_USERDATA) } {
        5=>[tr("窗口布局","Window layout").into(),screens::layout_name().into()],
        DIFF=>{
            let state=unsafe { GetParent(bar) }.map(button).unwrap_or_default();
            [if !state.ready { tr("当前目录不是 Git 仓库","Not a Git repository") } else if state.turn { tr("这次任务的改动","Changes from this task") } else { tr("工作区改动","Workspace changes") }.into(),
                tr("右键选择来源","Right-click for source").into()]
        }
        SETTINGS=>[tr("设置","Settings").into(),"Ctrl+,".into()],
        FIND=>[tr("全部会话","All chats").into(),tr("Ctrl+P · CLI 里 Ctrl+Shift+P","Ctrl+P · Ctrl+Shift+P in the CLI").into()],
        6=>[if sidebar::folded() { tr("展开侧边栏","Show sidebar") } else { tr("收起侧边栏","Hide sidebar") }.into(),tr("项目和会话","Projects and chats").into()],
        _=>time::tip(),
    }
}

/// 悬停时钟和工具按钮时，在它正下方弹出带边框的浮层，标题栏文字保持不变。
fn show_tip(bar:HWND) {
    if TIP.get().is_some_and(|t|unsafe { IsWindow(Some(t)).as_bool() }) { return }
    unsafe {
        let Ok(instance)=GetModuleHandleW(None) else { return };
        let wc=WNDCLASSW { lpfnWndProc:Some(tip_proc),hInstance:instance.into(),hCursor:LoadCursorW(None,IDC_ARROW).unwrap_or_default(),
            lpszClassName:w!("DecklineClockTip"),..Default::default() };
        RegisterClassW(&wc);
        let root=GetAncestor(bar,GA_ROOT);
        let (w,h)=tip_size(bar);
        let mut rc=RECT::default();
        let _=GetClientRect(bar,&mut rc);
        let scale=GetDpiForWindow(bar) as f32/96.;
        let span=GetWindowLongPtrW(bar,CLOCK_SPAN) as i32;
        let (left,width)=slot(root,rc.right,scale,span,GetWindowLongPtrW(bar,GWLP_USERDATA));
        let mut pt=POINT { x:left+width/2-w/2,y:rc.bottom+(4.*scale).round() as i32 };
        let _=ClientToScreen(bar,&mut pt);
        let mut frame=RECT::default();
        let _=GetWindowRect(root,&mut frame);
        let x=pt.x.min(frame.right-w-(6.*scale) as i32).max(frame.left);
        let Ok(tip)=CreateWindowExW(WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE,wc.lpszClassName,w!(""),WS_POPUP,x,pt.y,w,h,Some(root),None,Some(wc.hInstance),None) else { return };
        round_window(tip,w,h,scale);
        TIP.set(Some(tip));
        OWNER.set(Some(bar));
        if !cfg!(test) { let _=ShowWindow(tip,SW_SHOWNOACTIVATE); }
    }
}

fn tip_font(scale:f32)->HFONT { caption_font(crate::fonts::FAMILY,(SIZE.get().small*scale).round() as i32) }

fn tip_size(bar:HWND)->(i32,i32) {
    unsafe {
        let scale=GetDpiForWindow(bar) as f32/96.;
        let dc=GetDC(Some(bar));
        let old=SelectObject(dc,tip_font(scale).into());
        let mut width=0;
        let mut line=0;
        for text in tip_lines(bar) {
            let mut r=RECT::default();
            DrawTextW(dc,&mut text.encode_utf16().collect::<Vec<_>>(),&mut r,DT_SINGLELINE|DT_NOPREFIX|DT_CALCRECT);
            width=width.max(r.right-r.left);
            line=line.max(r.bottom-r.top);
        }
        SelectObject(dc,old);
        ReleaseDC(Some(bar),dc);
        let pad=(TIP_PAD*scale).round() as i32;
        (width+2*pad,2*line+(6.*scale).round() as i32+2*pad)
    }
}

extern "system" fn tip_proc(tip:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(tip,msg,wp,lp,tip_event) }

fn tip_event(tip:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                let dc=BeginPaint(tip,&mut ps);
                let mut rc=RECT::default();
                let _=GetClientRect(tip,&mut rc);
                let scale=GetDpiForWindow(tip) as f32/96.;
                let brush=|c:u32|{ SetDCBrushColor(dc,COLORREF(bgr(c))); HBRUSH(GetStockObject(DC_BRUSH).0) };
                FillRect(dc,&rc,brush(PAL.edge));
                FillRect(dc,&RECT { left:1,top:1,right:rc.right-1,bottom:rc.bottom-1 },brush(PAL.popup));
                let old=SelectObject(dc,tip_font(scale).into());
                SetBkMode(dc,TRANSPARENT);
                let pad=(TIP_PAD*scale).round() as i32;
                let half=(rc.bottom-2*pad)/2;
                for (i,(text,tone)) in OWNER.get().map_or_else(time::tip,tip_lines).into_iter().zip([PAL.text,PAL.muted]).enumerate() {
                    SetTextColor(dc,COLORREF(bgr(tone)));
                    let top=pad+i as i32*half;
                    let mut r=RECT { left:pad,top,right:rc.right-pad,bottom:top+half };
                    DrawTextW(dc,&mut text.encode_utf16().collect::<Vec<_>>(),&mut r,DT_SINGLELINE|DT_VCENTER|DT_NOPREFIX|DT_END_ELLIPSIS);
                }
                SelectObject(dc,old);
                let _=EndPaint(tip,&ps);
                LRESULT(0)
            }
            WM_NCDESTROY=>{
                if TIP.get()==Some(tip) { TIP.set(None); }
                DefWindowProcW(tip,msg,wp,lp)
            }
            _=>DefWindowProcW(tip,msg,wp,lp),
        }
    }
}

fn clock_span(dc:HDC,text:&mut [u16],padding:i32)->i32 {
    let mut r=RECT::default();
    unsafe { DrawTextW(dc,text,&mut r,DT_SINGLELINE|DT_NOPREFIX|DT_CALCRECT); }
    r.right-r.left+2*padding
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
            SetDCBrushColor(dc,native(c));
            FillRect(dc,&RECT { left:l,top:t,right:l+w,bottom:t+h },HBRUSH(GetStockObject(DC_BRUSH).0));
        };
        fill(0,top,width,bottom-top,PAL.panel);
        fill(inset,bottom-1,width,1,PAL.line);
        let mid=(top+bottom)/2;
        let active=GetForegroundWindow()==hwnd;
        for n in 0..3 {
            let h=px([10.,16.,12.][n]);
            fill(inset+px(14.+n as f32*5.),mid-h/2,px(3.),h,if active { PAL.accent } else { PAL.muted });
        }
        let label=|x:i32,width:i32,text:&str,face:windows::core::PCWSTR,size:f32,c:u32,align:DRAW_TEXT_FORMAT|{
            let old=SelectObject(dc,caption_font(face,px(size)).into());
            SetBkMode(dc,TRANSPARENT);
            SetTextColor(dc,native(c));
            let mut r=RECT {left:x,top,right:x+width,bottom};
            DrawTextW(dc,&mut text.encode_utf16().collect::<Vec<_>>(),&mut r,DT_SINGLELINE|DT_VCENTER|DT_NOPREFIX|DT_END_ELLIPSIS|align);
            SelectObject(dc,old);
        };
        let tree=current().map(|d|sidebar::context(&d.dir).unwrap_or_else(||projects::name(&d.dir)));
        let (short,_)=time::display();
        let target=GetWindowLongPtrW(bar,GWLP_USERDATA);
        let hot=target==4;
        let mut digits=short.encode_utf16().collect::<Vec<_>>();
        let old=SelectObject(dc,caption_font(crate::fonts::FAMILY,px(SIZE.get().project)).into());
        let span=clock_span(dc,&mut digits,px(12.));
        SetWindowLongPtrW(bar,CLOCK_SPAN,span as isize);
        let left=width-px(138.)-span;
        SetBkMode(dc,TRANSPARENT);
        if hot { fill(left,0,span,bottom-1,PAL.hover); }
        let mut clock=RECT { left,top,right:left+span,bottom };
        SetTextColor(dc,native(PAL.text));
        DrawTextW(dc,&mut digits,&mut clock,DT_SINGLELINE|DT_VCENTER|DT_NOPREFIX|DT_CENTER);
        SelectObject(dc,old);
        // 主窗口右上角的布局按钮，图形就是现在的样子。
        let mut left=left;
        for &id in tools(hwnd) {
            let (x,span)=slot(hwnd,width,scale,span,id);
            left=left.min(x);
            if target==id { fill(x,0,span,bottom-1,PAL.hover); }
            if id==DIFF {
                // 改动栏开着时底边亮一条，再点一次收起；红点是还没看过的改动。
                let state=button(hwnd);
                let text=if brief(width,scale) { "±" } else if state.turn { crate::language::tr("± 任务","± Task") } else { crate::language::tr("± 改动","± Changes") };
                label(x,span,text,crate::fonts::FAMILY,SIZE.get().action,if !state.ready { PAL.track } else if state.open || target==id { PAL.text } else { PAL.muted },DT_CENTER);
                if state.open { fill(x+px(8.),bottom-px(2.)-1,span-px(16.),px(2.),PAL.accent); }
                if state.unseen { fill(x+span-px(9.),px(7.),px(5.),px(5.),PAL.neg); }
                continue
            }
            if id==FIND {
                label(x,span,"\u{e721}",icon_face(),14.,if target==id { PAL.text } else { PAL.muted },DT_CENTER);
                continue
            }
            if id==SETTINGS {
                let open=center::is_open();
                label(x,span,"\u{e713}",icon_face(),14.,if open || target==id { PAL.text } else { PAL.muted },DT_CENTER);
                if open { fill(x+px(8.),bottom-px(2.)-1,span-px(16.),px(2.),PAL.accent); }
                continue
            }
            let c=if target==id { PAL.text } else { PAL.muted };
            let (w,h)=(px(16.),px(12.));
            let (l,t)=(x+(span-w)/2,mid-h/2);
            let one=px(1.).max(1);
            let frame=|l:i32,w:i32|for (x,y,w,h) in [(l,t,w,one),(l,t+h-one,w,one),(l,t,one,h),(l+w-one,t,one,h)] { fill(x,y,w,h,c); };
            if id==6 {
                frame(l,w);
                fill(l+px(5.),t,one,h,c);
                if !sidebar::folded() { fill(l+one,t+one,px(4.),h-2*one,c); }
            } else if screens::mode()!=screens::Mode::Joined { frame(l-px(1.),px(8.)); frame(l+px(9.),px(8.)); }
            else { frame(l,w); if !screens::single() { fill(l+w/2,t,one,h,c); } }
        }
        let face=crate::fonts::FAMILY;
        let size=SIZE.get().action;
        let old=SelectObject(dc,caption_font(face,px(size)).into());
        let measure=|s:&str|clock_span(dc,&mut s.encode_utf16().collect::<Vec<_>>(),0);
        let name=measure("Deckline");
        label(px(36.),name.min((left-px(42.)).max(0)),"Deckline",face,size,if active { PAL.text } else { PAL.muted },DT_LEFT);
        let mut x=px(36.)+name+px(22.);
        if let Some(tree)=tree && left-x>px(50.) {
            fill(x-px(11.),mid-px(7.),1,px(14.),PAL.edge);
            let (project,branch)=tree.rsplit_once(" · ").unwrap_or((&tree,""));
            let h=px(23.);
            for (i,text) in [project,branch].into_iter().enumerate() {
                let available=left-x-px(8.);
                if text.is_empty() || available<px(44.) { break }
                let limit=if i==0 && !branch.is_empty() && available>=px(124.) {
                    available-(measure(branch)+px(22.)).min(available/2)
                } else { available };
                let width=(measure(text)+px(16.)).min(limit);
                fill(x,mid-h/2,width,h,if i==0 { PAL.hover } else { PAL.accent_soft });
                label(x+px(8.),width-px(16.),text,face,size,if i==0 { PAL.text } else { PAL.accent },DT_LEFT);
                x+=width+px(6.);
            }
        }
        SelectObject(dc,old);
        for (i,glyph) in ["\u{e8bb}",if IsZoomed(hwnd).as_bool() { "\u{e923}" } else { "\u{e922}" },"\u{e921}"].iter().enumerate() {
            let x=width-px(46.*(i+1) as f32);
            let span=width-px(46.*i as f32)-x;
            let over=GetWindowLongPtrW(bar,GWLP_USERDATA)==i as isize+1;
            if over {
                fill(x,0,span,bottom-1,if i==0 { PAL.danger } else { PAL.hover });
            }
            label(x,span,glyph,icon_face(),11.,if over && i==0 && PAL.light { PAL.bg } else { PAL.text },DT_CENTER);
        }
    }
}

fn hit(bar:HWND,x:i32)->isize {
    let mut rc=RECT::default();
    unsafe {
        let _=GetClientRect(bar,&mut rc);
        let scale=GetDpiForWindow(bar) as f32/96.;
        let span=GetWindowLongPtrW(bar,CLOCK_SPAN) as i32;
        let found=hit_from_right(rc.right-x,scale,span);
        if found!=0 { return found }
        let Ok(hwnd)=GetParent(bar) else { return 0 };
        tools(hwnd).iter().copied().find(|&id|{ let (l,w)=slot(hwnd,rc.right,scale,span,id); (l..l+w).contains(&x) }).unwrap_or(0)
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
fn painted_title_stores_its_exact_hover_area() {
    let (frame,_)=build().unwrap();
    let _window=super::tests::TestWindow(frame);
    sidebar::install(frame).unwrap();
    sidebar::set_clock_zone("China Standard Time".into());
    unsafe {
        let bar=FindWindowExW(Some(frame),None,w!("DecklineTitle"),PCWSTR::null()).unwrap();
        let mut r=RECT::default();
        GetClientRect(bar,&mut r).unwrap();
        let scale=GetDpiForWindow(bar) as f32/96.;
        let dc=GetDC(Some(bar));
        for large in [false,true] {
            SIZE.set(Metrics::for_size(large));
            SendMessageW(bar,WM_PRINTCLIENT,Some(WPARAM(dc.0 as usize)),None);
            let span=GetWindowLongPtrW(bar,CLOCK_SPAN) as i32;
            let edge=r.right-(138.*scale).round() as i32;
            let old=SelectObject(dc,caption_font(crate::fonts::FAMILY,(SIZE.get().project*scale).round() as i32).into());
            let mut digits=time::display().0.encode_utf16().collect::<Vec<_>>();
            assert_eq!(span,clock_span(dc,&mut digits,(12.*scale).round() as i32));
            SelectObject(dc,old);
            let tool=(TOOL*scale).round() as i32;
            let diff=slot(frame,r.right,scale,span,DIFF).1;
            for (x,expected) in [(edge,3),(edge-1,4),(edge-span,4),(edge-span-1,SETTINGS),(edge-span-tool-1,FIND),(edge-span-2*tool-1,5),(edge-span-3*tool-1,DIFF),(edge-span-3*tool-diff-1,6),(edge-span-4*tool-diff-1,0)] {
                SendMessageW(bar,WM_MOUSEMOVE,None,Some(LPARAM((10<<16)|x as isize)));
                assert_eq!(GetWindowLongPtrW(bar,GWLP_USERDATA),expected);
                SendMessageW(bar,WM_PRINTCLIENT,Some(WPARAM(dc.0 as usize)),None);
            }
        }
        SIZE.set(METRICS);
        ReleaseDC(Some(bar),dc);
    }
}

#[test]
fn clock_hover_opens_a_bordered_tip_below_and_keeps_the_title() {
    let (frame,_)=build().unwrap();
    let _window=super::tests::TestWindow(frame);
    sidebar::install(frame).unwrap();
    unsafe {
        let bar=FindWindowExW(Some(frame),None,w!("DecklineTitle"),PCWSTR::null()).unwrap();
        let mut r=RECT::default();
        GetClientRect(bar,&mut r).unwrap();
        let scale=GetDpiForWindow(bar) as f32/96.;
        let dc=GetDC(Some(bar));
        SendMessageW(bar,WM_PRINTCLIENT,Some(WPARAM(dc.0 as usize)),None);
        ReleaseDC(Some(bar),dc);
        let x=r.right-(138.*scale).round() as i32-2;
        SendMessageW(bar,WM_MOUSEMOVE,None,Some(LPARAM((10<<16)|x as isize)));
        let tip=TIP.get().expect("悬停时钟应弹出浮层");
        let (mut t,mut b)=(RECT::default(),RECT::default());
        GetWindowRect(tip,&mut t).unwrap();
        GetWindowRect(bar,&mut b).unwrap();
        assert!(t.top>=b.bottom && t.left>=b.left && t.right<=b.right,"{t:?} {b:?}");
        assert!(time::tip().iter().all(|line|!line.is_empty() && !line.contains("  ")));
        SendMessageW(bar,WM_MOUSEMOVE,None,Some(LPARAM((10<<16)|10)));
        assert!(TIP.get().is_none() && !IsWindow(Some(tip)).as_bool());
    }
}

#[test]
fn clock_hit_matches_painted_pixels() {
    let dc=unsafe { CreateCompatibleDC(None) };
    for scale in [1.0f32,1.25,1.5,1.75,2.,3.,4.] {
        for size in [METRICS.project,METRICS.project+2.,28.] {
            let font=caption_font(crate::fonts::FAMILY,(size*scale).round() as i32);
            let old=unsafe { SelectObject(dc,font.into()) };
            let mut text="23:58".encode_utf16().collect::<Vec<_>>();
            let pad=(12.*scale).round() as i32;
            let span=clock_span(dc,&mut text,pad);
            let mut actual=windows::Win32::Foundation::SIZE::default();
            unsafe {
                GetTextExtentPoint32W(dc,&text,&mut actual).ok().unwrap();
                SelectObject(dc,old);
            }
            assert!(actual.cx>0 && span>=actual.cx+2*pad);
            let edge=(138.*scale).round() as i32;
            assert_eq!(hit_from_right(edge,scale,span),3);
            assert_eq!(hit_from_right(edge+1,scale,span),4);
            assert_eq!(hit_from_right(edge+span,scale,span),4);
            assert_eq!(hit_from_right(edge+span+1,scale,span),0);
        }
    }
    unsafe { let _=DeleteDC(dc); }
}

extern "system" fn title_proc(bar:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(bar,msg,wp,lp,title_event) }

fn title_event(bar:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_TIMER|WM_TIMECHANGE=>{
                time::arm(bar);
                let _=InvalidateRect(Some(bar),None,false);
                if let Some(tip)=TIP.get() { let _=InvalidateRect(Some(tip),None,false); }
            }
            WM_DESTROY=>hide_tip(),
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
                return LRESULT(if hit(bar,pt.x)==0 || pt.y<4 && !IsZoomed(GetAncestor(bar,GA_ROOT)).as_bool() { HTTRANSPARENT as i32 as isize } else { HTCLIENT as isize })
            }
            WM_MOUSEMOVE|0x02a3=>{
                let target=if msg==WM_MOUSEMOVE { hit(bar,lp.0 as i16 as i32) } else { 0 };
                let before=SetWindowLongPtrW(bar,GWLP_USERDATA,target);
                if target<4 || before!=target || GetCapture()==bar { hide_tip(); }
                if target>=4 && GetCapture()!=bar { show_tip(bar); }
                if before!=target {
                    let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:bar,..Default::default() };
                    let _=TrackMouseEvent(&mut track);
                    let _=InvalidateRect(Some(bar),None,false);
                }
            }
            WM_LBUTTONDOWN=>{
                hide_tip();
                SetWindowLongPtrW(bar,WINDOW_LONG_PTR_INDEX(0),hit(bar,lp.0 as i16 as i32));
                SetCapture(bar);
            }
            WM_CAPTURECHANGED=>{ SetWindowLongPtrW(bar,WINDOW_LONG_PTR_INDEX(0),0); }
            WM_RBUTTONUP if hit(bar,lp.0 as i16 as i32)==DIFF=>{
                hide_tip();
                if let Ok(hwnd)=GetParent(bar) && let Some((pane,_))=changes::button(hwnd) && let Some(key)=with_app(pane,|a|a.chat.key) { let _=sidebar::menu::source_menu(pane,key); }
            }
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
                if pressed==5 { screens::command(hwnd,screens::PICK); return LRESULT(0) }
                if pressed==DIFF { changes::toggle(hwnd); return LRESULT(0) }
                if pressed==SETTINGS { center::toggle(); return LRESULT(0) }
                if pressed==FIND { let _=sidebar::finder::open(bar); return LRESULT(0) }
                if pressed==6 { sidebar::fold(); let _=InvalidateRect(Some(bar),None,false); return LRESULT(0) }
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
