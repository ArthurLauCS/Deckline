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
mod words;
#[cfg(test)]
mod tests;
use data::{File,Line,Lane,Request,Reply};
use std::sync::{Arc,mpsc::Sender};

const READY:u32=WM_APP+60;
const MIN:f32=324.;
const RAIL:f32=36.;
/// 窗口至少这么宽才自动打开改动栏，否则会话太挤。
const ROOMY:f32=1180.;
/// 放大看改动时，旁边的会话至少这么宽，改动自己至少留 `ZOOM`，再窄就把会话收起来。
const CHAT:f32=340.;
const ZOOM:f32=560.;

/// 用户调过的宽度和看法，随布局一起保存。`drawer` 为 0 时按窗口大小自动定。
#[derive(Clone,Copy)]
struct Habit { drawer:f32,tree:f32,chat:f32,wrap:bool,beside:bool }
// 已有测试按改动独占窗口量位置，留着会话的测试自己打开。
thread_local! { static HABIT:Cell<Habit>=const { Cell::new(Habit { drawer:0.,tree:280.,chat:400.,wrap:true,beside:!cfg!(test) }) }; }
pub(super) fn widths()->String {
    let h=HABIT.get();
    format!("[{},{},{},{},{}]",h.drawer,h.tree,h.chat,u8::from(h.wrap),u8::from(h.beside))
}
pub(super) fn set_widths(j:&crate::json::Json) {
    let [drawer,tree,rest @ ..]=j.arr() else { return };
    let number=|i:usize|rest.get(i).map(|v|v.u64());
    // 以前固定 448，没有「自动」，按自动处理。
    let drawer=drawer.u64() as f32;
    HABIT.set(Habit { drawer:if drawer==0. || drawer==448. { 0. } else { drawer.clamp(MIN,8192.) },tree:(tree.u64() as f32).clamp(240.,440.),
        chat:number(0).map_or(400.,|n|(n as f32).clamp(CHAT,1600.)),wrap:number(1)!=Some(0),beside:number(2)!=Some(0) });
}

struct Panel {
    hwnd:HWND,
    parent:HWND,
    side:usize,
    key:u64,
    dir:PathBuf,
    source:Option<u64>,
    /// 看的是一次技能更新，不是会话里的改动。
    update:bool,
    mode:Display,
    split:bool,
    /// 放大看时停在旁边的会话。
    docked:Option<HWND>,
    /// 每一行（并排时每一对）从第几个可视行开始，最后一个是总数。不换行时为空。
    starts:Vec<u32>,
    /// `starts` 按哪种样子算的：是否并排，每行几格（0 为不换行）。
    shape:(bool,usize),
    digits:usize,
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
    /// 自动打开的，用户还没用过。窗口放不下时直接让位。
    loose:bool,
    /// 在「技能」页里打开的。只有它能和那一页并排，原来的改动栏先让位，回到会话再露出来。
    guest:bool,
    /// 是窗口太窄自己折起的，放得下就自己展开。用户点折起的不算。
    squeezed:bool,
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

#[derive(Clone,Copy)]
enum Drag { Width { at:i32,start:f32,want:f32 }, Divider(f32), Lines, Scroll(f32), Horizontal(f32) }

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

pub(super) fn revive(gfx:&Rc<Gfx>,fonts:&Rc<Fonts>)->Result<()> {
    access(|m|{
        gfx.adopt(&mut m.gfx,&mut m.surface,m.hwnd)?;
        m.fonts=fonts.clone();
        m.size=(1,1);
        Ok(())
    }).unwrap_or(Ok(()))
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
        chrome::refresh();
    }
}

thread_local! { static EXIT_ALLOWED:std::cell::Cell<bool>=const { std::cell::Cell::new(false) }; }

/// 用户在自绘确认弹层里选了「仍要退出」，下一次关闭消息直接放行。
pub(super) fn allow_exit() { EXIT_ALLOWED.set(true); }

