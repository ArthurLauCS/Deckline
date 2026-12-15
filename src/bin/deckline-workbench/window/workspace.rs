//! 两栏独立接收输入、计时器和异步结果。布局在单窗和双窗间切换时沿用原来的子窗口。
use super::*;
#[cfg(test)]
mod tests;

mod sidebar;
pub(super) use sidebar::menu::{link_menu,close_menu};
mod handoff;
pub(super) use handoff::transfer;
mod chrome;
pub(super) mod changes;
pub(super) mod skills;
pub(super) mod relay;
pub(super) mod restore;
mod screens;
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
pub(super) use sidebar::{record,Change,seen};
pub(super) use sidebar::{redirect,set_redirect};
pub(super) use sidebar::{new_permission,remember_permission,questions,set_questions};
use std::{cell::Cell,path::Path};
use crate::projects::{self,key};

struct Desk {
    dir:PathBuf,
    panes:[Pane;2],
    apps:[RefCell<App>;2],
    last:[Cell<HWND>;2],
}

thread_local! {
    static DESKS:RefCell<Vec<Rc<Desk>>>=const { RefCell::new(Vec::new()) };
    pub(super) static POWER_EPOCH:Cell<u64>=const { Cell::new(0) };
}

fn current() -> Option<Rc<Desk>> {
    DESKS.with_borrow(|desks|desks.get(panes::view()).cloned())
}

pub(super) fn foreground(hwnd:HWND) -> bool {
    panes::visible().is_none_or(|pair|pair.iter().any(|p|p.hwnd==hwnd)) &&
        !screens::minimized() && !unsafe { IsIconic(GetAncestor(hwnd,GA_ROOT)).as_bool() }
}

pub(super) fn reading(hwnd:HWND,chat:&chat::Chat)->bool {
    !screens::covered(hwnd) && chat.active && !chat.cold && !chat.loading && !chat.menu && !chat.meter.open() && !chat.tasks.open() && foreground(hwnd)
        && unsafe { !IsWindowVisible(hwnd).as_bool() || GetForegroundWindow()==GetAncestor(hwnd,GA_ROOT) }
}

fn task_states(c:&chat::Chat,mut emit:impl FnMut(Change,&str)) {
    let mut blocked=false;
    if !c.stopping {
        if c.relay.needs_decision(c.key) {
            emit(Change::RelayDecision,&c.relay.status().unwrap_or_default());
            blocked=true;
        }
        for (id,label,q) in c.tasks.items() { emit(Change::Request(id,label),q); blocked=true; }
    }
    if blocked { return }
    let detail=if c.subject.is_empty() { &c.status } else { &c.subject };
    if c.unread { emit(Change::Unread,detail); }
    else if c.busy || c.agents>0 { emit(Change::Running,detail); }
}

pub(super) fn activity(app:&App) -> [usize;3] {
    let mut counts=[0;3];
    for c in std::iter::once(&app.chat).chain(&app.sessions.others) {
        task_states(c,|state,_|counts[state.rank()]+=1);
    }
    counts
}

pub(super) fn progress() { sidebar::redraw(); sidebar::monitor::invalidate(); }
pub(super) fn notify() { restore::changed(); progress(); }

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

pub(super) fn shared_client(dir:&Path) -> Option<crate::codex::Client> {
    DESKS.with_borrow(|desks|desks.iter().flat_map(|d|&d.apps).find_map(|a|a.try_borrow().ok()?.fork_client(dir)))
}

fn open_desk(dir:&Path,gfx:Rc<Gfx>) -> Result<usize> {
    let id=key(dir);
    if let Some(index)=DESKS.with_borrow(|list|list.iter().position(|d|key(&d.dir)==id)) { return Ok(index) }
    let fonts=if let Some(desk)=current() { desk.apps[0].borrow().fonts.clone() } else { Rc::new(Fonts::new()?) };
    let (left,a)=Pane::create(screens::host(0),0,gfx.clone(),fonts.clone(),dir)?;
    let (right,b)=match Pane::create(screens::host(1),1,gfx,fonts,dir) {
        Ok(pair)=>pair,
        Err(e)=>{ unsafe { let _=DestroyWindow(left.hwnd); } return Err(e) }
    };
    let desk=Desk { dir:dir.into(),panes:[left,right],apps:[RefCell::new(a),RefCell::new(b)],last:[Cell::new(left.draft),Cell::new(right.draft)] };
    Ok(DESKS.with_borrow_mut(|list| { list.push(Rc::new(desk)); list.len()-1 }))
}

fn activate(dir:&Path) -> Result<()> { panes::open(dir,None) }

pub(super) fn remember(hwnd:HWND,focus:HWND) {
    if let Some((d,side))=owner(hwnd) { panes::remember(&d,side,focus); }
}

