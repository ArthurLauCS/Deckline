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

/// 第一项是默认布局。
pub(in crate::window::workspace) fn options()->[&'static str;ROWS] {
    use crate::language::tr;
    [tr("一栏会话","One column"),tr("两栏会话并排","Two columns"),tr("项目放到第二块屏幕","Projects on second screen"),tr("会话分到两个窗口","Chats in two windows")]
}

/// 现在用的是哪一项。
pub(in crate::window::workspace) fn active()->usize {
    match mode() { Mode::Joined=>!single() as usize,Mode::Overview=>2,Mode::Chats=>3 }
}

pub(super) fn name()->&'static str { options()[active()] }

/// 28×18 的小图照着实际样子画：一个窗口、窗口分两栏、两个窗口。`back` 是底色。
pub(in crate::window::workspace) fn sketch(p:&Paint,index:usize,x:f32,y:f32,ink:u32,back:u32) {
    let frame=|dx:f32,w:f32|{ p.fill(x+dx,y,w,18.,ink); p.fill(x+dx+1.5,y+1.5,w-3.,15.,back); };
    let chat=|dx:f32,w:f32|p.fill(x+dx,y+4.,w,10.,ink);
    match index {
        0=>{ frame(0.,28.); chat(8.,12.); }
        1=>{ frame(0.,28.); chat(5.,8.); chat(15.,8.); }
        2=>{ frame(0.,9.); frame(11.,17.); chat(15.,9.); }
        _=>for dx in [0.,15.] { frame(dx,13.); chat(dx+3.5,6.); }
    }
}

const FIRST:f32=50.;
/// 选项按钮高与行距随字号增长：标准 36 / 40，偏大 40 / 44。
fn button_h()->f32 { 36.+(SIZE.get().body-15.).max(0.)*2. }
fn row_h()->f32 { button_h()+4. }
/// 「全屏看改动」一行的顶边，和选项一样高。
fn zen_y()->f32 { FIRST+ROWS as f32*row_h()+8. }
/// 副屏总览时「锁定两窗」按钮的顶边。
fn lock_y()->f32 { zen_y()+button_h()+8. }
/// 浮窗总高：选项、全屏改动行，总览时再加锁定按钮。
fn height()->f32 { zen_y()+button_h()+10.+if mode()==Mode::Overview { 44. } else { 0. } }
/// 副屏总览时最下面两个按钮的左边界和宽度，偏大字号下也放得下。
const LOCK:[f32;2]=[13.,160.];
const COLUMNS:[f32;2]=[181.,166.];
/// 标题栏右边的「还原尺寸」和关闭。
fn tools(width:f32)->[[f32;4];2] { [[width-141.,10.,94.,30.],[width-43.,10.,30.,30.]] }

/// 换成第几种布局。前两种都是一个窗口，差在一栏还是两栏。
pub(in crate::window::workspace) fn choose(row:usize) {
    if row<2 { set_single(row==0); }
    apply([Mode::Joined,Mode::Joined,Mode::Overview,Mode::Chats][row]);
}

