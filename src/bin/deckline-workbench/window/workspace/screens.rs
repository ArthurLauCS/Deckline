//! 两块屏幕复用同一组原生子窗口。切换布局只改父窗口和位置，不重建会话和输入控件。
use super::*;
mod picker;
pub(super) mod placement;
pub(super) mod dock;
pub(super) use dock::Dock;
pub(super) use picker::menu_input;

pub(super) const PICK:u32=WM_APP+51;
pub(super) const JOIN:u32=WM_APP+52;

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(super) enum Mode { #[default] Joined, Overview, Chats }

#[derive(Clone,Copy,Default)]
struct Hosts {
    main:HWND,
    second:HWND,
    mode:Mode,
    second_left:bool,
}

impl Hosts {
    fn pane(self,side:usize) -> HWND {
        if self.mode==Mode::Chats && self.second_left!=columns::right(side) { self.second } else { self.main }
    }

    fn projects(self) -> HWND { if self.mode==Mode::Overview { self.second } else { self.pane(columns::at(0)) } }
}

thread_local! {
    static BACKDROPS:RefCell<Vec<(HWND,Surface)>>=const { RefCell::new(Vec::new()) };
    static HOSTS:Cell<Hosts>=Cell::new(Hosts::default());
    static SWITCHING:Cell<bool>=const { Cell::new(false) };
    static DIFF_PLACEMENT:Cell<Option<WINDOWPLACEMENT>>=const {Cell::new(None)};
    static MINIMIZED:Cell<[bool;2]>=const { Cell::new([false;2]) };
    /// 会话区只放一栏。另一栏的会话照常运行，从侧栏或标签行可以换过去。
    static SINGLE:Cell<bool>=const { Cell::new(true) };
}

pub(super) fn start(main:HWND) {
    dock::init(Default::default());
    splitter::init(Default::default());
    HOSTS.set(Hosts { main,..Default::default() });
    DIFF_PLACEMENT.set(None);
    MINIMIZED.set([false;2]);
    // 已有测试按两栏量位置，一栏的测试自己切换。
    SINGLE.set(!cfg!(test));
    columns::reset();
}
pub(super) fn minimized()->bool { unsafe { IsIconic(HOSTS.get().main).as_bool() } }

pub(super) fn mode() -> Mode { HOSTS.get().mode }
pub(super) fn frame()->HWND { HOSTS.get().main }
pub(super) fn host(side:usize) -> HWND { HOSTS.get().pane(side) }

pub(super) fn diff_host()->HWND {
    let hosts=HOSTS.get();
    if hosts.second.is_invalid() { hosts.main } else { hosts.second }
}

pub(super) fn covered(hwnd:HWND)->bool {
    hidden(hwnd) || !changes::zen() && center::over(hwnd) || changes::zen() && !changes::beside(hwnd) && unsafe { GetAncestor(hwnd,GA_ROOT)==diff_host() }
}

/// 会话区现在是不是只放一栏。左右分窗时每个窗口各有一栏，不算。
pub(super) fn single()->bool { mode()!=Mode::Chats && columns::split().map_or(SINGLE.get(),|open|!open) }

/// 用户平时要一栏还是两栏。团队分栏时实际栏数以 `single` 为准。
pub(super) fn prefers_single()->bool { SINGLE.get() }

/// 会话区放不放得下两栏。
pub(super) fn roomy()->bool {
    let main=HOSTS.get().main;
    let scale=unsafe { GetDpiForWindow(main) }.max(1) as f32/96.;
    mode()==Mode::Chats || bounds(main).is_ok_and(|r|r.right as f32>=(columns::ROOM-16.)*scale)
}

/// 会话名前面的「左栏 · 」。只放一栏时用户看不到左右，不用说。
pub(super) fn seat(side:usize,tail:&str)->String {
    use crate::language::tr;
    if single() { return String::new() }
    format!("{}{tail}",if columns::right(side) { tr("右栏","Right") } else { tr("左栏","Left") })
}

/// 只放一栏时没显示的那一栏。
pub(super) fn hidden(hwnd:HWND)->bool { single() && panes::visible().is_some_and(|pair|pair[1-panes::side()].hwnd==hwnd) }

/// 选一栏或两栏，并记住。正在用的那一栏保持不动。
pub(super) fn set_single(single:bool) {
    let was=self::single();
    if SINGLE.replace(single)==single { return }
    sidebar::save_columns(single);
    columns::settle();
    reflow(was);
    adjust(HOSTS.get().main);
}

/// 合回一栏并记住，怎么摆由调用方接着做。
pub(super) fn keep_single() { SINGLE.set(true); sidebar::save_columns(true); }

/// 分栏变了以后重新摆放：藏起来的一栏放掉画面，新露出的一栏接着看。
pub(super) fn reflow(was:bool) {
    splitter::cancel();
    let _=resize();
    let now=single();
    if let Some(pair)=panes::visible() {
        let (shown,other)=(pair[panes::side()],pair[1-panes::side()]);
        if now && !was { panes::rest(other); } else if was && !now { panes::wake(other,true); }
        unsafe { let _=InvalidateRect(Some(shown.hwnd),None,false); }
    }
    sidebar::changed();
}

/// 左右对调后重新摆放。左右分窗时两栏各换到对方的窗口。
pub(super) fn rehost()->Result<()> {
    reparent(HOSTS.get())?;
    resize()?;
    if let Some(pair)=panes::visible() { for p in pair { unsafe { let _=InvalidateRect(Some(p.hwnd),None,false); } } }
    Ok(())
}

pub(super) fn layout_name()->&'static str { picker::name() }
pub(super) use picker::{active as layout,choose,options as layouts,sketch};

/// 启动时按上次的选择摆放，不保存。
pub(super) fn restore_columns(single:bool) { SINGLE.set(single); }

// 只临时最大化副屏，不改常驻布局和窗体锁定偏好。
pub(super) fn diff_zoom(enter:bool) {
    let hosts=HOSTS.get();
    let second=hosts.second;
    if second.is_invalid() {
        // 禅模式允许缩到 640 DIP。恢复同窗双栏前先恢复普通窗口的最小宽度。
        let mut rect=RECT::default();
        if !enter && !SWITCHING.get() && !hosts.main.is_invalid() && !minimized()
            && unsafe { GetWindowRect(hosts.main,&mut rect).is_ok() } && rect.right-rect.left<minimum(hosts.main).x {
            adjust(hosts.main);
        }
        return
    }
    unsafe {
        if !enter {
            if let Some(old)=DIFF_PLACEMENT.take() { let _=SetWindowPlacement(second,&old); }
            if dock::locked() { dock::refresh(); }
            return
        }
        if DIFF_PLACEMENT.get().is_some() || !IsWindowVisible(hosts.main).as_bool() ||
            MonitorFromWindow(second,MONITOR_DEFAULTTONEAREST)==MonitorFromWindow(hosts.main,MONITOR_DEFAULTTONEAREST) && bounds(second).is_ok_and(|r|r.right>=minimum(second).x) { return }
        let mut old=WINDOWPLACEMENT { length:size_of::<WINDOWPLACEMENT>() as u32,..Default::default() };
        if GetWindowPlacement(second,&mut old).is_ok() {
            DIFF_PLACEMENT.set(Some(old));
            if other_screen(hosts.main).is_some() { let _=ShowWindow(second,SW_MAXIMIZE); }
            else { adjust(second); }
        }
    }
}

pub(super) fn finish() {
    sidebar::menu::dismiss();
    sidebar::monitor::close();
    picker::dismiss();
    let state=HOSTS.take();
    if !state.second.is_invalid() { unsafe { let _=DestroyWindow(state.second); } }
}

fn work_area(monitor:HMONITOR) -> Option<RECT> {
    let mut info=MONITORINFO { cbSize:size_of::<MONITORINFO>() as u32,..Default::default() };
    unsafe { GetMonitorInfoW(monitor,&mut info).as_bool().then_some(info.rcWork) }
}

fn other_screen(main:HWND) -> Option<(RECT,bool)> {
    neighbor(unsafe { MonitorFromWindow(main,MONITOR_DEFAULTTONEAREST) })
}

fn neighbor(current:HMONITOR) -> Option<(RECT,bool)> {
    unsafe extern "system" fn collect(h:HMONITOR,_:HDC,_:*mut RECT,data:LPARAM) -> windows::core::BOOL {
        unsafe { (*(data.0 as *mut Vec<HMONITOR>)).push(h); }
        TRUE
    }
    unsafe {
        let here=work_area(current)?;
        let mut monitors=Vec::<HMONITOR>::new();
        let _=EnumDisplayMonitors(None,None,Some(collect),LPARAM(&mut monitors as *mut _ as isize));
        monitors.into_iter().filter(|&m|m!=current).filter_map(work_area)
            .min_by_key(|r|(r.right!=here.left || r.top.max(here.top)>=r.bottom.min(here.bottom),r.left.abs_diff(here.left)+r.top.abs_diff(here.top)))
            .map(|r|(r,r.left<here.left))
    }
}

fn create(state:Hosts) -> Result<(HWND,bool)> {
    unsafe {
        let (rect,left)=match other_screen(state.main) {
            Some((area,left))=>(area,left),
            None=>{
                // 只有一块屏幕时仍可打开第二个独立窗口。
                let area=work_area(MonitorFromWindow(state.main,MONITOR_DEFAULTTONEAREST)).ok_or_else(windows::core::Error::from_thread)?;
                let mut r=area;
                r.left+=(area.right-area.left)/3;
                r.top+=(area.bottom-area.top)/10;
                r.bottom-=(area.bottom-area.top)/10;
                (r,false)
            }
        };
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,w!("DecklineSecond"),w!("Deckline"),
            WS_OVERLAPPEDWINDOW,rect.left,rect.top,rect.right-rect.left,rect.bottom-rect.top,
            Some(state.main),None,Some(GetModuleHandleW(None)?.into()),None)?;
        if let Some(desk)=current() && let Ok(app)=desk.apps[0].try_borrow() { backdrop(hwnd,&app.gfx); }
        caption(hwnd);
        Ok((hwnd,left))
    }
}

