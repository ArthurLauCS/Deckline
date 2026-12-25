//! 两栏独立接收输入、计时器和异步结果。布局在单窗和双窗间切换时沿用原来的子窗口。
use super::*;
use crate::language::tr;
#[cfg(test)]
mod tests;

mod sidebar;
pub(super) use sidebar::{quota_summary,refresh_usage};
pub(super) use sidebar::menu::{link_menu,close_menu,text_menu,team_menu};
#[cfg(test)]
pub(super) use sidebar::menu::text_menu_rows;
mod handoff;
pub(super) use handoff::transfer;
mod chrome;
pub(super) mod changes;
pub(super) mod center;
pub(super) mod skills;
pub(super) mod relay;
pub(super) mod restore;
pub(super) mod revive;
mod screens;
pub(super) mod columns;
pub(super) mod drag;
pub(super) mod panes;
pub(super) mod splitter;

pub(super) fn separated() -> bool { screens::mode()!=screens::Mode::Joined }

pub(super) fn feedback(from:HWND,message:&str) {
    with_app(from,|a|{
        a.info=message.into();
        a.show_header_info();
    });
    unsafe { let _=InvalidateRect(Some(from),None,false); }
}

pub(super) fn pick_layout(hwnd:HWND) {
    unsafe { let _=PostMessageW(Some(GetAncestor(hwnd,GA_ROOT)),screens::PICK,WPARAM(0),LPARAM(0)); }
}

pub(super) fn join(hwnd:HWND) {
    unsafe { let _=PostMessageW(Some(GetAncestor(hwnd,GA_ROOT)),screens::JOIN,WPARAM(0),LPARAM(0)); }
}
pub(super) use sidebar::{main_frame,record,Change,seen,visited};
pub(super) use sidebar::{branch,redirect};
pub(super) use sidebar::shelf::extension;
pub(super) use sidebar::{file_preferences,new_permission,remember_permission,questions,set_questions,flow,remember_flow,prefers_cli,remember_face,team_skills,starters};
use std::{cell::Cell,path::Path};
use crate::projects::{self,key};

struct Desk {
    dir:PathBuf,
    panes:[Pane;2],
    apps:[RefCell<App>;2],
    last:[Cell<HWND>;2],
    /// 只放一栏时，上次在这棵工作树里看的是哪一栏。
    side:Cell<Option<usize>>,
    /// 按团队分栏时主对话在哪一栏。各记各的，去别的项目转一圈回来还是原来那条在前面。
    lead:Cell<Option<usize>>,
    /// 主对话是单人的，队友是用户点开来看的。
    visiting:Cell<bool>,
    /// 这是哪个仓库的工作树，记主仓库的位置。文件夹删了以后，没发的草稿还在原来的项目下面。
    home:RefCell<Option<PathBuf>>,
}

thread_local! {
    static DESKS:RefCell<Vec<Rc<Desk>>>=const { RefCell::new(Vec::new()) };
    pub(super) static POWER_EPOCH:Cell<u64>=const { Cell::new(0) };
}

fn current() -> Option<Rc<Desk>> {
    DESKS.with_borrow(|desks|desks.get(panes::view()).cloned())
}

pub(super) fn foreground(hwnd:HWND) -> bool {
    panes::visible().is_none_or(|pair|pair.iter().any(|p|p.hwnd==hwnd)) && !screens::hidden(hwnd) &&
        !screens::minimized() && !unsafe { IsIconic(GetAncestor(hwnd,GA_ROOT)).as_bool() }
}

/// 窗格属于当前视图。最小化不算离开，自动归档不收这一页。
pub(super) fn displayed(hwnd:HWND) -> bool {
    panes::visible().is_none_or(|pair|pair.iter().any(|p|p.hwnd==hwnd))
}

#[cfg(test)]
thread_local! {
    /// 测试窗口不会成为系统前台：测试里按需假定「真正在前台」。
    pub(super) static FRONT:Cell<Option<bool>>=const { Cell::new(None) };
}

/// 窗格在当前视图、未最小化，而且所在顶层窗口真的是系统前台窗口。
pub(super) fn shown(hwnd:HWND) -> bool {
    #[cfg(test)]
    if let Some(front)=FRONT.get() { return front && foreground(hwnd) }
    foreground(hwnd) && unsafe { IsWindowVisible(hwnd).as_bool() && GetForegroundWindow()==GetAncestor(hwnd,GA_ROOT) }
}

/// 窗口看得见就算，不要求在前台。标签图标据此决定动不动。
pub(super) fn in_sight(hwnd:HWND)->bool {
    #[cfg(test)]
    if let Some(front)=FRONT.get() { return front }
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(GetAncestor(hwnd,GA_ROOT)).as_bool() }
}

/// 用户正看着的是哪一条，两栏时只认光标所在的那一栏。
pub(super) fn looked(hwnd:HWND,key:u64) { if panes::focus().is_some_and(|(p,_)|p.hwnd==hwnd) { sidebar::finder::looked(key); } }

pub(super) fn reading(hwnd:HWND,chat:&chat::Chat)->bool {
    !screens::covered(hwnd) && chat.active && (!chat.cold || chat.shows_cli()) && !chat.loading && !chat.menu && !chat.meter.open() && !chat.tasks.open() && foreground(hwnd)
        && unsafe { !IsWindowVisible(hwnd).as_bool() || GetForegroundWindow()==GetAncestor(hwnd,GA_ROOT) }
}

fn task_states(c:&chat::Chat,mut emit:impl FnMut(Change,&str)) {
    let state=c.display(false);
    if matches!(state,Change::Request(..)) {
        // 协作发起栏只显示指向执行栏的入口。全局待办由实际持有请求的会话列出一次。
        if !c.stopping {
            if let Some((id,label))=c.git_request() { emit(Change::Request(id,label),label); }
            for (id,label,q) in c.tasks.items() { emit(Change::Request(id,label),q); }
        }
        return
    }
    if state==Change::RelayDecision { emit(state,&c.relay.status().unwrap_or_default()); }
    else if state==Change::Asking { emit(state,c.cli_note()); }
    else if state.priority()<=2 || state==Change::Running && c.working() {
        emit(state,if state.priority()==1 || c.subject.is_empty() { &c.status } else { &c.subject });
    }
}

