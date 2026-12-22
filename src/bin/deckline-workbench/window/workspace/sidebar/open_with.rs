//! 独立的原生设置窗。仅在保存成功后替换当前规则，文件选择期间不持有窗口借用。
use super::*;
use crate::language::tr;
use windows::core::HSTRING;

const WIDTH:f32=580.;
const HEIGHT:f32=320.;
const ROWS:usize=6;
const TOP:f32=54.;
const STEP:f32=36.;

pub(super) enum Rule { Set(Program), Browse, Reset }

struct Dialog {
    hwnd:HWND,
    surface:Surface,
    gfx:Rc<Gfx>,
    first:usize,
    hint:&'static str,
}

thread_local! { static DIALOG:RefCell<Option<Dialog>>=const { RefCell::new(None) }; }

fn dialog<T>(f:impl FnOnce(&mut Dialog)->T)->Option<T> {
    DIALOG.with(|d|d.try_borrow_mut().ok()?.as_mut().map(f))
}

fn title()->HSTRING { HSTRING::from(tr("默认打开方式","Default apps")) }

pub(super) fn close() {
    if let Some(d)=DIALOG.take() { unsafe { let _=DestroyWindow(d.hwnd); } }
}

pub(super) fn restyle() {
    if let Some(hwnd)=dialog(|d|d.hwnd) { unsafe {
        screens::colors(hwnd);
        let _=SetWindowTextW(hwnd,&title());
        let _=InvalidateRect(Some(hwnd),None,false);
    } }
}

pub(super) fn show()->Result<()> {
    unsafe {
        if let Some(hwnd)=dialog(|d|d.hwnd) { let _=SetForegroundWindow(hwnd); return Ok(()) }
        let Some((owner,gfx))=access(|b|(GetAncestor(b.hwnd,GA_ROOT),b.gfx.clone())) else { return Ok(()) };
        let wc=WNDCLASSW { lpfnWndProc:Some(proc),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_ARROW)?,
            lpszClassName:w!("DecklineOpenWith"),..Default::default() };
        RegisterClassW(&wc);
        let dpi=GetDpiForWindow(owner);
        let scale=dpi as f32/96.;
        let mut bounds=RECT::default();
        GetWindowRect(owner,&mut bounds)?;
        let style=WS_POPUP|WS_CAPTION|WS_SYSMENU|WS_CLIPCHILDREN;
        let (w,h)=((WIDTH*scale).round() as i32,(HEIGHT*scale).round() as i32);
        let mut r=RECT { right:w,bottom:h,..Default::default() };
        AdjustWindowRectExForDpi(&mut r,style,false,WS_EX_NOREDIRECTIONBITMAP,dpi)?;
        let (width,height)=(r.right-r.left,r.bottom-r.top);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,&title(),style,
            (bounds.left+bounds.right-width)/2,(bounds.top+bounds.bottom-height)/2,width,height,Some(owner),None,Some(wc.hInstance),None)?;
        let build=||->Result<Dialog> {
            Ok(Dialog { hwnd,surface:gfx.surface_at(hwnd,w as u32,h as u32,false)?,gfx,first:0,hint:"" })
        };
        let d=match build() { Ok(d)=>d,Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) } };
        DIALOG.replace(Some(d));
        screens::colors(hwnd);
        let _=ShowWindow(hwnd,SW_SHOW);
        let _=SetFocus(Some(hwnd));
        Ok(())
    }
}

fn browse(hwnd:HWND)->Option<String> {
    let mut file=vec![0u16;32768];
    let caption=HSTRING::from(tr("选择应用程序","Select application"));
    let filter=HSTRING::from(tr("应用程序 (*.exe)\0*.exe\0","Applications (*.exe)\0*.exe\0"));
    let mut picker=OPENFILENAMEW {
        lStructSize:size_of::<OPENFILENAMEW>() as u32,hwndOwner:hwnd,lpstrTitle:windows::core::PCWSTR(caption.as_ptr()),
        lpstrFilter:windows::core::PCWSTR(filter.as_ptr()),lpstrFile:PWSTR(file.as_mut_ptr()),nMaxFile:file.len() as u32,
        Flags:OFN_FILEMUSTEXIST|OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_EXPLORER,..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut picker) }.as_bool() { return None }
    String::from_utf16(&file[..file.iter().position(|&c|c==0)?]).ok()
}

