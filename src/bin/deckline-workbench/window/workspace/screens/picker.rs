use super::*;

struct Picker {
    hwnd:HWND,
    focus:HWND,
    gfx:Rc<Gfx>,
    fonts:Rc<Fonts>,
    surface:Surface,
    scale:f32,
    row:usize,
    motion:motion::Motion,
}

thread_local! { static MENU:RefCell<Option<Picker>>=const {RefCell::new(None)}; }

fn options()->[(Mode,&'static str);3] { [
    (Mode::Joined,crate::language::tr("合在一个窗口","Single window")),
    (Mode::Overview,crate::language::tr("副屏项目总览","Projects on second screen")),
    (Mode::Chats,crate::language::tr("左右对话分屏","Separate chats")),
] }

const FIRST:f32=55.;
const ROW:f32=65.;
const BUTTON:f32=61.;

fn choose(row:usize) {
    if let Some(choice)=options().get(row) { apply(choice.0); }
    else {
        dismiss();
        if changes::from_layout().is_err() { sidebar::error(crate::language::tr("无法打开改动禅模式","Unable to open Zen view")); }
    }
}

pub(in crate::window::workspace) fn menu_input(msg:&MSG) -> bool {
    if !matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_MOUSEWHEEL|WM_SYSKEYDOWN|WM_KEYDOWN) { return false }
    let Some(menu)=MENU.with_borrow(|m|m.as_ref().map(|p|p.hwnd)) else { return false };
    if msg.message==WM_MOUSEWHEEL { return true }
    if msg.message==WM_KEYDOWN {
        unsafe { SendMessageW(menu,WM_KEYDOWN,Some(msg.wParam),None); }
        return true
    }
    if matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN) && msg.hwnd!=menu {
        dismiss();
        return true
    }
    msg.message==WM_SYSKEYDOWN && msg.wParam.0==VK_DOWN.0 as usize
}

pub(super) fn dismiss() {
    if let Some(menu)=MENU.with_borrow_mut(Option::take) {
        unsafe {
            let restore=GetFocus()==menu.hwnd;
            let _=DestroyWindow(menu.hwnd);
            if restore && IsWindowVisible(menu.focus).as_bool() { let _=SetFocus(Some(menu.focus)); }
        }
    }
}

pub(super) fn open(parent:HWND) -> Result<()> {
    dismiss();
    let Some(desk)=current() else { return Ok(()) };
    let (gfx,fonts)={
        let a=desk.apps[0].borrow();
        (a.gfx.clone(),a.fonts.clone())
    };
    let rc=bounds(parent)?;
    let scale=unsafe { GetDpiForWindow(parent) } as f32/96.;
    let w=((490.*scale) as i32).min(rc.right);
    let h=(if mode()==Mode::Overview { 348. } else { 302. }*scale) as i32;
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(proc_menu),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_ARROW)?,
            lpszClassName:w!("DecklineLayouts"),..Default::default() };
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("显示器布局"),WS_CHILD|WS_CLIPSIBLINGS,
            (rc.right-w)/2,(rc.bottom-h)/2,w,h,Some(parent),None,Some(wc.hInstance),None)?;
        let surface=match gfx.surface_at(hwnd,w as u32,h as u32,false) {
            Ok(s)=>s,
            Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) }
        };
        let row=options().iter().position(|o|o.0==mode()).unwrap_or_default();
        round_window(hwnd,w,h,scale);
        let focus=GetFocus();
        MENU.with_borrow_mut(|slot|*slot=Some(Picker { hwnd,focus,gfx,fonts,surface,scale,row,motion:Default::default() }));
        SetWindowPos(hwnd,Some(HWND_TOP),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_SHOWWINDOW|SWP_NOACTIVATE)?;
        let _=SetFocus(Some(hwnd));
        MENU.with_borrow_mut(|slot|if let Some(m)=slot { m.motion.change_page(hwnd); });
        Ok(())
    }
}

