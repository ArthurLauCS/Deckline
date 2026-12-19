//! 一棵工作树对应一对窗口。切换只改变工作树编号，左右栏分别保留会话与草稿。
use super::*;

thread_local! {
    static VIEW:Cell<usize>=const { Cell::new(0) };
    static LAST:Cell<usize>=const { Cell::new(0) };
    static PREVIOUS:RefCell<Vec<usize>>=const { RefCell::new(Vec::new()) };
}

pub(super) fn reset() {
    VIEW.set(0);
    LAST.set(0);
    PREVIOUS.with_borrow_mut(Vec::clear);
}

pub(super) fn view()->usize { VIEW.get() }
pub(super) fn visible()->Option<[Pane;2]> { current().map(|d|d.panes) }

pub(super) fn remember(d:&Desk,side:usize,focus:HWND) {
    d.last[side].set(focus);
    if visible().is_some_and(|pair|pair[side].hwnd==d.panes[side].hwnd) { LAST.set(side); }
}

pub(super) fn focus() -> Option<(Pane,HWND)> {
    let side=LAST.get();
    let d=current()?;
    Some((d.panes[side],d.last[side].get()))
}

pub(super) fn clear_focus_search() {
    if let Some((pane,focus))=focus() { restore(pane,focus); }
}

pub(super) fn locate(side:usize) {
    if let Some(desk)=current() { restore(desk.panes[side],desk.last[side].get()); }
}

fn restore(pane:Pane,focus:HWND) {
    unsafe {
        let target=if (focus==pane.hwnd || IsChild(pane.hwnd,focus).as_bool()) && IsWindowVisible(focus).as_bool() { focus }
            else if IsWindowVisible(pane.draft).as_bool() { pane.draft } else { pane.hwnd };
        if separated() { screens::show_target(pane.hwnd); }
        let _=SetFocus(Some(target));
    }
}

pub(super) fn display(next:usize,read:[bool;2]) -> Result<()> {
    splitter::cancel();
    let previous=view();
    let before=visible().unwrap();
    if previous!=next { changes::leave_project()?; }
    VIEW.set(next);
    if let Err(e)=screens::resize() {
        VIEW.set(previous);
        let _=screens::resize();
        return Err(e)
    }
    let after=visible().unwrap();
    for side in 0..2 {
        let changed=previous!=next;
        if changed {
            with_app(before[side].hwnd,|a|a.reader.release_images());
            unsafe { let _=ShowWindow(before[side].hwnd,SW_HIDE); }
            with_app(before[side].hwnd,|a| {
                // 阶段 1 规则 7：切走项目即显式离开，看到过第一条未读的随之读掉，没看到的保留到回来。
                chat::leave_unread(&mut a.chat);
                a.chat.pause_queue();
                if a.gfx.resize(&a.surface.swap,1,1).is_ok() { a.size=(1,1); a.buffer_width=1; }
                a.selecting=false;
                a.seeking=false;
                a.motion.hover(a.hwnd,None);
            });
        }
        let hwnd=after[side].hwnd;
        with_app(hwnd,|a| {
            // 阶段 1 规则 7：切回项目时与切回页签同一判断：离开前停在末尾的定位到第一条未读，不直接跳底吞掉未读；
            // 只定位不清未读，滚到底看完或再次离开时才算已读。
            if read[side] && reading(hwnd,&a.chat) { a.revisit(); a.acknowledge(); }
            if changed { a.motion.change_page(hwnd); }
        });
        unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
    }
    Ok(())
}

pub(super) fn open(dir:&Path,focus:Option<usize>) -> Result<()> {
    let gfx=current().unwrap().apps[0].borrow().gfx.clone();
    let count=DESKS.with_borrow(Vec::len);
    let next=open_desk(dir,gfx)?;
    if next==count {
        let desk=DESKS.with_borrow(|ds|ds[next].clone());
        for app in &desk.apps { app.borrow_mut().preset(); }
    }
    let old=view();
    let side=focus.unwrap_or(LAST.get());
    display(next,[true;2])?;
    if next!=old {
        PREVIOUS.with_borrow_mut(|stack| {
            if stack.len()>=32 { stack.remove(0); }
            stack.push(old);
        });
    }
    locate(side);
    Ok(())
}