/// 还有评论未入草稿，或 CLI 还在回答时不直接退出：弹出工作台自绘的主题确认层并先拦下这次关闭，
/// 用户确认后由弹层按原消息重新关闭；确认以后的重试（`wp` 为 1）不再问。
pub(super) fn confirm_exit(frame:HWND,msg:u32,wp:WPARAM)->bool {
    access(|m|m.checkpoint());
    if EXIT_ALLOWED.take() || wp.0==1 { return true }
    let any=|test:fn(&chat::Chat)->bool|DESKS.with_borrow(|ds|ds.iter().any(|d|d.apps.iter().any(|cell|{
        let a=cell.borrow();
        (0..=a.sessions.others.len()).any(|i|test(a.slot(i)))
    })));
    let reason=if any(|c|c.reviews.pending()) { crate::language::tr("还有评论未入草稿，退出吗？","Some comments are not in a draft. Exit?") }
        else if any(|c|c.terminal.as_ref().is_some_and(|t|t.busy())) { crate::language::tr("CLI 还在回答，退出会打断它","The CLI is still working. Exit?") }
        else if any(|c|c.terminal.as_ref().is_some_and(|t|t.interrupts().is_some())) { crate::language::tr("CLI 里还有后台任务，退出会中断它们","The CLI still has background tasks. Exit?") }
        else { return true };
    if sidebar::menu::exit_menu(frame,msg,wp.0,reason).is_err() { sidebar::error(reason); }
    false
}

pub(super) fn zen()->bool { access(|m|m.mode==Display::Zen).unwrap_or(false) }

/// 标题栏上「± 改动」的样子。
#[derive(Clone,Copy,Default,PartialEq)]
pub(super) struct Button { pub open:bool,pub turn:bool,pub unseen:bool,pub ready:bool }

/// 一个窗口只有一个「± 改动」，管的是正在用的那条会话。左右分窗时每个窗口管自己那一栏。
pub(super) fn button(frame:HWND)->Option<(HWND,Button)> {
    let hwnd=if screens::mode()==screens::Mode::Chats { panes::visible()?[usize::from(screens::host(0)!=frame)].hwnd } else { panes::focus()?.0.hwnd };
    with_app(hwnd,|a|{
        let (c,diff)=(&a.chat,a.chat.has_diff());
        (hwnd,Button { open:access(|m|m.mode==Display::Drawer && !m.collapsed && !m.yields() && screens::host(m.side)==frame)==Some(true),turn:a.prefers_turn(),unseen:diff && c.review_len()!=c.patch_seen,ready:a.git || !c.busy && diff })
    })
}

/// 点「± 改动」。有还没看过的任务改动时先打开它，否则再点一次就是收起。
pub(super) fn toggle(frame:HWND) {
    let Some((hwnd,state))=button(frame) else { return };
    let Some((key,git))=with_app(hwnd,|a|(a.chat.key,a.git)) else { return };
    if state.open && !state.turn { hide(); }
    else if state.turn { unsafe { let _=PostMessageW(Some(hwnd),CHANGES,WPARAM(1),LPARAM(key as isize)); } }
    else if !git { feedback(hwnd,crate::language::tr("当前目录不是 Git 仓库","This folder is not a Git repository")); }
    else if open(hwnd,None).is_err() { feedback(hwnd,crate::language::tr("暂时无法打开工作区改动","Unable to open changes")); }
    chrome::refresh();
}

/// 会话换到 CLI 或换回聊天后重画，评论按钮要写明去处。
pub(in crate::window) fn repaint() { access(|m|unsafe { let _=InvalidateRect(Some(m.hwnd),None,false); }); }

/// 收起右侧改动栏，以后不再自动打开，直到再点「± 改动」。没加入草稿的评论留着。
pub(super) fn hide() {
    if !center::is_open() { sidebar::save_review(false); }
    let Some((parent,keep))=access(|m|(m.parent,!m.notes.is_empty() || !m.edit.text().trim().is_empty())) else { return };
    if keep { let _=present(Display::Hidden); } else { dismiss(); }
    if center::take_focus() { return }
    if foreground(parent) { with_app(parent,|a|a.focus_input()); }
}

