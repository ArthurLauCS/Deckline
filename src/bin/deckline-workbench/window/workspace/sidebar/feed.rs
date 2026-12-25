//! 待处理直接从各会话读取。动态只留摘要和跳转标识，不持有审批对象、附件或整段输出。
use super::*;
use std::collections::VecDeque;

#[derive(Clone,Copy,PartialEq,Eq,Default)]
pub(super) enum Tab { #[default] Trees, Inbox, Chats, Log }

/// 会话页的归属范围。默认看整个项目：主工作树和通用对话是同一个文件夹，只看一处会以为会话没了。
/// 失效目录的会话只在「全部项目」里出现。
#[derive(Clone,Copy,PartialEq,Eq,Default,Debug)]
pub(super) enum Scope { Tree, #[default] Project, All }

impl Scope {
    pub(super) const ALL:[Scope;3]=[Self::Tree,Self::Project,Self::All];
    pub(super) fn label(self)->&'static str {
        use crate::language::tr;
        match self { Self::Tree=>tr("当前工作树","This worktree"),Self::Project=>tr("本项目全部","All worktrees"),Self::All=>tr("全部项目","All projects") }
    }
    /// 窄栏顶部的短标签，仍是一键切换。
    pub(super) fn short(self)->&'static str {
        use crate::language::tr;
        match self { Self::Tree=>tr("当前","Tree"),Self::Project=>tr("项目","Repo"),Self::All=>tr("全部","All") }
    }
    pub(super) fn next(self)->Self { match self { Self::Tree=>Self::Project,Self::Project=>Self::All,Self::All=>Self::Tree } }
}

/// 会话卡上的最近活动时间。今天写时分，今年写月日，更早写年月日；未知时留空。
pub(super) fn when(activity:u64,now:u64)->String {
    if activity==0 { return String::new() }
    let (Some(t),Some(today))=(sessions::local_time(activity),sessions::local_time(now)) else { return String::new() };
    if (t.wYear,t.wMonth,t.wDay)==(today.wYear,today.wMonth,today.wDay) { format!("{:02}:{:02}",t.wHour,t.wMinute) }
    else if t.wYear==today.wYear { format!("{:02}-{:02}",t.wMonth,t.wDay) }
    else { format!("{:04}-{:02}-{:02}",t.wYear,t.wMonth,t.wDay) }
}

