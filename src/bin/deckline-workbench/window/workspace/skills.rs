//! 技能选择只填入发起时的草稿，文件选择和正文预览沿用附件流程。
use super::*;
mod catalog;
pub(super) use catalog::Marks;
use catalog::{List,Tab,Entry};
use std::sync::Arc;

const READY:u32=WM_APP+1;
const TOP:f32=90.;
/// 行高按当前字号：名称一行加简介一行，偏大字号不裁掉简介。
fn row()->f32 { let m=SIZE.get(); ((m.project*1.55).ceil()+(m.small*1.55).ceil()+8.).max(52.) }

/// 分类标签按文字宽度排开，英文和偏大字号不挤成 54 宽。
/// 分类标签按字宽排开；窄浮窗放不下右侧计数时先收窄标签内边距。
fn tab_spans(w:f32)->[(f32,f32);4] {
    let size=SIZE.get().action;
    let en=["All","Starred","Recent","Project"];
    let lay=|pad:f32|{
        let mut x=12.;
        std::array::from_fn(|i|{
            let width=mono_width(crate::language::tr(TABS[i].1,en[i]),size).ceil().max(30.)+pad;
            let span=(x,width);
            x+=width+6.;
            span
        })
    };
    let wide:[(f32,f32);4]=lay(20.);
    if wide[3].0+wide[3].1+8.+COUNT_MIN<=w-8. { wide } else { lay(10.) }
}
/// 计数「↻ 12」至少要留的宽度。
const COUNT_MIN:f32=40.;

/// 右侧「↻ 计数」的位置：紧贴右缘，和最后一个分类标签之间至少留 8，放不下就不画也不响应。
fn count_area(w:f32,count:usize)->Option<[f32;4]> {
    let text=format!("↻ {count}");
    let width=(mono_width(&text,SIZE.get().small)+8.).ceil().max(COUNT_MIN);
    let [..,(l,tw)]=tab_spans(w);
    let x=w-8.-width;
    (x>=l+tw+8.).then_some([x,52.,width,28.])
}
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
    scroll:Option<f32>,
    motion:motion::Motion,
}

thread_local! { static CACHE:RefCell<Option<(PathBuf,bool,Vec<Entry>)>>=const {RefCell::new(None)}; }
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
            return matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN)
        }
        if msg.message!=WM_KEYDOWN || msg.hwnd==edit && commands::composing(edit) { return false }
        let ctrl=GetKeyState(VK_CONTROL.0 as i32)<0;
        match msg.wParam.0 {
            13 if msg.lParam.0&(1<<30)!=0 || ctrl=>return true,
            13|27|38|40|33|34|113=>{ SendMessageW(menu,WM_KEYDOWN,Some(msg.wParam),None); }
            0x41 if ctrl=>{ SendMessageW(edit,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); }
            9=>{ SendMessageW(menu,WM_KEYDOWN,Some(msg.wParam),None); }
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
    let rows=(((bottom-HEADER-TOP-FOOTER)/row()).floor() as usize).clamp(1,8);
    let height=TOP+rows as f32*row()+FOOTER;
    let px=|n:f32|(scale*n).round() as i32;
    let (w,h)=(px(width),px(height));
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(picker_proc),hInstance:GetModuleHandleW(None)?.into(),
            hCursor:LoadCursorW(None,IDC_ARROW)?,lpszClassName:w!("DecklineSkills"),..Default::default() };
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("Skills"),WS_CHILD|WS_CLIPSIBLINGS|WS_CLIPCHILDREN,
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
        let mut list=List { marks:sidebar::skill_marks(),..Default::default() };
        let cached=CACHE.with_borrow(|v|v.as_ref().filter(|(d,en,_)|d==&dir && *en==crate::language::is_en()).map(|(_,_,items)|items.clone()));
        if let Some(items)=cached {
            list.items=items;
            list.marks.add_manual(&dir,&mut list.items);
            list.filter(filter);
        }
        round_window(hwnd,w,h,scale);
        let token=if filter.is_empty() { None } else { with_app(parent,|a|a.draft.text()) };
        MENU.with_borrow_mut(|slot|*slot=Some(Picker {hwnd,parent,key,token,query,gfx,fonts,surface,scale,width,rows,
            dir:dir.clone(),_lifetime:lifetime,loading:Some(rx),list,scroll:None,motion:Default::default()}));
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