fn save(key:String,program:Option<Program>)->&'static str {
    if let Some(app)=&program {
        if links::restricted(&key) && !matches!(app,Program::Editor(_)) {
            return tr("此类型仅限编辑器打开","This type can only open in an editor")
        }
        if let Program::Exe(path)=app && (!links::executable(path) || !path.is_file()) {
            return tr("请选择本机已有的 .exe 文件","Choose an existing local .exe file")
        }
    }
    access(|b|{
        let s=&mut b.shelf;
        let old=s.extensions.remove(&key);
        let reset=program.is_none();
        if let Some(app)=program { s.extensions.insert(key.clone(),app); }
        if s.save().is_err() {
            s.extensions.remove(&key);
            if let Some(app)=old { s.extensions.insert(key,app); }
            return tr("保存失败，请检查设置文件","Cannot save. Check the settings file")
        }
        if reset { tr("已恢复跟随系统","Following the system default") } else { tr("已保存默认打开方式","Default app saved") }
    }).unwrap_or_else(||tr("设置暂不可用","Settings unavailable"))
}

pub(super) fn apply(owner:HWND,key:String,rule:Rule) {
    let program=match rule {
        Rule::Set(app)=>Some(app),
        Rule::Browse=>{
            let Some(path)=browse(owner) else { return };
            Some(Program::Exe(path.into()))
        }
        Rule::Reset=>None,
    };
    let hint=save(key,program);
    if let Some(hwnd)=dialog(|d|{ d.hint=hint; d.scroll(0); d.hwnd }) {
        unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
        if owner==hwnd { return }
    }
    error(hint);
}

impl Dialog {
    fn draw(&mut self,b:&Sidebar)->Result<()> {
        let dpi=unsafe { GetDpiForWindow(self.hwnd) };
        self.gfx.bind(&self.surface.swap,dpi as f32)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.panel))); }
        let f=&b.fonts;
        let p=Paint { gfx:&self.gfx,fonts:f,press:None };
        let rules=&b.shelf.extensions;
        p.label(18.,14.,544.,tr("点击应用即可更换，其他文件类型跟随系统","Click an app to change it. Other types follow Windows."),&f.single,PAL.muted);
        if rules.is_empty() {
            p.paragraph(rect(20.,93.,540.,86.),tr("还没有自定义应用。右键点击文件即可设置。","No overrides yet. Right-click a file to set a default app."),&f.action,PAL.text);
        }
        for (i,(ext,app)) in rules.iter().skip(self.first).take(ROWS).enumerate() {
            let y=TOP+i as f32*STEP;
            p.round(14.,y,552.,STEP-3.,5.,PAL.surface);
            p.paragraph(rect(22.,y,102.,STEP-3.),ext,&f.single,PAL.text);
            p.paragraph(rect(124.,y,250.,STEP-3.),&app.name(),&f.single,PAL.link);
            p.chevron(389.,y+16.,0.,PAL.muted);
            p.paragraph(rect(408.,y,152.,STEP-3.),tr("恢复跟随系统","Follow system"),&f.action,PAL.text);
        }
        view::scrollbar(&p,WIDTH,TOP,STEP,self.first,ROWS,rules.len());
        p.fill(16.,275.,548.,1.,PAL.line);
        p.label(16.,286.,452.,self.hint,&f.single,PAL.link);
        if rules.len()>ROWS {
            for (i,label) in ["‹","›"].into_iter().enumerate() {
                p.paragraph(rect(474.+i as f32*46.,280.,46.,34.),label,&f.action,PAL.text);
            }
        }
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }

    fn scroll(&mut self,delta:isize) {
        let len=access(|b|b.shelf.extensions.len()).unwrap_or_default();
        self.first=self.first.saturating_add_signed(delta).min(len.saturating_sub(ROWS));
    }
}

pub(in crate::window::workspace) fn input(msg:&MSG)->bool {
    if msg.message!=WM_KEYDOWN || msg.wParam.0!=27 || dialog(|d|d.hwnd)!=Some(msg.hwnd) { return false }
    unsafe { let _=DestroyWindow(msg.hwnd); }
    true
}