fn pick(row:usize) {
    dismiss();
    if row<ROWS { choose(row); }
    else if changes::from_layout().is_err() { sidebar::error(crate::language::tr("无法全屏打开改动","Unable to open full-window changes")); }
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
    let w=((360.*scale) as i32).min(rc.right);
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
        let [reset,close]=tools(width);
        p.line(20.,13.,reset[0]-24.,crate::language::tr("窗口布局","Layout"),&f.single_bold,PAL.text);
        p.round(reset[0],reset[1],reset[2],reset[3],5.,PAL.hover);
        p.paragraph(rect(reset[0],reset[1],reset[2],reset[3]),crate::language::tr("还原尺寸","Reset size"),&f.action,PAL.muted);
        p.paragraph(rect(close[0],close[1],close[2],close[3]),"\u{e711}",&f.icons,PAL.muted);
        let line=|y:f32,row:usize,text:&str,on:bool|{
            let hot=self.motion.hovered().is_some_and(|area|area[1]==y);
            let bg=self.motion.menu_color(on,hot);
            p.round(13.,y,width-26.,button_h(),5.,bg);
            if row==self.row { p.round(13.,y+9.,3.,button_h()-18.,1.5,PAL.accent); }
            let c=if on || hot { PAL.text } else { PAL.muted };
            p.line(70.,y+(button_h()-23.)/2.,width-110.,text,if on { &f.single_bold } else { &f.single_body },c);
            (c,bg)
        };
        for (index,title) in options().iter().enumerate() {
            let y=FIRST+index as f32*row_h();
            let on=index==active();
            let (c,bg)=line(y,index,title,on);
            sketch(&p,index,28.,y+(button_h()-18.)/2.,c,bg);
            if on { p.line(width-38.,y+(button_h()-23.)/2.,20.,"✓",&f.single_bold,PAL.accent); }
        }
        p.fill(19.,zen_y()-6.,width-38.,1.,PAL.line);
        line(zen_y(),ROWS,if changes::zen() { crate::language::tr("退出全屏改动","Exit full-window changes") } else { crate::language::tr("全屏看改动","Full-window changes") },false);
        if mode()==Mode::Overview {
            for ([x,w],text) in [(LOCK,if dock::locked() { crate::language::tr("解锁两窗","Unlock pair") } else { crate::language::tr("锁定两窗","Lock pair") }),
                (COLUMNS,if single() { crate::language::tr("主屏改两栏会话","Two columns here") } else { crate::language::tr("主屏改一栏会话","One column here") })] {
                p.round(x,lock_y(),w,34.,5.,PAL.hover);
                p.paragraph(rect(x,lock_y(),w,34.),text,&f.action,PAL.muted);
            }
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
                        } else if (zen_y()..zen_y()+button_h()).contains(&y) {
                            m.row=ROWS;
                            Some([13.,zen_y(),w-26.,button_h()])
                        } else {
                            let [reset,close]=tools(w);
                            [reset,close,[LOCK[0],lock_y(),LOCK[1],34.],[COLUMNS[0],lock_y(),COLUMNS[1],34.]]
                                .into_iter().find(|&a|(a[1]!=lock_y() || mode()==Mode::Overview) && tabs::inside(a,x,y))
                        };
                    if m.motion.hover(hwnd,area) { let _=InvalidateRect(Some(hwnd),None,false); }
                });
            }
            WM_KEYDOWN if wp.0==27=>dismiss(),
            WM_KEYDOWN if matches!(wp.0,38|40)=>{
                let count=ROWS+1;
                MENU.with_borrow_mut(|m|if let Some(m)=m { m.motion.hover(hwnd,None); m.row=(m.row+if wp.0==38 { count-1 } else { 1 })%count; });
                let _=InvalidateRect(Some(hwnd),None,false);
            }
            WM_KEYDOWN if wp.0==13=>{
                let choice=MENU.with_borrow(|m|m.as_ref().map(|m|m.row));
                if let Some(row)=choice { pick(row); }
            }
            WM_LBUTTONDOWN=>{
                let y=(lp.0>>16) as i16 as f32;
                let x=lp.0 as i16 as f32;
                let scale=GetDpiForWindow(hwnd) as f32/96.;
                let w=bounds(hwnd).unwrap_or_default().right as f32/scale;
                let (x,y)=(x/scale,y/scale);
                let [reset,close]=tools(w);
                if tabs::inside(close,x,y) { dismiss(); }
                else if tabs::inside(reset,x,y) { dismiss(); splitter::reset(); dock::reset(); }
                else if mode()==Mode::Overview && tabs::inside([LOCK[0],lock_y(),LOCK[1],34.],x,y) { dismiss(); dock::toggle(); }
                else if mode()==Mode::Overview && tabs::inside([COLUMNS[0],lock_y(),COLUMNS[1],34.],x,y) { dismiss(); set_single(!single()); }
                else if tabs::inside([13.,zen_y(),w-26.,button_h()],x,y) { pick(ROWS); }
                else if x>=13. && x<w-13. && (FIRST..FIRST+ROWS as f32*row_h()).contains(&y) && (y-FIRST)%row_h()<button_h() { pick(((y-FIRST)/row_h()) as usize); }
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
    assert_eq!((standard.0,standard.1),(36.,40.));
    SIZE.set(crate::style::Metrics::for_size(true));
    let large=(button_h(),row_h(),height());
    assert!(large.0>standard.0 && large.1>standard.1 && large.2>standard.2);
    // 偏大字号下文字行 (17×1.55 取整) 上下仍有留白；全屏改动行和锁定按钮都在浮窗内。
    let line=(SIZE.get().action*1.55).ceil();
    assert!(button_h()-line>=8.);
    assert!(zen_y()+button_h()<=height() && lock_y()+34.<=height()+44.);
    let [reset,close]=tools(360.);
    assert!(reset[0]+reset[2]<=close[0] && LOCK[0]+LOCK[1]<=COLUMNS[0] && COLUMNS[0]+COLUMNS[1]<=360.-13.);
    SIZE.set(crate::style::METRICS);
}
