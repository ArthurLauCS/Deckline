//! 变更栏归发起的会话所有。只把选中的几行和评论追加到草稿。
use super::*;
mod data;
mod task;
pub(in crate::window) use task::Task;
mod tree;
mod reviews;
pub(in crate::window) use reviews::Reviews;
use reviews::Note;
mod view;
mod find;
mod index;
mod popup;
mod syntax;
#[cfg(test)]
mod tests;
use data::{File,Line,Lane,Request,Reply};
use std::sync::{Arc,mpsc::Sender};

const READY:u32=WM_APP+60;
const MIN:f32=324.;
const RAIL:f32=36.;

thread_local! { static WIDTHS:Cell<(f32,f32)>=const { Cell::new((448.,280.)) }; }
pub(super) fn widths()->String {
    let (drawer,tree)=WIDTHS.get();
    format!("[{drawer},{tree}]")
}
pub(super) fn set_widths(j:&crate::json::Json) {
    if let [drawer,tree]=j.arr() {
        WIDTHS.set(((drawer.u64() as f32).clamp(MIN,8192.),(tree.u64() as f32).clamp(240.,440.)));
    }
}

struct Panel {
    hwnd:HWND,
    parent:HWND,
    side:usize,
    key:u64,
    dir:PathBuf,
    source:Option<u64>,
    mode:Display,
    split:bool,
    file_width:f32,
    pairs:Vec<[Option<usize>;2]>,
    counterparts:Vec<Option<usize>>,
    lane:Lane,
    gfx:Rc<Gfx>,
    fonts:Rc<Fonts>,
    surface:Surface,
    edit:edit::Edit,
    query:edit::Edit,
    find_open:bool,
    find_files:bool,
    filtered:Option<Vec<usize>>,
    match_row:Option<usize>,
    refreshing:bool,
    size:(u32,u32),
    scale:f32,
    preferred:f32,
    collapsed:bool,
    motion:motion::Motion,
    drag:Option<Drag>,
    serial:u64,
    requests:Sender<(u64,Request)>,
    replies:Receiver<(u64,Reply)>,
    files:Arc<[File]>,
    tree:Vec<tree::Row>,
    closed:std::collections::HashSet<String>,
    flat:bool,
    counts:Vec<Option<(usize,usize)>>,
    states:Vec<data::Change>,
    root:PathBuf,
    confirm_after_read:bool,
    index:usize,
    first:usize,
    lines:Vec<Line>,
    top:usize,
    column:usize,
    longest:usize,
    selection:Option<(usize,usize)>,
    reviews:Reviews,
    patch:Arc<str>,
    positions:Vec<(File,usize,usize)>,
    notes:Vec<Note>,
    markers:Vec<(usize,Lane)>,
    editing:Option<usize>,
    jump:Option<usize>,
    status:String,
    hint:String,
    popup:Option<popup::Popup>,
    composing:bool,
    cells:view::Cells,
    measure:view::Measure,
}

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
enum Display { Drawer,Zen,Hidden }

enum Drag { Width(i32,f32), Divider(f32), Lines, Scroll(f32), Horizontal(f32) }

thread_local! { static PANEL_STATE:RefCell<Option<Panel>>=const { RefCell::new(None) }; }
pub(super) fn leave_project()->Result<()> { dismiss(); Ok(()) }
pub(super) fn shutdown() { dismiss(); }

pub(in crate::window) fn refresh() {
    access(|m|{
        if m.source.is_some() || m.refreshing || m.mode==Display::Hidden || m.drag.is_some() || m.lines.is_empty()
            || m.selection.is_some() || !m.edit.text().is_empty() || m.find_open { return }
        m.checkpoint();
        m.serial=m.serial.wrapping_add(1);
        m.refreshing=m.requests.send((m.serial,Request::List)).is_ok();
    });
}
pub(super) fn restyle(fonts:&Rc<Fonts>) {
    access(|m|m.fonts=fonts.clone());
}