/// 改动栏常开时跟着正在看的会话走，不抢输入焦点。窗口放不下时不自动占地方。
pub(super) fn follow() {
    if screens::minimized() || center::is_open() { return }
    if zen() { keep_beside(); return }
    if !sidebar::review() { return }
    let Some((pane,_))=panes::focus() else { return };
    let Some((key,side,dir,git,reviews))=chat_in(pane.hwnd) else { return };
    let host=screens::host(side);
    let mut area=RECT::default();
    if unsafe { GetClientRect(host,&mut area) }.is_err() { return }
    let scale=unsafe { GetDpiForWindow(host) }.max(1) as f32/96.;
    let narrow=(area.right as f32)<ROOMY.max(easy_width()+sidebar::RAIL+MIN+sidebar::WIDTH)*scale;
    if narrow && access(|m|m.loose && m.mode==Display::Drawer && m.popup.is_none() && m.drag.is_none() && screens::host(m.side)==host)==Some(true) { return dismiss() }
    let state=access(|m|(m.parent==pane.hwnd && m.key==key,m.mode,m.popup.is_some() || m.drag.is_some(),screens::host(m.side)==host));
    match state {
        Some((true,Display::Drawer,..))|Some((_,_,true,_))=>return,
        // 左右分窗时改动栏留在原来那个窗口，不跟着跑。
        Some((_,Display::Drawer,_,false))=>return,
        _=>{}
    }
    if !git {
        if state.is_some_and(|s|s.1==Display::Drawer) { dismiss(); }
        return
    }
    // 用户打开或用过的一直跟着当前会话，没开的只在够宽时才自动打开。
    if narrow && !state.is_some_and(|s|s.1==Display::Drawer) { return }
    let same=access(|m|{
        if m.dir!=dir || m.source.is_some() { return false }
        m.rebind(pane.hwnd,side,key,reviews.clone());
        true
    })==Some(true);
    let _=if same { arrange(Display::Drawer,false) } else { open_at(pane.hwnd,None,false,false) };
}

/// 这一栏正在看的会话，用来决定改动栏显示谁的改动。
fn chat_in(hwnd:HWND)->Option<(u64,usize,PathBuf,bool,Reviews)> {
    with_app(hwnd,|a|(a.chat.active && !a.chat.menu && foreground(hwnd)).then(||(a.chat.key,a.side,a.directory.clone(),a.git,a.chat.reviews.clone()))).flatten()
}

/// 放大看改动、会话停在旁边时，换到哪条会话就看哪条会话的改动。
fn keep_beside() {
    let Some((hwnd,parent,key))=access(|m|(m.popup.is_none() && m.drag.is_none()).then_some((m.docked?,m.parent,m.key))).flatten() else { return };
    let Some((now,side,dir,git,reviews))=chat_in(hwnd) else { return };
    if (hwnd,now)==(parent,key) { return }
    let same=access(|m|{
        if m.dir!=dir || m.source.is_some() { return false }
        m.rebind(hwnd,side,now,reviews.clone());
        true
    })==Some(true);
    if same { return repaint() }
    if git { let _=open_at(hwnd,None,true,false); } else { dismiss(); }
}

/// 同一个窗口里放大看改动时，会话停在左边占多宽。收起了或放不下时为 0。
pub(super) fn dock(room:i32,scale:f32,pane:HWND)->i32 {
    let (h,room)=(HABIT.get(),room as f32/scale);
    let width=if h.beside && room>=CHAT+ZOOM { (h.chat.clamp(CHAT,room-ZOOM)*scale).round() as i32 } else { 0 };
    access(|m|m.docked=(width>0).then_some(pane));
    width
}

/// 放大看改动时，这一栏会话正停在旁边，看得见。
pub(super) fn beside(hwnd:HWND)->bool { access(|m|m.mode==Display::Zen && m.docked==Some(hwnd))==Some(true) }

/// 点「会话」把旁边的会话收起或放回来。窗口太窄放不下时直接回到会话。
fn toggle_chat() {
    let Some((open,hwnd))=access(|m|(m.docked.is_some(),m.hwnd)) else { return };
    HABIT.set(Habit { beside:!open,..HABIT.get() });
    if open { unsafe { let _=SetFocus(Some(hwnd)); } }
    let _=screens::resize();
    if !open && access(|m|m.docked.is_none())==Some(true) { back(false); }
    restore::changed();
}

fn present(mode:Display)->Result<()> { arrange(mode,true) }