impl Picker {
    fn draw(&self) -> Result<()> {
        let width=bounds(self.hwnd)?.right as f32/self.scale;
        self.gfx.bind(&self.surface.swap,self.scale*96.)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.line))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:None };
        let f=&self.fonts;
        p.round(1.,1.,width-2.,if mode()==Mode::Overview { 346. } else { 300. },8.,PAL.popup);
        if width>=422. { p.label(20.,14.,135.,crate::language::tr("显示器布局","Layout"),&f.title,PAL.text); }
        for (x,text) in [(width-283.,if motion::enabled() { crate::language::tr("动效已开","Motion on") } else { crate::language::tr("动效已关","Motion off") }),(width-181.,crate::language::tr("还原尺寸","Reset size"))] {
            p.round(x,12.,94.,30.,5.,PAL.hover);
            p.paragraph(rect(x,12.,94.,30.),text,&f.action,PAL.muted);
        }
        p.round(width-79.,12.,60.,30.,5.,PAL.hover);
        p.paragraph(rect(width-79.,12.,60.,30.),crate::language::tr("关闭","Close"),&f.action,PAL.text);
        for (index,(option,title)) in options().iter().enumerate() {
            let y=FIRST+index as f32*ROW;
            let active=*option==mode();
            let hot=self.motion.hovered().is_some_and(|area|area[1]==y);
            let bg=self.motion.menu_color(active,hot);
            p.round(13.,y,width-26.,BUTTON,7.,bg);
            if index==self.row { p.round(13.,y+15.,3.,BUTTON-30.,2.,PAL.muted); }
            let c=if active || hot { PAL.text } else { PAL.muted };
            p.fill(34.,y+25.,23.,18.,c);
            p.fill(36.,y+27.,19.,14.,bg);
            if index>0 { p.fill(if index==1 { 41. } else { 45. },y+25.,2.,18.,c); }
            p.label(70.,y+19.,width-145.,title,&f.bold,c);
            if active { p.label(width-66.,y+19.,40.,crate::language::tr("当前","Active"),&f.small,c); }
        }
        let y=FIRST+3.*ROW;
        if self.row==3 { p.round(13.,y,width-26.,42.,5.,self.motion.menu_color(true,self.motion.hovered().is_some_and(|a|a[1]==y))); }
        p.fill(19.,y,width-38.,1.,PAL.line);
        p.label(32.,y+10.,156.,if changes::zen() { crate::language::tr("退出改动禅模式","Exit Zen view") } else { crate::language::tr("改动禅模式","Changes · Zen") },&f.bold,PAL.text);
        if mode()==Mode::Overview {
            let locked=dock::locked();
            p.round(16.,297.,100.,34.,6.,if locked { PAL.surface } else { PAL.hover });
            p.paragraph(rect(16.,297.,100.,34.),if locked { crate::language::tr("已锁定 · 解锁","Unlock") } else { crate::language::tr("锁定两窗","Lock pair") },&f.action,PAL.muted);
        }
        if let Some([x,y,w,h])=self.motion.hovered() && (y<FIRST || y==297.) {
            p.veil(x,y,w,h,5.,PAL.text,0.13*self.motion.hover_ease());
        }
        p.veil(1.,1.,width-2.,if mode()==Mode::Overview { 346. } else { 300. },8.,PAL.popup,self.motion.page_offset()*0.8);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }
}

extern "system" fn proc_menu(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                MENU.with_borrow(|m|if let Some(m)=m { let _=m.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_TIMER if wp.0==motion::TICK=>{
                if MENU.with_borrow_mut(|s|s.as_mut().is_some_and(|m|m.motion.tick(hwnd))) { let _=InvalidateRect(Some(hwnd),None,false); }
            }
            WM_MOUSEMOVE|0x02a3=>{
                MENU.with_borrow_mut(|m|if let Some(m)=m {
                    let (x,y)=(lp.0 as i16 as f32/m.scale,(lp.0>>16) as i16 as f32/m.scale);
                    let w=bounds(hwnd).unwrap_or_default().right as f32/m.scale;
                    let row=y-FIRST;
                    let area=if msg!=WM_MOUSEMOVE { None }
                        else if (0. ..ROW*3.+42.).contains(&row) && row%ROW<BUTTON {
                            m.row=(row/ROW) as usize;
                            Some([13.,FIRST+m.row as f32*ROW,w-26.,if m.row==3 { 42. } else { BUTTON }])
                        } else {
                            [[w-283.,12.,94.,30.],[w-181.,12.,94.,30.],[w-79.,12.,60.,30.],[16.,297.,100.,34.]]
                                .into_iter().find(|&a|(a[1]!=297. || mode()==Mode::Overview) && tabs::inside(a,x,y))
                        };
                    if m.motion.hover(hwnd,area) { let _=InvalidateRect(Some(hwnd),None,false); }
                });
            }
            WM_KEYDOWN if wp.0==27=>dismiss(),
            WM_KEYDOWN if matches!(wp.0,38|40)=>{
                let count=options().len()+1;
                MENU.with_borrow_mut(|m|if let Some(m)=m { m.motion.hover(hwnd,None); m.row=(m.row+if wp.0==38 { count-1 } else { 1 })%count; });
                let _=InvalidateRect(Some(hwnd),None,false);
            }
            WM_KEYDOWN if wp.0==13=>{
                let choice=MENU.with_borrow(|m|m.as_ref().map(|m|m.row));
                if let Some(row)=choice { choose(row); }
            }
            WM_LBUTTONDOWN=>{
                let y=(lp.0>>16) as i16 as f32;
                let x=lp.0 as i16 as f32;
                let scale=GetDpiForWindow(hwnd) as f32/96.;
                let w=bounds(hwnd).unwrap_or_default().right as f32/scale;
                let (x,y)=(x/scale,y/scale);
                if (12. ..42.).contains(&y) && (w-79. ..w-19.).contains(&x) { dismiss(); }
                else if (12. ..42.).contains(&y) && (w-283. ..w-189.).contains(&x) {
                    sidebar::toggle_motion();
                    let _=InvalidateRect(Some(hwnd),None,false);
                }
                else if (12. ..42.).contains(&y) && (w-181. ..w-87.).contains(&x) {
                    dismiss();
                    splitter::reset();
                    dock::reset();
                }
                else if mode()==Mode::Overview && (297. ..331.).contains(&y) && (16. ..116.).contains(&x) {
                    dismiss();
                    dock::toggle();
                }
                else if x>=13. && x<w-13. && (FIRST+ROW*3. ..FIRST+ROW*3.+42.).contains(&y) { choose(3); }
                else if x>=19. && x<w-19. && y>=FIRST && (y-FIRST)%ROW<BUTTON
                    && let Some(choice)=options().get(((y-FIRST)/ROW) as usize) {
                    apply(choice.0);
                }
            }
            WM_KILLFOCUS=>{ let _=PostMessageW(Some(hwnd),WM_CLOSE,WPARAM(0),LPARAM(0)); }
            WM_CLOSE=>dismiss(),
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
        LRESULT(0)
    }
}