pub(in crate::window) fn detach(key:u64) {
    if access(|m|m.key==key)==Some(true) { dismiss(); }
}

fn access<T>(f:impl FnOnce(&mut Panel)->T)->Option<T> {
    PANEL_STATE.with(|s|Some(f(s.try_borrow_mut().ok()?.as_mut()?)))
}

pub(in crate::window) fn valid_file(hwnd:HWND,key:u64,path:Option<&Path>)->bool {
    access(|m|m.hwnd==hwnd && m.key==key && path.is_some_and(|p|m.menu_file(p)))==Some(true)
}

pub(in crate::window) fn file_hint(hwnd:HWND,info:&str) {
    access(|m|if m.hwnd==hwnd { m.hint=info.into(); });
    unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
}

pub(super) fn dismiss() {
    if let Some(m)=PANEL_STATE.with_borrow_mut(Option::take) {
        m.checkpoint();
        restore::changed();
        unsafe { let _=DestroyWindow(m.hwnd); }
        drop(m);
        screens::diff_zoom(false);
        let _=screens::resize();
    }
}

thread_local! { static EXIT_ALLOWED:std::cell::Cell<bool>=const { std::cell::Cell::new(false) }; }

/// 用户在自绘确认弹层里选了「仍要退出」，下一次关闭消息直接放行。
pub(super) fn allow_exit() { EXIT_ALLOWED.set(true); }

/// 还有评论未入草稿时不直接退出：弹出工作台自绘的主题确认层并先拦下这次关闭，
/// 用户确认后由弹层按原消息重新关闭。
pub(super) fn confirm_exit(frame:HWND,msg:u32,wp:WPARAM)->bool {
    access(|m|m.checkpoint());
    if EXIT_ALLOWED.take() { return true }
    let pending=DESKS.with_borrow(|ds|ds.iter().any(|d|d.apps.iter().any(|cell|{
        let a=cell.borrow();
        (0..=a.sessions.others.len()).any(|i|a.slot(i).reviews.pending())
    })));
    if !pending { return true }
    if sidebar::menu::exit_menu(frame,msg,wp.0).is_err() { sidebar::error(crate::language::tr("还有评论未入草稿","Some comments are not in a draft")); }
    false
}

pub(super) fn zen()->bool { access(|m|m.mode==Display::Zen).unwrap_or(false) }

fn present(mode:Display)->Result<()> {
    let Some((hwnd,side))=access(|m|{
        let split=m.is_split();
        m.mode=mode;
        m.collapsed=false;
        m.drag=None;
        m.motion.hover(m.hwnd,None);
        m.remap_top(split);
        (m.hwnd,m.side)
    }) else { return Ok(()) };
    let host=if mode==Display::Zen { screens::diff_host() } else { screens::host(side) };
    unsafe {
        if GetParent(hwnd)?!=host {
            let _=ShowWindow(hwnd,SW_HIDE);
            SetParent(hwnd,Some(host))?;
        }
        if mode==Display::Hidden { let _=ShowWindow(hwnd,SW_HIDE); }
    }
    screens::diff_zoom(mode==Display::Zen);
    screens::resize()?;
    if mode!=Display::Hidden {
        screens::show_target(hwnd);
        unsafe { let _=SetFocus(Some(hwnd)); }
    }
    Ok(())
}

fn back(drafted:bool) {
    let Some((parent,keep))=access(|m|(m.parent,!m.notes.is_empty() || !m.edit.text().trim().is_empty())) else { return };
    if keep { let _=present(Display::Hidden); } else { dismiss(); }
    if foreground(parent) {
        if drafted { screens::show_target(parent); }
        with_app(parent,|a|a.draft.focus(false));
    }
}

pub(super) fn reveal_chats() { if zen() { let _=present(Display::Hidden); } }

