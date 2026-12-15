//! 技能选择只填入发起时的草稿，文件选择和正文预览沿用附件流程。
use super::*;
mod catalog;
pub(super) use catalog::Marks;
use catalog::{List,Tab,Entry};
use std::sync::Arc;

const READY:u32=WM_APP+1;
const TOP:f32=90.;
const ROW:f32=52.;
const FOOTER:f32=38.;
const TABS:[(Tab,&str);4]=[(Tab::All,"全部"),(Tab::Starred,"收藏"),(Tab::Recent,"最近"),(Tab::Project,"项目")];

struct Picker {
    hwnd:HWND,
    parent:HWND,
    key:u64,
    token:Option<String>,
    dir:PathBuf,
    _lifetime:Arc<()>,
    query:edit::Edit,
    gfx:Rc<Gfx>,
    fonts:Rc<Fonts>,
    surface:Surface,
    scale:f32,
    width:f32,
    rows:usize,
    loading:Option<Receiver<Vec<Entry>>>,
    list:List,
    motion:motion::Motion,
}

thread_local! { static MENU:RefCell<Option<Picker>>=const { RefCell::new(None) }; }

pub(super) fn restyle(fonts:&Rc<Fonts>) {
    MENU.with_borrow_mut(|slot|if let Some(m)=slot {
        m.fonts=fonts.clone();
        unsafe { let _=RedrawWindow(Some(m.hwnd),None,None,RDW_INVALIDATE|RDW_ALLCHILDREN); }
    });
}

pub(in crate::window) fn used(path:&Path,manual_dir:Option<&Path>) {
    sidebar::update_skills(|m|{
        if let Some(dir)=manual_dir { m.manual.insert((key(dir),path.display().to_string())); }
        m.used(key(path));
    });
}

pub(super) fn dismiss() {
    if let Some(m)=MENU.with_borrow_mut(Option::take) {
        unsafe {
            let restore=GetFocus()==m.query.hwnd;
            let _=DestroyWindow(m.hwnd);
            if restore && IsWindowVisible(m.parent).as_bool() {
                with_app(m.parent,|a|if a.chat.key==m.key { a.draft.focus(false); });
            }
        }
    }
}

pub(super) fn input(msg:&MSG)->bool {
    if !matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_NCLBUTTONDOWN|WM_MOUSEWHEEL|WM_KEYDOWN|WM_SYSKEYDOWN) { return false }
    let Some((menu,edit))=MENU.with_borrow(|s|s.as_ref().map(|m|(m.hwnd,m.query.hwnd))) else { return false };
    unsafe {
        if msg.message==WM_MOUSEWHEEL {
            let hit=WindowFromPoint(msg.pt);
            if hit!=menu && hit!=edit { return false }
            SendMessageW(menu,WM_MOUSEWHEEL,Some(msg.wParam),None);
            return true
        }
        if msg.hwnd!=menu && msg.hwnd!=edit || matches!(msg.message,WM_NCLBUTTONDOWN|WM_SYSKEYDOWN) {
            dismiss();
            return false
        }
        if msg.message!=WM_KEYDOWN { return false }
        let ctrl=GetKeyState(VK_CONTROL.0 as i32)<0;
        match msg.wParam.0 {
            13 if msg.lParam.0&(1<<30)!=0 || ctrl=>return true,
            13|27|38|40|33|34=>{ SendMessageW(menu,WM_KEYDOWN,Some(msg.wParam),None); }
            0x41 if ctrl=>{ SendMessageW(edit,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); }
            9=>dismiss(),
            _=>return false,
        }
    }
    true
}