enum Action { Choose(PathBuf), File, Close, Refresh(String), Inspect(PathBuf,bool) }

impl Picker {
    fn draw(&self)->Result<()> {
        let w=self.width;
        let bottom=TOP+row()*self.rows as f32;
        self.gfx.bind(&self.surface.swap,self.scale*96.)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.frame))); }
        let f=&self.fonts;
        let p=Paint { gfx:&self.gfx,fonts:f,press:None };
        p.round(1.,1.,w-2.,bottom+FOOTER-2.,7.,PAL.popup);
        p.field(12.,12.,w-110.,32.,true);
        p.line(22.,16.,39.,crate::language::tr("搜索","Find"),&f.single,PAL.muted);
        p.line(w-90.,16.,82.,crate::language::tr("从文件选","Browse"),&f.single_bold,PAL.link);
        let list=&self.list;
        let spans=tab_spans(w);
        for (i,(tab,label)) in TABS.iter().enumerate() {
            let (x,width)=spans[i];
            let active=list.tab==*tab;
            if active { p.round(x,52.,width,28.,5.,PAL.hover); }
            let en=["All","Starred","Recent","Project"];
            p.paragraph(rect(x,52.,width,28.),crate::language::tr(label,en[i]),&f.action,if active { PAL.link } else { PAL.muted });
        }
        let count=list.found.len();
        if self.loading.is_none() && let Some([x,_,width,_])=count_area(w,count) { p.line(x+4.,55.,width-4.,&format!("↻ {count}"),&f.single,PAL.link); }
        p.fill(12.,TOP-4.,w-24.,1.,PAL.line);
        if count==0 {
            let message=if self.loading.is_some() { crate::language::tr("正在查找技能…","Finding skills…") }
                else if !self.query.text().is_empty() && list.tab!=Tab::All { crate::language::tr("当前分类无匹配项","No matches in this category") }
                else if !self.query.text().is_empty() { crate::language::tr("没有匹配的技能","No matching skills") }
                else { match list.tab {
                    Tab::Recent=>crate::language::tr("暂无最近使用","No recent skills"),
                    Tab::Starred=>crate::language::tr("暂无收藏","No starred skills"),
                    Tab::Project=>crate::language::tr("当前项目没有技能","No project skills"),
                    Tab::All=>crate::language::tr("没有找到技能","No skills found"),
                }};
            p.line(20.,TOP+12.,w-40.,message,&f.single,PAL.muted);
        }
        for (slot,&i) in list.found.iter().skip(list.top).take(self.rows).enumerate() {
            let e=&list.items[i];
            let y=TOP+slot as f32*row();
            let hot=list.hover==Some(slot+list.top);
            let selected=slot+list.top==list.selected;
            if hot || selected { p.round(8.,y,w-16.,row()-2.,5.,self.motion.menu_color(selected,hot)); }
            // 键盘选中条用主题强调色。
            if selected { p.round(8.,y+9.,3.,row()-20.,1.5,PAL.accent); }
            let name=(f.metrics.project*1.55).ceil();
            p.paragraph(rect(20.,y+3.,w-244.,name),&e.name,&f.project,PAL.text);
            p.line(w-218.,y+3.,147.,&e.source,&f.single,if hot { PAL.text } else if e.project { PAL.link } else { PAL.muted });
            p.line(20.,y+3.+name,w-98.,if e.summary.is_empty() { crate::language::tr("F2 预览原文","F2 to preview") } else { &e.summary },&f.single,if hot { PAL.text } else { PAL.muted });
            let star=list.marks.stars.contains(&e.id);
            p.line(w-70.,y+(row()-23.)/2.,62.,if star { crate::language::tr("已收藏","Starred") } else { crate::language::tr("收藏","Star") },&f.single,if hot { PAL.text } else { PAL.link });
        }
        if count>self.rows {
            let track=bottom-TOP;
            p.fill(w-5.,TOP+track*list.top as f32/count as f32,3.,track*self.rows as f32/count as f32,PAL.track);
        }
        p.fill(12.,bottom+1.,w-24.,1.,PAL.line);
        if let Some(item)=list.found.get(list.hover.unwrap_or(list.selected)).and_then(|&n|list.items.get(n)) {
            p.line(18.,bottom+8.,w-84.,&format!("{} · {}",crate::language::tr("F2 预览","F2 preview"),item.path.display()),&f.single,PAL.muted);
        }
        p.line(w-58.,bottom+8.,46.,crate::language::tr("关闭","Close"),&f.single,PAL.link);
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
                CACHE.set(Some((self.dir.clone(),crate::language::is_en(),l.items.clone())));
                l.marks.add_manual(&self.dir,&mut l.items);
                l.filter(&self.query.text());
            }
            WM_COMMAND if wp.0>>16==0x300=>l.filter(&self.query.text()),
            WM_KEYDOWN if wp.0==113=>return Some(Action::Inspect(l.items.get(*l.found.get(l.selected)?)?.path.clone(),false)),
            WM_RBUTTONUP=>{
                let y=(lp.0>>16) as i16 as f32/self.scale;
                if y<TOP || y>=TOP+self.rows as f32*row() { return None }
                let index=l.top+((y-TOP)/row()) as usize;
                return Some(Action::Inspect(l.items.get(*l.found.get(index)?)?.path.clone(),true))
            }
            WM_KEYDOWN if wp.0==27=>return Some(Action::Close),
            WM_KEYDOWN if wp.0==9=>{
                let i=TABS.iter().position(|(tab,_)|*tab==l.tab)?;
                l.tab=TABS[(i+if unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 } { 3 } else { 1 })%4].0;
                l.filter(&self.query.text());
            }
            WM_LBUTTONUP|WM_CAPTURECHANGED=>{
                self.scroll=None;
                unsafe { if GetCapture()==self.hwnd { let _=ReleaseCapture(); } }
            }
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
                if l.found.len()>self.rows && (self.scroll.is_some() || click && x>self.width-12. && y>=TOP) {
                    let step=self.rows as f32*row()/l.found.len() as f32;
                    let bar=step*self.rows as f32;
                    if click {
                        let dy=y-TOP-step*l.top as f32;
                        self.scroll=Some(if (0. ..bar).contains(&dy) { dy } else { bar/2. });
                        unsafe { SetCapture(self.hwnd); }
                    }
                    l.top=(((y-TOP-self.scroll?)/step).round() as usize).min(l.found.len()-self.rows);
                    unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
                    return None
                }
                if y<TOP {
                    if !click { return None }
                    if self.loading.is_none() && count_area(self.width,l.found.len()).is_some_and(|a|tabs::inside(a,x,y)) { return Some(Action::Refresh(self.query.text())) }
                    if (10. ..46.).contains(&y) && x>=self.width-94. { return Some(Action::File) }
                    if (52. ..80.).contains(&y) && let Some((tab,_))=tab_spans(self.width).iter().position(|(l,width)|(*l..l+width).contains(&x)).and_then(|i|TABS.get(i)) {
                        l.tab=*tab;
                        l.filter(&self.query.text());
                    }
                    return None
                }
                let slot=((y-TOP)/row()) as usize;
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