/// 换一种摆法。`focus` 为假时只摆好，光标留在原处。
fn arrange(mode:Display,focus:bool)->Result<()> {
    let Some((hwnd,side))=access(|m|{
        m.mode=mode;
        m.docked=None;
        m.collapsed=false;
        m.loose&=!focus;
        m.drag=None;
        m.motion.hover(m.hwnd,None);
        m.relayout();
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
        if focus {
            screens::show_target(hwnd);
            unsafe { let _=SetFocus(Some(hwnd)); }
        } else { unsafe { let _=InvalidateRect(Some(hwnd),None,false); } }
    }
    chrome::refresh();
    Ok(())
}

fn back(drafted:bool) {
    let Some((parent,keep,side))=access(|m|(m.parent,!m.notes.is_empty() || !m.edit.text().trim().is_empty(),m.side)) else { return };
    let mut area=RECT::default();
    let host=screens::host(side);
    // 改动栏常开而且放得下时留在右边，只把光标交回会话。
    if sidebar::review() && unsafe { GetClientRect(host,&mut area) }.is_ok() && fits(host,area.right) { let _=arrange(Display::Drawer,false); }
    else if keep { let _=present(Display::Hidden); } else { dismiss(); }
    if center::take_focus() { return }
    if foreground(parent) {
        if drafted { screens::show_target(parent); }
        with_app(parent,|a|a.focus_input());
    }
}

/// 离开「技能」页：在那里打开的更新记录一起收起，原来的改动栏照旧。
pub(super) fn leave_page() { if access(|m|m.guest && m.source.is_some())==Some(true) { dismiss(); } else { access(|m|m.guest=false); } }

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

/// 看一次技能更新改了什么。
pub(super) fn open_update(parent:HWND,patch:Arc<str>)->Result<()> {
    open(parent,Some(patch))?;
    access(|m|{ m.update=true; unsafe { let _=InvalidateRect(Some(m.hwnd),None,false); } });
    Ok(())
}

pub(in crate::window) fn open(parent:HWND,patch:Option<Arc<str>>)->Result<()> {
    open_view(parent,patch,false)?;
    if !center::is_open() && access(|m|m.mode==Display::Drawer)==Some(true) { sidebar::save_review(true); }
    Ok(())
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
    chrome::refresh();
}

fn open_view(parent:HWND,patch:Option<Arc<str>>,force:bool)->Result<()> { open_at(parent,patch,force,true) }

fn open_at(parent:HWND,patch:Option<Arc<str>>,force:bool,focus:bool)->Result<()> {
    use std::hash::{DefaultHasher,Hash,Hasher};
    let Some((gfx,fonts,dir,side,key,scale,reviews))=with_app(parent,|a|
        (foreground(parent) && a.chat.active).then(||(a.gfx.clone(),a.fonts.clone(),a.directory.clone(),a.side,a.chat.key,a.scale,a.chat.reviews.clone()))
    ).flatten() else { return Err(E_ACCESSDENIED.into()) };
    let source=patch.as_ref().map(|s|{ let mut hash=DefaultHasher::new(); s.hash(&mut hash); hash.finish() });
    let mut area=RECT::default();
    let host=screens::host(side);
    unsafe { GetClientRect(host,&mut area)?; }
    let mode=if force || !fits(host,area.right) { Display::Zen } else { Display::Drawer };
    if access(|m|{ let same=m.key==key && m.parent==parent && m.source==source; m.guest|=same && center::is_open(); same })==Some(true) {
        arrange(mode,focus)?;
        if focus { mark_read(parent); }
        return Ok(())
    }
    dismiss();
    let saved=reviews.page(source.is_some());
    let original=patch.clone().unwrap_or_default();
    unsafe {
        let wc=WNDCLASSW { style:CS_DBLCLKS,lpfnWndProc:Some(panel_proc),hInstance:GetModuleHandleW(None)?.into(),
            hCursor:LoadCursorW(None,IDC_ARROW)?,lpszClassName:w!("DecklineChanges"),..Default::default() };
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("代码改动"),WS_CHILD|WS_CLIPSIBLINGS|WS_CLIPCHILDREN,
            0,0,1,1,Some(screens::host(side)),None,Some(wc.hInstance),None)?;
        let init=||->Result<_>{ Ok((gfx.pane_surface(hwnd)?,edit::Edit::new(hwnd,true)?,edit::Edit::new(hwnd,false)?)) };
        let (surface,edit,query)=match init() { Ok(v)=>v,Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) } };
        let (requests,rx)=mpsc::channel();
        let (tx,replies)=mpsc::channel();
        let handle=hwnd.0 as usize;
        let path=dir.clone();
        std::thread::spawn(move ||data::serve(path,patch,rx,|reply|{
            if tx.send(reply).is_err() { return false }
            PostMessageW(Some(HWND(handle as _)),READY,WPARAM(0),LPARAM(0)).is_ok()
        }));
        let mut panel=Panel { hwnd,parent,side,key,root:dir.clone(),dir,source,update:false,gfx,fonts,surface,edit,query,find_open:false,find_files:false,filtered:None,match_row:None,refreshing:false,size:(1,1),scale,preferred:HABIT.get().drawer,collapsed:false,loose:!focus,guest:center::is_open(),squeezed:false,drag:None,requests,replies,
            mode:Display::Hidden,split:!saved.unified,docked:None,starts:vec![],shape:(false,0),digits:3,file_width:HABIT.get().tree,pairs:vec![],counterparts:vec![],lane:Lane::Both,
            tree:Vec::new(),closed:saved.closed,flat:saved.flat,counts:vec![],states:vec![],confirm_after_read:false,
            reviews,patch:original,positions:saved.positions,editing:None,jump:None,
            motion:Default::default(),serial:0,files:Arc::default(),index:0,first:saved.first,lines:vec![],top:0,column:0,longest:0,selection:None,notes:saved.notes,markers:Vec::new(),status:String::new(),hint:String::new(),
            popup:None,composing:false,cells:Default::default(),measure:Default::default() };
        panel.reload();
        PANEL_STATE.with_borrow_mut(|s|*s=Some(panel));
        if let Err(e)=arrange(mode,focus) { dismiss(); return Err(e) }
        access(|m|m.motion.start(hwnd));
        if focus {
            mark_read(parent);
            let _=SetFocus(Some(hwnd));
        }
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