pub(super) fn backdrop(hwnd:HWND,gfx:&Gfx) {
    if let Ok(surface)=gfx.paint_fill(color(PAL.bg)).and_then(|_|gfx.backdrop(hwnd)) {
        BACKDROPS.with_borrow_mut(|layers|layers.push((hwnd,surface)));
    }
}

pub(super) fn release_backdrop(hwnd:HWND) {
    BACKDROPS.with_borrow_mut(|layers|layers.retain(|(h,_)|*h!=hwnd));
}

pub(super) fn caption(hwnd:HWND) {
    super::chrome::install(hwnd);
    colors(hwnd);
}

pub(super) fn colors(hwnd:HWND) {
    use windows::Win32::Graphics::Dwm::*;
    unsafe {
        for (attribute,value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE,u32::from(!PAL.light)),(DWMWA_CAPTION_COLOR,bgr(PAL.panel)),(DWMWA_TEXT_COLOR,bgr(PAL.muted))] {
            let _=DwmSetWindowAttribute(hwnd,attribute,(&value as *const u32).cast(),4);
        }
    }
}

pub(super) fn restyle(gfx:&Gfx) {
    dismiss_popups();
    let _=gfx.paint_fill(color(PAL.bg));
    repaint();
}

pub(super) fn repaint() {
    let hosts=HOSTS.get();
    for h in [hosts.main,hosts.second] {
        if h.is_invalid() { continue }
        colors(h);
        chrome::resize(h);
        unsafe { let _=RedrawWindow(Some(h),None,None,RDW_INVALIDATE|RDW_FRAME|RDW_ALLCHILDREN); }
    }
}

