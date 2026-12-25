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

/// 最近用的是哪一栏。只放一栏时就是正显示的那一栏。
pub(in crate::window) fn side()->usize { LAST.get() }

/// 换成用这一栏，返回原来是哪一栏。并排时两栏的发送按钮颜色跟着变，都要重画。
fn turn_to(side:usize)->usize {
    let old=LAST.replace(side);
    if old!=side && !screens::single() && let Some(pair)=visible() { for pane in pair { unsafe { let _=InvalidateRect(Some(pane.hwnd),None,false); } } }
    old
}

/// 只记下用的是哪一栏，怎么摆由调用方接着做。
pub(super) fn settle_on(side:usize) {
    turn_to(side);
    if let Some(desk)=current() { desk.side.set(Some(side)); }
}

/// 只放一栏时换成指定的一栏，返回有没有换。两栏都在时只记下用的是哪一栏。
pub(super) fn show(side:usize,read:bool)->bool {
    let old=turn_to(side);
    if let Some(desk)=current() { desk.side.set(Some(side)); }
    if old==side || !screens::single() { return false }
    splitter::cancel();
    let _=screens::resize();
    if let Some(pair)=visible() { rest(pair[old]); wake(pair[side],read); }
    sidebar::changed();
    true
}

/// 这一栏不再显示：看过的回复算已读，画面占的内存先放掉。
pub(super) fn rest(pane:Pane) {
    with_app(pane.hwnd,|a|a.reader.release_images());
    unsafe { let _=ShowWindow(pane.hwnd,SW_HIDE); }
    with_app(pane.hwnd,|a|{
        // 切走项目即显式离开，看到过第一条未读的随之读掉，没看到的保留到回来。
        chat::leave_unread(&mut a.chat);
        // 回来时会整栏重画，不随后台会话保留隐藏前的整帧位图和局部失效区。
        a.pulse=Default::default();
        if a.gfx.resize(&a.surface.swap,1,1).is_ok() { a.size=(1,1); a.buffer_width=1; }
        a.end_drag(false);
        a.motion.hover(a.hwnd,None);
    });
}

/// 这一栏重新显示：从没读过的地方接着看，整栏重画。
pub(super) fn wake(pane:Pane,read:bool) {
    with_app(pane.hwnd,|a|{
        // 只定位不清未读，滚到底看完或再次离开时才算已读。
        if read && reading(pane.hwnd,&a.chat) { a.revisit(); a.acknowledge(); }
        a.motion.change_page(pane.hwnd);
        // 收起来的时候 CLI 可能放久了自己关掉，或者停下来等人选。露出来就接着开、翻到它。
        a.show_waiting_cli();
        a.cli_pending();
    });
    unsafe { let _=InvalidateRect(Some(pane.hwnd),None,false); }
}

/// 进入工作树时先看哪一栏：分了团队的先看主对话，没分的看上次用的那一栏。
/// 那一栏空着、另一栏有用户自己聊着的会话，就看聊着的那条。
fn first_side(d:&Desk,last:Option<usize>)->usize {
    let app=|i:usize|d.apps[i].try_borrow().ok();
    let side=d.lead.get().or(last).unwrap_or(0);
    let blank=app(side).is_some_and(|a|!a.filled(&a.chat));
    let own=app(1-side).is_some_and(|a|!a.chat.relay.background() && a.filled(&a.chat));
    if blank && own { 1-side } else { side }
}

/// 只放一栏时另一栏里的会话数和最要紧的状态，没有会话就不提。
pub(in crate::window) fn other_chats(hwnd:HWND)->Option<(usize,Change)> {
    if !screens::single() || owner(hwnd).is_none() { return None }
    if columns::lead().is_some() { return columns::peer_state(hwnd) }
    other_pane(hwnd,|a|{
        let state=(0..=a.sessions.others.len()).map(|i|a.slot(i)).filter(|c|!c.marks.archived).map(|c|c.display(a.slot_draft(c))).min_by_key(|s|s.priority())?;
        let n=a.used();
        (n>0).then_some((n,state))
    })?
}

/// 另一栏的会话数或状态变了，标签行上的按钮跟着更新。
pub(super) fn refresh_peer() {
    let Some(pane)=visible().filter(|_|screens::single()).map(|pair|pair[side()]) else { return };
    let now=other_chats(pane.hwnd);
    if with_app(pane.hwnd,|a|a.sessions.peer!=now)==Some(true) { unsafe { let _=InvalidateRect(Some(pane.hwnd),None,false); } }
}

/// 并排时一栏的标题行高度变了，另一栏跟着重画，两边保持一样高。
pub(in crate::window) fn redraw_peer(hwnd:HWND) {
    if let Some(peer)=visible().and_then(|pair|pair.into_iter().find(|p|p.hwnd!=hwnd)) { unsafe { let _=InvalidateRect(Some(peer.hwnd),None,false); } }
}