pub(super) fn from_layout()->Result<()> {
    if zen() { back(false); return Ok(()) }
    if let Some((parent,key))=access(|m|(m.parent,m.key)) && foreground(parent) && with_app(parent,|a|a.chat.key==key)==Some(true) {
        present(Display::Zen)?;
        mark_read(parent);
        return Ok(())
    }
    if let Some((pane,_))=panes::focus() {
        if with_app(pane.hwnd,|a|a.git)!=Some(true) { sidebar::error(crate::language::tr("当前目录不是 Git 仓库","Not a Git repository")); return Ok(()) }
        open_view(pane.hwnd,None,true)?;
    }
    Ok(())
}

pub(in crate::window) fn open(parent:HWND,patch:Option<Arc<str>>)->Result<()> {
    open_view(parent,patch,false)
}

pub(in crate::window) fn select_source(parent:HWND,key:u64,turn:bool,zen:bool) {
    use crate::language::tr;
    let Some(patch)=with_app(parent,|a|{
        if a.chat.key!=key { return Err(tr("会话已切换","Chat changed")) }
        if !turn {
            return if a.git { Ok(None) } else { Err(tr("当前目录不是 Git 仓库","Not a Git repository")) }
        }
        if a.chat.busy { return Err(tr("请等本轮结束再查看","Wait for this turn to finish")) }
        let patch=a.chat.review_patch();
        patch.map(Some).ok_or(tr("本次任务没有可查看的改动","No task changes available"))
    }) else { return };
    let result=patch.and_then(|patch|open_view(parent,patch,zen).map_err(|_|tr("暂时无法打开改动","Unable to open changes")));
    if let Err(e)=result {
        if access(|m|if m.parent==parent && m.mode!=Display::Hidden {
            m.hint=e.into();
            unsafe { let _=InvalidateRect(Some(m.hwnd),None,false); }
            true
        } else { false })!=Some(true) { feedback(parent,e); }
    }
}

fn mark_read(parent:HWND) {
    with_app(parent,|a|if access(|m|m.source.is_none() || a.chat.review_patch().as_ref()==Some(&m.patch))==Some(true) {
        a.chat.patch_seen=a.chat.review_len();
        unsafe { let _=InvalidateRect(Some(parent),None,false); }
    });
}