/// 换绘图设备前收起临时弹窗，它们各自拿着旧设备；底色层直接重建。
pub(super) fn revive(gfx:&Gfx)->Result<()> {
    dismiss_popups();
    gfx.paint_fill(color(PAL.bg))?;
    BACKDROPS.with_borrow_mut(|layers|{
        for (hwnd,surface) in layers {
            gfx.detach(surface);
            *surface=gfx.backdrop(*hwnd)?;
        }
        Ok(())
    })
}

fn reparent(next:Hosts) -> Result<()> {
    let panes=DESKS.with_borrow(|list|list.iter().map(|d|d.panes).collect::<Vec<_>>());
    let children=panes.iter().flat_map(|pair|[(pair[0].hwnd,next.pane(0)),(pair[1].hwnd,next.pane(1))])
        .chain(sidebar::window().map(|h|(h,next.projects())))
        .chain(changes::window().map(|(h,side)|(h,if changes::zen() { diff_host() } else { next.pane(side) })));
    unsafe {
        for (child,parent) in children {
            if GetParent(child)?!=parent { SetParent(child,Some(parent))?; }
        }
    }
    Ok(())
}

fn adjust(hwnd:HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() { let _=ShowWindow(hwnd,SW_RESTORE); }
        if IsZoomed(hwnd).as_bool() { return }
        let mut r=RECT::default();
        if GetWindowRect(hwnd,&mut r).is_err() { return }
        let Some(area)=work_area(MonitorFromWindow(hwnd,MONITOR_DEFAULTTONEAREST)) else { return };
        let min=minimum(hwnd);
        let w=(r.right-r.left).max(min.x).min(area.right-area.left);
        let h=(r.bottom-r.top).max(min.y).min(area.bottom-area.top);
        let x=r.left.clamp(area.left,area.right-w);
        let y=r.top.clamp(area.top,area.bottom-h);
        if (x,y,w,h)!=(r.left,r.top,r.right-r.left,r.bottom-r.top) {
            let _=SetWindowPos(hwnd,None,x,y,w,h,SWP_NOACTIVATE|SWP_NOZORDER);
        }
    }
}

