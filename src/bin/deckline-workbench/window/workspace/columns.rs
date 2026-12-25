//! 哪条会话放在哪一栏、哪一栏在左边。
//! 单人会话由用户拖标签分栏；团队会话自动分成两栏，主对话一栏、队友一栏，主对话在左在右由用户定。
use super::*;
use std::collections::HashSet;

/// 这一栏在团队分栏里的角色。
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub(in crate::window) enum Role { #[default] Plain, Main, Member }

thread_local! {
    /// 第 0 栏现在放在右边。
    static FLIP:Cell<bool>=const { Cell::new(false) };
    /// 团队分栏时主对话放右边。用户换过就记住。
    static MAIN_RIGHT:Cell<bool>=const { Cell::new(false) };
    /// 队友栏现在展开着。
    static OPEN:Cell<bool>=const { Cell::new(false) };
    /// 用户收起了队友栏的主对话，和工作现场一起保存。
    static FOLDED:RefCell<HashSet<u64>>=RefCell::new(HashSet::new());
    /// 刚关掉或拖走最后一个标签的那一栏。
    static EMPTIED:Cell<Option<HWND>>=const { Cell::new(None) };
    /// 已经替用户翻到前面的那个请求，同一个只翻一次。
    static RAISED:Cell<(u64,u64)>=const { Cell::new((0,0)) };
    static BUSY:Cell<bool>=const { Cell::new(false) };
}

/// 窗口至少这么宽才放得下两栏。
pub(super) const ROOM:f32=944.;

pub(super) fn reset() {
    FLIP.set(false);
    MAIN_RIGHT.set(false);
    OPEN.set(false);
    EMPTIED.set(None);
    RAISED.set((0,0));
    FOLDED.with_borrow_mut(HashSet::clear);
}

pub(super) fn restore_main_side(right:bool) { MAIN_RIGHT.set(right); }
pub(super) fn main_right()->bool { MAIN_RIGHT.get() }

/// 这一栏是不是放在右边。
pub(in crate::window) fn right(side:usize)->bool { (side==1)!=FLIP.get() }
/// 左边（0）或右边（1）现在是第几栏。
pub(super) fn at(position:usize)->usize { position^FLIP.get() as usize }
/// 主对话所在的栏。没有按团队分栏时为空。
pub(super) fn lead()->Option<usize> { current().and_then(|d|d.lead.get()) }
/// 按团队分栏时，队友栏是不是展开着。
pub(super) fn split()->Option<bool> { lead().map(|_|OPEN.get()) }

/// 新会话、历史记录这些都开在主对话那一栏，队友栏只放队友。
pub(in crate::window) fn home(hwnd:HWND)->HWND {
    lead().and_then(|l|panes::visible().filter(|pair|pair[1-l].hwnd==hwnd).map(|pair|pair[l].hwnd)).unwrap_or(hwnd)
}

/// 选了分工流程，或者正有队友在替它干活。
fn team(a:&App)->bool {
    let c=&a.chat;
    c.active && !c.temporary && !c.relay.background() && (c.flow.is_some() || c.relay.live())
}

/// 这一栏前面是用户自己开的会话，不能拿来放队友。两边都归用户放时，新开还没用的也算。
fn taken(a:&App)->bool { !a.chat.relay.background() && (a.filled(&a.chat) || a.chat.explicit && !screens::gathered()) }

/// 用户点开的队友，派活的那条已经关了：没有人带它，单独看，不塞进别人的队友栏。
fn orphan(member:&App,other:&App)->bool {
    let c=&member.chat;
    c.relay.background() && member.sessions.previews.contains(&c.key) && !(0..=other.sessions.others.len()).map(|i|other.slot(i)).any(|l|l.relay.leads(c) && !l.marks.archived)
}

fn find_lead(apps:&[&App;2],visiting:bool)->Option<usize> {
    let own=|i:usize|team(apps[i]) && !taken(apps[1-i]) && !orphan(apps[1-i],apps[i]);
    // 单人会话里点开它以前的队友，两条并排看。关掉队友、换到别的会话就收回一栏。
    let beside=|i:usize|apps[1-i].chat.relay.background() && !apps[i].chat.relay.background() && apps[i].chat.relay.leads(&apps[1-i].chat);
    // 点到队友栏上时，主对话还是原来那条。
    if let Some(l)=lead() && (own(l) || visiting && beside(l)) { return Some(l) }
    let side=panes::side();
    if own(side) { return Some(side) }
    // 停在队友上，或停在垫着的空白会话上，主对话都是对面那条。
    let front=&apps[side].chat;
    (front.relay.background() && beside(1-side) || (front.relay.background() || apps[side].spare(front)) && own(1-side)).then_some(1-side)
}

/// 用户点名要看这一栏里自己的会话：这一栏就不再当队友栏，由它重新决定谁是主对话。
pub(super) fn claim(side:usize) {
    if let Some(desk)=current() && desk.lead.get().is_some_and(|l|l!=side) { desk.lead.set(None); }
    panes::settle_on(side);
    follow();
}

/// 一条消息处理完后，按现在的会话重新决定怎么分栏。
pub(super) fn follow() {
    /// 中途出错也要放开，不然以后都不再自动分栏。
    struct Free;
    impl Drop for Free { fn drop(&mut self) { BUSY.set(false); } }
    if splitter::dragging() || BUSY.replace(true) { return }
    let _free=Free;
    let was=screens::single();
    if settle() || was!=screens::single() { screens::reflow(was); }
}

/// 只更新归属和角色，不动窗口。返回要不要重新摆放。
pub(super) fn settle()->bool {
    let Some(desk)=current() else { return false };
    if desk.apps.iter().any(|a|a.try_borrow_mut().is_err()) { return false }
    let mut moved=merge(&desk);
    let visiting=desk.visiting.get();
    let found=find_lead(&[&desk.apps[0].borrow(),&desk.apps[1].borrow()],visiting);
    // 看完队友关掉了，或主对话改成单人了，回到那条主对话，不停在垫着的空白会话上。
    if found.is_none() && let Some(l)=lead() && panes::side()!=l && { let a=desk.apps[1-l].borrow(); a.spare(&a.chat) || visiting && !a.filled(&a.chat) } { panes::settle_on(l); }
    desk.visiting.set(found.is_some_and(|l|!team(&desk.apps[l].borrow())));
    let one=screens::gathered();
    if one { gather(&desk,found.unwrap_or(panes::side())); }
    dress(&desk,found);
    let key=found.map(|l|desk.apps[l].borrow().chat.key);
    let open=key.is_some_and(|k|!folded(k)) && screens::roomy();
    moved|=desk.lead.replace(found)!=found;
    moved|=OPEN.replace(open)!=open;
    // 一栏变两栏时，主对话放到用户选的那一边。用户自己分好的两栏不去动它。
    if one && let Some(l)=found { moved|=FLIP.replace((l==1)!=MAIN_RIGHT.get())!=((l==1)!=MAIN_RIGHT.get()); }
    moved
}

/// 用户分出来的一栏没有会话了，合回一栏。不在眼前的项目，等回到那里再合。
fn merge(desk:&Desk)->bool {
    let Some(side)=EMPTIED.get().and_then(|h|desk.panes.iter().position(|p|p.hwnd==h)) else { return false };
    EMPTIED.set(None);
    if screens::prefers_single() || screens::mode()==screens::Mode::Chats || desk.apps[side].borrow().used()>0 { return false }
    panes::settle_on(1-side);
    screens::keep_single();
    true
}

/// 从侧栏、提醒或「全部会话」打开队友时，它的主对话也一起到前面。
/// 只在点名打开时才换：队友栏的说明底下可能还压着别的主对话的队友，点一下说明不算。
pub(super) fn open_owner() {
    let Some(desk)=current() else { return };
    let side=panes::side();
    let n={
        let (a,b)=(desk.apps[side].borrow(),desk.apps[1-side].borrow());
        if !a.chat.relay.background() { return }
        if b.chat.relay.leads(&a.chat) {
            // 主对话是单人的，点开队友就是要两条对着看，以前收起过也展开。
            if !team(&b) { FOLDED.with_borrow_mut(|f|f.remove(&b.chat.key)); }
            return
        }
        (0..=b.sessions.others.len()).find(|&i|!b.slot(i).marks.archived && b.slot(i).relay.leads(&a.chat))
    };
    if let Some(n)=n {
        let mut b=desk.apps[1-side].borrow_mut();
        b.switch_quietly();
        b.select_slot_quietly(n);
    }
}

/// 只放一栏时，用户自己开的会话都收在正看的这一栏，标签只有一行。
fn gather(desk:&Desk,to:usize) {
    let keys={
        let a=desk.apps[1-to].borrow();
        (0..=a.sessions.others.len()).map(|i|a.slot(i)).filter(|c|!c.relay.background() && a.filled(c)).map(|c|c.key).collect::<Vec<_>>()
    };
    for key in keys { shift(desk,1-to,key,false); }
}

/// 标好两栏的角色，挑出队友栏要显示的队友。
fn dress(desk:&Desk,lead:Option<usize>) {
    let keys=lead.map_or(Vec::new(),|l|{
        let (a,b)=(desk.apps[l].borrow(),desk.apps[1-l].borrow());
        (0..=b.sessions.others.len()).map(|i|b.slot(i)).filter(|c|c.relay.background() && b.sessions.previews.contains(&c.key) && a.chat.relay.leads(c)).map(|c|c.key).collect()
    });
    for (i,cell) in desk.apps.iter().enumerate() {
        let role=match lead { None=>Role::Plain,Some(l) if l==i=>Role::Main,_=>Role::Member };
        let mut a=cell.borrow_mut();
        if role==Role::Member { pick(&mut a,&keys); }
        if a.sessions.role!=role || a.sessions.team!=keys {
            a.sessions.role=role;
            a.sessions.team=keys.clone();
            unsafe { let _=InvalidateRect(Some(a.hwnd),None,false); }
        }
    }
}

/// 正在这一栏里写东西：聊天草稿、提问的回答，或 CLI 里没发的字。
pub(super) fn typing(a:&App)->bool { a.slot_draft(&a.chat) || a.chat.tasks.answering() || a.cli_visible() && !a.chat.cli_unsent().trim().is_empty() }

/// 队友栏先看等用户处理的，其次看正在干活的。正在给某位队友写话时不换走。
fn pick(b:&mut App,keys:&[u64]) {
    let typing=typing(b);
    let find=|b:&App,f:&dyn Fn(&chat::Chat)->bool|(0..=b.sessions.others.len()).rev().find(|&i|keys.contains(&b.slot(i).key) && f(b.slot(i)));
    let waiting=find(b,&|c|c.tasks.pending().is_some() || c.cli_request().is_some())
        .map(|i|(i,(b.slot(i).key,b.slot(i).tasks.items().next().map(|v|v.0).or_else(||b.slot(i).cli_request().map(|r|r.0)).unwrap_or(0))));
    let mut next=None;
    if let Some((i,stamp))=waiting { if RAISED.replace(stamp)!=stamp && !typing { next=Some(i); } } else { RAISED.set((0,0)); }
    if next.is_none() && !keys.contains(&b.chat.key) { next=find(b,&|c|c.working()).or_else(||find(b,&|_|true)); }
    if let Some(i)=next.filter(|&i|i!=b.sessions.active) {
        b.switch_quietly();
        b.select_slot_quietly(i);
        b.show_waiting_cli();
    }
}

pub(super) fn folded(key:u64)->bool { FOLDED.with_borrow(|f|f.contains(&key)) }
pub(super) fn keep_folded(key:u64) { FOLDED.with_borrow_mut(|f|f.insert(key)); }

/// 收起队友栏，队友照常干活。
pub(super) fn fold() {
    let Some(l)=lead() else { return };
    let Some(desk)=current() else { return };
    keep_folded(desk.apps[l].borrow().chat.key);
    restore::changed();
    panes::settle_on(l);
    follow();
    panes::locate(l);
}

/// 点「队友」：放得下就展开队友栏，放不下就整栏换过去看，再点回来。
pub(super) fn open_team() {
    let Some(l)=lead() else { return };
    if panes::side()!=l { return panes::locate(l) }
    if let Some(desk)=current() { let key=desk.apps[l].borrow().chat.key; FOLDED.with_borrow_mut(|f|f.remove(&key)); restore::changed(); }
    follow();
    if screens::single() { panes::locate(1-l); }
}

/// 两栏左右对调。团队分栏时记住主对话放哪边。
pub(super) fn swap() {
    splitter::cancel();
    FLIP.set(!FLIP.get());
    if let Some(l)=lead() {
        MAIN_RIGHT.set(right(l));
        sidebar::save_main_side(right(l));
    }
    splitter::mirror();
    let _=screens::rehost();
    sidebar::changed();
}

/// 团队分栏时主对话放哪边。
pub(super) fn set_main_right(value:bool) {
    if lead().is_some_and(|l|right(l)!=value) && !screens::single() { return swap() }
    MAIN_RIGHT.set(value);
    sidebar::save_main_side(value);
}

/// 这一栏最后一个标签没了。
pub(in crate::window) fn emptied(pane:HWND) { EMPTIED.set(Some(pane)); }

/// 能不能搬走：正在读记录、协作或顺便问的先留在原处。
fn movable(a:&App,c:&chat::Chat)->bool {
    !c.relay.live() && !c.loading && !c.listing && !a.btw_running(c) && a.chat.active && !a.chat.loading && a.details.is_none() && a.replay.is_none() && a.loading.is_none()
        && !if c.active { a.files.reading() } else { c.files.reading() }
}

fn take(a:&mut App,key:u64)->Option<chat::Chat> {
    let n=a.find_key(key)?;
    if n==a.sessions.active {
        let next=(0..=a.sessions.others.len()).filter(|&i|i!=n && !a.slot(i).marks.archived && !a.slot(i).relay.background()).min_by_key(|&i|i.abs_diff(n));
        if let Some(i)=next { a.select_slot_quietly(i); }
        else {
            let c=a.new_slot();
            a.sessions.others.push(c);
            a.select_slot_quietly(a.sessions.others.len());
            a.start_as(sessions::starters()[0]);
        }
    }
    let n=a.find_key(key)?;
    let active=a.sessions.active;
    if n==active { return None }
    let draft=a.release_btw(key);
    let mut c=a.sessions.others.remove(n-usize::from(n>active));
    if n<active { a.sessions.active-=1; }
    c.btw_draft=chat::join_btw(&draft,&c.btw_draft);
    Some(c)
}

/// 搬来会话后，原先垫着的空白标签不再留着。
fn drop_blank(b:&mut App) {
    let keep=b.chat.key;
    let blank=(0..=b.sessions.others.len()).map(|i|b.slot(i)).filter(|c|c.key!=keep && b.spare(c)).map(|c|c.key).collect::<Vec<_>>();
    for key in blank { if let Some(mut c)=take(b,key) { c.client=None; } }
}

/// 一条会话换到的位置和新编号。
pub(super) struct Moved { pub key:u64,pub agent:&'static str,pub old:u32,pub number:u32,pub side:usize,pub pane:HWND }

fn put(b:&mut App,mut c:chat::Chat,preview:bool)->Moved {
    let old=c.number;
    // 旧存档里两栏各自编号，可能撞上。
    if (0..=b.sessions.others.len()).any(|i|b.slot(i).number==old) { c.number=b.next_number(); }
    if let Some(t)=&c.terminal { t.rehost(b.hwnd,c.key); }
    if let Some(s)=&c.guard_label { s.locate(sidebar::main_frame().0 as isize,b.hwnd.0 as isize); }
    c.woken=true;
    if preview { b.sessions.previews.insert(c.key); }
    let moved=Moved { key:c.key,agent:c.agent(),old,number:c.number,side:b.side,pane:b.hwnd };
    b.sessions.others.push(c);
    unsafe { SetTimer(Some(b.hwnd),chat::POLL,16,None); }
    moved
}

/// 把一条会话连同正文、草稿、附件和正在跑的回复搬到另一栏，它空闲的队友换到对面。`front` 为真时搬过去就显示它。
pub(super) fn shift(desk:&Desk,from:usize,key:u64,front:bool)->bool {
    let (Ok(mut a),Ok(mut b))=(desk.apps[from].try_borrow_mut(),desk.apps[1-from].try_borrow_mut()) else { return false };
    let Some(n)=a.find_key(key) else { return false };
    let ready=b.chat.active && !b.chat.loading && b.details.is_none() && b.replay.is_none() && b.loading.is_none();
    if !ready || a.slot(n).relay.background() || !movable(&a,a.slot(n)) { return false }
    let members=(0..=b.sessions.others.len()).map(|i|b.slot(i)).filter(|c|c.relay.background() && a.slot(n).relay.leads(c)).map(|c|c.key).collect::<Vec<_>>();
    if members.iter().any(|&k|b.find_key(k).is_none_or(|i|!movable(&b,b.slot(i)))) { return false }
    let Some(chat)=take(&mut a,key) else { return false };
    let mut moved=Vec::new();
    for k in members {
        let preview=b.sessions.previews.remove(&k);
        if let Some(c)=take(&mut b,k) { moved.push(put(&mut a,c,preview)); }
    }
    moved.push(put(&mut b,chat,false));
    for m in &moved {
        let app=if m.side==from { &mut a } else { &mut b };
        if let Some(i)=app.find_key(m.key) { relay::rehome(app.slot_mut(i),&moved,1-from); }
    }
    if front && let Some(i)=b.find_key(key) { b.select_slot_quietly(i); drop_blank(&mut b); }
    unsafe { for h in [a.hwnd,b.hwnd] { let _=InvalidateRect(Some(h),None,false); } }
    drop((a,b));
    restore::changed();
    true
}

/// 标签拖到了某一栏的左半、右半或整栏。
pub(super) fn drop_tab(from:HWND,key:u64,to_right:bool) {
    use crate::language::tr;
    let Some((desk,side))=owner(from) else { return };
    // 团队分栏里拖到对面，就是把主对话换边。
    if lead().is_some() && !screens::single() { if right(side)!=to_right { swap(); } return }
    if screens::single() {
        if !screens::roomy() { return feedback(from,tr("窗口太窄，放不下两栏","The window is too narrow for two columns")) }
        if lead().is_some() { set_main_right(to_right); return open_team() }
    } else if right(side)==to_right { return }
    let only=desk.apps[side].borrow().used()<=1;
    if !shift(&desk,side,key,true) { return feedback(from,tr("这条会话正在协作或读取记录，结束后再移动","This chat is in a team task or loading. Move it later")) }
    if screens::single() {
        FLIP.set((side==0)!=to_right);
        panes::settle_on(1-side);
        screens::set_single(false);
    } else if only { emptied(from); }
    panes::locate(1-side);
    follow();
}

/// 把标签挪到同一栏的另一个位置。
pub(super) fn reorder(from:HWND,key:u64,to:usize) {
    with_app(from,|a|{
        let Some(n)=a.find_key(key) else { return };
        let to=to.min(a.sessions.others.len());
        if n==to { return }
        let active=a.sessions.active;
        if n==active { a.sessions.active=to; }
        else {
            let c=a.sessions.others.remove(n-usize::from(n>active));
            let rest=active-usize::from(n<active);
            // 当前会话不在这份名单里，插入位置在它后面时少算一个。
            a.sessions.others.insert(to-usize::from(to>rest),c);
            a.sessions.active=rest+usize::from(to<=rest);
        }
    });
    restore::changed();
    unsafe { let _=InvalidateRect(Some(from),None,false); }
}

/// 团队分栏只剩一栏时，按钮上写的队友数和最要紧的状态。
pub(super) fn peer_state(hwnd:HWND)->Option<(usize,Change)> {
    let main=lead().and_then(|l|panes::visible().map(|pair|pair[l].hwnd==hwnd))?;
    other_pane(hwnd,|a|{
        let each=|c:&chat::Chat|c.display(a.slot_draft(c));
        if !main { return (1,each(&a.chat)) }
        let team=(0..=a.sessions.others.len()).map(|i|a.slot(i)).filter(|c|a.sessions.team.contains(&c.key)).map(each).collect::<Vec<_>>();
        (team.len(),team.into_iter().min_by_key(|s|s.priority()).unwrap_or(Change::Session("")))
    })
}
