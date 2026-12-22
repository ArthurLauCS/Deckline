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

const ROWS:usize=4;

/// 名称和一句说明。第一项是默认布局。
fn options()->[(&'static str,&'static str);ROWS] {
    use crate::language::tr;
    [
        (tr("一栏会话","One column"),tr("左边项目，中间会话，右边改动","Projects, chat, changes")),
        (tr("两栏会话并排","Two columns"),tr("同一个项目左右各开一条会话","Two chats of one project side by side")),
        (tr("项目放到第二块屏幕","Projects on second screen"),tr("主屏只留会话，两个窗口一起移动","The main screen keeps the chats")),
        (tr("会话分到两个窗口","Chats in two windows"),tr("左右两栏各占一个窗口，可放两块屏幕","Each column gets its own window")),
    ]
}

/// 现在用的是哪一项。
fn active()->usize {
    match mode() { Mode::Joined=>!single() as usize,Mode::Overview=>2,Mode::Chats=>3 }
}

pub(super) fn name()->&'static str { options()[active()].0 }

const FIRST:f32=55.;
/// 选项按钮高与行距随字号增长：标准 61 / 65，偏大 65 / 69。
fn button_h()->f32 { 61.+(SIZE.get().body-15.).max(0.)*2. }
fn row_h()->f32 { button_h()+4. }
/// 「全屏看改动」一行的高度，偏大字号同样加高。
fn zen_h()->f32 { 42.+(SIZE.get().body-15.).max(0.) }
/// 副屏总览时「锁定两窗」按钮的顶边。
fn lock_y()->f32 { side_y()+zen_h()+5. }
/// 「全屏看改动」一行的顶边。
fn zen_y()->f32 { FIRST+ROWS as f32*row_h() }
/// 「团队分栏时主对话放哪边」一行的顶边，和上一行一样高。
fn side_y()->f32 { zen_y()+zen_h() }
/// 浮窗总高：选项、全屏改动行、主对话位置行，总览时再加锁定按钮。
fn height()->f32 { side_y()+zen_h()+10.+if mode()==Mode::Overview { 46. } else { 0. } }
/// 「已锁定 · 解锁」在偏大字号下也放得下。
const LOCK:f32=128.;
/// 副屏总览时「主屏改两栏」按钮的左边界和宽度。
const COLUMNS:[f32;2]=[152.,160.];

fn choose(row:usize) {
    if row<ROWS {
        dismiss();
        if row<2 { set_single(row==0); }
        apply([Mode::Joined,Mode::Joined,Mode::Overview,Mode::Chats][row]);
    } else if row>ROWS {
        dismiss();
        columns::set_main_right(!columns::main_right());
    } else {
        dismiss();
        if changes::from_layout().is_err() { sidebar::error(crate::language::tr("无法全屏打开改动","Unable to open full-window changes")); }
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
    let h=(height()*scale) as i32;
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(proc_menu),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_ARROW)?,
            lpszClassName:w!("DecklineLayouts"),..Default::default() };
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("Layouts"),WS_CHILD|WS_CLIPSIBLINGS,
            (rc.right-w-(8.*scale) as i32).max(0),super::super::chrome::height(parent)+(4.*scale) as i32,w,h,Some(parent),None,Some(wc.hInstance),None)?;
        let surface=match gfx.surface_at(hwnd,w as u32,h as u32,false) {
            Ok(s)=>s,
            Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) }
        };
        let row=active();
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
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.frame))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:None };
        let f=&self.fonts;
        p.round(1.,1.,width-2.,height()-2.,8.,PAL.popup);
        if width>=422. { p.line(20.,12.,135.,crate::language::tr("窗口布局","Layout"),&f.single_bold,PAL.text); }
        for (x,text) in [(width-283.,if motion::enabled() { crate::language::tr("动效已开","Motion on") } else { crate::language::tr("动效已关","Motion off") }),(width-181.,crate::language::tr("还原尺寸","Reset size"))] {
            p.round(x,12.,94.,30.,5.,PAL.hover);
            p.paragraph(rect(x,12.,94.,30.),text,&f.action,PAL.muted);
        }
        p.round(width-79.,12.,60.,30.,5.,PAL.hover);
        p.paragraph(rect(width-79.,12.,60.,30.),crate::language::tr("关闭","Close"),&f.action,PAL.text);
        for (index,(title,note)) in options().iter().enumerate() {
            let y=FIRST+index as f32*row_h();
            let active=index==self::active();
            let hot=self.motion.hovered().is_some_and(|area|area[1]==y);
            let bg=self.motion.menu_color(active,hot);
            p.round(13.,y,width-26.,button_h(),7.,bg);
            if index==self.row { p.round(13.,y+15.,3.,button_h()-30.,2.,PAL.accent); }
            let c=if active || hot { PAL.text } else { PAL.muted };
            // 小图照着实际样子画：一个窗口、窗口分两栏、两个窗口。
            let top=y+(button_h()-18.)/2.;
            let frame=|x:f32,w:f32|{ p.fill(x,top,w,18.,c); p.fill(x+1.5,top+1.5,w-3.,15.,bg); };
            match index {
                0=>{ frame(32.,28.); p.fill(40.,top+4.,12.,10.,c); }
                1=>{ frame(32.,28.); p.fill(39.,top+4.,8.,10.,c); p.fill(49.,top+4.,8.,10.,c); }
                2=>{ frame(32.,9.); frame(43.,17.); p.fill(47.,top+4.,9.,10.,c); }
                _=>{ for x in [32.,47.] { frame(x,13.); p.fill(x+3.5,top+4.,6.,10.,c); } }
            }
            let line=(f.metrics.action*1.55).ceil();
            let y=y+(button_h()-line*2.)/2.;
            p.line(74.,y,width-150.,title,&f.single_bold,c);
            p.line(74.,y+line,width-92.,note,&f.single,PAL.muted);
            if active { p.line(width-74.,y,56.,crate::language::tr("当前","Active"),&f.single,PAL.link); }
        }
        let y=zen_y();
        for (row,y) in [(ROWS,y),(ROWS+1,side_y())] { if self.row==row { p.round(13.,y,width-26.,zen_h(),5.,self.motion.menu_color(true,self.motion.hovered().is_some_and(|a|a[1]==y))); } }
        let side=if columns::main_right() { crate::language::tr("团队分栏时主对话在右边 · 点击换到左边","Team lead sits on the right · Click for left") } else { crate::language::tr("团队分栏时主对话在左边 · 点击换到右边","Team lead sits on the left · Click for right") };
        p.line(32.,side_y()+(zen_h()-23.)/2.,width-64.,side,&f.single,PAL.muted);
        p.fill(19.,y,width-38.,1.,PAL.line);
        p.line(32.,y+(zen_h()-23.)/2.,width-64.,if changes::zen() { crate::language::tr("退出全屏改动","Exit full-window changes") } else { crate::language::tr("全屏看改动","Full-window changes") },&f.single_bold,PAL.text);
        if mode()==Mode::Overview {
            let locked=dock::locked();
            p.round(16.,lock_y(),LOCK,34.,6.,if locked { PAL.surface } else { PAL.hover });
            p.paragraph(rect(16.,lock_y(),LOCK,34.),if locked { crate::language::tr("已锁定 · 解锁","Unlock") } else { crate::language::tr("锁定两窗","Lock pair") },&f.action,PAL.muted);
            p.round(COLUMNS[0],lock_y(),COLUMNS[1],34.,6.,PAL.hover);
            p.paragraph(rect(COLUMNS[0],lock_y(),COLUMNS[1],34.),if single() { crate::language::tr("主屏改两栏会话","Two columns here") } else { crate::language::tr("主屏改一栏会话","One column here") },&f.action,PAL.muted);
        }
        if let Some([x,y,w,h])=self.motion.hovered() && (y<FIRST || y==lock_y()) {
            p.veil(x,y,w,h,5.,PAL.text,0.13*self.motion.hover_ease());
        }
        p.veil(1.,1.,width-2.,height()-2.,8.,PAL.popup,self.motion.page_offset()*0.8);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }
}