pub(super) fn activity(app:&App) -> [usize;3] {
    let mut counts=[0;3];
    for c in std::iter::once(&app.chat).chain(&app.sessions.others) {
        task_states(c,|state,_|if let Some(n)=counts.get_mut(state.rank()) { *n+=1; });
        // 上一条回复还没看、又在跑新的一轮：两样都要看得到。
        if c.working() && c.display(false)==Change::Unread { counts[2]+=1; }
    }
    counts
}

pub(super) fn progress() {
    sidebar::redraw();
    sidebar::monitor::invalidate();
    settle_soon();
}

/// 正在借用会话时也会走到这里，分栏、改动栏和「另一栏」等这条消息处理完再更新。
/// 窗口还没建好时不发，免得消息落空后再也不更新。
pub(super) fn settle_soon() {
    let frame=screens::frame();
    if frame.is_invalid() { return }
    if !SETTLING.replace(true) && unsafe { PostMessageW(Some(frame),SETTLED,WPARAM(0),LPARAM(0)) }.is_err() { SETTLING.set(false); }
}

const SETTLED:u32=WM_APP+53;
thread_local! { static SETTLING:Cell<bool>=const { Cell::new(false) }; }

/// 按设置的期限，对所有项目、所有主会话统一自动归档。
/// 运行中、待审批、有未发草稿或已置顶的不收。返回本次归档条数。
/// 删除会话后，各栏撤销关闭记录与内存副本里的同一会话一并清掉，快捷键与撤销都不会再找回。
/// 正在调用的那一栏已借出，由调用方自己清。
pub(super) fn forget_recent(space:&Path,agent:&str,id:&str) {
    DESKS.with_borrow(|ds|for d in ds {
        for cell in &d.apps {
            if let Ok(mut a)=cell.try_borrow_mut() { a.forget_recent(space,agent,id); }
        }
    });
}

/// 同一会话有了更新的关闭结果，其他栏内存里的旧撤销副本作废。
pub(super) fn forget_copies(space:&Path,agent:&str,id:&str,listed:bool) {
    DESKS.with_borrow(|ds|for d in ds {
        for cell in &d.apps {
            if let Ok(mut a)=cell.try_borrow_mut() { a.forget_copies(space,agent,id,listed); }
        }
    });
}

pub(super) fn auto_archive()->usize {
    let days=sidebar::archive_days();
    if days==0 { return 0 }
    let now=restore::catalog::now();
    let mut n=restore::catalog::sweep(days,now);
    DESKS.with_borrow(|ds|for d in ds {
        for cell in &d.apps {
            let Ok(mut a)=cell.try_borrow_mut() else { continue };
            let count=a.auto_archive(days,now);
            if count>0 { unsafe { let _=InvalidateRect(Some(a.hwnd),None,false); } }
            n+=count;
        }
    });
    if n>0 { notify(); }
    n
}
pub(super) fn notify() { restore::changed(); progress(); }

/// 不属于任何一组窗口时视为单栏；否则只有「左右对话分屏」时每栏独占窗口。
pub(super) fn single_column(hwnd:HWND)->bool { owner(hwnd).is_none() || !splitter::paired() }

fn owner(hwnd:HWND) -> Option<(Rc<Desk>,usize)> {
    DESKS.with_borrow(|desks|desks.iter().find_map(|d|d.panes.iter().position(|p|p.hwnd==hwnd).map(|i|(d.clone(),i))))
}

// Win32 的焦点和文本消息允许重入。只借用收到消息的栏，不跨系统调用锁住整个项目列表。
pub(super) fn with_app<T>(hwnd:HWND,f:impl FnOnce(&mut App)->T) -> Option<T> {
    let (desk,i)=owner(hwnd)?;
    let mut app=desk.apps[i].try_borrow_mut().ok()?;
    Some(f(&mut app))
}

pub(super) fn other_pane<T>(hwnd:HWND,f:impl FnOnce(&App)->T) -> Option<T> {
    let (desk,i)=owner(hwnd)?;
    let app=desk.apps[1-i].try_borrow().ok()?;
    Some(f(&app))
}

// 只比较仍在执行、且工具明确报告了写入路径的操作。绝不猜测 shell 命令的写入范围。
pub(super) fn edit_warning(a:&App,op:&crate::operation::Operation)->Option<String> {
    if !a.chat.busy || a.chat.replaying || op.state!=crate::operation::State::Running || op.edits.paths.is_empty() { return None }
    let paths=|p:&str|std::path::absolute(a.directory.join(p)).ok().map(|p|key(&p));
    let current=if a.chat.active { &a.reader.history } else { &a.chat.parked.history };
    for file in &op.edits.paths {
        let Some(path)=paths(file) else { continue };
        if current.active_edits().any(|p|paths(p).as_ref()==Some(&path)) { continue }
        let find=|other:&App,c:&chat::Chat|{
            if !c.busy || c.replaying || c.key==a.chat.key { return None }
            let history=if c.active { &other.reader.history } else { &c.parked.history };
            history.active_edits().any(|p|paths(p).as_ref()==Some(&path)).then(||(c.agent(),c.number,other.side))
        };
        let peer=a.sessions.others.iter().find_map(|c|find(a,c))
            .or_else(||other_pane(a.hwnd,|b|std::iter::once(&b.chat).chain(&b.sessions.others).find_map(|c|find(b,c))).flatten());
        if let Some((agent,number,side))=peer {
            let tr=crate::language::tr;
            let warning=format!("{}{} #{} {} {}{agent} #{number} {} {file}",screens::seat(a.side," "),a.chat.agent(),a.chat.number,tr("与","and"),screens::seat(side," "),tr("正在同时修改","are both editing"));
            sidebar::note(&warning,sidebar::Tone::Warn);
            return Some(warning)
        }
    }
    None
}

pub(super) fn shared_client(dir:&Path) -> Option<Client> {
    DESKS.with_borrow(|desks|desks.iter().flat_map(|d|&d.apps).find_map(|a|a.try_borrow().ok()?.fork_client(dir)))
}