pub(in crate::window) fn open(parent:HWND,key:u64,filter:&str)->Result<()> {
    dismiss();
    let Some((gfx,fonts,dir,scale,size,bottom))=with_app(parent,|a|{
        let h=a.size.1 as f32/a.scale;
        (a.chat.key==key && a.chat.active && !a.chat.menu && !a.chat.tasks.answering() && foreground(parent))
            .then(||(a.gfx.clone(),a.fonts.clone(),a.directory.clone(),a.scale,a.size,h-a.composer(h)-FOOT-a.file_bar()-6.))
    }).flatten() else { return Ok(()) };
    let width=(size.0 as f32/scale-32.).min(536.);
    let rows=(((bottom-HEADER-TOP-FOOTER)/ROW).floor() as usize).clamp(1,8);
    let height=TOP+rows as f32*ROW+FOOTER;
    let px=|n:f32|(scale*n).round() as i32;
    let (w,h)=(px(width),px(height));
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(picker_proc),hInstance:GetModuleHandleW(None)?.into(),
            hCursor:LoadCursorW(None,IDC_ARROW)?,lpszClassName:w!("DecklineSkills"),..Default::default() };
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("选择技能"),WS_CHILD|WS_CLIPSIBLINGS|WS_CLIPCHILDREN,
            size.0 as i32-w-px(16.),px((bottom-height).max(4.)),w,h,Some(parent),None,Some(wc.hInstance),None)?;
        let init=||->Result<_>{
            let surface=gfx.surface_at(hwnd,w as u32,h as u32,false)?;
            let mut query=edit::Edit::new(hwnd,false)?;
            query.place(GetDpiForWindow(parent),64.,18.,width-172.,21.)?;
            if !filter.is_empty() { query.replace(filter); }
            Ok((surface,query))
        };
        let (surface,query)=match init() { Ok(v)=>v,Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) } };
        let edit=query.hwnd;
        let (tx,rx)=mpsc::channel();
        let lifetime=Arc::new(());
        let picker=Arc::downgrade(&lifetime);
        let list=List { marks:sidebar::skill_marks(),..Default::default() };
        round_window(hwnd,w,h,scale);
        let token=if filter.is_empty() { None } else { with_app(parent,|a|a.draft.text()) };
        MENU.with_borrow_mut(|slot|*slot=Some(Picker {hwnd,parent,key,token,query,gfx,fonts,surface,scale,width,rows,
            dir:dir.clone(),_lifetime:lifetime,loading:Some(rx),list,motion:Default::default()}));
        if let Err(e)=SetWindowPos(hwnd,Some(HWND_TOP),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_SHOWWINDOW|SWP_NOACTIVATE) {
            dismiss();
            return Err(e)
        }
        let _=SetFocus(Some(edit));
        MENU.with_borrow_mut(|s|if let Some(m)=s { m.motion.change_page(hwnd); });
        let handle=hwnd.0 as usize;
        std::thread::spawn(move ||{
            let home=std::env::var_os("USERPROFILE").map(PathBuf::from);
            if tx.send(catalog::scan(&dir,home.as_deref(),||picker.strong_count()==0)).is_ok() {
                let _=PostMessageW(Some(HWND(handle as _)),READY,WPARAM(key as usize),LPARAM(0));
            }
        });
    }
    Ok(())
}

enum Action { Choose(PathBuf), File, Close }