pub(super) fn title(name:&str,project:Option<&str>) {
    let state=HOSTS.get();
    let suffix=|window|match state.mode {
        Mode::Joined=>"",
        Mode::Overview if window==state.second=>crate::language::tr("项目总览","Projects"),
        Mode::Overview=>crate::language::tr("双栏对话","Chats"),
        Mode::Chats if window==state.pane(columns::at(0))=>crate::language::tr("左栏","Left pane"),
        Mode::Chats=>crate::language::tr("右栏","Right pane"),
    };
    for h in [state.main,state.second] {
        if h.is_invalid() { continue }
        let role=if h==state.main { crate::language::tr("主窗口","Main") } else { crate::language::tr("副窗口","Secondary") };
        let label=if state.mode==Mode::Joined { name.to_owned() } else {
            let specific=if state.mode==Mode::Chats { project.unwrap_or(name) } else { name };
            if dock::locked() && h==state.second { crate::language::tr("Deckline / 项目总览 · 已锁定","Deckline / Projects · Locked").into() }
            else { format!("{} · {role} / {specific}",suffix(h)) }
        };
        unsafe { let _=SetWindowTextW(h,&windows::core::HSTRING::from(label)); }
        chrome::resize(h);
    }
}

fn change(next_mode:Mode) -> Result<()> {
    let old=HOSTS.get();
    if old.mode==next_mode { return Ok(()) }
    let focus=unsafe { GetFocus() };
    let mut next=Hosts { mode:next_mode,..old };
    if next_mode==Mode::Joined {
        next.second=HWND::default();
        next.second_left=false;
    } else if old.second.is_invalid() {
        (next.second,next.second_left)=create(old)?;
    } else {
        unsafe {
            let left=work_area(MonitorFromWindow(old.second,MONITOR_DEFAULTTONEAREST));
            let right=work_area(MonitorFromWindow(old.main,MONITOR_DEFAULTTONEAREST));
            next.second_left=left.zip(right).is_some_and(|(a,b)|a.left<b.left);
        }
    }
    if old.mode==Mode::Overview { dock::detach(true); }
    HOSTS.set(next);
    let result=reparent(next).and_then(|_|{
        adjust(next.main);
        if !next.second.is_invalid() { adjust(next.second); }
        arrange()
    });
    if let Err(e)=result {
        HOSTS.set(old);
        reparent(old)?;
        dock::attach();
        if old.second.is_invalid() && !next.second.is_invalid() { unsafe { let _=DestroyWindow(next.second); } }
        let _=arrange();
        return Err(e)
    }
    unsafe {
        if !next.second.is_invalid() && IsWindowVisible(next.main).as_bool() {
            let _=ShowWindow(next.second,SW_SHOWNOACTIVATE);
        }
        if next_mode==Mode::Joined { DestroyWindow(old.second)?; }
        dock::attach();
        dock::remember();
        arrange()?;
        sidebar::changed();
        if let Some(pair)=panes::visible() {
            for pane in pair {
                let _=InvalidateRect(Some(pane.hwnd),None,false);
                let _=UpdateWindow(pane.hwnd);
            }
        }
        if !focus.is_invalid() && IsWindowVisible(focus).as_bool() { let _=SetFocus(Some(focus)); }
    }
    Ok(())
}