fn open_desk(dir:&Path,gfx:Rc<Gfx>) -> Result<usize> {
    let id=key(dir);
    if let Some(index)=DESKS.with_borrow(|list|list.iter().position(|d|key(&d.dir)==id)) { return Ok(index) }
    let fonts=if let Some(desk)=current() { desk.apps[0].borrow().fonts.clone() } else { Rc::new(Fonts::new()?) };
    // 通用对话与主工作树共用实际目录，但各自是一组独立的窗口和会话。
    let real=projects::real(dir);
    let (left,a)=Pane::create(screens::host(0),0,gfx.clone(),fonts.clone(),real)?;
    let (right,b)=match Pane::create(screens::host(1),1,gfx,fonts,real) {
        Ok(pair)=>pair,
        Err(e)=>{ unsafe { let _=DestroyWindow(left.hwnd); } return Err(e) }
    };
    let (mut a,mut b)=(a,b);
    a.space=dir.into();
    b.space=dir.into();
    b.sessions.highest=a.sessions.highest.clone();
    b.chat.number=a.next_number();
    let desk=Desk { dir:dir.into(),panes:[left,right],apps:[RefCell::new(a),RefCell::new(b)],last:[Cell::new(left.draft),Cell::new(right.draft)],side:Cell::new(None),lead:Cell::new(None),visiting:Cell::new(false),home:RefCell::new(projects::linked_primary(real)) };
    Ok(DESKS.with_borrow_mut(|list| { list.push(Rc::new(desk)); list.len()-1 }))
}

fn activate(dir:&Path) -> Result<()> { panes::open(dir,None) }

/// 两栏各垫一条选好的第一家，露出来时不会冒出没选的那家。不算用户开的，有了真的会话就让开。
fn bed(desk:&Desk) { for app in &desk.apps { app.borrow_mut().start_as(sessions::starters()[0]); } }

/// 这棵工作树里有关掉的旧会话。
fn closed_before(desk:&Desk)->bool {
    let mut known=false;
    restore::catalog::each(|e|known|=key(&e.space)==key(&desk.dir));
    known
}

/// 旧会话一条都没开着，写明它们在哪里。
fn point_to_closed(desk:&Desk) {
    if !closed_before(desk) || desk.apps.iter().any(|a|a.borrow().used()>0) { return }
    for app in &desk.apps { app.borrow_mut().info=crate::language::tr("以前的会话都关了，在左侧「会话」里能重新打开","Earlier chats are closed. Reopen them from Chats on the left").into(); }
}

/// 第一次打开的项目，先开好用户选的那几家。两栏并排时最后一家放右栏，别的都在左栏。
/// 以前聊过、标签都关了的不另开一批，只留垫着的那条。
fn stock(desk:&Desk) {
    if closed_before(desk) { bed(desk); point_to_closed(desk); return }
    let mut left=sessions::starters();
    let right=if screens::gathered() || left.len()<2 { Vec::new() } else { left.split_off(left.len()-1) };
    let [mut a,mut b]=desk.apps.each_ref().map(RefCell::borrow_mut);
    // 编号跟着标签从左到右排，右栏的最后编。
    a.sessions.highest.update(|n|n-1);
    a.preset(&left,prefers_cli());
    b.chat.number=b.next_number();
    if right.is_empty() { b.start_as(left[0]); } else { b.preset(&right,prefers_cli()); }
}

/// 这棵工作树里的会话最近一次用是什么时候，没有聊过的为空。
fn last_used(dir:&Path)->Option<u64> {
    let id=key(dir);
    let desk=DESKS.with_borrow(|ds|ds.iter().find(|d|key(&d.dir)==id).cloned())?;
    desk.apps.iter().filter_map(|a|{ let a=a.try_borrow().ok()?; (0..=a.sessions.others.len()).map(|i|a.slot(i)).filter(|c|!c.marks.archived && a.filled(c)).map(|c|c.activity.get()).max() }).max()
}

pub(super) fn remember(hwnd:HWND,focus:HWND) {
    if let Some((d,side))=owner(hwnd) { panes::remember(&d,side,focus); }
}

#[derive(Clone,Copy)]
struct Pane {
    hwnd: HWND,
    search: HWND,
    draft: HWND,
    answer: HWND,
    /// BTW 输入框：Enter 只发给 BTW，Esc 只收起抽屉。
    btw: HWND,
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum SearchState { Idle, Scanning, Waiting }

impl Pane {
    fn create(parent:HWND,side:usize,gfx:Rc<Gfx>,fonts:Rc<Fonts>,dir:&Path) -> Result<(Self,App)> {
        let hwnd=unsafe {
            CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP|WS_EX_ACCEPTFILES,w!("DecklineWorkbenchPane"),w!(""),
                WS_CHILD|WS_CLIPCHILDREN|WS_CLIPSIBLINGS,0,0,1,1,Some(parent),None,Some(GetModuleHandleW(None)?.into()),None)?
        };
        let mut app=match App::pane(hwnd,side,gfx,fonts,dir.into()) {
            Ok(app)=>app,
            Err(e)=>{ unsafe { let _=DestroyWindow(hwnd); } return Err(e) }
        };
        app.switch(true);
        if !cfg!(test) { attachments::drop_target::register(hwnd); }
        let pane=Self { hwnd,search:app.search.hwnd,draft:app.draft.hwnd,answer:app.answer.hwnd,btw:app.btw_edit.hwnd };
        Ok((pane,app))
    }

    fn search_idle(&self)->SearchState {
        with_app(self.hwnd,|app|{
            let Some(reader)=app.reading().filter(|r|r.searching()) else { return SearchState::Idle };
            if let Some(found)=reader.search_slice() {
                if !found { app.info=tr("正文中没有找到，折叠内容请先展开","Not found in the text. Expand folded parts first").into(); }
                unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
                SearchState::Idle
            } else if reader.waiting_for_output() { SearchState::Waiting }
            else { SearchState::Scanning }
        }).unwrap_or(SearchState::Idle)
    }