fn open_view(parent:HWND,patch:Option<Arc<str>>,force:bool)->Result<()> {
    use std::hash::{DefaultHasher,Hash,Hasher};
    let Some((gfx,fonts,dir,side,key,scale,reviews))=with_app(parent,|a|
        (foreground(parent) && a.chat.active).then(||(a.gfx.clone(),a.fonts.clone(),a.directory.clone(),a.side,a.chat.key,a.scale,a.chat.reviews.clone()))
    ).flatten() else { return Err(E_ACCESSDENIED.into()) };
    let source=patch.as_ref().map(|s|{ let mut hash=DefaultHasher::new(); s.hash(&mut hash); hash.finish() });
    let mut area=RECT::default();
    let host=screens::host(side);
    unsafe { GetClientRect(host,&mut area)?; }
    let mode=if force || !fits(host,area.right) { Display::Zen } else { Display::Drawer };
    if access(|m|m.key==key && m.parent==parent && m.source==source)==Some(true) {
        present(mode)?;
        mark_read(parent);
        return Ok(())
    }
    dismiss();
    let saved=reviews.page(source.is_some());
    let original=patch.clone().unwrap_or_default();
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(panel_proc),hInstance:GetModuleHandleW(None)?.into(),
            hCursor:LoadCursorW(None,IDC_ARROW)?,lpszClassName:w!("DecklineChanges"),..Default::default() };
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("代码改动"),WS_CHILD|WS_CLIPSIBLINGS|WS_CLIPCHILDREN,
            0,0,1,1,Some(screens::host(side)),None,Some(wc.hInstance),None)?;
        let init=||->Result<_>{ Ok((gfx.surface_at(hwnd,1,1,false)?,edit::Edit::new(hwnd,true)?,edit::Edit::new(hwnd,false)?)) };
        let (surface,edit,query)=match init() { Ok(v)=>v,Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) } };
        let (requests,rx)=mpsc::channel();
        let (tx,replies)=mpsc::channel();
        let handle=hwnd.0 as usize;
        let path=dir.clone();
        std::thread::spawn(move ||data::serve(path,patch,rx,|reply|{
            if tx.send(reply).is_err() { return false }
            PostMessageW(Some(HWND(handle as _)),READY,WPARAM(0),LPARAM(0)).is_ok()
        }));
        let mut panel=Panel { hwnd,parent,side,key,root:dir.clone(),dir,source,gfx,fonts,surface,edit,query,find_open:false,find_files:false,filtered:None,match_row:None,refreshing:false,size:(1,1),scale,preferred:WIDTHS.get().0,collapsed:false,drag:None,requests,replies,
            mode:Display::Hidden,split:!saved.unified,file_width:WIDTHS.get().1,pairs:vec![],counterparts:vec![],lane:Lane::Both,
            tree:Vec::new(),closed:saved.closed,flat:saved.flat,counts:vec![],states:vec![],confirm_after_read:false,
            reviews,patch:original,positions:saved.positions,editing:None,jump:None,
            motion:Default::default(),serial:0,files:Arc::default(),index:0,first:saved.first,lines:vec![],top:0,column:0,longest:0,selection:None,notes:saved.notes,markers:Vec::new(),status:String::new(),hint:String::new(),
            popup:None,composing:false,cells:Default::default(),measure:Default::default() };
        panel.reload();
        PANEL_STATE.with_borrow_mut(|s|*s=Some(panel));
        if let Err(e)=present(mode) { dismiss(); return Err(e) }
        access(|m|m.motion.start(hwnd));
        mark_read(parent);
        let _=SetFocus(Some(hwnd));
    }
    Ok(())
}

pub(super) fn input(msg:&MSG)->bool {
    if !matches!(msg.message,WM_MOUSEWHEEL|WM_KEYDOWN) { return false }
    let Some((hwnd,edit))=access(|m|(m.mode!=Display::Hidden).then_some((m.hwnd,m.edit.hwnd))).flatten() else { return false };
    unsafe {
        if msg.message==WM_MOUSEWHEEL {
            match WindowFromPoint(msg.pt) {
                h if h==hwnd=>{ SendMessageW(hwnd,WM_MOUSEWHEEL,Some(msg.wParam),Some(msg.lParam)); }
                h if h==edit=>{ SendMessageW(edit,WM_MOUSEWHEEL,Some(msg.wParam),Some(msg.lParam)); }
                _=>return false,
            }
            return true
        }
        let ctrl=GetKeyState(VK_CONTROL.0 as i32)<0;
        let query=access(|m|m.query.hwnd==msg.hwnd)==Some(true);
        if msg.hwnd!=hwnd && msg.hwnd!=edit && !query { return false }
        if access(|m|m.popup.is_some())==Some(true) {
            SendMessageW(hwnd,WM_KEYDOWN,Some(msg.wParam),Some(msg.lParam));
            return true
        }
        if commands::composing(msg.hwnd) { return false }
        if msg.hwnd==hwnd && ctrl && msg.wParam.0==83 && GetKeyState(VK_SHIFT.0 as i32)<0 {
            if msg.lParam.0&(1<<30)==0 { index::confirm(hwnd); }
            return true
        }
        if ctrl && matches!(msg.wParam.0,70|80) {
            find::open(msg.wParam.0==80);
            return true
        }
        if query {
            if msg.wParam.0==117 {
                SendMessageW(hwnd,WM_KEYDOWN,Some(msg.wParam),Some(msg.lParam));
                return true
            }
            if matches!(msg.wParam.0,13|27|114) {
                access(|m|m.query_key(msg.wParam.0,GetKeyState(VK_SHIFT.0 as i32)<0));
                return true
            }
            return false
        }
        match msg.wParam.0 {
            27 if msg.lParam.0&(1<<30)!=0=>{}
            27 if msg.hwnd==edit=>{
                if commands::composing(edit) { return false }
                let _=SetFocus(Some(hwnd));
            }
            27=>back(false),
            117|118 if msg.hwnd==edit && !commands::composing(edit)=>{ SendMessageW(hwnd,WM_KEYDOWN,Some(msg.wParam),Some(msg.lParam)); }
            8|46 if ctrl && msg.hwnd==edit=>{
                if commands::composing(edit) { return false }
                access(|m|m.edit.delete_word(msg.wParam.0==46));
            }
            37|39 if ctrl && msg.hwnd==edit=>{
                if commands::composing(edit) { return false }
                access(|m|m.edit.word(msg.wParam.0==39,GetKeyState(VK_SHIFT.0 as i32)<0));
            }
            9 if !ctrl=>{ let _=SetFocus(Some(if msg.hwnd==edit { hwnd } else { edit })); }
            65 if ctrl && msg.hwnd==edit=>{ SendMessageW(edit,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); }
            13 if msg.hwnd==edit && GetKeyState(VK_SHIFT.0 as i32)>=0=>{
                if commands::composing(edit) { return false }
                if msg.lParam.0&(1<<30)==0 { SendMessageW(hwnd,WM_KEYDOWN,Some(msg.wParam),Some(msg.lParam)); }
            }
            _=>return false,
        }
    }
    true
}