#[test]
fn native_rules_window_switches_resets_and_redraws_each_theme() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let scratch=crate::config::TempDir(crate::config::temp_path());
    let file=scratch.0.join("projects.txt");
    access(|b|b.shelf=Shelf::load_from(Some(file.clone())));
    run_action(Action::DefaultEditor(Editor::Windsurf));
    assert_eq!(Shelf::load_from(Some(file.clone())).editor,Editor::Windsurf);
    show().unwrap();
    let hwnd=dialog(|d|d.hwnd).unwrap();
    let click=|x:i32,y:i32|unsafe {
        let scale=GetDpiForWindow(hwnd) as f32/96.;
        let pos=LPARAM(((y as f32*scale) as isize)<<16|(x as f32*scale) as isize);
        SendMessageW(hwnd,WM_LBUTTONDOWN,None,Some(pos));
    };
    let exe=Program::Exe(std::env::current_exe().unwrap());
    save(".cmd".into(),Some(exe.clone()));
    assert!(Shelf::load_from(Some(file.clone())).extensions.is_empty());
    apply(hwnd,".md".into(),Rule::Set(exe.clone()));
    assert_eq!(file_preferences(Path::new("index.Md")),(Editor::Windsurf,Some(exe)));
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        appearance(theme,theme==Theme::Ink,false).unwrap();
        dialog(|d|access(|b|d.draw(b).unwrap()).unwrap()).unwrap();
    }
    click(155,70);
    let menu=unsafe { GetFocus() };
    assert_ne!(menu,hwnd);
    unsafe { SendMessageW(menu,WM_KEYDOWN,Some(WPARAM(13)),None); }
    let saved=Shelf::load_from(Some(file.clone()));
    assert!(matches!(saved.extensions[".md"],Program::Editor(_)));
    click(470,70);
    assert!(Shelf::load_from(Some(file)).extensions.is_empty());
    assert_eq!(file_preferences(Path::new("a.md")).1,None);
    unsafe { DestroyWindow(hwnd).unwrap(); }
    appearance(Theme::Warm,false,false).unwrap();
}

extern "system" fn proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,dialog_event) }

fn dialog_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                dialog(|d|{ access(|b|d.draw(b)); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_DESTROY=>{ DIALOG.take(); }
            WM_ERASEBKGND=>return LRESULT(1),
            WM_MOUSEWHEEL=>{ dialog(|d|d.scroll(-((wp.0>>16) as i16 as isize).signum())); }
            WM_DPICHANGED=>{
                let r=&*(lp.0 as *const RECT);
                let _=SetWindowPos(hwnd,None,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOACTIVATE|SWP_NOZORDER);
                let mut area=RECT::default();
                if GetClientRect(hwnd,&mut area).is_ok() { dialog(|d|{ let _=d.gfx.resize(&d.surface.swap,area.right as u32,area.bottom as u32); }); }
            }
            WM_COMMAND=>{}
            WM_LBUTTONDOWN=>{
                let scale=GetDpiForWindow(hwnd) as f32/96.;
                let (x,y)=(lp.0 as i16 as f32/scale,(lp.0>>16) as i16 as f32/scale);
                if (TOP..TOP+STEP*ROWS as f32).contains(&y) && (14. ..566.).contains(&x) {
                    let i=dialog(|d|d.first).unwrap_or_default()+((y-TOP)/STEP) as usize;
                    if let Some(ext)=access(|b|b.shelf.extensions.keys().nth(i).cloned()).flatten() {
                        if x>=408. { apply(hwnd,ext,Rule::Reset); }
                        else { let _=menu::rule_menu(hwnd,&ext,x,y); }
                    }
                } else if (280. ..314.).contains(&y) && (474. ..566.).contains(&x) {
                    dialog(|d|d.scroll(if x<520. { -(ROWS as isize) } else { ROWS as isize }));
                }
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
        if !matches!(msg,WM_PAINT|WM_DESTROY) { let _=InvalidateRect(Some(hwnd),None,false); }
    }
    LRESULT(0)
}