    fn key(&self,msg:&mut MSG,ctrl:bool,shift:bool) -> bool {
        let Self { hwnd,search,draft,answer,btw }=*self;
        if ![search,draft,answer,btw].contains(&msg.hwnd) || commands::composing(msg.hwnd) { return false }
        if msg.hwnd==btw {
            unsafe {
                match msg.wParam.0 {
                    0x0d if !shift && !ctrl=>{
                        if msg.lParam.0&(1<<30)==0 { SendMessageW(hwnd,BTW_SUBMIT,None,None); }
                        return true
                    }
                    0x41 if ctrl=>{ SendMessageW(btw,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); return true }
                    // Esc 与 Ctrl+B 交给本栏：只收起抽屉，不碰主输入框与排队。
                    0x1b=>msg.hwnd=hwnd,
                    0x42 if ctrl=>msg.hwnd=hwnd,
                    _=>{}
                }
            }
            return false
        }
        if msg.hwnd==draft && ctrl && matches!(msg.wParam.0,89|90) {
            return with_app(hwnd,|a|{
                a.draft.undo(shift || msg.wParam.0==89);
                a.sync_blocks();
                a.sync_draft_badge();
                restore::changed();
                unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            }).is_some()
        }
        if ctrl && matches!(msg.wParam.0,8|46) {
            return with_app(hwnd,|a|{
                if msg.hwnd==draft && a.delete_marker(msg.wParam.0==8) { return }
                let edit=if msg.hwnd==draft { &a.draft } else if msg.hwnd==answer { &a.answer } else { &a.search };
                edit.delete_word(msg.wParam.0==46);
            }).is_some()
        }
        if ctrl && matches!(msg.wParam.0,37|39) {
            return with_app(hwnd,|a|{
                let edit=if msg.hwnd==draft { &a.draft } else if msg.hwnd==answer { &a.answer } else { &a.search };
                edit.word(msg.wParam.0==39,shift);
            }).is_some()
        }
        unsafe {
            if msg.hwnd==draft {
                let key=msg.wParam.0;
                if matches!(key,9|13|27|38|40) && !shift {
                    if !ctrl && with_app(hwnd,|a|a.commands_visible())==Some(true) {
                        if key!=13 || msg.lParam.0&(1<<30)==0 { SendMessageW(hwnd,COMMAND_KEY,Some(msg.wParam),None); }
                        return true
                    }
                }
                if key==0x56 && ctrl || key==0x2d && shift {
                    SendMessageW(hwnd,PASTE,None,None);
                    return true
                }
                if matches!(key,8|0x2e) && !ctrl && with_app(hwnd,|a|a.delete_marker(key==8))==Some(true) {
                    let _=InvalidateRect(Some(hwnd),None,false);
                    return true
                }
            }
            match msg.wParam.0 {
                0x0d if msg.hwnd==draft && !shift => {
                    // 只接收第一次按下。菜单确认后焦点可能已经落到另一栏。
                    if msg.lParam.0&(1<<30)==0 { SendMessageW(hwnd,SUBMIT,None,None); }
                    return true
                }
                0x41 if ctrl => { SendMessageW(msg.hwnd,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); return true }
                0x0d if msg.hwnd==answer && !shift && !ctrl=>{
                    if msg.lParam.0&(1<<30)==0 { SendMessageW(hwnd,WM_KEYDOWN,Some(msg.wParam),Some(msg.lParam)); }
                    return true
                }
                38|40 if msg.hwnd==answer && GetWindowTextLengthW(answer)==0=>msg.hwnd=hwnd,
                0x09 if ctrl => msg.hwnd=hwnd,
                0x09 => {
                    let next=if msg.hwnd!=search && IsWindowVisible(search).as_bool() { search } else if IsWindowVisible(answer).as_bool() { answer } else if IsWindowVisible(draft).as_bool() { draft } else { hwnd };
                    let _=SetFocus(Some(next));
                    return true
                }
                0x23 if msg.hwnd==draft && GetWindowTextLengthW(draft)==0 && with_app(hwnd,|a|a.reader.fresh)==Some(true)=>msg.hwnd=hwnd,
                0x1b | 0x72 => msg.hwnd=hwnd,
                0x0d if msg.hwnd==search => msg.hwnd=hwnd,
                0x42 if ctrl => msg.hwnd=hwnd,
                0x46 | 0x4f if ctrl => msg.hwnd=hwnd,
                _=>{}
            }
        }
        false
    }
}


// 即使系统只发恢复通知，或某栏正被重入借用，睡眠前排队的消息也不能自动发出。
fn power(event:u32) {
    let suspend=event==PBT_APMSUSPEND;
    if !suspend && !matches!(event,PBT_APMRESUMEAUTOMATIC|PBT_APMRESUMESUSPEND|PBT_APMRESUMECRITICAL) { return }
    if !suspend {
        sidebar::refresh_usage();
        crate::bridge::window(sidebar::main_frame());
        crate::bridge::control(crate::wire::Action::Status);
    }
    POWER_EPOCH.set(POWER_EPOCH.get().wrapping_add(1));
    DESKS.with_borrow(|desks|for desk in desks {
        for cell in &desk.apps {
            let Ok(mut app)=cell.try_borrow_mut() else { continue };
            let a=&mut *app;
            for c in std::iter::once(&mut a.chat).chain(&mut a.sessions.others) {
                c.pause_queue();
                if suspend && !c.busy && !c.disconnected && let Some(s)=&mut c.claude && s.started() {
                    if s.hosted && s.project.as_ref().is_some_and(|p|p.resume) { c.client=None; }
                    s.sleep();
                    if s.asleep() { c.status=crate::language::tr("已休眠，发送时恢复","Asleep. Send a message to resume.").into(); }
                }
            }
            unsafe { let _=InvalidateRect(Some(a.hwnd),None,false); }
        }
    });
    notify();
}

const IDLE:usize=81;

fn sleep_background(now:Instant) {
    let mut changed=false;
    DESKS.with_borrow(|ds|for d in ds {
        for cell in &d.apps {
            let Ok(mut a)=cell.try_borrow_mut() else { continue };
            let app=&mut *a;
            let shown=foreground(app.hwnd);
            for c in std::iter::once(&mut app.chat).chain(&mut app.sessions.others) {
                c.rest_cli(now,shown);
                if c.active && shown { if c.finished.is_some() { c.finished=Some(now); } continue }
                if c.finished.is_some_and(|t|now.saturating_duration_since(t).as_secs()>=900) && c.sleep_if_idle() {
                    changed=true;
                    unsafe { let _=InvalidateRect(Some(app.hwnd),None,false); }
                }
            }
        }
    });
    if changed { notify(); }
}

/// 更新前放开闲着的会话，下次发送时自动接回。只要有一条在忙就都不动，这次先不更新。
fn release_clients(codex:bool) {
    DESKS.with_borrow(|ds|{
        let apps=ds.iter().flat_map(|d|&d.apps).map(|a|a.try_borrow_mut()).collect::<std::result::Result<Vec<_>,_>>();
        let Ok(mut apps)=apps else { return };
        let mine=|c:&&mut chat::Chat|if codex { c.claude.is_none() && c.gemini.is_none() } else { c.claude.is_some() };
        let mut all=apps.iter_mut().flat_map(|a|{ let a=&mut **a; std::iter::once(&mut a.chat).chain(&mut a.sessions.others) }).filter(mine).collect::<Vec<_>>();
        if all.iter().any(|c|c.busy || c.stopping || c.loading || c.queued() || c.relay.live() || c.tasks.pending().is_some() || c.terminal.as_ref().is_some_and(|t|t.in_use())) { return }
        for c in &mut all { if let Some(t)=&mut c.terminal { t.close(); } if codex { c.client=None; } else { c.sleep_if_idle(); } }
    });
}