pub(super) fn window()->Option<(HWND,usize)> { access(|m|(m.hwnd,m.side)) }

fn keep_width()->f32 {
    if screens::mode()==screens::Mode::Chats { 456.+sidebar::RAIL }
    else { 2.*splitter::MIN_PANE+sidebar::RAIL }
}

fn fits(host:HWND,total:i32)->bool {
    let scale=unsafe { GetDpiForWindow(host) }.max(1) as f32/96.;
    total as f32 >= ((keep_width()+MIN)*scale).ceil()
}

pub(super) fn width(host:HWND,total:i32)->i32 {
    access(|m|{
        if m.mode!=Display::Drawer || screens::host(m.side)!=host { return 0 }
        let dpi=unsafe { GetDpiForWindow(host) }.max(1) as f32/96.;
        if total>0 && !fits(host,total) {
            m.collapsed=true;
            m.drag=None;
        }
        let keep=keep_width();
        let space=(total as f32/dpi-keep).max(0.);
        let width=if m.collapsed { RAIL.min(total as f32/dpi) } else { m.preferred.clamp(MIN,space.max(MIN)) };
        (width*dpi).round() as i32
    }).unwrap_or(0)
}

pub(super) fn position(host:HWND,area:RECT)->Result<i32> {
    let Some((hwnd,side))=window() else { return Ok(area.right) };
    if area.right<=0 || area.bottom<=0 { return Ok(area.right) }
    let w=if zen() && host==screens::diff_host() { area.right-area.left } else if screens::host(side)==host { width(host,area.right) } else { 0 };
    if w<=0 { return Ok(area.right) }
    let x=area.right-w;
    unsafe {
        let title=chrome::height(host);
        SetWindowPos(hwnd,Some(HWND_TOP),x,title,w,(area.bottom-title).max(1),SWP_SHOWWINDOW|SWP_NOACTIVATE)?;
        let _=InvalidateRect(Some(hwnd),None,false);
    }
    if zen() { return Ok(0) }
    Ok(x)
}

impl Panel {
    fn request(&mut self,request:Request) {
        self.match_row=None;
        self.refreshing=false;
        self.markers.clear();
        self.confirm_after_read=false;
        self.serial=self.serial.wrapping_add(1);
        self.lines.clear();
        self.cells.clear();
        self.pairs.clear();
        self.longest=0;
        self.top=0;
        self.column=0;
        self.selection=None;
        self.status=if self.requests.send((self.serial,request)).is_ok() { crate::language::tr("正在读取改动…","Loading changes…") } else { crate::language::tr("读取失败，请重新打开","Read failed. Reopen the view.") }.into();
    }