extern "system" fn proc_menu(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,menu_event) }

fn menu_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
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
                        else if (0. ..row_h()*ROWS as f32).contains(&row) && row%row_h()<button_h() {
                            m.row=(row/row_h()) as usize;
                            Some([13.,FIRST+m.row as f32*row_h(),w-26.,button_h()])
                        } else if (zen_y()..zen_y()+2.*zen_h()).contains(&y) {
                            m.row=ROWS+usize::from(y>=side_y());
                            Some([13.,if y>=side_y() { side_y() } else { zen_y() },w-26.,zen_h()])
                        } else {
                            [[w-283.,12.,94.,30.],[w-181.,12.,94.,30.],[w-79.,12.,60.,30.],[16.,lock_y(),LOCK,34.],[COLUMNS[0],lock_y(),COLUMNS[1],34.]]
                                .into_iter().find(|&a|(a[1]!=lock_y() || mode()==Mode::Overview) && tabs::inside(a,x,y))
                        };
                    if m.motion.hover(hwnd,area) { let _=InvalidateRect(Some(hwnd),None,false); }
                });
            }
            WM_KEYDOWN if wp.0==27=>dismiss(),
            WM_KEYDOWN if matches!(wp.0,38|40)=>{
                let count=ROWS+2;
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
                else if mode()==Mode::Overview && (lock_y()..lock_y()+34.).contains(&y) && (16. ..16.+LOCK).contains(&x) {
                    dismiss();
                    dock::toggle();
                }
                else if mode()==Mode::Overview && tabs::inside([COLUMNS[0],lock_y(),COLUMNS[1],34.],x,y) { dismiss(); set_single(!single()); }
                else if x>=13. && x<w-13. && (zen_y()..zen_y()+2.*zen_h()).contains(&y) { choose(ROWS+usize::from(y>=side_y())); }
                else if x>=13. && x<w-13. && (FIRST..zen_y()).contains(&y) && (y-FIRST)%row_h()<button_h() { choose(((y-FIRST)/row_h()) as usize); }
            }
            WM_KILLFOCUS=>{ let _=PostMessageW(Some(hwnd),WM_CLOSE,WPARAM(0),LPARAM(0)); }
            WM_CLOSE=>dismiss(),
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
        LRESULT(0)
    }
}

#[test]
fn layout_rows_grow_with_the_font_size_and_stay_inside_the_picker() {
    let standard=(button_h(),row_h(),height());
    assert_eq!((standard.0,standard.1),(61.,65.));
    SIZE.set(crate::style::Metrics::for_size(true));
    let large=(button_h(),row_h(),height());
    assert!(large.0>standard.0 && large.1>standard.1 && large.2>standard.2);
    // 偏大字号下标题行高 (17×1.55 取整) 在按钮内上下留白；禅模式行与锁定按钮都在浮窗内。
    let line=(SIZE.get().action*1.55).ceil();
    assert!(button_h()-line>=30. && zen_h()>=line+16.);
    assert!(side_y()+zen_h()<=height() && lock_y()+34.<=height()+46.);
    SIZE.set(crate::style::METRICS);
}