/// 拖动时会话最窄能让到多少，加上左边的窄边条。
fn keep_width()->f32 {
    if splitter::paired() { 2.*splitter::LEAST+splitter::BAR+sidebar::RAIL } else { splitter::LEAST+sidebar::RAIL }
}

/// 会话看着不挤的宽度。
fn easy_width()->f32 { if splitter::paired() { 2.*splitter::MIN_PANE } else { 456. } }

/// 没拖过时的宽度：先保证侧边栏和会话不挤，多出来的地方分一半给改动。
fn auto_width(total:f32)->f32 {
    let spare=total-sidebar::HOME_WIDTH-easy_width()-splitter::BAR-448.;
    (448.+spare.max(0.)*0.5).min(900.).min(total-sidebar::RAIL-easy_width())
}

fn fits(host:HWND,total:i32)->bool {
    let scale=unsafe { GetDpiForWindow(host) }.max(1) as f32/96.;
    total as f32 >= ((keep_width()+MIN)*scale).ceil()
}

pub(super) fn width(host:HWND,total:i32)->i32 {
    access(|m|{
        if m.mode!=Display::Drawer || screens::host(m.side)!=host || m.yields() { return 0 }
        let dpi=unsafe { GetDpiForWindow(host) }.max(1) as f32/96.;
        if total>0 && !fits(host,total) {
            m.squeezed|=!m.collapsed;
            m.collapsed=true;
            m.drag=None;
        } else if total>0 && std::mem::take(&mut m.squeezed) { m.collapsed=false; }
        let total=total as f32/dpi;
        let want=if m.preferred>0. { m.preferred } else { auto_width(total) };
        let width=if m.collapsed { RAIL.min(total) } else { want.clamp(MIN,(total-keep_width()).max(MIN)) };
        (width*dpi).round() as i32
    }).unwrap_or(0)
}