    fn reload(&mut self) {
        self.park_edit();
        self.files=Arc::default();
        self.filtered=None;
        self.tree.clear();
        self.counts.clear();
        self.states.clear();
        self.index=0;
        self.request(Request::List);
    }

    fn choose(&mut self,i:usize) {
        self.park_edit();
        self.index=i;
        self.hint.clear();
        self.request(Request::Read(i));
    }

    fn update(&mut self) {
        while let Ok((id,reply))=self.replies.try_recv() {
            if id!=self.serial { continue }
            match reply {
                Reply::Index(result)=>{
                    self.refreshing=false;
                    self.status.clear();
                    match result {
                        Ok(())=>self.reload(),
                        Err(e)=>self.hint=e.into(),
                    }
                }
                Reply::Files(Ok(files),states,counts,root)=>{
                    let mut list=files.to_vec();
                    for n in &self.notes { if !list.contains(&n.file) { list.push(n.file.clone()); } }
                    let current=self.files.get(self.index).cloned();
                    if self.refreshing && (self.drag.is_some() || self.selection.is_some() || !self.edit.text().is_empty()) {
                        self.refreshing=false;
                        continue
                    }
                    self.files=list.into();
                    if self.find_files { self.update_filter(); }
                    self.tree=tree::rows(&self.files,&self.closed);
                    self.root=root;
                    self.states=states;
                    self.states.resize(self.files.len(),data::Change { code:'·',from:None,origin:String::new() });
                    self.counts=counts;
                    self.counts.resize(self.files.len(),None);
                    if self.refreshing && let Some(i)=current.and_then(|f|self.files.iter().position(|v|*v==f)) {
                        self.index=i;
                        self.serial=self.serial.wrapping_add(1);
                        self.refreshing=self.requests.send((self.serial,Request::Read(i))).is_ok();
                        continue
                    }
                    self.refreshing=false;
                    if self.files.is_empty() { self.lines.clear(); self.pairs.clear(); self.status=crate::language::tr("没有改动","No changes").into(); }
                    else {
                        let i=self.positions.last().and_then(|(f,..)|self.files.iter().position(|v|v==f)).unwrap_or(0);
                        self.choose(i);
                    }
                }
                Reply::Files(Err(e),..)=>{ self.refreshing=false; self.status=e.into(); }
                Reply::Lines(result)=>{
                    let refreshing=std::mem::take(&mut self.refreshing);
                    if refreshing && (self.selection.is_some() || !self.edit.text().is_empty() || self.drag.is_some()) { continue }
                    self.match_row=None;
                    self.selection=None;
                    match result {
                        Ok(lines)=>{
                            self.counts[self.index]=Some(lines.iter().fold((0,0),|(a,d),r|
                                (a+usize::from(r.old.is_none() && r.new.is_some()),d+usize::from(r.old.is_some() && r.new.is_none()))));
                            self.longest=lines.iter().map(|r|r.width).max().unwrap_or_default();
                            self.pairs=data::paired(&lines);
                            self.counterparts=vec![None;lines.len()];
                            for &[a,b] in &self.pairs {
                                if let (Some(a),Some(b))=(a,b) && a!=b {
                                    self.counterparts[a]=Some(b);
                                    self.counterparts[b]=Some(a);
                                }
                            }
                            self.lines=lines;
                            self.cells.clear();
                            self.status.clear();
                        }
                        Err(e)=>{ self.confirm_after_read=false; self.status=e.into(); }
                    }
                    self.refresh_markers();
                    if !refreshing { self.resume_file(); }
                }
            }
        }
    }