extern "system" fn picker_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,picker_event) }

fn picker_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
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
            READY|WM_COMMAND|WM_KEYDOWN|WM_RBUTTONUP|WM_LBUTTONDOWN|WM_LBUTTONUP|WM_CAPTURECHANGED|WM_MOUSEMOVE|WM_MOUSEWHEEL|0x02a3=>{
                let action=MENU.with_borrow_mut(|s|{
                    let m=s.as_mut()?;
                    let before=m.list.hover;
                    let action=m.event(msg,wp,lp);
                    if m.list.hover!=before {
                        m.motion.hover(hwnd,m.list.hover.map(|i|[8.,TOP+(i-m.list.top) as f32*row(),m.width-16.,row()-2.]));
                    }
                    if msg!=WM_MOUSEMOVE || m.list.hover!=before { let _=InvalidateRect(Some(hwnd),None,false); }
                    action.map(|a|(m.parent,m.key,m.token.take(),a))
                });
                if let Some((parent,key,token,action))=action {
                    dismiss();
                    match action {
                        Action::Close=>{}
                        Action::Inspect(path,folder)=>{
                            let Some(system)=std::env::var_os("SystemRoot").map(PathBuf::from).filter(|p|p.is_absolute()) else { return LRESULT(0) };
                            let result=if folder {
                                std::process::Command::new(system.join("explorer.exe")).arg(path.parent().unwrap_or(&path)).spawn()
                            } else { std::process::Command::new(system.join("System32/notepad.exe")).arg(path).spawn() };
                            if let Err(e)=result { sidebar::error(&e.to_string()); }
                        }
                        Action::Refresh(query)=>{ CACHE.set(None); let _=open(parent,key,&query); MENU.with_borrow_mut(|m|if let Some(m)=m { m.token=token; }); }
                        Action::File=>{ let _=PostMessageW(Some(parent),ADD,WPARAM(1),LPARAM(key as isize)); }
                        Action::Choose(path)=>{
                            with_app(parent,|a|{
                                a.info=if a.chat.key!=key || !a.chat.active || !foreground(parent) { crate::language::tr("会话已切换，未添加技能","Chat changed. Skill not added.").into() }
                                    else if let Err(e)=a.attach_skill(parent,vec![path],false) { e }
                                    else {
                                        if let Some(t)=token.filter(|t|a.draft.text()==*t) {
                                            let start=t.rsplit_once(char::is_whitespace).map_or(0,|(_,b)|t[..t.len()-b.len()].encode_utf16().count());
                                            a.draft.select(start as u32,u32::MAX);
                                            a.draft.insert("");
                                            a.sync_draft_badge();
                                        }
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

#[test]
fn skill_rows_and_tabs_grow_with_the_font_size() {
    for large in [false,true] {
        SIZE.set(Metrics::for_size(large));
        let m=SIZE.get();
        assert!(row()>=(m.project*1.55).ceil()+(m.small*1.55).ceil()+8.);
        let spans=tab_spans(600.);
        for pair in spans.windows(2) { assert!(pair[0].0+pair[0].1<pair[1].0); }
        for (i,(_,width)) in spans.iter().enumerate() { assert!(*width>=mono_width(TABS[i].1,m.action)+16.); }
        // 380 宽会话子栏里的 348 宽浮窗：英文分类与计数互不碰撞，标签仍完整。
        for en in [false,true] {
            crate::language::set(en);
            for w in [300.,348.,420.] {
                let spans=tab_spans(w);
                let names=["All","Starred","Recent","Project"];
                for (i,(_,width)) in spans.iter().enumerate() {
                    assert!(*width>=mono_width(crate::language::tr(TABS[i].1,names[i]),m.action)+8.,"{w} {i}");
                }
                if let Some([x,..])=count_area(w,128) { assert!(x>=spans[3].0+spans[3].1+8.,"{w}"); }
            }
            assert!(count_area(348.,128).is_some());
        }
        crate::language::set(false);
    }
    SIZE.set(METRICS);
}