pub(super) fn remember(d:&Desk,side:usize,focus:HWND) {
    let hwnd=d.panes[side].hwnd;
    // 收起来的栏和不在眼前的项目，光标到过不算用户在用。
    if screens::hidden(hwnd) || visible().is_none_or(|pair|pair[side].hwnd!=hwnd) { return }
    d.last[side].set(focus);
    d.side.set(Some(side));
    turn_to(side);
    chrome::refresh();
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
    show(side,true);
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
    if previous!=next { columns::settle(); }
    if let Err(e)=screens::resize() {
        VIEW.set(previous);
        let _=screens::resize();
        return Err(e)
    }
    let after=visible().unwrap();
    for side in 0..2 {
        let changed=previous!=next;
        if changed {
            rest(before[side]);
            with_app(before[side].hwnd,|a|a.chat.pause_queue());
        }
        let hwnd=after[side].hwnd;
        with_app(hwnd,|a| {
            // 切回项目时与切回页签同一判断：离开前停在末尾的定位到第一条未读，不直接跳底吞掉未读；
            // 只定位不清未读，滚到底看完或再次离开时才算已读。
            if read[side] && reading(hwnd,&a.chat) { a.revisit(); a.acknowledge(); }
            if changed {
                a.motion.change_page(hwnd);
                a.show_waiting_cli();
                a.cli_pending();
            }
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
        stock(&desk);
    }
    let old=view();
    let side=focus.unwrap_or_else(||landing(next,LAST.get()));
    arrive(next,side,[true;2])?;
    if next!=old {
        PREVIOUS.with_borrow_mut(|stack| {
            if stack.len()>=32 { stack.remove(0); }
            stack.push(old);
        });
    }
    locate(side);
    Ok(())
}

/// 启动时落到上次那棵工作树、上次用的那一栏。先定好栏再分，聊着的会话不会被来回搬到空白标签后面。
pub(super) fn enter(next:usize,side:usize)->Result<()> {
    let side=DESKS.with_borrow(|ds|first_side(&ds[next],Some(side)));
    arrive(next,side,[false;2])
}

/// 换到这棵工作树时先看哪一栏：回到它上次用的那一栏，分成两个窗口的留在正用的那个窗口。
fn landing(next:usize,same:usize)->usize {
    if screens::mode()==screens::Mode::Chats { same } else { DESKS.with_borrow(|ds|first_side(&ds[next],ds[next].side.get())) }
}

/// 分栏要按落脚的那一栏来定，先记下再换。
pub(super) fn arrive(next:usize,side:usize,read:[bool;2])->Result<()> {
    let last=LAST.replace(side);
    display(next,read).inspect_err(|_|LAST.set(last))
}

fn back(side:usize) {
    if sidebar::return_from_visit() { return }
    let Some(index)=PREVIOUS.with_borrow(|s|s.last().copied()) else { return };
    let side=landing(index,side);
    if arrive(index,side,[true;2]).is_err() { return sidebar::error(crate::language::tr("无法返回，当前会话已保留","Can't go back. This chat is kept")) }
    PREVIOUS.with_borrow_mut(|s| { s.pop(); });
    sidebar::selected(current().unwrap().dir.clone());
    locate(side);
}

pub(in crate::window) fn has_back()->bool {
    sidebar::can_return() || PREVIOUS.with_borrow(|s|!s.is_empty())
}

pub(in crate::window) fn controls(p:&Paint,a:&App,l:&tabs::Layout) {
    if sidebar::drop_side()==Some(a.side) {
        p.label(l.view,l.area(tabs::Hit::View)[1]+2.,l.tools-l.view-4.,crate::language::tr("松开切换工作树","Drop to switch worktree"),&p.fonts.bold,PAL.link);
        return
    }
    if !l.search && l.back {
        let [x,y,w,h]=l.area(tabs::Hit::Back);
        p.paragraph(rect(x,y,w,h),"←",&p.fonts.action,PAL.text);
    }
}

pub(in crate::window) fn permission_menu(hwnd:HWND) {
    if with_app(hwnd,|a|a.can_switch_permission())!=Some(true) {
        feedback(hwnd,crate::language::tr("请等当前会话空闲后再切换权限","Wait until this chat is idle"));
    } else if sidebar::menu::permission_menu(hwnd).is_err() {
        feedback(hwnd,crate::language::tr("无法打开权限菜单","Cannot open permissions"));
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
        Back=>back(side),
        Solo|Team if with_app(hwnd,|a|a.chat.relay.in_talk(a.chat.key))==Some(true)=>{ with_app(hwnd,|a|if hit==Team { a.open_talk(); } else { a.close_drawer(); }); }
        Solo|Team=>{
            let on=with_app(hwnd,|a|{
                let was=a.chat.flow;
                let next=(hit==Team).then(||was.unwrap_or_else(sidebar::last_flow));
                a.set_flow(next);
                a.show_header_info();
                was.is_some()
            });
            // 已经是团队时再点，打开三家的分工。
            if hit==Team && on==Some(true) {
                // 点的不一定是正在用的那一栏，设置页要对着点的这条会话。
                settle_on(side);
                if center::open(center::Tab::Roles).is_err() { feedback(hwnd,crate::language::tr("暂时打不开设置","Could not open settings")); }
            }
            restore::changed();
            notify();
        }
        Swap=>columns::swap(),
        Fold=>columns::fold(),
        Peer if columns::lead().is_some()=>columns::open_team(),
        // 按钮亮着金色时直接去等人的那一条，不只是换一栏。
        Peer=>{
            let asking=other_pane(hwnd,|a|(0..=a.sessions.others.len()).map(|i|a.slot(i)).filter(|c|!c.marks.archived).find_map(|c|{
                let state=c.display(false);
                (state.priority()==0).then(||sidebar::Target::display(a.hwnd,c,state))
            })).flatten();
            match asking {
                Some(t)=>{ let _=match t.request { Some(key)=>sidebar::visit_request(t.pane,t.session,t.turn,key),None=>sidebar::visit_step(t.pane,t.session,t.turn) }; }
                None=>locate(1-side),
            }
        }
        Add=>if sidebar::menu::tab_menu(hwnd,x).is_err() { feedback(hwnd,crate::language::tr("无法打开对话菜单","Could not open the chat menu")); },
        _=>return false,
    }
    unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
    true
}