    fn refresh_markers(&mut self) {
        self.markers.clear();
        self.markers.extend(self.notes.iter().filter(|n|self.files.get(self.index)==Some(&n.file))
            .filter_map(|n|n.locate(&self.lines).map(|(first,_)|(first,n.lane))));
    }

    fn selected(&self)->&[Line] {
        self.selection.and_then(|(a,b)|self.lines.get(a.min(b)..=a.max(b))).unwrap_or_default()
    }

    fn save(&mut self)->std::result::Result<(),&'static str> {
        let mut note=self.current_note().ok_or(if self.edit.text().trim().is_empty() { crate::language::tr("先写一句评论","Write a comment first") } else { crate::language::tr("请先选择代码行","Select lines first") })?;
        note.render()?;
        note.editing=false;
        if let Some(i)=self.editing.take() { self.notes[i]=note; } else { self.notes.push(note); }
        self.edit.clear();
        self.selection=None;
        self.refresh_markers();
        self.hint.clear();
        restore::changed();
        Ok(())
    }

    fn draft(&mut self,all:bool)->std::result::Result<(),&'static str> {
        let current=self.current_note();
        if current.is_none() && !self.edit.text().trim().is_empty() { return Err(crate::language::tr("请先选择代码行","Select lines first")) }
        let mut notes=self.notes.clone();
        let one=if let Some(note)=current {
            if let Some(i)=self.editing { notes[i]=note; i } else { notes.push(note); notes.len()-1 }
        } else { self.editing.unwrap_or(notes.len().saturating_sub(1)) };
        if notes.is_empty() { return Err(crate::language::tr("请先写评论","Write a comment first")) }
        let entries=notes.iter().enumerate().filter(|(i,_)|all || *i==one).map(|(_,n)|n.render()).collect::<std::result::Result<Vec<_>,_>>()?;
        let text=format!("请结合下面的代码评论逐条讨论。\r\n\r\n{}",entries.join("\r\n\r\n"));
        let blocked=crate::language::tr("请回到原会话再加入草稿","Return to the original chat first");
        with_app(self.parent,|a|{
            if a.directory!=self.dir || !foreground(self.parent) { return Err(blocked) }
            if a.chat.key!=self.key {
                let slot=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==self.key).ok_or(blocked)?;
                a.select_slot(slot);
            }
            if a.chat.key!=self.key || !handoff::conversation(a) { return Err(blocked) }
            let end=unsafe { GetWindowTextLengthW(a.draft.hwnd) } as u32;
            let value=if end>0 { format!("\r\n\r\n{text}") } else { text };
            let previous=a.draft.text();
            let selection=a.draft.selection();
            a.draft.select(end,end);
            a.draft.insert(&value);
            if unsafe { GetWindowTextLengthW(a.draft.hwnd) } as usize!=end as usize+value.encode_utf16().count() {
                a.draft.replace(&previous);
                a.draft.select(selection.0,selection.1);
                return Err(crate::language::tr("草稿写入失败","Cannot update draft"))
            }
            a.sync_draft_badge();
            restore::changed();
            a.info=crate::language::tr("评论已入草稿","Comments added to draft").into();
            unsafe { let _=InvalidateRect(Some(a.hwnd),None,false); }
            Ok(())
        }).ok_or(blocked)??;
        if all { self.notes.clear(); }
        else if one<self.notes.len() { self.notes.remove(one); }
        self.editing=None;
        self.edit.clear();
        self.selection=None;
        self.refresh_markers();
        self.hint=crate::language::tr("已加入草稿","Added to draft").into();
        self.checkpoint();
        Ok(())
    }
}