fn in_flight()->(usize,bool) {
    DESKS.with_borrow(|ds|{
        let mut count=0;
        let mut hold=false;
        for d in ds {
            for cell in &d.apps {
                let Ok(a)=cell.try_borrow() else { return (count,true) };
                for c in std::iter::once(&a.chat).chain(&a.sessions.others) {
                    if c.busy || c.agents>0 || c.stopping || c.local_request().is_some() { count+=1; }
                    hold|=c.relay.live() || c.loading || c.listing || c.terminal.is_some();
                }
            }
        }
        (count,hold)
    })
}

/// 这一栏收在后面看不见。
pub(super) fn covered(hwnd:HWND)->bool { screens::covered(hwnd) }

/// 正在退出，不再打开新的 CLI。
pub(super) fn leaving()->bool { unsafe { !GetPropW(sidebar::main_frame(),w!("Deckline.Closing")).is_invalid() } }

/// 让所有打开的 CLI 收尾，返回是否还要再等。最多等 5 秒，之后照常退出。停在 CLI 那一面的，重开工作台时回到 CLI。
fn hand_back()->bool {
    thread_local! { static SINCE:Cell<Option<Instant>>=const { Cell::new(None) }; }
    let open=DESKS.with_borrow(|ds|{
        let mut open=false;
        for cell in ds.iter().flat_map(|d|&d.apps) {
            let Ok(mut a)=cell.try_borrow_mut() else { return true };
            let a=&mut *a;
            for c in std::iter::once(&mut a.chat).chain(&mut a.sessions.others) {
                c.cli_wait|=c.shows_cli();
                if let Some(t)=&mut c.terminal { t.close(); open=true; }
            }
        }
        open
    });
    let since=SINCE.get().unwrap_or_else(Instant::now);
    let wait=open && since.elapsed().as_secs()<5;
    SINCE.set(wait.then_some(since));
    wait
}

const CLOSE_HINT:usize=494;
const CLOSE_WAIT:usize=495;
const QUIT_HINT:usize=496;

extern "system" fn frame_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,frame_event) }