impl Picker {
    fn draw(&self)->Result<()> {
        let w=self.width;
        let bottom=TOP+ROW*self.rows as f32;
        self.gfx.bind(&self.surface.swap,self.scale*96.)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.edge))); }
        let f=&self.fonts;
        let p=Paint { gfx:&self.gfx,fonts:f,press:None };
        p.round(1.,1.,w-2.,bottom+FOOTER-2.,7.,PAL.popup);
        p.field(12.,12.,w-110.,32.,true);
        p.label(22.,18.,39.,"搜索",&f.small,PAL.muted);
        p.label(w-84.,18.,78.,"从文件选",&f.bold,PAL.link);
        let list=&self.list;
        for (i,(tab,label)) in TABS.iter().enumerate() {
            let x=12.+i as f32*60.;
            let active=list.tab==*tab;
            if active { p.round(x,52.,54.,28.,5.,PAL.hover); }
            p.paragraph(rect(x,52.,54.,28.),label,&f.action,if active { PAL.link } else { PAL.muted });
        }
        let count=list.found.len();
        if self.loading.is_none() && w>338. { p.label(w-78.,57.,70.,&format!("{count} 项"),&f.small,PAL.muted); }
        p.fill(12.,TOP-4.,w-24.,1.,PAL.line);
        if count==0 {
            let message=if self.loading.is_some() { "正在查找技能…" }
                else if !self.query.text().is_empty() && list.tab!=Tab::All { "当前分类无匹配项" }
                else if !self.query.text().is_empty() { "没有匹配的技能" }
                else { match list.tab {
                    Tab::Recent=>"暂无最近使用",
                    Tab::Starred=>"暂无收藏",
                    Tab::Project=>"当前项目没有技能",
                    Tab::All=>"没有找到技能",
                }};
            p.label(20.,TOP+14.,w-40.,message,&f.small,PAL.muted);
        }
        for (slot,&i) in list.found.iter().skip(list.top).take(self.rows).enumerate() {
            let e=&list.items[i];
            let y=TOP+slot as f32*ROW;
            let hot=list.hover==Some(slot+list.top);
            let selected=slot+list.top==list.selected;
            if hot || selected { p.round(8.,y,w-16.,ROW-2.,5.,self.motion.menu_color(selected,hot)); }
            if selected { p.round(8.,y+9.,3.,ROW-20.,1.5,PAL.link); }
            p.label(20.,y+4.,w-244.,&e.name,&f.project,PAL.text);
            p.label(w-218.,y+4.,147.,&e.source,&f.small,if hot { PAL.text } else if e.project { PAL.link } else { PAL.muted });
            p.paragraph(rect(20.,y+26.,w-98.,19.),if e.summary.is_empty() { "添加后可查看技能原文" } else { &e.summary },&f.small,if hot { PAL.text } else { PAL.muted });
            let star=list.marks.stars.contains(&e.id);
            p.label(w-64.,y+15.,54.,if star { "已收藏" } else { "收藏" },&f.small,if hot { PAL.text } else { PAL.link });
        }
        if count>self.rows {
            let track=bottom-TOP;
            p.fill(w-5.,TOP+track*list.top as f32/count as f32,3.,track*self.rows as f32/count as f32,PAL.track);
        }
        p.fill(12.,bottom+1.,w-24.,1.,PAL.line);
        if list.hover.is_some() { p.label(18.,bottom+10.,w-84.,"↑ ↓ 选择 · 回车加入草稿 · Esc 关闭",&f.small,PAL.muted); }
        p.label(w-55.,bottom+10.,40.,"关闭",&f.small,PAL.link);
        p.veil(1.,46.,w-2.,bottom+FOOTER-47.,5.,PAL.popup,self.motion.page_offset()*0.7);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }

    fn event(&mut self,msg:u32,wp:WPARAM,lp:LPARAM)->Option<Action> {
        let l=&mut self.list;
        l.hover=None;
        match msg {
            READY if wp.0 as u64==self.key=>{
                l.items=self.loading.as_ref()?.try_recv().ok()?;
                self.loading=None;
                l.marks.add_manual(&self.dir,&mut l.items);
                l.filter(&self.query.text());
            }
            WM_COMMAND if wp.0>>16==0x300=>l.filter(&self.query.text()),
            WM_KEYDOWN if wp.0==27=>return Some(Action::Close),
            WM_KEYDOWN if matches!(wp.0,13|38|40|33|34) && !(l.top..l.top+self.rows).contains(&l.selected)=>{
                l.selected=if matches!(wp.0,38|33) { l.top+self.rows-1 } else { l.top };
                l.navigate(0,self.rows);
            }
            WM_KEYDOWN if wp.0==13=>return Some(Action::Choose(l.items[*l.found.get(l.selected)?].path.clone())),
            WM_KEYDOWN=>{
                let page=self.rows as isize;
                l.navigate(match wp.0 { 38=>-1,40=>1,33=>-page,34=>page,_=>0 },self.rows);
            }
            WM_MOUSEWHEEL=>{
                l.top=l.wheel.scroll((wp.0>>16) as i16,l.top,l.found.len(),self.rows);
            }
            WM_LBUTTONDOWN|WM_MOUSEMOVE=>{
                let x=lp.0 as i16 as f32/self.scale;
                let y=(lp.0>>16) as i16 as f32/self.scale;
                let click=msg==WM_LBUTTONDOWN;
                if y<TOP {
                    if !click { return None }
                    if (10. ..46.).contains(&y) && x>=self.width-94. { return Some(Action::File) }
                    if (52. ..80.).contains(&y) && x>=12. && let Some((tab,_))=TABS.get(((x-12.)/60.) as usize) {
                        l.tab=*tab;
                        l.filter(&self.query.text());
                    }
                    return None
                }
                let slot=((y-TOP)/ROW) as usize;
                if slot>=self.rows { return (click && x>=self.width-66.).then_some(Action::Close) }
                let index=l.top+slot;
                let item=&l.items[*l.found.get(index)?];
                if !click { l.hover=Some(index); return None }
                l.selected=index;
                if x<self.width-74. { return Some(Action::Choose(item.path.clone())) }
                let id=item.id.clone();
                let star=!l.marks.stars.remove(&id);
                if star { l.marks.stars.insert(id.clone()); }
                sidebar::update_skills(|m|{ m.stars.clone_from(&l.marks.stars); m.prune(); });
                if l.tab==Tab::Starred {
                    l.found.remove(index);
                    l.top=l.top.min(l.found.len().saturating_sub(self.rows));
                    l.navigate(0,self.rows);
                }
            }
            _=>{}
        }
        None
    }
}