fn back(side:usize) {
    if sidebar::return_from_visit() { return }
    let Some(index)=PREVIOUS.with_borrow(|s|s.last().copied()) else { return };
    if display(index,[true;2]).is_err() { return sidebar::error("无法返回，当前会话已保留") }
    PREVIOUS.with_borrow_mut(|s| { s.pop(); });
    sidebar::selected(current().unwrap().dir.clone());
    locate(side);
}

pub(in crate::window) fn has_back()->bool {
    sidebar::can_return() || PREVIOUS.with_borrow(|s|!s.is_empty())
}

pub(in crate::window) fn controls(p:&Paint,a:&App,l:&tabs::Layout) {
    if sidebar::drop_side()==Some(a.side) {
        p.label(l.permission,l.area(tabs::Hit::Permission)[1]+4.,l.tools-l.permission-4.,crate::language::tr("松开切换工作树","Drop to switch worktree"),&p.fonts.bold,PAL.link);
        return
    }
    if !l.search && l.back {
        let [x,y,w,h]=l.area(tabs::Hit::Back);
        p.paragraph(rect(x,y,w,h),"←",&p.fonts.action,PAL.text);
    }
}

// 弹出菜单、切换工作树会同步派发原生消息，先结束对 App 的借用。
pub(in crate::window) fn click(hwnd:HWND,lp:LPARAM) -> bool {
    use tabs::Hit::*;
    let Some((desk,side))=owner(hwnd) else { return false };
    if visible().is_none_or(|pair|pair[side].hwnd!=hwnd) { return false }
    let (hit,x)={
        let Ok(a)=desk.apps[side].try_borrow() else { return false };
        let w=a.size.0 as f32/a.scale;
        let Some(hit)=a.header_hit(w,lp.0 as i16 as f32/a.scale,(lp.0>>16) as i16 as f32/a.scale) else { return false };
        (hit,a.header_layout(w).area(hit)[0])
    };
    match hit {
        Tab(_)|Prev|Next=>{
            let target={
                let a=desk.apps[side].borrow();
                let Some((i,state))=a.indicated_tab(a.size.0 as f32/a.scale,hit) else { return false };
                sidebar::Target::display(hwnd,a.slot(i),state)
            };
            let result=if let Some(key)=target.request { sidebar::visit_request(target.pane,target.session,target.turn,key) }
                else { sidebar::visit_step(target.pane,target.session,target.turn) };
            if let Err(e)=result { feedback(hwnd,e); }
        }
        Changes=>{
            let turn={
                let a=desk.apps[side].borrow();
                a.prefers_turn()
            };
            if turn {
                let key=desk.apps[side].borrow().chat.key;
                unsafe { let _=PostMessageW(Some(hwnd),CHANGES,WPARAM(1),LPARAM(key as isize)); }
                return true
            }
            if !desk.apps[side].borrow().git { feedback(hwnd,crate::language::tr("当前目录不是 Git 仓库","This folder is not a Git repository")); return true }
            if changes::open(hwnd,None).is_err() { feedback(hwnd,"暂时无法打开工作区改动"); }
        }
        Back=>back(side),
        Add|Permission=>{
            if hit==Permission && !desk.apps[side].borrow().can_switch_permission() {
                feedback(hwnd,"请等当前会话空闲后再切换权限");
            } else if sidebar::menu::tab_menu(hwnd,hit==Permission,x).is_err() { feedback(hwnd,"无法打开对话菜单"); }
        }
        _=>return false,
    }
    unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
    true
}