#[derive(Clone,Copy)]
struct Pane {
    hwnd: HWND,
    search: HWND,
    draft: HWND,
    answer: HWND,
}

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
        let pane=Self { hwnd,search:app.search.hwnd,draft:app.draft.hwnd,answer:app.answer.hwnd };
        Ok((pane,app))
    }

    fn search_idle(&self) -> bool {
        with_app(self.hwnd,|app| {
            let Some(reader)=app.reading().filter(|r|r.searching()) else { return false };
            if let Some(found)=reader.search_slice() {
                if !found { app.info="正文中没有找到，折叠内容请先展开".into(); }
                unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
            }
            true
        }).unwrap_or(false)
    }

    fn key(&self,msg:&mut MSG,ctrl:bool,shift:bool) -> bool {
        let Self { hwnd,search,draft,answer }=*self;
        if ![search,draft,answer].contains(&msg.hwnd) { return false }
        if ctrl && matches!(msg.wParam.0,37|39) {
            if commands::composing(msg.hwnd) { return false }
            return with_app(hwnd,|a|{
                let edit=if msg.hwnd==draft { &a.draft } else if msg.hwnd==answer { &a.answer } else { &a.search };
                edit.word(msg.wParam.0==39,shift);
            }).is_some()
        }
        if msg.hwnd!=draft && matches!(msg.wParam.0,9|13|27|38|40) && commands::composing(msg.hwnd) { return false }
        unsafe {
            if msg.hwnd==draft {
                let key=msg.wParam.0;
                if matches!(key,9|13|27|38|40) && !shift {
                    if commands::composing(draft) { return false }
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
    POWER_EPOCH.set(POWER_EPOCH.get().wrapping_add(1));
    DESKS.with_borrow(|desks|for desk in desks {
        for cell in &desk.apps {
            let Ok(mut app)=cell.try_borrow_mut() else { continue };
            let a=&mut *app;
            for c in std::iter::once(&mut a.chat).chain(&mut a.sessions.others) {
                c.pause_queue();
                if suspend && !c.busy && !c.disconnected && let Some(s)=&mut c.claude && s.started() {
                    s.sleep();
                    if s.asleep() { c.status="已休眠，发送时恢复".into(); }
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

extern "system" fn frame_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM) -> LRESULT {
    if msg==WM_NCDESTROY { screens::release_backdrop(hwnd); }
    if let Some(r)=chrome::event(hwnd,msg,wp,lp) { return r }
    unsafe {
        if let Some(result)=screens::dock::event(hwnd,msg,wp,lp) { return result }
        match msg {
            WM_CLOSE=>{
                if !changes::confirm_exit(hwnd) { return LRESULT(0) }
                if !cfg!(test) && let Err(e)=restore::save() {
                    let detail=match e.kind() {
                        std::io::ErrorKind::AlreadyExists=>"另一个工作台已更新保存记录，本窗口不会覆盖它。",
                        std::io::ErrorKind::WouldBlock=>"附件仍在读取或保存文件正被使用，请稍后再试。",
                        _=>"工作现场未能保存。请先备份未发草稿。",
                    };
                    let message=windows::core::HSTRING::from(format!("{detail}\n仍要关闭并放弃本窗口的未保存更改吗？"));
                    if MessageBoxW(Some(hwnd),&message,w!("Deckline"),MB_YESNO|MB_ICONWARNING|MB_DEFBUTTON2)!=IDYES { return LRESULT(0) }
                }
                return DefWindowProcW(hwnd,msg,wp,lp)
            }
            WM_QUERYENDSESSION=>{ if !cfg!(test) { let _=restore::save(); } return LRESULT(1) }
            WM_DESTROY => { screens::finish(); PostQuitMessage(0); }
            WM_TIMER if wp.0==IDLE=>sleep_background(Instant::now()),
            WM_TIMER if wp.0==restore::CHECKPOINT=>restore::tick(),
            WM_SIZE => screens::size_changed(hwnd,wp.0==SIZE_MINIMIZED as usize),
            WM_SETFOCUS => screens::focus(hwnd),
            WM_POWERBROADCAST=>{
                power(wp.0 as u32);
                if !cfg!(test) && wp.0 as u32==PBT_APMSUSPEND && restore::save().is_err() { sidebar::error("休眠前未能保存，草稿仍在当前窗口"); }
                return LRESULT(1)
            }
            WM_ACTIVATEAPP if wp.0==0=>{ sidebar::monitor::close(); return DefWindowProcW(hwnd,msg,wp,lp) }
            WM_ACTIVATE if wp.0&0xffff!=0=>{
                sidebar::activated();
                screens::activated(hwnd);
                sidebar::redraw();
                return DefWindowProcW(hwnd,msg,wp,lp)
            }
            WM_GETMINMAXINFO => {
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize=screens::minimum(hwnd);
            }
            screens::PICK|screens::JOIN|WM_DISPLAYCHANGE|WM_SETTINGCHANGE=>{
                if msg==WM_SETTINGCHANGE { sidebar::system_motion_changed(); }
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
        let frame=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,w!("DecklineWorkbench"),w!("Deckline   /   AI 工作台"),WS_OVERLAPPEDWINDOW|WS_CLIPCHILDREN,
            area.left+(area.right-area.left-width)/2,area.top+(area.bottom-area.top-height)/2,width,height,None,None,Some(instance),None)?;
        screens::caption(frame);
        screens::start(frame);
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
        for pane in panes {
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
    skills::dismiss();
    restore::reset();
    sidebar::shutdown();
    let decks=DESKS.with_borrow_mut(std::mem::take);
    panes::reset();
    for d in &decks {
        for cell in &d.apps {
            let app=&mut *cell.borrow_mut();
            for chat in std::iter::once(&mut app.chat).chain(&mut app.sessions.others) {
                if let Some(session)=&mut chat.claude { session.begin_shutdown(); }
                if let Some(session)=&chat.gemini { session.stop(); }
            }
        }
    }
    let limit=Instant::now()+std::time::Duration::from_millis(1800);
    for d in decks {
        for cell in &d.apps {
            let mut app=cell.borrow_mut();
            for chat in &mut app.sessions.others { chat.shutdown(limit); }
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
        a.info="新建 Codex 完整权限会话，交接草稿尚未发送".into();
        notify();
        Some(side)
    })?
}

pub fn run() -> Result<()> {
    unsafe {
        let _=SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok()?;
        let (frame,_)=build()?;
        SetTimer(Some(frame),IDLE,60000,None);
        sidebar::install(frame)?;
        let mut side=restore::start(frame);
        let mut args=std::env::args_os().skip(1);
        let mut path=args.next();
        if path.as_deref()==Some(std::ffi::OsStr::new("--codex-full-draft")) {
            path=None;
            if let Some(selected)=args.next().and_then(|s|full_draft(&s.to_string_lossy())) { side=selected; }
            else { sidebar::error("未能创建交接草稿，请核对当前项目"); }
        }
        let panes=panes::visible().unwrap();
        screens::resize()?;
        sidebar::refresh();
        if let Some(path)=path { with_app(panes[0].hwnd,|a|a.open(a.hwnd,PathBuf::from(path))); }
        let _=ShowWindow(frame,SW_SHOWNORMAL);
        if screens::dock::reopen() { screens::switch(screens::Mode::Overview)?; }
        let _=SetFocus(Some(panes[side].draft));
        let mut msg=MSG::default();
        loop {
            let panes=panes::visible().unwrap();
            if !PeekMessageW(&mut msg,None,0,0,PM_NOREMOVE).as_bool() {
                let left=panes[0].search_idle();
                let right=panes[1].search_idle();
                if left || right { continue }
            }
            if GetMessageW(&mut msg,None,0,0).0<=0 { break }
            if msg.message==WM_KEYDOWN && msg.wParam.0==27 && splitter::cancel() { continue }
            if skills::input(&msg) || changes::input(&msg) || sidebar::menu::input(&msg) || screens::menu_input(&msg) { continue }
            if matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_NCLBUTTONDOWN) &&
                sidebar::monitor::window().is_some_and(|h|msg.hwnd!=h) { sidebar::monitor::close(); }
            if msg.message==WM_KEYDOWN && msg.wParam.0==27 && sidebar::monitor::escape() { continue }
            if msg.message==WM_SYSKEYDOWN && msg.wParam.0==VK_DOWN.0 as usize && msg.lParam.0&(1<<29)!=0 {
                sidebar::next_item();
                continue
            }
            if msg.message==WM_KEYDOWN {
                let ctrl=GetKeyState(VK_CONTROL.0 as i32)<0;
                let shift=GetKeyState(VK_SHIFT.0 as i32)<0;
                if ctrl && !shift && matches!(msg.wParam.0,0x31|0x32) {
                    panes::locate(msg.wParam.0-0x31);
                    continue
                }
                if sidebar::key_down(&msg,ctrl) || panes.iter().any(|pane|pane.key(&mut msg,ctrl,shift)) { continue }
            }
            if msg.message==WM_MOUSEWHEEL {
                let Some(target)=wheel_target(&panes,msg.lParam) else { continue };
                msg.hwnd=target;
            }
            let _=TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        shutdown();
        CoUninitialize();
        Ok(())
    }
}