fn frame_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM) -> LRESULT {
    if msg>=0xc000 && msg==unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) } {
        sidebar::taskbar_ready();
        return LRESULT(0)
    }
    if msg==WM_NCDESTROY { screens::release_backdrop(hwnd); }
    if let Some(r)=chrome::event(hwnd,msg,wp,lp) { return r }
    unsafe {
        if let Some(result)=screens::dock::event(hwnd,msg,wp,lp) { return result }
        match msg {
            SETTLED=>{
                SETTLING.set(false);
                columns::follow();
                panes::refresh_peer();
                changes::follow();
                chrome::refresh();
                return LRESULT(0)
            }
            crate::bridge::NOTICE=>{
                use crate::language::tr;
                match wp.0 {
                    0=>{
                        crate::bridge::restore(relay::resume_parked);
                        sidebar::refresh_usage();
                        // 首屏或断线期间跳过的模型预读在握手后补上，不发送草稿。
                        if let Some(pair)=panes::visible() {
                            for pane in pair { let _=InvalidateRect(Some(pane.hwnd),None,false); }
                        }
                    }
                    1=>{
                        let message=crate::bridge::unavailable();
                        sidebar::error(message);
                        if let Some(panes)=panes::visible() { feedback(panes[0].hwnd,message); }
                    }
                    2=>sidebar::error(tr("无法启动同目录的 deckline-host.exe","Cannot start deckline-host.exe in this folder")),
                    7=>{
                        let message=crate::bridge::legacy_hint();
                        sidebar::error(message);
                        if let Some(panes)=panes::visible() { feedback(panes[0].hwnd,message); }
                    }
                    crate::bridge::CLOSED=>{
                        let _=KillTimer(Some(hwnd),CLOSE_WAIT);
                        let _=DestroyWindow(hwnd);
                    }
                    6=>{
                        let _=RemovePropW(hwnd,w!("Deckline.Closing"));
                        let _=EnableWindow(hwnd,true);
                        sidebar::error(tr("后台连接中断，无法确认是否已全部停止","Connection lost. Shutdown could not be confirmed."));
                    }
                    5=>DESKS.with_borrow(|ds|for d in ds { for cell in &d.apps {
                        if let Ok(mut a)=cell.try_borrow_mut() {
                            a.chat.woken=true;
                            for c in &mut a.sessions.others { c.woken=true; }
                            SetTimer(Some(a.hwnd),chat::POLL,16,None);
                        }
                    }}),
                    _=>{}
                }
            }
            WM_MOVE=>{ crate::bridge::window(hwnd); }
            WM_TIMER if wp.0==CLOSE_HINT=>{
                let _=KillTimer(Some(hwnd),CLOSE_HINT);
                let _=PostMessageW(Some(hwnd),WM_CLOSE,WPARAM(1),LPARAM(0));
            }
            WM_TIMER if wp.0==QUIT_HINT=>{
                let _=KillTimer(Some(hwnd),QUIT_HINT);
                let _=PostMessageW(Some(hwnd),crate::bridge::QUIT,WPARAM(1),LPARAM(0));
            }
            WM_TIMER if wp.0==CLOSE_WAIT=>{ let _=DestroyWindow(hwnd); }
            WM_CLOSE|crate::bridge::QUIT=>{
                use crate::{bridge,language::tr,wire::Action};
                if !IsWindowEnabled(hwnd).as_bool() { return LRESULT(0) }
                if !changes::confirm_exit(hwnd,msg,wp) {
                    let _=RemovePropW(hwnd,w!("Deckline.Closing"));
                    return LRESULT(0)
                }
                let _=SetPropW(hwnd,w!("Deckline.Closing"),Some(HANDLE(1 as _)));
                let (count,hold)=in_flight();
                if !cfg!(test) && msg==WM_CLOSE && relay::writing() {
                    // 已经由用户确认的本地写入要先收到回读结果，不能把写线程当成可重放消息。
                    SetTimer(Some(hwnd),CLOSE_HINT,150,None);
                    return LRESULT(0)
                }
                if !cfg!(test) && msg==WM_CLOSE && wp.0==0 && count>0 {
                    let hint=tr("仍有 {n} 个 AI 任务在后台继续运行，重开工作台即可接管","{n} AI task(s) continue in the background. Reopen to resume.").replace("{n}",&count.to_string());
                    sidebar::error(&hint);
                    if let Some(panes)=panes::visible() { feedback(panes[0].hwnd,&hint); }
                    let _=SetWindowTextW(hwnd,&windows::core::HSTRING::from(hint));
                    if SetTimer(Some(hwnd),CLOSE_HINT,1200,None)!=0 { return LRESULT(0) }
                }
                // 开着的 CLI 先交还会话，刚说过的话才会留在聊天记录里。
                if !cfg!(test) && hand_back() {
                    if let Some(panes)=panes::visible() { feedback(panes[0].hwnd,tr("正在从 CLI 接回会话，随后退出","Resuming from the CLI, then closing.")); }
                    SetTimer(Some(hwnd),if msg==WM_CLOSE { CLOSE_HINT } else { QUIT_HINT },150,None);
                    return LRESULT(0)
                }
                if !cfg!(test) && let Err(e)=restore::save() {
                    let detail=match e.kind() {
                        std::io::ErrorKind::AlreadyExists=>tr("另一个工作台已更新保存记录，本窗口不会覆盖它。","Another workbench updated the saved state. This window will not overwrite it."),
                        std::io::ErrorKind::WouldBlock=>tr("附件仍在读取或保存文件正被使用，请稍后再试。","Attachments are still loading or the save file is in use. Try again later."),
                        _=>tr("工作现场未能保存。请先备份未发草稿。","The workspace could not be saved. Back up unsent drafts first."),
                    };
                    let message=windows::core::HSTRING::from(format!("{detail}\n{e}\n{}",tr("仍要关闭并放弃本窗口的未保存更改吗？","Close anyway and discard this window's unsaved changes?")));
                    if MessageBoxW(Some(hwnd),&message,w!("Deckline"),MB_YESNO|MB_ICONWARNING|MB_DEFBUTTON2)!=IDYES {
                        let _=RemovePropW(hwnd,w!("Deckline.Closing"));
                        return LRESULT(0)
                    }
                }
                if cfg!(test) { return DefWindowProcW(hwnd,msg,wp,lp) }
                let _=KillTimer(Some(hwnd),CLOSE_HINT);
                if msg==bridge::QUIT {
                    if !bridge::control(Action::ShutdownAll) {
                        let _=RemovePropW(hwnd,w!("Deckline.Closing"));
                        sidebar::error(tr("后台未连接，无法确认任务已停止","Host unavailable. Shutdown unconfirmed."));
                        return LRESULT(0)
                    }
                    bridge::quitting();
                    sidebar::error(tr("正在停止全部后台任务…","Stopping all background tasks…"));
                } else {
                    bridge::leaving();
                    bridge::control(Action::Hold(hold));
                    if !bridge::control(Action::Detach(relay::park())) || SetTimer(Some(hwnd),CLOSE_WAIT,if bridge::busy() {1500} else {600},None)==0 {
                        let _=DestroyWindow(hwnd);
                        return LRESULT(0)
                    }
                }
                let _=EnableWindow(hwnd,false);
                return LRESULT(0)
            }
            WM_QUERYENDSESSION=>{ if !cfg!(test) { let _=restore::save(); } return LRESULT(1) }
            // 注销、关机或安装包升级，上面已经存好，直接退出。
            WM_ENDSESSION if wp.0!=0=>{
                crate::bridge::leaving();
                let _=DestroyWindow(hwnd);
                return LRESULT(0)
            }
            WM_DESTROY => { screens::finish(); PostQuitMessage(0); }
            WM_TIMER if wp.0==IDLE=>{ sleep_background(Instant::now()); auto_archive(); }
            updates::RELEASE=>release_clients(wp.0==1),
            updates::DONE=>for pane in DESKS.with_borrow(|ds|ds.iter().flat_map(|d|d.panes).collect::<Vec<_>>()) { with_app(pane.hwnd,App::cli_pending); },
            WM_TIMER if wp.0==restore::CHECKPOINT=>restore::tick(),
            WM_TIMER if wp.0==revive::RETRY=>revive::tick(),
            revive::REVIVE if wp.0==1=>if let Some(text)=health::warning() { sidebar::note(&text,sidebar::Tone::Warn); },
            revive::REVIVE | WM_DWMCOMPOSITIONCHANGED=>revive::request(),
            WM_SIZE => screens::size_changed(hwnd,wp.0==SIZE_MINIMIZED as usize),
            WM_SETFOCUS => screens::focus(hwnd),
            WM_POWERBROADCAST=>{
                power(wp.0 as u32);
                if !cfg!(test) && wp.0 as u32==PBT_APMSUSPEND && restore::save().is_err() { sidebar::error(tr("休眠前未能保存，草稿仍在当前窗口","Could not save before sleep. Drafts are still in this window")); }
                return LRESULT(1)
            }
            WM_ACTIVATEAPP if wp.0==0=>{ sidebar::monitor::close(); return DefWindowProcW(hwnd,msg,wp,lp) }
            WM_ACTIVATE if wp.0&0xffff!=0=>{
                crate::bridge::window(hwnd);
                revive::check();
                sidebar::activated();
                screens::activated(hwnd);
                sidebar::redraw();
                return DefWindowProcW(hwnd,msg,wp,lp)
            }
            WM_GETMINMAXINFO => {
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize=screens::minimum(hwnd);
            }
            screens::PICK|screens::JOIN|WM_DISPLAYCHANGE|WM_SETTINGCHANGE=>{
                if msg==WM_SETTINGCHANGE { sidebar::system_motion_changed(); sidebar::sync_theme(); }
                screens::command(hwnd,msg);
            }
            WM_DPICHANGED => {
                let r=&*(lp.0 as *const RECT);
                let _=SetWindowPos(hwnd,None,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOZORDER|SWP_NOACTIVATE);
                let _=screens::resize();
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
        LRESULT(0)
    }
}

fn build() -> Result<(HWND,[Pane;2])> {
    unsafe {
        let instance=GetModuleHandleW(None)?.into();
        let cursor=LoadCursorW(None,IDC_ARROW)?;
        let classes:[(_,WNDPROC);3]=[(w!("DecklineWorkbench"),Some(frame_proc)),(w!("DecklineWorkbenchPane"),Some(proc)),(w!("DecklineSecond"),Some(screens::second_proc))];
        for (name,handler) in classes {
            RegisterClassW(&WNDCLASSW { style:CS_DBLCLKS,lpfnWndProc:handler,hInstance:instance,hCursor:cursor,lpszClassName:name,..Default::default() });
        }
        let scale=GetDpiForSystem() as f32/96.;
        let mut area=RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA,0,Some((&mut area as *mut RECT).cast()),SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
        let width=((1440.*scale) as i32).min(area.right-area.left);
        let height=((900.*scale) as i32).min(area.bottom-area.top);
        // 不裁掉子窗口所在的区域：几栏同时挪动时位置和大小不是同一瞬间生效，缝隙里要露出窗口自己的底色，不能是后面的软件。
        let frame=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,w!("DecklineWorkbench"),w!("Deckline"),WS_OVERLAPPEDWINDOW,
            area.left+(area.right-area.left-width)/2,area.top+(area.bottom-area.top-height)/2,width,height,None,None,Some(instance),None)?;
        if let Some(id)=crate::isolation()? {
            SetPropW(frame,w!("Deckline.Isolated"),Some(HANDLE(1 as _)))?;
            SetPropW(frame,&id,Some(HANDLE(1 as _)))?;
        }
        screens::caption(frame);
        screens::start(frame);
        splitter::install(frame);
        let gfx=App::device()?;
        screens::backdrop(frame,&gfx);
        let dir=crate::codex::workspace().map_err(|_|windows::core::Error::from_thread())?;
        open_desk(&dir,gfx)?;
        screens::resize()?;
        Ok((frame,current().unwrap().panes))
    }
}