extern "system" fn panel_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_CTLCOLOREDIT=>return edit::background(HDC(wp.0 as _)),
            WM_ERASEBKGND=>return LRESULT(1),
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                access(|m|{ let _=m.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_DESTROY=>{ PANEL_STATE.with(|s|if let Ok(mut panel)=s.try_borrow_mut() && panel.as_ref().is_some_and(|m|m.hwnd==hwnd) { *panel=None; }); }
            WM_SETCURSOR=>{
                let mut pt=POINT::default();
                if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd,&mut pt).as_bool() &&
                    access(|m|m.divider(pt.x as f32/m.scale,pt.y as f32/m.scale))==Some(true) && let Ok(cursor)=LoadCursorW(None,IDC_SIZEWE) {
                    SetCursor(Some(cursor));
                    return LRESULT(1)
                }
                return DefWindowProcW(hwnd,msg,wp,lp)
            }
            WM_TIMER if wp.0==92=>{
                let mut pt=POINT::default();
                if GetCapture()!=hwnd { let _=KillTimer(Some(hwnd),92); }
                else if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd,&mut pt).as_bool() {
                    let edge=access(|m|{
                        let y=pt.y as f32/m.scale;
                        y<m.code_y() || y>=m.code_y()+m.page() as f32*m.fonts.metrics.diff_row()
                    }).unwrap_or(false);
                    if edge { SendMessageW(hwnd,WM_MOUSEMOVE,Some(WPARAM(1)),Some(LPARAM((pt.x as u16 as isize)|((pt.y as u16 as isize)<<16)))); }
                }
            }
            WM_TIMER if wp.0==motion::TICK=>{
                if access(|m|m.motion.tick(hwnd))==Some(true) { let _=InvalidateRect(Some(hwnd),None,false); }
            }
            READY|WM_SIZE|WM_RBUTTONUP|WM_LBUTTONDOWN|WM_LBUTTONUP|WM_MOUSEMOVE|0x02a3|WM_CAPTURECHANGED|WM_MOUSEWHEEL|WM_KEYDOWN|WM_SETFOCUS|WM_KILLFOCUS|WM_COMMAND=>{
                let action=access(|m|m.event(msg,wp,lp)).flatten();
                if matches!(msg,WM_COMMAND|WM_LBUTTONDOWN|WM_LBUTTONUP|WM_MOUSEWHEEL|WM_KEYDOWN) { restore::changed(); }
                match action {
                    Some(view::Action::Confirm)=>{ index::confirm(hwnd); let _=InvalidateRect(Some(hwnd),None,false); }
                    Some(view::Action::Source)=>{
                        if let Some((parent,key,turn,zen))=access(|m|(m.parent,m.key,m.source.is_none(),m.mode==Display::Zen)) {
                            select_source(parent,key,turn,zen);
                        }
                    }
                    Some(view::Action::Close)=>dismiss(),
                    Some(view::Action::Toggle)=>{
                        if present(if zen() {Display::Drawer} else {Display::Zen}).is_err() { sidebar::error(crate::language::tr("无法切换改动视图","Cannot switch diff view")); }
                    }
                    Some(view::Action::Back)=>back(true),
                    Some(view::Action::Resize)=>{ let _=screens::resize(); }
                    Some(view::Action::Context(i))=>{
                        let item=access(|m|{
                            let path=m.files.get(i)?.path.clone();
                            m.menu_file(&m.root.join(&path)).then(||links::Item::review(m.parent,m.key,hwnd,m.root.clone(),path))
                        }).flatten();
                        if let Some(item)=item {
                            let _=link_menu(item,POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 });
                        } else { file_hint(hwnd,crate::language::tr("文件不在当前项目中","File unavailable in this project")); }
                    }
                    Some(view::Action::Shortcut(q,i))=>{
                        if access(|m|m.shortcut(q,i))==Some(true) { index::confirm(hwnd); }
                        let _=InvalidateRect(Some(hwnd),None,false);
                    }
                    Some(view::Action::Paint)=>{ let _=InvalidateRect(Some(hwnd),None,false); }
                    Some(view::Action::Find(files))=>{ find::open(files); let _=InvalidateRect(Some(hwnd),None,false); }
                    None=>{}
                }
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
    }
    LRESULT(0)
}