pub(super) fn switch(mode:Mode) -> Result<()> {
    sidebar::monitor::close();
    splitter::cancel();
    if SWITCHING.replace(true) { return Ok(()) }
    dismiss_popups();
    diff_zoom(false);
    let result=change(mode);
    if changes::zen() { diff_zoom(true); }
    SWITCHING.set(false);
    if changes::zen() { resize()?; }
    result
}

fn apply(mode:Mode) {
    if let Err(e)=switch(mode) {
        let message=windows::core::HSTRING::from(format!("{}\n{e}",crate::language::tr("无法切换显示器布局，请重试。","Could not switch layout. Try again.")));
        unsafe { MessageBoxW(Some(HOSTS.get().main),&message,w!("Deckline"),MB_ICONWARNING); }
    }
}

fn bounds(hwnd:HWND) -> Result<RECT> {
    let mut rect=RECT::default();
    unsafe { GetClientRect(hwnd,&mut rect)?; }
    Ok(rect)
}

fn place(pane:Pane,x:i32,width:i32,height:i32) -> Result<()> {
    if width<1 || height<1 { return Ok(()) }
    let title=super::chrome::height(pane.hwnd);
    unsafe { SetWindowPos(pane.hwnd,None,x,title,width,(height-title).max(1),SWP_NOACTIVATE|SWP_NOZORDER|SWP_SHOWWINDOW) }
}

fn arrange() -> Result<()> {
    let hosts=HOSTS.get();
    let projects=hosts.projects();
    let area=bounds(projects)?;
    let hide=changes::zen() && projects==diff_host() && hosts.mode!=Mode::Joined;
    if let Some(bar)=sidebar::window() {
        unsafe { let _=ShowWindow(bar,if hide { SW_HIDE } else { SW_SHOWNOACTIVATE }); }
    }
    let offset=if hide { 0 } else { sidebar::position(projects,area.right-changes::width(projects,area.right),area.bottom)? };
    sidebar::monitor::align();
    layout_pair(offset)
}

pub(super) fn resize_pair() -> Result<()> {
    if changes::zen() || center::is_open() { return arrange() }
    let first=if single() { panes::side() } else { columns::at(0) };
    let Some(pair)=panes::visible() else { return Ok(()) };
    let mut origin=POINT::default();
    unsafe { MapWindowPoints(Some(pair[first].hwnd),Some(host(first)),std::slice::from_mut(&mut origin)); }
    layout_pair(origin.x.max(0))
}