pub(super) fn position(host:HWND,area:RECT)->Result<i32> {
    let Some((hwnd,side))=window() else { return Ok(area.right) };
    if area.right<=0 || area.bottom<=0 { return Ok(area.right) }
    if access(|m|m.yields() && screens::host(m.side)==host)==Some(true) { unsafe { let _=ShowWindow(hwnd,SW_HIDE); } return Ok(area.right) }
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
    fn yields(&self)->bool { !self.guest && self.mode==Display::Drawer && center::over(self.parent) }

    /// 同一目录的另一条会话：文件和改动不用重读，只换成那条会话的评论和上次看到的位置。
    fn rebind(&mut self,parent:HWND,side:usize,key:u64,reviews:Reviews) {
        self.park_edit();
        let saved=reviews.page(false);
        (self.parent,self.side,self.key,self.reviews)=(parent,side,key,reviews);
        (self.notes,self.positions)=(saved.notes,saved.positions);
        self.hint.clear();
        self.refresh_markers();
        self.resume_file();
    }

    fn request(&mut self,request:Request) {
        self.match_row=None;
        self.refreshing=false;
        self.markers.clear();
        self.confirm_after_read=false;
        self.serial=self.serial.wrapping_add(1);
        self.lines.clear();
        self.cells.clear();
        self.pairs.clear();
        self.fold();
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
                    if self.files.is_empty() { self.lines.clear(); self.pairs.clear(); self.fold(); self.status=crate::language::tr("没有改动","No changes").into(); }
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
                            self.digits=lines.iter().filter_map(|l|l.new.max(l.old)).max().unwrap_or(0).max(100).ilog10() as usize+1;
                            self.lines=lines;
                            self.cells.clear();
                            self.fold();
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
        let text=format!("{}\r\n\r\n{}",crate::language::tr("请结合下面的代码评论逐条讨论。","Please go through the code comments below one by one."),entries.join("\r\n\r\n"));
        let blocked=crate::language::tr("请回到原会话再加入草稿","Return to the original chat first");
        let cli=with_app(self.parent,|a|{
            if a.directory!=self.dir || !foreground(self.parent) { return Err(blocked) }
            if a.chat.key!=self.key {
                let slot=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==self.key).ok_or(blocked)?;
                a.select_slot(slot);
            }
            if a.chat.key!=self.key { return Err(blocked) }
            // 正开着 CLI 就直接放进它的输入框，不替用户提交。放不进去时切回聊天，写进聊天草稿。
            if a.cli_visible() {
                if a.type_into_cli(&text) {
                    a.info=crate::language::tr("评论已放进 CLI 输入框，核对后按回车发送","Comments are in the CLI input. Review, then press Enter.").into();
                    a.show_header_info();
                    unsafe { let _=InvalidateRect(Some(a.hwnd),None,false); }
                    return Ok(true)
                }
                a.toggle_cli();
            }
            if !handoff::conversation(a) { return Err(crate::language::tr("请先关掉会话里打开的面板，再加入草稿","Close the open panel in the chat first")) }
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
            Ok(false)
        }).ok_or(blocked)??;
        if all { self.notes.clear(); }
        else if one<self.notes.len() { self.notes.remove(one); }
        self.editing=None;
        self.edit.clear();
        self.selection=None;
        self.refresh_markers();
        self.hint=if cli { crate::language::tr("已放进 CLI 输入框","Sent to the CLI input") } else { crate::language::tr("已加入草稿","Added to draft") }.into();
        self.checkpoint();
        Ok(())
    }
}

extern "system" fn panel_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,panel_event) }

fn panel_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_CTLCOLOREDIT=>return edit::background(HDC(wp.0 as _)),
            WM_ERASEBKGND=>return LRESULT(1),
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                if access(|m|m.draw().is_err())==Some(true) { revive::request(); }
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
            READY|WM_SIZE|WM_RBUTTONUP|WM_LBUTTONDOWN|WM_LBUTTONDBLCLK|WM_LBUTTONUP|WM_MOUSEMOVE|0x02a3|WM_CAPTURECHANGED|WM_MOUSEWHEEL|WM_KEYDOWN|WM_SETFOCUS|WM_KILLFOCUS|WM_COMMAND=>{
                let action=access(|m|m.event(msg,wp,lp)).flatten();
                if matches!(msg,WM_COMMAND|WM_LBUTTONDOWN|WM_LBUTTONUP|WM_MOUSEWHEEL|WM_KEYDOWN) { restore::changed(); }
                if matches!(msg,WM_LBUTTONDOWN|WM_MOUSEWHEEL|WM_KEYDOWN) { access(|m|m.loose=false); }
                match action {
                    Some(view::Action::Confirm)=>{ index::confirm(hwnd); let _=InvalidateRect(Some(hwnd),None,false); }
                    Some(view::Action::Source)=>{
                        if let Some((parent,key,turn,zen))=access(|m|(m.parent,m.key,m.source.is_none(),m.mode==Display::Zen)) {
                            select_source(parent,key,turn,zen);
                        }
                    }
                    Some(view::Action::Close)=>{ if !center::is_open() { sidebar::save_review(false); } dismiss(); center::take_focus(); }
                    Some(view::Action::Toggle)=>{
                        if present(if zen() {Display::Drawer} else {Display::Zen}).is_err() { sidebar::error(crate::language::tr("无法切换改动视图","Cannot switch diff view")); }
                    }
                    Some(view::Action::Back)=>back(true),
                    Some(view::Action::Resize)=>{
                        let _=screens::resize();
                        // 拖着的时候两边一起跟手，不等空闲再重画。
                        if access(|m|m.drag.is_some())==Some(true) { splitter::repaint_panes(); let _=InvalidateRect(Some(hwnd),None,false); let _=UpdateWindow(hwnd); }
                    }
                    Some(view::Action::Chat)=>toggle_chat(),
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