#[test]
fn skills_wheel_only_scrolls_the_list() {
    let (frame,[pane,_])=build().unwrap();
    let _window=super::tests::TestWindow(frame);
    pane.draw();
    let key=pane.inspect(|a|a.chat.key);
    open(pane.hwnd,key,"").unwrap();
    MENU.with_borrow_mut(|slot|{
        let m=slot.as_mut().unwrap();
        m.list.found=(0..30).collect();
        m.event(WM_MOUSEWHEEL,WPARAM((-120i32<<16) as usize),LPARAM(0));
        assert_eq!((m.list.top,m.list.selected),(3,0));
        assert!(m.event(WM_KEYDOWN,WPARAM(13),LPARAM(0)).is_none());
        assert_eq!(m.list.selected,3);
    });
    dismiss();
}

extern "system" fn picker_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_CTLCOLOREDIT=>return edit::background(HDC(wp.0 as _)),
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                MENU.with_borrow(|s|if let Some(m)=s { let _=m.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_DESTROY=>{ MENU.with_borrow_mut(|s|if s.as_ref().is_some_and(|m|m.hwnd==hwnd) { *s=None; }); }
            WM_COMMAND if wp.0>>16==0x200=>{ let _=PostMessageW(Some(hwnd),WM_CLOSE,WPARAM(0),LPARAM(0)); }
            WM_CLOSE|WM_CANCELMODE=>dismiss(),
            WM_TIMER if wp.0==motion::TICK=>{
                if MENU.with_borrow_mut(|s|s.as_mut().is_some_and(|m|m.motion.tick(hwnd))) { let _=InvalidateRect(Some(hwnd),None,false); }
            }
            READY|WM_COMMAND|WM_KEYDOWN|WM_LBUTTONDOWN|WM_MOUSEMOVE|WM_MOUSEWHEEL|0x02a3=>{
                let action=MENU.with_borrow_mut(|s|{
                    let m=s.as_mut()?;
                    let before=m.list.hover;
                    let action=m.event(msg,wp,lp);
                    if m.list.hover!=before {
                        m.motion.hover(hwnd,m.list.hover.map(|i|[8.,TOP+(i-m.list.top) as f32*ROW,m.width-16.,ROW-2.]));
                    }
                    if msg!=WM_MOUSEMOVE || m.list.hover!=before { let _=InvalidateRect(Some(hwnd),None,false); }
                    action.map(|a|(m.parent,m.key,m.token.take(),a))
                });
                if let Some((parent,key,token,action))=action {
                    dismiss();
                    match action {
                        Action::Close=>{}
                        Action::File=>{ let _=PostMessageW(Some(parent),ADD,WPARAM(1),LPARAM(key as isize)); }
                        Action::Choose(path)=>{
                            with_app(parent,|a|{
                                a.info=if a.chat.key!=key || !a.chat.active || !foreground(parent) { "会话已切换，未添加技能".into() }
                                    else if let Err(e)=a.attach_skill(parent,vec![path],false) { e }
                                    else {
                                        if token.is_some_and(|t|a.draft.text()==t) { a.draft.clear(); a.sync_draft_badge(); }
                                        String::new()
                                    };
                            });
                            let _=InvalidateRect(Some(parent),None,false);
                        }
                    }
                }
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
    }
    LRESULT(0)
}