fn layout_pair(offset:i32) -> Result<()> {
    let hosts=HOSTS.get();
    let Some(pair)=panes::visible() else { return Ok(()) };
    if changes::zen() {
        let host=diff_host();
        if host==hosts.main { center::place(RECT::default(),false)?; }
        let mut area=bounds(host)?;
        let joined=hosts.mode==Mode::Joined;
        // 会话停在左边，改动占其余地方，看着代码就能接着聊。
        let side=if single() { panes::side() } else { changes::window().map_or(0,|w|w.1) };
        let scale=unsafe { GetDpiForWindow(host) }.max(1) as f32/96.;
        let chat=changes::dock(if joined { area.right-offset } else { 0 },scale,pair[side].hwnd);
        if joined { area.left=offset+chat; }
        changes::position(host,area)?;
        if hosts.mode==Mode::Joined && let Some(bar)=sidebar::window() {
            unsafe { SetWindowPos(bar,Some(HWND_TOP),0,0,0,0,SWP_NOACTIVATE|SWP_NOMOVE|SWP_NOSIZE)?; }
        }
        for (i,pane) in pair.iter().enumerate() {
            if chat>0 && i==side { continue }
            if hosts.pane(i)==host || single() && i!=panes::side() { unsafe { let _=ShowWindow(pane.hwnd,SW_HIDE); } }
        }
        if joined {
            unsafe { let _=ShowWindow(splitter::bar(),SW_HIDE); }
            return if chat>0 { place(pair[side],offset,chat,area.bottom) } else { Ok(()) }
        }
        if hosts.mode==Mode::Chats {
            let main=bounds(hosts.main)?;
            let i=columns::at(usize::from(hosts.second_left));
            let x=if hosts.second_left { 0 } else { offset };
            return place(pair[i],x,main.right-x,main.bottom)
        }
    }
    if center::is_open() {
        // 设置页占用主窗口的会话区，侧边栏和改动栏照常在两边。左右分窗时另一个窗口的会话不受影响。
        let mut area=bounds(hosts.main)?;
        if hosts.projects()==hosts.main { area.left=offset; }
        area.right=changes::position(hosts.main,area)?;
        center::place(area,true)?;
        unsafe { let _=ShowWindow(splitter::bar(),SW_HIDE); }
        for (i,pane) in pair.iter().enumerate() {
            if hosts.pane(i)==hosts.main { unsafe { let _=ShowWindow(pane.hwnd,SW_HIDE); } continue }
            let mut other=bounds(hosts.pane(i))?;
            other.right=changes::position(hosts.pane(i),other)?;
            let left=if hosts.projects()==hosts.pane(i) { offset } else { 0 };
            place(*pane,left,other.right-left,other.bottom)?;
        }
        return Ok(())
    }
    // 左右是看到的位置，对应第几栏由 columns 决定。
    let [first,last]=[columns::at(0),columns::at(1)];
    let mut left=bounds(hosts.pane(first))?;
    left.right=changes::position(hosts.pane(first),left)?;
    if hosts.mode==Mode::Chats {
        let mut right=bounds(hosts.pane(last))?;
        right.right=changes::position(hosts.pane(last),right)?;
        place(pair[first],offset,left.right-offset,left.bottom)?;
        place(pair[last],0,right.right,right.bottom)?;
    } else if single() {
        let side=panes::side();
        place(pair[side],offset,left.right-offset,left.bottom)?;
        unsafe { for h in [pair[1-side].hwnd,splitter::bar()] { let _=ShowWindow(h,SW_HIDE); } }
    } else {
        let scale=unsafe { GetDpiForWindow(hosts.pane(first)) } as f32/96.;
        let bar=(splitter::BAR*scale).round() as i32;
        let mid=splitter::mid((left.right-offset-bar).max(0),scale);
        let title=super::chrome::height(hosts.pane(first));
        let height=(left.bottom-title).max(1);
        if mid>0 {
            // 同一父窗口内，两栏和中间的拖动条一次生效，避免先收窄的一侧露出空隙。
            unsafe {
                let flags=SWP_NOACTIVATE|SWP_NOZORDER|SWP_SHOWWINDOW;
                let batch=BeginDeferWindowPos(3)?;
                let batch=DeferWindowPos(batch,pair[first].hwnd,None,offset,title,mid,height,flags)?;
                let batch=DeferWindowPos(batch,splitter::bar(),None,offset+mid,title,bar,height,flags)?;
                let batch=DeferWindowPos(batch,pair[last].hwnd,None,offset+mid+bar,title,left.right-offset-mid-bar,height,flags)?;
                EndDeferWindowPos(batch)?;
            }
        }
    }
    Ok(())
}

