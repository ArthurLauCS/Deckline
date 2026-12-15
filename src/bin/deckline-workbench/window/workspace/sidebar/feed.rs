//! 待处理直接从各会话读取。动态只留摘要和跳转标识，不持有审批对象、附件或整段输出。
use super::*;
use std::collections::VecDeque;

#[derive(Clone,Copy,PartialEq,Eq,Default)]
pub(super) enum Tab { #[default] Trees, Inbox, Chats, Log }

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(in crate::window) enum Change {
    Session(&'static str),
    RelayDecision,Delayed,
    Running,Request(u64,&'static str),Resolved,Done,Partial,Stopped,Failed,Closed,Unread,Interrupted,
}

impl Change {
    pub(super) fn label(self) -> (&'static str,u32) {
        match self {
            Self::Session(label)=>(label,match label { "有草稿"=>PAL.link,"当前"=>PAL.text,_=>PAL.muted }),
            Self::Running=>("运行中",PAL.link),
            Self::Delayed=>("接力等回复",PAL.gold),
            Self::RelayDecision=>("协作待核对",PAL.gold),
            Self::Request(_,s)=>(s,PAL.gold),
            Self::Resolved=>("请求结束",PAL.muted),
            Self::Done=>("已完成",PAL.pos),
            Self::Partial=>("操作未完成",PAL.gold),
            Self::Interrupted=>("上轮待核对",PAL.gold),
            Self::Stopped=>("已停止",PAL.muted),
            Self::Failed=>("本轮失败",PAL.neg),
            Self::Closed=>("连接断开",PAL.neg),
            Self::Unread=>("新回复",PAL.pos),
        }
    }

    pub(in crate::window::workspace) fn rank(self) -> usize {
        match self { Self::Request(..)|Self::RelayDecision=>0,Self::Unread=>1,_=>2 }
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct Target {
    pub pane:HWND,
    pub session:u64,
    pub turn:u64,
    pub request:Option<u64>,
}

impl Target {
    pub(super) fn at(pane:HWND,chat:&chat::Chat,request:Option<u64>) -> Self {
        Self { pane,session:chat.key,turn:chat.turn,request }
    }
}

#[derive(Clone)]
pub(super) struct Row {
    pub children:usize,
    pub assist:Option<Target>,
    pub pinned:bool,
    pub agent:&'static str,
    pub target:Target,
    pub kind:Change,
    pub detail:String,
    pub stamp:String,
}

impl Row {
    fn new(pane:HWND,chat:&chat::Chat,kind:Change,detail:&str) -> Self {
        let detail=if chat.claude.is_some() && chat.temporary { "Claude 临时会话" } else { detail };
        let request=if let Change::Request(k,_)=kind { Some(k) } else { None };
        let detail=detail.lines().next().unwrap_or("").trim().chars().take(80).collect();
        Self { children:0,assist:None,target:Target::at(pane,chat,request),agent:chat.agent(),kind,detail,stamp:String::new(),pinned:chat.marks.pinned }
    }
}

#[derive(Clone,Copy)]
pub(super) struct Place {
    pub view:usize,
    pub target:Target,
    pub preview:bool,
    pub focus:HWND,
}

#[derive(Default)]
pub(super) struct Feed {
    pub tab:Tab,
    pub notices:desktop::Notices,
    pub all_projects:bool,
    pub archived:bool,
    pub collaboration:bool,
    pub expanded:std::collections::HashSet<u64>,
    pub search:String,
    search_cache:RefCell<HashMap<u64,(String,String,String)>>,
    pub log:VecDeque<Row>,
    pub paused:Option<VecDeque<Row>>,
    pub unseen:usize,
    pub filter:Option<(String,usize)>,
    pub top:usize,
    pub back:Option<Place>,
    pub last:Option<Target>,
    // 点击取上次真正画出的目标，避免更新排队期间用变动后的行号跳转。
    pub shown:Vec<Row>,
    pub peek:Option<Row>,
    pub shortcuts:HashMap<usize,Target>,
}

pub(in crate::window) fn record(hwnd:HWND,chat:&chat::Chat,kind:Change,detail:&str) {
    access(|b| {
        let mut row=Row::new(hwnd,chat,kind,detail);
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        if let Some(time)=sessions::local_time(now) {
            row.stamp=format!("{:02}:{:02}:{:02}",time.wHour,time.wMinute,time.wSecond);
        }
        desktop::record(b,chat,row.target,kind);
        let ask=matches!(kind,Change::Request(..)|Change::RelayDecision);
        if ask || matches!(kind,Change::Done|Change::Partial) {
            unsafe { let _=PostMessageW(Some(hwnd),NEW_NOTICE,WPARAM(chat.key as usize),LPARAM(ask as isize)); }
        }
        let visible=b.expanded() && b.tab()==Tab::Log;
        let blocking=matches!(kind,Change::Request(..)|Change::RelayDecision|Change::Failed|Change::Closed|Change::Partial|Change::Delayed);
        let frame=unsafe { GetAncestor(hwnd,GA_ROOT) };
        let background=unsafe { GetForegroundWindow()!=frame };
        let hidden=chat.unread || !reading(hwnd,chat);
        let reply=matches!(kind,Change::Done|Change::Partial);
        if (reply || matches!(kind,Change::Resolved|Change::Stopped|Change::Running|Change::Session(_)|Change::Closed|Change::Failed)) && b.alert.as_ref().is_some_and(|a|a.0.session==chat.key) {
            b.alert=None;
        }
        let has_request=b.alert.as_ref().is_some_and(|a|a.0.request.is_some());
        if b.shelf.reminders!=Reminders::Mute && (blocking && (!has_request || row.target.request.is_some()) || b.shelf.reminders!=Reminders::Important && hidden && reply && b.alert.is_none()) {
            let (label,tone)=kind.label();
            let name=owner(hwnd).map(|(d,side)|{
                format!("{} · {} {} #{}",b.task_title(&d.dir),if side==0 { "左" } else { "右" },chat.agent(),chat.number)
            }).unwrap_or_default();
            if unsafe { SetTimer(Some(b.hwnd),ALERT,6000,None) }!=0 {
                if b.editing.is_none() && b.naming.is_none() { b.notice.clear(); }
                let tag=chat.relay.tag().map_or(String::new(),|id|format!("  ·  {id}"));
                b.alert=Some((row.target,format!("{label}{tag}    {name}    ›"),tone));
            }
            if blocking && background && !cfg!(test) {
                let flash=FLASHWINFO { cbSize:std::mem::size_of::<FLASHWINFO>() as u32,hwnd:frame,dwFlags:FLASHW_TRAY,uCount:2,dwTimeout:0 };
                unsafe { let _=FlashWindowEx(&flash); }
            }
        }
        let feed=&mut b.feed;
        feed.log.push_front(row);
        // 与正式版最近操作记录保持相同的条数上限。
        feed.log.truncate(200);
        if !visible || feed.paused.is_some() {
            b.feed.unseen+=1;
        } else if b.feed.top>0 { b.feed.top+=1; }
    });
    notify();
}

impl Feed {
    pub fn select(&mut self,tab:Tab) {
        self.tab=tab;
        self.all_projects=false;
        self.archived=false;
        self.collaboration=false;
        self.search.clear();
        self.search_cache.get_mut().clear();
        self.top=0;
        self.filter=None;
        self.paused=None;
        self.shown.clear();
        self.peek=None;
        if tab==Tab::Log { self.unseen=0; }
    }

    pub fn pause(&mut self) {
        if self.paused.take().is_none() { self.paused=Some(self.log.clone()); }
        else { self.unseen=0; self.top=0; }
    }

    pub fn history(&self) -> &VecDeque<Row> { self.paused.as_ref().unwrap_or(&self.log) }
}

impl Sidebar {
    // 每条已打开会话只占一行。有多项审批时直接定位第一项，具体请求仍由待处理页列出。
    pub(super) fn chats(&self)->Vec<Row> {
        let mut rows=Vec::new();
        let mut grouped=HashMap::new();
        let selected=self.tree_index.get(&key(&self.selected)).map(|v|v.0);
        DESKS.with_borrow(|ds|for desk in ds {
            let project=self.tree_index.get(&key(&desk.dir)).map(|v|v.0);
            let lost=self.missing.contains(&key(&desk.dir)) || project.is_none() && !desk.dir.is_dir();
            if !lost && !self.feed.all_projects && project!=selected { continue }
            for cell in &desk.apps {
                let Ok(a)=cell.try_borrow() else { continue };
                for i in 0..=a.sessions.others.len() {
                    let c=a.slot(i);
                    if c.marks.archived!=self.feed.archived && !c.relay.background() || !a.listed(c) { continue }
                    let mut children=Vec::new();
                    if !c.relay.background() {
                        for (side,number,agent,id) in c.relay.recorded_peers() {
                            let Ok(worker)=desk.apps[side].try_borrow() else { continue };
                            let Some(peer)=std::iter::once(&worker.chat).chain(&worker.sessions.others)
                                .find(|p|p.number==number && p.agent()==agent && p.relay.belongs(&id)) else { continue };
                            if !children.contains(&peer.key) { children.push(peer.key); }
                        }
                    }
                    if !children.is_empty() { grouped.insert(c.key,children); }
                    let mut matches=true;
                    if !self.feed.search.is_empty() {
                        let name=self.labels.get(&desk.dir).map_or("",String::as_str);
                        let title=a.slot_title(c);
                        let mut cache=self.feed.search_cache.borrow_mut();
                        if cache.len()>1024 { cache.clear(); }
                        let entry=cache.entry(c.key).or_default();
                        if entry.0!=title || entry.1!=name || entry.2.is_empty() {
                            *entry=(title.into(),name.into(),format!("{title} {} #{} {} {name} {}",c.agent(),c.number,c.mode(),if a.side==0 { "左栏" } else { "右栏" }).to_lowercase());
                        }
                        matches=self.feed.search.split_whitespace().all(|q|entry.2.contains(q) || c.relay.task_number().is_some_and(|s|s.to_lowercase().contains(q)));
                    }
                    let kind=if c.stopping { Change::Session("停止中") }
                        else if c.relay.needs_decision(c.key) { Change::RelayDecision }
                        else if let Some((k,label,_))=c.tasks.items().next() { Change::Request(k,label) }
                        else if c.unread && c.outcome==Some(Change::Partial) { Change::Partial }
                        else if c.unread { Change::Unread }
                        else if c.busy || c.agents>0 { Change::Running }
                        else if c.relay.live() { Change::Session(c.relay.progress(c.key)) }
                        else if c.disconnected { Change::Closed }
                        else if let Some(k @ (Change::Failed|Change::Partial|Change::Closed|Change::Interrupted))=c.outcome { k }
                        else if a.slot_draft(c) || c.has_spare() { Change::Session("有草稿") }
                        else if c.asleep() { Change::Session("已休眠") }
                        else if c.outcome==Some(Change::Stopped) { Change::Stopped }
                        else if c.active && foreground(a.hwnd) { Change::Session("当前") }
                        else { Change::Session("已打开") };
                    let mut row=Row::new(a.hwnd,c,kind,a.slot_title(c));
                    if let Some(item)=c.relay.attention(c.key) {
                        row.assist=Some(Target { pane:item.pane,session:item.session,turn:item.turn,request:Some(item.request) });
                        row.detail=item.compact();
                    }
                    if c.temporary && !c.marks.name.is_empty() { row.detail=c.marks.name.clone(); }
                    row.stamp=if let Some(id)=c.relay.task_number() { id }
                    else { c.mode().into() };
                    if lost { row.detail=format!("找回 · {} · {}",projects::name(&desk.dir),row.detail); }
                    if c.relay.background() { row.detail=format!("↳ {}",row.detail); }
                    rows.push((row,c.relay.background(),matches));
                }
            }
        });
        let mut peers=HashMap::new();
        let mut matched=std::collections::HashSet::new();
        let mut rows=rows.into_iter().filter_map(|(r,peer,hit)|{
            if hit { matched.insert(r.target.session); }
            if peer { peers.insert(r.target.session,r); None } else { Some(r) }
        }).collect::<Vec<_>>();
        rows.sort_by_key(|r|(!r.pinned,if r.assist.is_some() { 0 } else { match r.kind {
            Change::Request(..)|Change::RelayDecision=>0, Change::Unread=>1, Change::Failed|Change::Partial|Change::Closed|Change::Interrupted=>2,
            Change::Running=>3, Change::Session("有草稿")=>4, _=>5,
        }}));
        let mut result=Vec::new();
        for mut row in rows {
            let key=row.target.session;
            let children=grouped.remove(&key).unwrap_or_default();
            let child_hit=children.iter().any(|k|matched.contains(k));
            let hit=matched.contains(&key);
            let expanded=self.feed.collaboration || self.feed.expanded.contains(&key) || !self.feed.search.is_empty() && (hit || child_hit);
            row.children=children.len();
            if !self.feed.collaboration && (hit || child_hit) { result.push(row); }
            for id in children {
                if let Some(child)=peers.remove(&id) && expanded && (hit || matched.contains(&id)) { result.push(child); }
            }
        }
        // 发起者被归档或已关闭时，专用会话仍能在协作筛选中找回。
        if self.feed.collaboration {
            let mut rest=peers.into_values().filter(|r|matched.contains(&r.target.session)).collect::<Vec<_>>();
            rest.sort_by_key(|r|r.target.session);
            result.extend(rest);
        }
        result
    }

    pub(super) fn project(&self,path:&Path) -> Option<(&Project,&Tree)> {
        let &(i,j)=self.tree_index.get(&key(path))?;
        let p=self.list.get(i)?;
        Some((p,p.trees.get(j)?))
    }

    pub(super) fn items(&self,filtered:bool) -> Vec<Row> {
        let mut rows=Vec::new();
        let filter=if filtered { self.feed.filter.as_ref() } else { None };
        DESKS.with_borrow(|ds|for desk in ds {
            if let Some((root,_))=filter && !self.project(&desk.dir).is_some_and(|(p,_)|key(p.root())==*root) { continue }
            for cell in &desk.apps {
                let Ok(app)=cell.try_borrow() else { continue };
                for i in 0..=app.sessions.others.len() {
                    let c=app.slot(i);
                    task_states(c,|kind,detail|{
                        if filter.is_some() || kind!=Change::Running { rows.push(Row::new(app.hwnd,c,kind,detail)); }
                    });
                }
            }
        });
        if let Some((_,rank))=filter { rows.retain(|r|r.kind.rank()==*rank); }
        rows.sort_by_key(|r|(r.kind.rank(),r.target.request.unwrap_or(r.target.turn)));
        rows
    }
}

fn origin() -> Option<Place> {
    let (pane,focus)=panes::focus()?;
    with_app(pane.hwnd,|a|Place {
        view:panes::view(),
        target:Target::at(a.hwnd,&a.chat,a.chat.tasks.current_key()),preview:!a.chat.active,focus,
    })
}

pub(in crate::window::workspace) fn next_item() {
    let candidates=access(|b| {
        let items=b.items(b.feed.tab==Tab::Inbox);
        if items.is_empty() { b.notice="没有待处理事项".into(); return Vec::new() }
        let here=origin().map(|p|p.target);
        let last=items.iter().position(|r|Some(r.target)==here).or_else(||items.iter().position(|r|Some(r.target)==b.feed.last));
        items.iter().cycle().skip(last.map_or(0,|i|i+1)).take(items.len()).map(|r|r.target).collect::<Vec<_>>()
    }).unwrap_or_default();
    let mut skipped=None;
    for target in candidates {
        match visit(target,None) {
            Ok(())=>{ skipped=None; break }
            Err(e)=>skipped=Some(e),
        }
    }
    if let Some(reason)=skipped { error(reason); }
    redraw();
}

// 同一槽位可重新开会话，队列也可旋转。只认原会话和原请求，失效时保持现有窗口。
pub(super) fn visit(target:Target,back:Option<Place>) -> std::result::Result<(),&'static str> {
    let Some((desk,index))=owner(target.pane) else { return Err("工作区已关闭") };
    let slot={
        let a=desk.apps[index].borrow();
        if a.chat.loading || a.details.is_some() || a.loading.is_some() || a.replay.is_some() {
            return Err("请等加载完成或先停止本地回放")
        }
        let Some(slot)=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==target.session) else { return Err("这条会话已关闭或已更换") };
        let chat=a.slot(slot);
        if back.is_none() && let Some(k)=target.request && (chat.turn!=target.turn || chat.stopping || !chat.tasks.items().any(|(id,_,_)|id==k)) {
            return Err("该请求已处理或已撤回")
        }
        slot
    };
    let from=origin();
    let view=if let Some(place)=back { place.view } else {
        DESKS.with_borrow(|ds|ds.iter().position(|d|Rc::ptr_eq(d,&desk))).ok_or("工作区已关闭")?
    };
    if view!=panes::view() { panes::display(view,[false;2]).map_err(|_|"工作树切换失败")?; }
    let (focus,acknowledged)=with_app(target.pane,|a| {
        let unchanged=back.is_some_and(|p|a.chat.key==target.session && a.chat.active!=p.preview && a.chat.tasks.current_key()==target.request);
        if !unchanged {
            let unread=a.chat.unread;
            if !a.chat.active {
                a.switch(true);
                if slot!=a.sessions.active { a.chat.unread=unread; }
            }
            if a.slot(slot).relay.background() { a.sessions.previews.insert(target.session); }
            let target_unread=a.slot(slot).unread;
            if slot!=a.sessions.active || a.chat.menu { a.select_slot(slot); }
            a.files.close();
            a.chat.meter.close();
            a.chat.tasks.save_answer(&a.answer);
            a.chat.tasks.close();
            if back.is_some_and(|p|p.preview) { a.switch(false); a.chat.unread=target_unread; }
            else if let Some(k)=target.request { a.chat.tasks.show(k,&a.answer); }
            else if back.is_none() && a.chat.turn==target.turn && !from.is_some_and(|p|p.target==target && !p.preview) {
                a.reader.tail();
                a.follow=true;
            }
        }
        // 返回时可能仍停在菜单、用量或附件页，不能替用户读掉被遮住的回复。
        let visible=a.shows_reply();
        if visible { a.chat.unread=false; }
        let focus=back.map(|p|p.focus).unwrap_or(if a.chat.tasks.answering() { a.answer.hwnd } else { a.hwnd });
        (focus,visible || target.request.is_some() && a.chat.tasks.open())
    }).ok_or("会话正忙，请重试")?;
    access(|b| {
        b.selected=current().unwrap().dir.clone();
        b.feed.peek=None;
        if acknowledged && b.alert.as_ref().is_some_and(|a|a.0.session==target.session) { b.alert=None; }
        b.overlay=false;
        b.notice.clear();
        if back.is_some() { b.feed.back=None; b.feed.last=None; }
        else {
            if b.feed.back.is_none() { b.feed.back=from; }
            b.feed.last=Some(target);
        }
        b.reveal();
    });
    let _=screens::resize();
    refresh_panes();
    monitor::invalidate();
    unsafe {
        let _=InvalidateRect(Some(target.pane),None,false);
        let _=UpdateWindow(target.pane);
        if separated() { screens::show_target(target.pane); }
        let _=SetFocus(Some(if IsWindowVisible(focus).as_bool() { focus } else { target.pane }));
        if back.is_none() && with_app(target.pane,|a|a.chat.relay.needs_decision(target.session))==Some(true) {
            let _=PostMessageW(Some(target.pane),RELAY_MENU,WPARAM(target.session as usize),LPARAM(0));
        }
    }
    Ok(())
}