/// 会话目录里保存的是权限稳定值，显示时按当前语言翻译。
fn mode_text(key:&str)->&str {
    match key { "只读"=>Permission::Read.label(),"改动前询问"=>Permission::Review.label(),"完整权限"=>Permission::Full.label(),"临时"=>crate::language::tr("临时","Temporary"),_=>key }
}

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(in crate::window) enum Change {
    Session(&'static str),
    RelayDecision,Asking,Delayed,Denied,
    Running,Request(u64,&'static str),Resolved,Done,Partial,Stopped,Failed,Closed,Unread,Interrupted,
}

impl Change {
    pub(in crate::window) fn label(self) -> (&'static str,u32) {
        match self {
            Self::Session(label)=>match label {
                "已关闭"=>(crate::language::tr("已关闭 · 可重新打开","Closed · reopen"),PAL.muted),
                "已排队"=>(crate::language::tr("已排队","Queued"),PAL.link),
                "有草稿"=>(crate::language::tr("有草稿","Draft"),PAL.link),
                "当前"=>(crate::language::tr("当前","Current"),PAL.text),
                "停止中"=>(crate::language::tr("停止中","Stopping"),PAL.muted),
                "已休眠"=>(crate::language::tr("已休眠","Asleep"),PAL.muted),
                "已打开"=>(crate::language::tr("已打开","Open"),PAL.muted),
                "已派单"=>(crate::language::tr("已派单","Dispatched"),PAL.link),
                "已交接"=>(crate::language::tr("已交接 ✓","Handed off ✓"),PAL.pos),
                "迟到回复"=>(crate::language::tr("迟到回复","Late reply"),PAL.muted),
                "已收到"=>(crate::language::tr("已收到 · 待交接","Received · not handed off"),PAL.link),
                "已写入"=>(crate::language::tr("已写入","Written"),PAL.muted),
                "未选中"=>(crate::language::tr("未选中 · 未交接","Not selected"),PAL.muted),
                "已选择"=>(crate::language::tr("已选择 · 待交接","Selected · not sent yet"),PAL.link),
                _=>(label,PAL.muted),
            },
            Self::Running=>(crate::language::tr("运行中","Running"),PAL.link),
            Self::Delayed=>(crate::language::tr("接力等回复","Awaiting reply"),PAL.gold),
            Self::RelayDecision=>(crate::language::tr("协作待核对","Review"),PAL.gold),
            Self::Asking=>(crate::language::tr("CLI 等你确认","CLI needs you"),PAL.gold),
            Self::Request(_,s)=>(s,PAL.gold),
            Self::Resolved=>(crate::language::tr("请求结束","Resolved"),PAL.muted),
            Self::Done=>(crate::language::tr("已完成","Done"),PAL.pos),
            Self::Partial=>(crate::language::tr("操作未完成","Incomplete"),PAL.gold),
            Self::Interrupted=>(crate::language::tr("上轮待核对","Check last turn"),PAL.gold),
            Self::Stopped=>(crate::language::tr("已停止","Stopped"),PAL.muted),
            Self::Failed=>(crate::language::tr("本轮失败","Failed"),PAL.neg),
            Self::Denied=>(crate::language::tr("未获授权","Authorization denied"),PAL.neg),
            Self::Closed=>(crate::language::tr("连接断开","Disconnected"),PAL.neg),
            Self::Unread=>(crate::language::tr("新回复","New reply"),PAL.pos),
        }
    }

    pub(in crate::window) fn priority(self)->usize {
        match self {
            Self::Request(..)|Self::RelayDecision|Self::Asking=>0,
            Self::Failed|Self::Partial|Self::Closed|Self::Interrupted|Self::Denied=>1,
            Self::Unread=>2,
            Self::Running|Self::Session("停止中")=>3,
            Self::Session("有草稿"|"已排队")=>4,
            _=>5,
        }
    }

    // 三列只计可操作的待办、未读和执行。异常在列表与会话单独显示。
    pub(in crate::window::workspace) fn rank(self)->usize {
        match self.priority() { 0=>0,2=>1,3=>2,_=>3 }
    }

    pub(in crate::window) fn hint(self)->String {
        let label=self.label().0;
        if self.priority()<=2 { format!("{label} · Alt+↓") } else { label.into() }
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(in crate::window::workspace) struct Target {
    pub pane:HWND,
    pub session:u64,
    pub turn:u64,
    pub request:Option<u64>,
}

impl Target {
    pub(in crate::window::workspace) fn display(pane:HWND,c:&chat::Chat,state:Change)->Self {
        let request=if let Change::Request(k,_)=state { Some(k) } else { None };
        if let Some(item)=c.relay.attention(c.key).filter(|i|Some(i.request)==request) {
            return Self {pane:item.pane,session:item.session,turn:item.turn,request}
        }
        Self::at(pane,c,request)
    }
    pub(super) fn at(pane:HWND,chat:&chat::Chat,request:Option<u64>) -> Self {
        Self { pane,session:chat.key,turn:chat.turn,request }
    }
}

#[derive(Clone)]
pub(super) struct Row {
    /// 最近活动时刻（Unix 秒），会话页按它排序。
    pub activity:u64,
    /// 已关闭、只在会话目录里的主会话。target.session 是目录里的列表身份，没有窗格。
    pub closed:bool,
    /// 会话页卡片第二行：栏位、AI、编号与权限。
    pub location:String,
    /// 会话页卡片第三行：所属项目或工作树。
    pub place:String,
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
        let detail=if chat.claude.is_some() && chat.temporary { crate::language::tr("Claude 临时会话","Temporary Claude chat") } else { detail };
        let request=if let Change::Request(k,_)=kind { Some(k) } else { None };
        let detail=detail.lines().next().unwrap_or("").trim().chars().take(80).collect();
        Self { activity:chat.activity.get(),closed:false,location:String::new(),place:String::new(),children:0,assist:None,target:Target::at(pane,chat,request),agent:chat.agent(),kind,detail,stamp:String::new(),pinned:chat.marks.pinned }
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
    pub scope:Scope,
    pub archived:bool,
    /// 目录是否已失效的短时缓存（5 秒），侧栏重画时不必逐条查询磁盘。
    lost:RefCell<HashMap<String,(bool,std::time::Instant)>>,
    pub expanded:std::collections::HashSet<u64>,
    pub search:String,
    pub body:fulltext::Search,
    search_cache:RefCell<HashMap<u64,(String,String,String,&'static str,bool)>>,
    pub log:VecDeque<Row>,
    pub paused:Option<VecDeque<Row>>,
    pub unseen:usize,
    pub filter:Option<(String,usize)>,
    pub top:usize,
    positions:[usize;4],
    pub tree_query:String,
    pub tree_position:(usize,usize),
    pub chat_query:String,
    pub project_tops:[usize;4],
    pub back:Option<Place>,
    pub last:Option<Target>,
    // 点击取上次真正画出的目标，避免更新排队期间用变动后的行号跳转。
    pub shown:Vec<Row>,
    pub peek:Option<Row>,
    pub shortcuts:HashMap<usize,Target>,
}

pub(in crate::window) fn record(hwnd:HWND,chat:&chat::Chat,kind:Change,detail:&str) {
    if matches!(kind,Change::Done|Change::Partial|Change::Stopped) { center::after_turn(chat); }
    access(|b| {
        let mut row=Row::new(hwnd,chat,kind,detail);
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        // 真实事件刷新最近活动时刻。
        chat.activity.set(now);
        row.activity=now;
        if let Some(time)=sessions::local_time(now) {
            row.stamp=format!("{:02}:{:02}:{:02}",time.wHour,time.wMinute,time.wSecond);
        }
        desktop::record(b,chat,row.target,kind);
        let ask=matches!(kind,Change::Request(..)|Change::RelayDecision|Change::Asking);
        if ask || matches!(kind,Change::Done|Change::Partial) {
            unsafe { let _=PostMessageW(Some(hwnd),NEW_NOTICE,WPARAM(chat.key as usize),LPARAM(ask as isize)); }
        }
        let visible=b.expanded() && b.tab()==Tab::Log;
        let blocking=desktop::urgent(kind);
        let hidden=chat.unread || !reading(hwnd,chat);
        let reply=matches!(kind,Change::Done|Change::Partial);
        if (reply || matches!(kind,Change::Resolved|Change::Stopped|Change::Running|Change::Session(_)|Change::Closed|Change::Failed)) && b.alert.as_ref().is_some_and(|a|a.0.session==chat.key) {
            b.alert=None;
        }
        let has_request=b.alert.as_ref().is_some_and(|a|a.0.request.is_some());
        if b.shelf.reminders!=Reminders::Mute && (blocking && (!has_request || row.target.request.is_some()) || b.shelf.reminders!=Reminders::Important && hidden && reply && b.alert.is_none()) {
            let (label,tone)=kind.label();
            let name=owner(hwnd).map(|(d,side)|{
                format!("{} · {}{} #{}",b.task_title(&d.dir),screens::seat(side," "),chat.agent(),chat.number)
            }).unwrap_or_default();
            if unsafe { SetTimer(Some(b.hwnd),ALERT,6000,None) }!=0 {
                if b.editing.is_none() && b.naming.is_none() { b.notice.clear(); }
                let tag=chat.relay.tag().map_or(String::new(),|id|format!(" · {id}"));
                b.alert=Some((row.target,format!("{label}{tag} · {name} ›"),tone));
            }
        }
        let feed=&mut b.feed;
        feed.log.push_front(row);
        // 与正式版最近操作记录保持相同的条数上限。
        feed.log.truncate(200);
        if !visible || feed.paused.is_some() {
            feed.unseen+=1;
        }
        if feed.paused.is_none() {
            let top=if feed.tab==Tab::Log { &mut feed.top } else { &mut feed.positions[Tab::Log as usize] };
            if *top>0 { *top+=1; }
        }
    });
    notify();
}

impl Feed {
    pub fn select(&mut self,tab:Tab) {
        self.positions[self.tab as usize]=self.top;
        self.tab=tab;
        self.top=self.positions[tab as usize];
        self.shown.clear();
        self.peek=None;
        if tab==Tab::Log && self.paused.is_none() { self.unseen=0; }
    }

    pub fn pause(&mut self) {
        if self.paused.take().is_none() { self.paused=Some(self.log.clone()); }
        else { self.unseen=0; self.top=0; }
    }

    pub fn history(&self) -> &VecDeque<Row> { self.paused.as_ref().unwrap_or(&self.log) }
}

impl Sidebar {
    /// 目录是否落在当前归属范围里，以及是否已失效。路径先归一化再比较。
    /// 失效目录只在「全部项目」里出现，不混进任何正常项目。
    pub(super) fn in_scope(&self,dir:&Path)->(bool,bool) {
        let k=key(dir);
        let lost=self.missing.contains(&k) || {
            let mut cache=self.feed.lost.borrow_mut();
            match cache.get(&k) {
                Some(&(value,at)) if at.elapsed().as_secs()<5=>value,
                _=>{
                    if cache.len()>4096 { cache.clear(); }
                    let value=!crate::projects::real(dir).is_dir();
                    cache.insert(k.clone(),(value,std::time::Instant::now()));
                    value
                }
            }
        };
        let visible=match self.feed.scope {
            Scope::All=>true,
            _ if lost=>false,
            Scope::Tree=>k==key(&self.selected),
            Scope::Project=>self.same_project(dir),
        };
        (visible,lost)
    }

    /// 和正看着的工作树是不是同一个项目。
    pub(super) fn same_project(&self,dir:&Path)->bool {
        let (k,here)=(key(dir),key(&self.selected));
        k==here || {
            let project=self.tree_index.get(&k).map(|v|v.0);
            project.is_some() && project==self.tree_index.get(&here).map(|v|v.0)
        }
    }

    fn query_hit(&self,text:&str,task:Option<String>)->bool {
        self.feed.search.split_whitespace().all(|q|text.contains(q) || task.as_ref().is_some_and(|s|s.to_lowercase().contains(q)))
    }

    /// 会话页只列有效主会话，每条只占一行。
    /// 已打开的页签与已关闭、留在会话目录里的主会话一起排；协作专用会话只挂在所属主会话下，不单独成行；
    /// 空白页签与只有草稿的页签不列。有多项审批时直接定位第一项，具体请求仍由待处理页列出。
    pub(super) fn chats(&self)->Vec<Row> {
        use crate::window::workspace::restore::catalog;
        let now=catalog::now();
        let scoped=self.feed.scope!=Scope::Tree;
        let mut rows=Vec::new();
        let mut grouped:HashMap<u64,Vec<u64>>=HashMap::new();
        let mut peers=HashMap::new();
        let mut matched=std::collections::HashSet::new();
        let mut open=std::collections::HashSet::new();
        DESKS.with_borrow(|ds|for desk in ds {
            let (visible,lost)=self.in_scope(&desk.dir);
            let place=self.task_title(&desk.dir).to_owned();
            for cell in &desk.apps {
                let Ok(a)=cell.try_borrow() else { continue };
                for i in 0..=a.sessions.others.len() {
                    let c=a.slot(i);
                    let id=catalog::session_id(c);
                    if !id.is_empty() { open.insert((key(&desk.dir),c.agent(),id)); }
                    if !visible { continue }
                    let background=c.relay.background();
                    // 临时会话只在打开期间留在标签栏，不进长期的主会话列表。
                    if !background && (c.temporary || c.marks.archived!=self.feed.archived || !a.conversed(c)) { continue }
                    if !background {
                        let mut children=Vec::new();
                        for (side,number,agent,id) in c.relay.recorded_peers() {
                            let Ok(worker)=desk.apps[side].try_borrow() else { continue };
                            let Some(peer)=std::iter::once(&worker.chat).chain(&worker.sessions.others)
                                .find(|p|p.number==number && p.agent()==agent && p.relay.belongs(&id)) else { continue };
                            if !children.contains(&peer.key) { children.push(peer.key); }
                        }
                        if !children.is_empty() { grouped.insert(c.key,children); }
                    }
                    let side=screens::seat(a.side," · ");
                    if !self.feed.search.is_empty() {
                        let name=self.labels.get(&desk.dir).map_or("",String::as_str);
                        let title=a.slot_title(c);
                        let mut cache=self.feed.search_cache.borrow_mut();
                        if cache.len()>1024 { cache.clear(); }
                        let entry=cache.entry(c.key).or_default();
                        if entry.0!=title || entry.1!=name || entry.3!=c.mode() || entry.4!=crate::language::is_en() {
                            *entry=(title.into(),name.into(),format!("{title} {} #{} {} {name} {side}",c.agent(),c.number,c.mode()).to_lowercase(),c.mode(),crate::language::is_en());
                        }
                        if self.query_hit(&entry.2,c.relay.task_number()) { matched.insert(c.key); }
                    } else { matched.insert(c.key); }
                    let kind=c.display(a.slot_draft(c));
                    let mut row=Row::new(a.hwnd,c,kind,a.slot_title(c));
                    if let Change::Request(key,_)=kind && let Some(item)=c.relay.attention(c.key).filter(|i|i.request==key) {
                        row.target.request=None;
                        row.assist=Some(Target::display(a.hwnd,c,kind));
                        row.detail=item.compact();
                    }
                    if c.temporary && !c.marks.name.is_empty() { row.detail=c.marks.name.clone(); }
                    row.stamp=when(row.activity,now);
                    row.location=format!("{side}{} #{} · {}",c.agent(),c.number,c.mode());
                    if let Some(task)=c.relay.task_number() { row.location+=&format!(" · {task}"); }
                    row.place=if lost { format!("{} · {}",crate::language::tr("失效目录","Missing folder"),projects::name(&desk.dir)) }
                        else if scoped { format!("{place} · {}",projects::name(&desk.dir)) } else { place.clone() };
                    if background {
                        row.detail=format!("↳ {}",row.detail);
                        peers.insert(c.key,row);
                    } else { rows.push(row); }
                }
            }
        });
        // 已关闭、仍在会话列表里的主会话。同一条已经重新打开时以页签为准，不重复列出。
        // 只读索引里显示所需的字段；先按归档与范围筛掉，不复制整条目录。
        catalog::each(|e|{
            if e.marks.archived!=self.feed.archived { return }
            if open.contains(&(key(&e.space),e.agent.as_str(),e.id.clone())) { return }
            let (visible,lost)=self.in_scope(&e.space);
            if !visible { return }
            let title=if e.marks.name.is_empty() { e.title.clone() } else { e.marks.name.clone() };
            let side=screens::seat(e.side," · ");
            let place=self.task_title(&e.space).to_owned();
            if self.feed.search.is_empty() || self.query_hit(&format!("{title} {} #{} {} {} {side}",e.agent,e.number,mode_text(&e.mode),self.labels.get(&e.space).map_or("",String::as_str)).to_lowercase(),None) {
                matched.insert(e.key);
            }
            // 关闭时记下的协作成员仍以协作专用会话留在原工作区时，照旧挂在它下面。
            let mut children=Vec::new();
            DESKS.with_borrow(|ds|if let Some(desk)=ds.iter().find(|d|key(&d.dir)==key(&e.space)) {
                for (side,number,agent,id) in &e.peers {
                    let Ok(worker)=desk.apps[(*side).min(1)].try_borrow() else { continue };
                    if let Some(peer)=std::iter::once(&worker.chat).chain(&worker.sessions.others)
                        .find(|p|p.number==*number && p.agent()==agent && p.relay.belongs(id)) && !children.contains(&peer.key) { children.push(peer.key); }
                }
            });
            if !children.is_empty() { grouped.insert(e.key,children); }
            let agent=Agent::ALL.into_iter().find(|a|a.name()==e.agent).map_or("Codex",Agent::name);
            rows.push(Row {
                activity:e.activity,closed:true,
                location:format!("{side}{agent} #{} · {}",e.number,mode_text(&e.mode)),
                place:if lost { format!("{} · {}",crate::language::tr("失效目录","Missing folder"),projects::name(&e.space)) }
                    else if scoped { format!("{place} · {}",projects::name(&e.space)) } else { place },
                children:0,assist:None,pinned:e.marks.pinned,agent,
                target:Target { pane:HWND::default(),session:e.key,turn:0,request:None },
                kind:if e.unread { Change::Unread } else { Change::Session("已关闭") },
                detail:title.lines().next().unwrap_or("").trim().chars().take(80).collect(),
                stamp:when(e.activity,now),
            });
        });
        for row in rows.iter_mut().chain(peers.values_mut()) {
            if let Some(snippet)=self.feed.body.hits.get(&row.target.session) {
                matched.insert(row.target.session);
                let source=if snippet.1 { crate::language::tr("协作原文","Team reply") } else { crate::language::tr("正文","Text") };
                row.location=format!("{source} · {} · {}",snippet.0,row.location);
            }
        }
        // 协作成员有待审批或异常时，先冒泡到所属主会话这一行，再按最终状态排序。
        let mut rows=rows.into_iter().filter_map(|mut row|{
            let key=row.target.session;
            let children=grouped.remove(&key).unwrap_or_default();
            let hit=matched.contains(&key);
            if !hit && !children.iter().any(|k|matched.contains(k)) { return None }
            row.children=children.len();
            if let Some(child)=children.iter().filter_map(|k|peers.get(k)).filter(|c|c.kind.priority()<=1).min_by_key(|c|c.kind.priority())
                && child.kind.priority()<row.kind.priority() {
                row.assist=Some(child.assist.unwrap_or(child.target));
                row.kind=child.kind;
            }
            Some((row,children,hit))
        }).collect::<Vec<_>>();
        // 置顶优先；其次待处理、异常、未读、运行中；同档按最近活动从新到旧。
        rows.sort_by_key(|(r,..)|(!r.pinned,r.kind.priority(),std::cmp::Reverse(r.activity)));
        let mut result=Vec::new();
        for (row,children,hit) in rows {
            let expanded=self.feed.expanded.contains(&row.target.session) || !self.feed.search.is_empty();
            result.push(row);
            if !expanded { continue }
            for id in children {
                if let Some(child)=peers.remove(&id) && (hit || matched.contains(&id)) { result.push(child); }
            }
        }
        result
    }

    pub(super) fn project(&self,path:&Path) -> Option<(&Project,&Tree)> {
        let &(i,j)=self.tree_index.get(&key(path))?;
        let p=self.list.get(i)?;
        Some((p,p.trees.get(j)?))
    }

    pub(super) fn project_action(&self,root:String,rank:usize)->Action {
        if rank==0 {
            let rows=self.filtered_items(Some(&(root.clone(),rank)));
            if let [only]=rows.as_slice() { return Action::Visit(only.target) }
        }
        Action::Filter(root,rank)
    }

    pub(super) fn items(&self,filtered:bool) -> Vec<Row> {
        self.filtered_items(if filtered { self.feed.filter.as_ref() } else { None })
    }

    /// 收起窄边条「运行」项跳转到的第一条运行中会话。待办列表本身不列运行项。
    pub(super) fn running_item(&self)->Option<Row> {
        let mut found=None;
        DESKS.with_borrow(|ds|for desk in ds {
            for cell in &desk.apps {
                let Ok(app)=cell.try_borrow() else { continue };
                for i in 0..=app.sessions.others.len() {
                    let c=app.slot(i);
                    task_states(c,|kind,detail|if found.is_none() && kind==Change::Running { found=Some(Row::new(app.hwnd,c,kind,detail)); });
                }
            }
        });
        found
    }

    fn filtered_items(&self,filter:Option<&(String,usize)>)->Vec<Row> {
        let mut rows=Vec::new();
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
        // 请求被点开时答题队列会旋转。按原编号轮转，避免 Alt+↓ 重复跳回上一题。
        rows.sort_by_key(|r|(r.kind.priority(),r.target.request.unwrap_or(r.target.turn)));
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
        if items.is_empty() { b.notice=crate::language::tr("没有待处理事项","No pending tasks").into(); return Vec::new() }
        let here=origin().map(|p|p.target);
        let last=items.iter().position(|r|Some(r.target)==here).or_else(||items.iter().position(|r|Some(r.target)==b.feed.last));
        items.iter().cycle().skip(last.map_or(0,|i|i+1)).take(items.len()).map(|r|r.target).collect::<Vec<_>>()
    }).unwrap_or_default();
    let mut skipped=None;
    for target in candidates {
        match go(target,None) {
            Ok(())=>{ skipped=None; break }
            Err(e)=>skipped=Some(e),
        }
    }
    if let Some(reason)=skipped { tell(reason); }
    redraw();
}

/// 从会话列表重新打开已关闭的主会话。装回原工作区原栏位的新页签并切过去，
/// 正文从三家原始记录重建，协作关系、草稿与阅读位置随关闭时的记录恢复。失败时原样留在列表里。
/// 从「已归档」打开只是查看，不改归档；发送新消息时才回到活跃列表。
pub(super) fn reopen(key:u64)->std::result::Result<(),&'static str> {
    use crate::language::tr;
    use crate::window::workspace::restore::catalog;
    let Some(entry)=catalog::take(key) else { return Err(tr("这条会话已不在列表中","Chat is no longer listed")) };
    if !crate::projects::real(&entry.space).is_dir() {
        catalog::put_back(entry);
        return Err(tr("工作目录已失效，暂不能重新打开","Folder is missing. Cannot reopen."))
    }
    let side=entry.side.min(1);
    let space=entry.space.clone();
    let opened=(||{
        let gfx=current()?.apps[0].try_borrow().ok()?.gfx.clone();
        let count=DESKS.with_borrow(Vec::len);
        let index=open_desk(&space,gfx).ok()?;
        let desk=DESKS.with_borrow(|ds|ds.get(index).cloned())?;
        if index==count { bed(&desk); }
        Some(desk)
    })();
    let Some(desk)=opened else {
        catalog::put_back(entry);
        return Err(tr("会话正忙或记录无法读取，请稍后重试","Chat busy or record unreadable. Try again."))
    };
    let target={
        let Ok(mut a)=desk.apps[side].try_borrow_mut() else {
            catalog::put_back(entry);
            return Err(tr("会话正忙，请重试","Chat busy. Try again."))
        };
        a.reopen_listed(entry,false)?;
        Target::at(a.hwnd,&a.chat,None)
    };
    notify();
    visit(target,None)?;
    fulltext::locate(target,key);
    Ok(())
}

/// 会话现在在哪一栏。分栏时会搬到另一栏。
pub(super) fn chase(target:&mut Target) {
    if let Some((desk,index))=owner(target.pane) && other_pane(target.pane,|a|a.find_key(target.session).is_some())==Some(true) { target.pane=desk.panes[1-index].hwnd; }
}

/// 没能跳过去的原因，写在用户正看着的那一栏上。侧栏收起来时，只写在侧栏里等于没说。
pub(super) fn tell(reason:&str) {
    if let Some((pane,_))=panes::focus() { feedback(pane.hwnd,reason); }
}

/// 去到那条会话，去不了就当面说为什么。
pub(super) fn visit(target:Target,back:Option<Place>)->std::result::Result<(),&'static str> {
    go(target,back).inspect_err(|e|tell(e))
}

/// 那条会话真的在用户眼前：所在的栏露着，前面是它，没有被队友栏的说明盖住。
fn landed(target:Target)->bool {
    !screens::covered(target.pane) && with_app(target.pane,|a|a.chat.key==target.session && !a.board())==Some(true)
}

// 同一槽位可重新开会话，队列也可旋转。只认原会话；请求已经处理掉的，照样带用户到那条会话。
fn go(mut target:Target,back:Option<Place>)->std::result::Result<(),&'static str> {
    chase(&mut target);
    let Some((desk,index))=owner(target.pane) else { return Err(crate::language::tr("工作区已关闭","Workspace closed")) };
    let mut stale=false;
    {
        let Ok(a)=desk.apps[index].try_borrow() else { return Err(crate::language::tr("会话正忙，请重试","Chat busy. Try again.")) };
        let Some(slot)=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==target.session) else { return Err(crate::language::tr("这条会话已关闭或已更换","Chat closed or replaced")) };
        let chat=a.slot(slot);
        if back.is_none() && !chat.stopping && chat.turn==target.turn && let Some((k,hwnd,_))=&chat.git_wait && target.request==Some(*k) {
            let current=chat.guard_label.as_ref().and_then(|s|s.pending_handle());
            let handle=*hwnd;
            drop(a);
            if current==Some(handle) && crate::window::focus_guard(handle) {
                visited(target.session,target.request);
                return Ok(())
            }
            return Err(crate::language::tr("Git 确认已结束","Git confirmation ended"))
        }
        // 停在 CLI 里等确认的，到了那边翻到 CLI 就是，没有要另外打开的问题。
        if back.is_none() && target.request.is_some() && target.request==chat.cli_request().map(|r|r.0) { target.request=None; }
        if back.is_none() && let Some(k)=target.request && (chat.turn!=target.turn || chat.stopping || !chat.tasks.items().any(|(id,_,_)|id==k)) {
            target.request=None;
            stale=true;
        }
    }
    let from=origin();
    splitter::cancel();
    // 全屏看改动时会话收着，先让它露出来。
    if changes::zen() && !changes::beside(target.pane) { changes::reveal_chats(); }
    let view=if let Some(place)=back { place.view } else {
        DESKS.with_borrow(|ds|ds.iter().position(|d|Rc::ptr_eq(d,&desk))).ok_or(crate::language::tr("工作区已关闭","Workspace closed"))?
    };
    // 分栏按落脚的那一栏来定，先记下目标在哪一栏再换。
    if view!=panes::view() { panes::arrive(view,index,[false;2]).map_err(|_|crate::language::tr("工作树切换失败","Cannot switch worktree"))?; }
    // 切换项目会重新分栏，会话换了栏，序号也跟着变。
    chase(&mut target);
    if let Some((_,index))=owner(target.pane) { panes::show(index,false); }
    chase(&mut target);
    let (focus,acknowledged)=with_app(target.pane,|a| {
        let slot=a.find_key(target.session)?;
        let unchanged=back.is_some_and(|p|a.chat.key==target.session && a.chat.active!=p.preview && a.chat.tasks.current_key()==target.request);
        if !unchanged {
            let unread=a.chat.unread;
            // 那一栏正在读别的记录或回放：先放下，不让它挡着。
            if slot!=a.sessions.active || !a.chat.active { a.step_away(); }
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
            else if let Some(k)=target.request { a.chat.tasks.show(k,&a.answer); relay::sync_request(&a.chat); }
            // 从侧栏返回与切换页签一致——离开前停在末尾的从第一条未读接着看，
            // 主动上翻过的留在原处，顶部提示「回到未读」；不跳底、不覆盖上次阅读位置。
        }
        a.show_waiting_cli();
        // 返回时可能仍停在菜单、用量或附件页，也可能停在上翻的位置，不能替用户读掉没看到的回复。
        // 跨项目从「全部项目 / 待办」直达原本就在显示的页签时，同一标签不经过切标签处理，这里同样先
        // 定位到第一条未读，不把跟随到底的末屏当作看过。
        if a.shows_reply() { a.revisit(); }
        let visible=a.shows_reply() || a.cli_visible();
        a.acknowledge();
        let focus=back.map(|p|p.focus).unwrap_or(if a.chat.tasks.answering() { a.answer.hwnd } else if a.cli_visible() { a.hwnd } else { a.draft.hwnd });
        Some((focus,visible || target.request.is_some() && a.chat.tasks.open()))
    }).flatten().ok_or(crate::language::tr("会话正忙，请重试","Chat busy. Try again."))?;
    // 分栏会跟着前面的会话重新安排，它可能被判成队友栏整个盖住，或收在没露出来的那一栏。到了以后再核对一遍。
    columns::open_owner();
    columns::follow();
    chase(&mut target);
    if back.is_none() && !landed(target) {
        if let Some((_,index))=owner(target.pane) {
            if with_app(target.pane,|a|a.chat.relay.background())==Some(false) { columns::claim(index); }
            chase(&mut target);
            if let Some((_,index))=owner(target.pane) { panes::show(index,false); }
        }
        if !landed(target) { return Err(crate::language::tr("会话正忙，请重试","Chat busy. Try again.")) }
    }
    // 会话可能刚搬到另一栏，光标跟过去。
    let focus=if back.is_some() { focus } else { with_app(target.pane,|a|if a.chat.tasks.answering() { a.answer.hwnd } else if a.cli_visible() { a.hwnd } else { a.draft.hwnd }).unwrap_or(focus) };
    // 停在 CLI 的，趁露出来接着开。
    with_app(target.pane,App::cli_pending);
    if stale { feedback(target.pane,crate::language::tr("该请求已处理或已撤回","Request resolved or withdrawn")); }
    access(|b| {
        b.selected=current().unwrap().dir.clone();
        b.feed.peek=None;
        if acknowledged && back.is_none() { b.feed.notices.visit(target.session,target.request); }
        if acknowledged && b.alert.as_ref().is_some_and(|a|a.0.session==target.session) { b.alert=None; }
        b.overlay=false;
        b.notice.clear();
        if back.is_some() { b.feed.back=None; b.feed.last=None; }
        else {
            if b.feed.back.is_none() { b.feed.back=from; }
            b.feed.last=Some(target);
        }
        b.show_current();
    });
    let _=screens::resize();
    refresh_panes();
    monitor::invalidate();
    unsafe {
        let _=InvalidateRect(Some(target.pane),None,false);
        let _=UpdateWindow(target.pane);
        if separated() { screens::show_target(target.pane); }
        let _=SetFocus(Some(if IsWindowVisible(focus).as_bool() { focus } else { target.pane }));
        if back.is_none() && target.request.is_none() && with_app(target.pane,|a|a.chat.relay.needs_decision(target.session))==Some(true) {
            let _=PostMessageW(Some(target.pane),RELAY_MENU,WPARAM(target.session as usize),LPARAM(0));
        }
    }
    Ok(())
}