pub(super) fn size_changed(frame:HWND,minimized:bool) {
    let mut flags=MINIMIZED.get();
    let index=usize::from(frame!=HOSTS.get().main);
    let restored=flags[index] && !minimized;
    flags[index]=minimized;
    MINIMIZED.set(flags);
    if minimized { return }
    if restored {
        if !changes::zen() { dock::restored(); }
        mark_visible(frame);
        let hosts=HOSTS.get();
        if frame==hosts.main && !hosts.second.is_invalid() {
            unsafe {
                if IsIconic(hosts.second).as_bool() { let _=ShowWindow(hosts.second,SW_SHOWNOACTIVATE); }
            }
            mark_visible(hosts.second);
        }
    }
    let _=resize();
    settle_soon();
}

// 从任务栏激活时，Windows 有时把焦点交给上次使用的副窗口。
// 把另一个窗口也带到前面，同时保留当前输入焦点。
pub(super) fn activated(frame:HWND) {
    let hosts=HOSTS.get();
    if !SWITCHING.get() && !hosts.second.is_invalid() && !minimized() && !changes::zen() {
        let peer=if frame==hosts.main { hosts.second } else { hosts.main };
        unsafe {
            if IsWindowVisible(peer).as_bool() && !IsIconic(peer).as_bool() {
                let after=if peer==hosts.main { frame } else { HWND_TOP };
                let _=SetWindowPos(peer,Some(after),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE|SWP_NOOWNERZORDER);
            }
        }
    }
    mark_visible(frame);
}

pub(super) fn mark_visible(frame:HWND) {
    if unsafe { IsIconic(frame).as_bool() } { return }
    if let Some(pair)=panes::visible() {
        for pane in pair {
            // 窗口恢复显示时与其他入口同一判断：只定位到第一条未读，不替用户读掉新回复。
            if covered(pane.hwnd) { continue }
            with_app(pane.hwnd,|a|if unsafe { IsChild(frame,a.hwnd).as_bool() } {
                a.revisit();
                a.acknowledge();
                unsafe { let _=InvalidateRect(Some(pane.hwnd),None,false); }
            });
        }
    }
}

fn dismiss_popups() {
    sidebar::menu::dismiss();
    picker::dismiss();
    skills::dismiss();
    if let Some(pair)=panes::visible() {
        for pane in pair { with_app(pane.hwnd,|a|{ a.chat.meter.close(); a.close_more(); }); }
    }
}

pub(super) fn resize() -> Result<()> {
    if SWITCHING.get() || HOSTS.get().main.is_invalid() { return Ok(()) }
    dismiss_popups();
    arrange()
}

pub(super) fn minimum(hwnd:HWND) -> POINT {
    let hosts=HOSTS.get();
    let width=match hosts.mode {
        _ if changes::zen() && hwnd==diff_host()=>640.,
        Mode::Overview if hwnd==hosts.second=>320.,
        Mode::Chats=>520.,
        // 团队分栏放不下时自己合成一栏，不因此限制窗口能缩多小。
        _ if SINGLE.get()=>520.,
        _=>columns::ROOM,
    };
    let scale=unsafe { GetDpiForWindow(hwnd) } as f32/96.;
    POINT { x:(width*scale) as i32,y:(420.*scale) as i32 }
}