// 滚轮按指针位置分配，保留多行输入框自己的滚动，不改变键盘焦点。
fn wheel(panes:&[Pane;2],lp:LPARAM) -> Option<HWND> {
    let point=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
    unsafe {
        for pane in panes.iter().filter(|p|!screens::hidden(p.hwnd)) {
            for target in [pane.draft,pane.answer,pane.hwnd] {
                let mut rect=RECT::default();
                if GetWindowLongW(target,GWL_STYLE) as u32 & WS_VISIBLE.0!=0 && GetWindowRect(target,&mut rect).is_ok() && PtInRect(&rect,point).as_bool() {
                    return Some(target)
                }
            }
        }
    }
    None
}

fn wheel_target(panes:&[Pane;2],lp:LPARAM) -> Option<HWND> {
    if let Some(panel)=sidebar::monitor::window() && unsafe { WindowFromPoint(POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 }) }==panel { return Some(panel) }
    if !separated() { return sidebar::wheel_target(lp).or_else(||wheel(panes,lp)) }
    // 两个顶层窗口可被拖到同一块屏幕，重叠时只滚动指针下实际可见的窗口。
    unsafe {
        let hit=WindowFromPoint(POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 });
        if let Some(bar)=sidebar::window() && (bar==hit || IsChild(bar,hit).as_bool()) { return Some(bar) }
        for pane in panes {
            if hit==pane.draft || hit==pane.answer { return Some(hit) }
            if hit==pane.hwnd || hit==pane.search { return Some(pane.hwnd) }
        }
        None
    }
}

fn shutdown() {
    changes::shutdown();
    center::shutdown();
    skills::dismiss();
    sidebar::finder::dismiss();
    restore::reset();
    sidebar::shutdown();
    let decks=DESKS.with_borrow_mut(std::mem::take);
    panes::reset();
    if !cfg!(test) { return }
    for d in &decks {
        for cell in &d.apps {
            let app=&mut *cell.borrow_mut();
            for chat in std::iter::once(&mut app.chat).chain(&mut app.sessions.others) {
                if let Some(session)=&mut chat.claude { session.begin_shutdown(); }
                if let Some(session)=&chat.gemini { session.stop(); }
            }
        }
    }
    let limit=Instant::now()+std::time::Duration::from_millis(8200);
    for d in decks {
        for cell in &d.apps {
            let mut app=cell.borrow_mut();
            for chat in &mut app.sessions.others { chat.shutdown(limit); }
            for chat in &mut app.sessions.closed { chat.shutdown(limit); }
            app.chat.shutdown(limit);
        }
    }
}

// 显式启动参数只准备新草稿，绝不自动提交，也不改已有对话的权限。
fn full_draft(text:&str)->Option<usize> {
    if text.trim().is_empty() || text.len()>chat::MAX_HANDOFF { return None }
    let dir=crate::codex::workspace().ok()?;
    let side=0;
    if key(&current()?.dir)!=key(&dir) { panes::open(&dir,Some(side)).ok()?; }
    let pane=panes::visible()?[side];
    with_app(pane.hwnd,|a|{
        if key(&a.directory)!=key(&dir) || !a.create_slot() { return None }
        a.full_thread();
        a.chat.explicit=true;
        a.draft.replace(text);
        a.sync_draft_badge();
        a.info=tr("新建 Codex 完整权限会话，交接草稿尚未发送","New Codex chat with full access. The handoff draft is not sent yet").into();
        notify();
        Some(side)
    })?
}