pub(super) fn focus(hwnd:HWND) {
    unsafe {
        if changes::zen() && hwnd==diff_host() && !panes::visible().is_some_and(|p|p.iter().any(|p|changes::beside(p.hwnd))) && let Some((diff,_))=changes::window() {
            let _=SetFocus(Some(diff));
            return
        }
        let last=HWND(GetWindowLongPtrW(hwnd,GWLP_USERDATA) as _);
        if IsChild(hwnd,last).as_bool() && IsWindowVisible(last).as_bool() {
            let _=SetFocus(Some(last));
        } else if let Some(pair)=panes::visible() && let Some(p)=pair.iter().find(|p|IsChild(hwnd,p.hwnd).as_bool()) {
            let _=SetFocus(Some(p.hwnd));
        } else if let Some(side)=sidebar::window() && IsChild(hwnd,side).as_bool() { let _=SetFocus(Some(side)); }
    }
}

pub(super) fn reveal_peer(child:HWND) {
    if hidden(child) || center::over(child) || !panes::visible().is_some_and(|pair|pair.iter().any(|p|p.hwnd==child)) { return }
    unsafe {
        let frame=GetAncestor(child,GA_ROOT);
        if covered(child) { changes::reveal_chats(); }
        if frame==HOSTS.get().second && (!IsWindowVisible(frame).as_bool() || IsIconic(frame).as_bool()) {
            let _=ShowWindow(frame,SW_SHOWNOACTIVATE);
        }
        if GetWindowLongW(child,GWL_STYLE) as u32 & WS_VISIBLE.0==0 {
            let _=ShowWindow(child,SW_SHOWNOACTIVATE);
            let _=resize_pair();
        }
    }
}

pub(super) fn show_target(child:HWND) {
    unsafe {
        let frame=GetAncestor(child,GA_ROOT);
        let hosts=HOSTS.get();
        if frame==hosts.second && IsIconic(hosts.main).as_bool() { let _=ShowWindow(hosts.main,SW_RESTORE); }
        if IsIconic(frame).as_bool() { let _=ShowWindow(frame,SW_RESTORE); }
        if IsWindowVisible(frame).as_bool() { let _=SetForegroundWindow(frame); }
    }
}

pub(super) fn command(hwnd:HWND,msg:u32) {
    match msg {
        PICK=>{ dismiss_popups(); if picker::open(hwnd).is_err() { sidebar::error(crate::language::tr("无法打开窗口布局","Could not open the layout menu")); } }
        JOIN=>apply(Mode::Joined),
        WM_DISPLAYCHANGE if mode()!=Mode::Joined && other_screen(HOSTS.get().main).is_none()=>{
            let second=HOSTS.get().second;
            if !second.is_invalid() {
                let mut rc=RECT::default();
                unsafe {
                    if GetWindowRect(second,&mut rc).is_ok() && MonitorFromRect(&rc,MONITOR_DEFAULTTONULL).is_invalid() {
                        let _=SetWindowPos(second,None,48,48,0,0,SWP_NOSIZE|SWP_NOACTIVATE|SWP_NOZORDER);
                    }
                }
            }
        }
        WM_DISPLAYCHANGE|WM_SETTINGCHANGE if dock::locked()=>dock::refresh(),
        _=>{}
    }
}

pub(super) extern "system" fn second_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,second_event) }

fn second_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM) -> LRESULT {
    match msg {
        WM_SYSCOMMAND if wp.0 as u32&0xfff0==SC_MINIMIZE=>{
            unsafe { SendMessageW(HOSTS.get().main,msg,Some(wp),Some(lp)) }
        }
        WM_CLOSE if changes::zen()=>{ let _=changes::from_layout(); LRESULT(0) }
        WM_CLOSE=>{ apply(Mode::Joined); LRESULT(0) }
        WM_DESTROY=>LRESULT(0),
        _=>frame_proc(hwnd,msg,wp,lp),
    }
}