/// 取一条消息并处理。收到退出消息时返回 false。
fn step(msg:&mut MSG)->bool {
    unsafe {
        let panes=panes::visible().unwrap();
        if !PeekMessageW(msg,None,0,0,PM_NOREMOVE).as_bool() {
            let search=[panes[0].search_idle(),panes[1].search_idle()];
            if search.contains(&SearchState::Scanning) { return true }
            if search.contains(&SearchState::Waiting) {
                // 两栏都没有可继续扫描的正文。等待期间仍可随时处理按键、滚动和窗口消息。
                let _=MsgWaitForMultipleObjectsEx(None,8,QS_ALLINPUT,MWMO_INPUTAVAILABLE);
                return true
            }
        }
        if GetMessageW(msg,None,0,0).0<=0 { return false }
        health::MESSAGE.store(msg.message,std::sync::atomic::Ordering::Relaxed);
        // 组字时由原生编辑框和输入法处理所有按键，包括切栏、待办和工作树快捷键。
        if matches!(msg.message,WM_KEYDOWN|WM_SYSKEYDOWN) && commands::composing(msg.hwnd) {
            let _=TranslateMessage(msg);
            DispatchMessageW(msg);
            return true
        }
        if msg.message==WM_KEYDOWN && msg.wParam.0==27 && (splitter::cancel() || drag::cancel()) { return true }
        if sidebar::open_with::input(msg) || sidebar::finder::input(msg) || skills::input(msg) || changes::input(msg) || center::input(msg) || sidebar::menu::input(msg) || screens::menu_input(msg) { return true }
        sidebar::monitor::outside(msg);
        if msg.message==WM_KEYDOWN && msg.wParam.0==27 && sidebar::monitor::escape() { return true }
        if msg.message==WM_SYSKEYDOWN && msg.wParam.0==VK_DOWN.0 as usize && msg.lParam.0&(1<<29)!=0 {
            sidebar::next_item();
            return true
        }
        let ctrl=GetKeyState(VK_CONTROL.0 as i32)<0;
        let shift=GetKeyState(VK_SHIFT.0 as i32)<0;
        if msg.message==WM_KEYDOWN && ctrl && !shift && msg.wParam.0==VK_OEM_COMMA.0 as usize {
            if msg.lParam.0&(1<<30)==0 { center::toggle(); }
            return true
        }
        // CLI 在前面时按键归它。弹出的菜单、Alt+↓、Ctrl+1/2 和 Ctrl+Shift 加字母除外，后几组 CLI 本来就收不到或分不清。
        if matches!(msg.message,WM_KEYDOWN|WM_SYSKEYDOWN|WM_CHAR) && panes.iter().any(|p|p.hwnd==msg.hwnd)
            && !(msg.message==WM_KEYDOWN && ctrl && match msg.wParam.0 { 0x31|0x32=>!shift,0x43|0x56=>false,0x41..=0x5a=>shift,_=>false })
            && with_app(msg.hwnd,|a|a.cli_visible()).unwrap_or(false) {
            let _=TranslateMessage(msg);
            DispatchMessageW(msg);
            return true
        }
        if msg.message==WM_KEYDOWN {
            // 全部会话。CLI 在前面时按 Ctrl+Shift+P，Ctrl+P 归 CLI。
            if ctrl && msg.wParam.0==0x50 {
                if msg.lParam.0&(1<<30)==0 { let _=sidebar::finder::open(msg.hwnd); }
                return true
            }
            if ctrl && !shift && matches!(msg.wParam.0,0x31|0x32) {
                panes::locate(columns::at(msg.wParam.0-0x31));
                return true
            }
            if ctrl && msg.wParam.0==0xc0 && let Some(pane)=panes.iter().find(|p|[p.hwnd,p.draft].contains(&msg.hwnd)) {
                if msg.lParam.0&(1<<30)==0 { with_app(pane.hwnd,App::toggle_cli); }
                let _=InvalidateRect(Some(pane.hwnd),None,false);
                return true
            }
            if ctrl && matches!(msg.wParam.0,78|84|87)
                && let Some(pane)=panes.iter().find(|p|[p.hwnd,p.draft,p.search,p.answer,p.btw].contains(&msg.hwnd)) {
                let hwnd=if msg.wParam.0==87 { pane.hwnd } else { columns::home(pane.hwnd) };
                if msg.lParam.0&(1<<30)==0 {
                    with_app(hwnd,|a|{
                        match msg.wParam.0 {
                            87=>a.close_slot(a.sessions.active),
                            84 if shift=>a.reopen_tab(),
                            _=>{ a.add_agent(a.chat.agent(),a.sessions.mode); }
                        }
                        restore::changed();
                    });
                    let _=InvalidateRect(Some(hwnd),None,false);
                }
                return true
            }
            if sidebar::key_down(msg,ctrl) || panes.iter().any(|pane|pane.key(msg,ctrl,shift)) { return true }
        }
        if msg.message==WM_MOUSEWHEEL {
            let Some(target)=wheel_target(&panes,msg.lParam) else { return true };
            msg.hwnd=panes.iter().find(|p|p.draft==target && with_app(p.hwnd,|a|!a.draft.overflow()).unwrap_or(false)).map_or(target,|p|p.hwnd);
        }
        if msg.message==WM_CHAR && msg.wParam.0==127 { return true }
        let _=TranslateMessage(msg);
        DispatchMessageW(msg);
        true
    }
}

pub fn run() -> Result<()> {
    unsafe {
        let _=SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        windows::Win32::System::Ole::OleInitialize(None)?;
        let (frame,_)=build()?;
        SetTimer(Some(frame),IDLE,60000,None);
        sidebar::install(frame)?;
        // 自带的团队说明跟着界面语言走，要等侧栏读出语言以后再对。
        crate::kit::sync();
        health::watch(frame);
        let mut side=restore::start(frame);
        auto_archive();
        crate::bridge::start(frame);
        updates::start(frame);
        center::watch_skills();
        let mut args=std::env::args_os().skip(1);
        let mut path=args.next();
        if path.as_deref()==Some(std::ffi::OsStr::new("--codex-full-draft")) {
            path=None;
            if let Some(selected)=args.next().and_then(|s|full_draft(&s.to_string_lossy())) { side=selected; }
            else { sidebar::error(tr("未能创建交接草稿，请核对当前项目","Could not create the handoff draft. Check the current project")); }
        }
        let panes=panes::visible().unwrap();
        panes::show(side,false);
        columns::settle();
        screens::resize()?;
        sidebar::refresh();
        if let Some(path)=path { with_app(panes[0].hwnd,|a|a.open(a.hwnd,PathBuf::from(path))); }
        let _=ShowWindow(frame,SW_SHOWNORMAL);
        if let Err(e)=screens::placement::reopen() { sidebar::error(&e.to_string()); }
        let _=SetFocus(Some(panes[side].draft));
        for p in panes { with_app(p.hwnd,App::cli_pending); }
        // 第一次用：入门的团队技能直接放好，打开「开始使用」。
        if sidebar::first_run() { let _=crate::kit::add_skills(); let _=center::open(center::Tab::Start); }
        let mut msg=MSG::default();
        // 单条消息出错只丢这一条，循环继续。
        while crate::fault::caught(||step(&mut msg)).unwrap_or_else(||{ revive::broken(); true }) {}
        shutdown();
        windows::Win32::System::Ole::OleUninitialize();
        Ok(())
    }
}
