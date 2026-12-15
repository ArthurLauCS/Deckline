//! 项目和工作树分别滚动。状态更新只变数字和颜色，不改变项目顺序。
use super::*;
use projects::{Project,Tree};
use crate::editors::Editor;
use std::collections::HashMap;
mod view;
mod shelf;
mod organize;
pub(super) mod menu;
pub(super) mod monitor;
mod usage;
mod heat;
mod watch;
use shelf::{Shelf,Row,Reminders};
mod desktop;
use organize::{Gesture,Command};
use crate::deck::{Key,Target as DropTo};
mod feed;
mod library;
use feed::{Feed,Tab,Target};
pub(in crate::window) use feed::{Change,record};
pub(super) use feed::next_item;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod feed_tests;

pub(super) const WIDTH:f32=278.;
const HOME_WIDTH:f32=312.;
const RAIL:f32=36.;
const SCANNED:u32=WM_APP+40;
const SAVE:usize=21;
const ALERT:usize=22;
const UNDO:usize=23;
const RUNNING:usize=24;
const COOLDOWN:usize=26;
const TOP:f32=120.;
#[cfg(test)]
const ROW:f32=METRICS.row;
#[cfg(test)]
const TREE:f32=METRICS.tree;
#[cfg(test)]
const ITEM:f32=METRICS.item;
#[cfg(test)]
const TABS:f32=METRICS.tabs;
const BOTTOM:f32=METRICS.footer;

thread_local! {
    static BAR:RefCell<Option<Sidebar>>=const {RefCell::new(None)};
}

struct SidebarLayout {
    rows:usize,project_end:f32,tabs:f32,list:f32,list_end:f32,heatmap:f32,footer:f32,buttons:f32,
}
impl SidebarLayout {
    fn new(h:f32,row:f32,overview:bool,count:usize,requested:usize,heat_height:f32)->Self {
        let footer=h-BOTTOM;
        let heatmap=footer-heat_height;
        let room=heatmap-TOP;
        let rows=if overview { (room/row).floor().max(1.) as usize } else {
            let free=room-34.-SIZE.get().tabs;
            let max=((free-SIZE.get().item)/row).floor().max(1.) as usize;
            let auto=(free*0.55/row).floor().clamp(3.,16.) as usize;
            (if requested==0 { auto.min(count.max(3)) } else { requested }).min(max)
        };
        let project_end=TOP+rows as f32*row;
        let tabs=if overview { 7. } else { project_end };
        Self { rows,project_end,tabs,list:tabs+SIZE.get().tabs+34.,list_end:if overview { h-8. } else { heatmap },heatmap,footer,buttons:footer+34. }
    }
}

struct Sidebar {
    editors:[bool;2],
    shelf:Shelf,
    gesture:Option<Gesture>,
    tree_drag:Option<(PathBuf,f32,f32,bool)>,
    drop_side:Option<usize>,
    hover:Option<usize>,
    motion:motion::Motion,
    pulse:Option<usize>,
    shift:Vec<organize::Shift>,
    undo:Option<(crate::deck::Deck,Vec<String>,String)>,
    dirty:bool,
    found:(Vec<usize>,Vec<(usize,usize)>),
    labels:HashMap<PathBuf,String>,
    tree_index:HashMap<String,(usize,usize)>,
    monitor:monitor::List,
    usage:usage::Usage,
    heat:heat::Heat,
    animation:Option<Instant>,
    clock:Option<crate::gfx::Pacer>,
    frame_pending:bool,
    alert:Option<(Target,String,u32)>,
    rename:edit::Edit,
    naming:Option<Key>,
    feed:Feed,
    chat_input:edit::Edit,
    editing:Option<Target>,
    frame:HWND,
    hwnd:HWND,
    search:edit::Edit,
    gfx:Rc<Gfx>,
    surface:Surface,
    fonts:Rc<Fonts>,
    size:(u32,u32),
    scale:f32,
    collapsed:bool,
    before_zen:Option<(bool,bool)>,
    narrow:bool,
    overlay:bool,
    loading:Option<Receiver<Scan>>,
    watching:Option<watch::Watch>,
    rescan:bool,
    missing:std::collections::HashSet<String>,
    list:Vec<Project>,
    query:String,
    highlight:usize,
    selected:PathBuf,
    recent:HashMap<String,PathBuf>,
    top:usize,
    tree_top:usize,
    notice:String,
}

enum Action {
    ChatOptions(Target,(f32,f32)),
    RenameChat(bool),
    Monitor,
    Quota,
    RefreshUsage,
    Bell,
    Reminder(Reminders),
    Sound,
    Options(Key,(f32,f32)),
    Organize(Command),
    Displays,
    Refresh,
    Visit(Target),
    Back,
    Next,
    Page(Tab),
    Filter(String,usize),
    Open(PathBuf),
    OpenIn(PathBuf,usize),
    Pick,
    AddRoot,
    Roots,
    Editors,
    Toggle,
    Editor(Editor),
    Copy,
    More,
    Language(bool),
    Appearance(Theme,bool),
    Forget(PathBuf),
}

fn access<T>(f:impl FnOnce(&mut Sidebar)->T) -> Option<T> {
    BAR.with(|b|b.try_borrow_mut().ok()?.as_mut().map(f))
}

pub(in crate::window) fn questions(side:usize)->Option<i32> {
    access(|b|b.shelf.questions[side]).flatten()
}

pub(in crate::window) fn set_questions(side:usize,width:i32) {
    access(|b|{ b.shelf.questions[side]=Some(width); b.save_later(); });
}

pub(in crate::window) fn new_permission()->Permission {
    access(|b|b.shelf.permission).flatten().unwrap_or(Permission::Full)
}

pub(in crate::window) fn remember_permission(value:Permission) {
    access(|b|{
        let choice=Some(value);
        if b.shelf.permission!=choice { b.shelf.permission=choice; b.save_later(); }
    });
}

pub(in crate::window) fn redirect()->bool {
    access(|b|b.shelf.redirect).unwrap_or_default()
}

pub(in crate::window) fn set_redirect(value:bool) {
    access(|b|{ b.shelf.redirect=value; b.save_later(); });
    if let Some(panes)=panes::visible() {
        for p in panes { unsafe { let _=InvalidateRect(Some(p.hwnd),None,false); } }
    }
}

pub(super) fn skill_marks()->skills::Marks {
    access(|b|b.shelf.skills.clone()).unwrap_or_default()
}

pub(super) fn update_skills(change:impl FnOnce(&mut skills::Marks)) {
    access(|b|{
        change(&mut b.shelf.skills);
        b.save_later();
    });
}

pub(super) fn install(frame:HWND) -> Result<()> {
    let desk=current().unwrap();
    let gfx=desk.apps[0].borrow().gfx.clone();
    let hwnd=unsafe {
        let wc=WNDCLASSW { style:CS_DBLCLKS,lpfnWndProc:Some(side_proc),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_ARROW)?,
            lpszClassName:w!("DecklineProjects"),..Default::default() };
        RegisterClassW(&wc);
        CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!(""),WS_CHILD|WS_VISIBLE|WS_CLIPSIBLINGS|WS_CLIPCHILDREN,
            0,0,1,1,Some(frame),None,Some(wc.hInstance),None)?
    };
    let mut bar=Sidebar {
        editors:links::installed(),shelf:Shelf::load(),gesture:None,hover:None,motion:Default::default(),rename:edit::Edit::new(hwnd,false)?,naming:None,
        tree_drag:None,drop_side:None,shift:Vec::new(),undo:None,
        pulse:None,dirty:false,found:Default::default(),labels:HashMap::new(),tree_index:HashMap::new(),
        monitor:monitor::List::default(),usage:Default::default(),heat:heat::Heat::start(hwnd),animation:None,clock:None,frame_pending:false,alert:None,
        feed:Feed::default(),chat_input:edit::Edit::new(hwnd,false)?,editing:None,
        frame,hwnd,search:edit::Edit::new(hwnd,false)?,surface:gfx.surface_at(hwnd,1,1,false)?,gfx,fonts:desk.apps[0].borrow().fonts.clone(),
        size:(1,1),scale:1.,collapsed:false,before_zen:None,narrow:false,overlay:false,loading:None,watching:None,rescan:false,missing:Default::default(),
        list:Vec::new(),query:String::new(),highlight:0,
        selected:desk.dir.clone(),recent:HashMap::new(),top:0,tree_top:0,notice:String::new(),
    };
    crate::language::set(bar.shelf.english);
    chrome::resize(frame);
    splitter::init(bar.shelf.layouts);
    screens::dock::init(bar.shelf.dock);
    motion::enable(!bar.shelf.still);
    bar.list=opened();
    bar.shelf.sync(&bar.list,false);
    bar.label_projects();
    bar.reveal();
    BAR.with_borrow_mut(|b|*b=Some(bar));
    let (theme,large)=access(|b|{
        let value=|k|b.shelf.reserved.get(k).map(String::as_str).unwrap_or_default();
        (Theme::parse(value("theme")),value("font_size")=="large")
    }).unwrap();
    if theme!=Theme::Warm || large { appearance(theme,large,false)?; }
    if !cfg!(test) {
        unsafe { SetTimer(Some(hwnd),usage::TIMER,usage::INTERVAL as u32*1000,None); }
        refresh_usage();
    }
    Ok(())
}

fn refresh_usage() {
    access(|b|b.usage.refresh(b.hwnd));
    progress();
}

pub(super) fn refresh() { access(|b|b.refresh()); }

pub(super) fn activated() {
    if let Some(h)=window() { unsafe { SetTimer(Some(h),watch::FOCUS,1500,None); } }
}

pub(super) fn page()->u8 { access(|b|match b.tab() { Tab::Trees=>0,Tab::Inbox=>1,Tab::Chats=>2,Tab::Log=>3 }).unwrap_or(0) }
pub(super) fn reopen(page:u64) {
    access(|b| {
        b.selected=current().unwrap().dir.clone();
        b.list=opened();
        b.shelf.sync(&b.list,false);
        b.label_projects();
        b.reveal();
        b.feed.select(match page { 1=>Tab::Inbox,2=>Tab::Chats,3=>Tab::Log,_=>Tab::Trees });
    });
}

pub(super) fn save_layouts(layouts:[splitter::Layout;3]) {
    access(|b| { b.shelf.layouts=layouts; b.save_later(); });
}

pub(super) fn save_dock(dock:screens::Dock) {
    access(|b|if b.shelf.dock!=dock { b.shelf.dock=dock; b.save_later(); });
}

pub(super) fn system_motion_changed() {
    access(|b|motion::enable(!b.shelf.still));
    progress();
}

pub(super) fn toggle_motion() {
    access(|b| {
        b.shelf.still=!b.shelf.still;
        motion::enable(!b.shelf.still);
        b.save_later();
    });
    progress();
}

fn max_width(width:f32) -> f32 {
    let room=match screens::mode() { screens::Mode::Chats=>456.,screens::Mode::Overview=>WIDTH,_=>912. };
    (width-room).clamp(WIDTH,if screens::mode()==screens::Mode::Overview { 960. } else { 540. })
}

pub(super) fn split_hit(x:f32,y:f32) -> Option<(splitter::Handle,f32,f32)> {
    access(|b| {
        if !b.expanded() { return None }
        let pw=b.project_width();
        if b.overview() || !b.detached() && !b.narrow {
            let mut rect=RECT::default();
            if (x==f32::MAX || (x-pw).abs()<=4.) && unsafe { GetClientRect(GetAncestor(b.hwnd,GA_ROOT),&mut rect) }.is_ok() {
                return Some((splitter::Handle::Sidebar,pw,max_width(rect.right as f32/b.scale)))
            }
        }
        if !b.overview() && (y-b.project_end()).abs()<=4. && x>6. && x<pw-6. {
            return Some((splitter::Handle::Projects,b.project_end()-TOP,b.row_height()))
        }
        None
    }).flatten()
}

pub(super) fn window() -> Option<HWND> { access(|b|b.hwnd) }

pub(super) fn changed() {
    access(|b|b.reveal());
    redraw();
}

pub(super) fn error(message:&str) {
    access(|b|b.notice=message.into());
    redraw();
}

pub(super) fn visit_step(pane:HWND,session:u64,turn:u64)->std::result::Result<(),&'static str> {
    feed::visit(Target { pane,session,turn,request:None },None)
}

pub(super) fn visit_request(pane:HWND,session:u64,turn:u64,key:u64)->std::result::Result<(),&'static str> {
    feed::visit(Target { pane,session,turn,request:Some(key) },None)
}

pub(super) fn shutdown() {
    desktop::close();
    monitor::close();
    if let Some(mut bar)=BAR.with_borrow_mut(Option::take) { bar.flush(); }
}

pub(super) fn redraw() {
    access(|b|unsafe { let _=InvalidateRect(Some(b.hwnd),None,false); });
}

pub(in crate::window) fn seen(key:u64) {
    access(|b|b.feed.notices.seen(key));
    access(|b|if b.alert.as_ref().is_some_and(|(target,..)|target.session==key && target.request.is_none()) {
        b.alert=None;
    });
    notify();
}

pub(super) fn position(frame:HWND,width:i32,height:i32) -> Result<i32> {
    let title=chrome::height(frame);
    let height=height-title;
    if width<=0 || height<=0 { return Ok(0) }
    let scale=unsafe { GetDpiForWindow(frame) } as f32/96.;
    let zen=screens::mode()==screens::Mode::Joined && changes::zen();
    access(|b|{
        if zen && b.before_zen.is_none() {
            b.before_zen=Some((b.collapsed,b.overlay));
            b.collapsed=true;
            b.overlay=false;
        } else if !zen && let Some((collapsed,overlay))=b.before_zen.take() {
            b.collapsed=collapsed;
            b.overlay=overlay;
        }
    });
    if screens::mode()==screens::Mode::Overview {
        if let Some(hwnd)=window() {
            unsafe { SetWindowPos(hwnd,Some(HWND_TOP),0,title,width,height,SWP_NOACTIVATE)?; }
        }
        return Ok(0)
    }
    let Some((hwnd,shown,offset))=access(|b| {
        b.scale=scale;
        let needed=if zen { 640. } else if screens::mode()==screens::Mode::Chats { 456. } else { 912. };
        b.narrow=(width as f32)<(WIDTH+needed)*scale;
        if !b.narrow { b.overlay=false; }
        let shown=if b.expanded() {
            let preferred=splitter::current_layout().width;
            let requested=if preferred==0. { HOME_WIDTH } else { preferred };
            if b.narrow { HOME_WIDTH } else { requested.clamp(WIDTH,max_width(width as f32/scale)) }
        } else { RAIL };
        (b.hwnd,shown,if b.narrow { RAIL } else { shown })
    }) else { return Ok(0) };
    unsafe { SetWindowPos(hwnd,Some(HWND_TOP),0,title,(shown*scale).round() as i32,height,SWP_NOACTIVATE)?; }
    Ok((offset*scale).round() as i32)
}

pub(super) fn wheel_target(lp:LPARAM) -> Option<HWND> {
    let hwnd=access(|b|b.hwnd)?;
    let point=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
    let mut rect=RECT::default();
    unsafe { GetWindowRect(hwnd,&mut rect).ok()?; PtInRect(&rect,point).as_bool().then_some(hwnd) }
}

fn dirs() -> Vec<PathBuf> { DESKS.with_borrow(|ds|ds.iter().map(|d|d.dir.clone()).collect()) }

struct Scan {
    roots:Vec<PathBuf>,
    open:Vec<PathBuf>,
    list:Vec<Project>,
    targets:watch::Targets,
    repositories:std::collections::HashSet<String>,
}

fn recoverable(desk:&Desk)->bool {
    desk.apps.iter().any(|cell|{
        let Ok(a)=cell.try_borrow() else { return true };
        if !a.files.empty() || unsafe { GetWindowTextLengthW(a.draft.hwnd)>0 } { return true }
        std::iter::once(&a.chat).chain(&a.sessions.others).any(|c|
            !c.draft.is_empty() || !c.files.empty() || c.has_spare() || c.has_saved_drafts() || c.queued() || c.reviews.pending()
            || c.tasks.pending().is_some() || c.busy || c.loading || c.agents>0 || c.relay.live() || c.relay.needs_decision(c.key))
    })
}

fn opened()->Vec<Project> {
    let mut list=Vec::new();
    for path in dirs() { projects::add_open(&mut list,path); }
    list
}

impl Sidebar {
    fn update_animation(&mut self) {
        let animate=motion::enabled() && (self.expanded() || monitor::window().is_some()) && DESKS.with_borrow(|ds|ds.iter().flat_map(|d|&d.apps)
            .any(|a|a.try_borrow().is_ok_and(|app|{ let [_,unread,busy]=activity(&app); unread+busy>0 })));
        if animate {
            self.animation.get_or_insert_with(Instant::now);
            // 等上一次刷新到达后才请求下一帧，鼠标移动和流式输出不会积压节拍。
            if !self.frame_pending {
                self.clock.get_or_insert_with(||crate::gfx::Pacer::new(self.hwnd.0 as usize)).next();
                self.frame_pending=true;
            }
        } else if self.animation.take().is_some() {
            unsafe { let _=KillTimer(Some(self.hwnd),RUNNING); }
        }
    }

    fn flush(&mut self) {
        if self.dirty && let Err(e)=self.shelf.save() {
            self.notice=if e.kind()==std::io::ErrorKind::AlreadyExists { "其他窗口已改布局，本窗口未覆盖" } else { "布局未能保存，本次使用仍有效" }.into();
        } else { self.dirty=false; }
    }

    fn fixed(&self) -> usize { self.shelf.fixed.min(self.capacity().saturating_sub(2)) }

    fn reveal_row(&mut self,i:usize) {
        let fixed=self.fixed();
        if i<fixed { return }
        let cap=self.capacity()-fixed;
        self.top=visible(self.top,i-fixed,cap);
        // 选中组内项目时，能同时容纳组头和目标就一起露出来。
        if self.top>0 && self.query.is_empty() && let Some(Row::Project(n))=self.shelf.rows.get(i)
            && let Some(id)=self.shelf.deck.group_of(&self.shelf.ids[*n]) {
            let start=(i+1).saturating_sub(cap).max(fixed);
            if let Some(g)=(start..i).rev().find(|&j|matches!(self.shelf.rows[j],Row::Group(k) if self.shelf.group(k).id==id)) {
                self.top=self.top.min(g-fixed);
            }
        }
    }

    fn row_index(&self,slot:usize) -> usize {
        if slot<self.fixed() { slot } else { slot+self.top }
    }

    fn detached(&self) -> bool { screens::mode()==screens::Mode::Overview }
    fn overview(&self) -> bool { self.detached() && self.size.0 as f32/self.scale>=2.*WIDTH+12. }
    fn project_name(&self,i:usize) -> &str {
        self.shelf.aliases.get(&self.shelf.ids[i]).map(String::as_str).unwrap_or(&self.list[i].title)
    }
    fn expanded(&self) -> bool { self.detached() || if self.narrow { self.overlay } else { !self.collapsed } }
    fn task_title<'a>(&'a self,dir:&Path)->&'a str {
        self.labels.get(dir).map_or("本地项目",|s|s.split(" · ").next().unwrap_or(s))
    }

    fn project_width(&self) -> f32 {
        let width=self.size.0 as f32/self.scale;
        if self.overview() {
            let requested=splitter::current_layout().width;
            if requested==0. { (width*0.48).clamp(WIDTH,480.) } else { requested.clamp(WIDTH,max_width(width)) }
        } else { width.max(WIDTH) }
    }
    fn list_left(&self) -> f32 { if self.overview() { self.project_width() } else { 0. } }
    fn docked(&self) -> bool {
        self.overview() && self.size.0 as f32/self.scale-self.list_left()>=WIDTH+monitor::WIDTH
    }
    fn list_width(&self) -> f32 {
        if self.overview() {
            let right=if self.docked() { monitor::WIDTH } else { 0. };
            (self.size.0 as f32/self.scale-self.list_left()-right).max(WIDTH)
        } else { self.project_width() }
    }
    fn feed_width(&self) -> f32 {
        let width=self.list_width();
        if self.tab()!=Tab::Trees && self.feed.peek.is_some() {
            if width>=710. { (width*0.48).round() } else { 0. }
        } else { width }
    }
    fn columns(&self)->(f32,f32) {
        let step=((self.project_width()-158.)/3.).clamp(32.,40.);
        (self.project_width()-34.-step*3.,step)
    }

    fn tabs(&self) -> [(f32,f32,Tab);4] {
        let start=self.list_left()+10.;
        let width=(self.list_width()-32.)/4.;
        [(start,width,Tab::Trees),(start+width+4.,width,Tab::Inbox),
            (start+2.*width+8.,width,Tab::Chats),(start+3.*width+12.,width,Tab::Log)]
    }

    fn refresh(&mut self) {
        self.notice.clear();
        self.editors=links::installed();
        self.scan();
    }

    fn scan(&mut self) {
        if self.loading.is_some() { self.rescan=true; return }
        self.rescan=false;
        let (tx,rx)=mpsc::channel();
        self.loading=Some(rx);
        let hwnd=self.hwnd.0 as usize;
        let open=dirs();
        let roots=self.shelf.roots.clone();
        std::thread::spawn(move || {
            use windows::Win32::System::Threading::{SetThreadPriority,GetCurrentThread,THREAD_MODE_BACKGROUND_BEGIN};
            unsafe { let _=SetThreadPriority(GetCurrentThread(),THREAD_MODE_BACKGROUND_BEGIN); }
            let list=projects::scan(&roots,open.clone());
            let targets=watch::Targets::new(&roots,&list);
            let repositories=open.iter().filter(|p|p.is_dir() && projects::repository(p)).map(|p|key(p)).collect();
            if tx.send(Scan { roots,open,list,targets,repositories }).is_ok() {
                unsafe { let _=PostMessageW(Some(HWND(hwnd as _)),SCANNED,WPARAM(0),LPARAM(0)); }
            }
        });
    }

    fn receive(&mut self) {
        let Some(rx)=self.loading.take() else { return };
        let scan=match rx.try_recv() {
            Ok(scan)=>scan,
            Err(mpsc::TryRecvError::Empty)=>{ self.loading=Some(rx); return }
            Err(mpsc::TryRecvError::Disconnected)=>return,
        };
        if scan.roots!=self.shelf.roots || scan.open!=dirs() { return self.scan() }
        if !self.watching.as_ref().is_some_and(|w|w.matches(&scan.targets)) {
            self.watching=None;
            self.watching=watch::Watch::start(scan.targets,self.hwnd);
        }
        DESKS.with_borrow(|ds|for desk in ds {
            let git=scan.repositories.contains(&key(&desk.dir));
            for cell in &desk.apps {
                if let Ok(mut a)=cell.try_borrow_mut() && a.git!=git {
                    a.git=git;
                    unsafe { let _=InvalidateRect(Some(a.hwnd),None,false); }
                }
            }
        });
        self.merge_scan(scan.list);
        if self.rescan { self.scan(); }
    }

    fn merge_scan(&mut self,mut list:Vec<Project>) {
        let mut missing=std::collections::HashSet::new();
        DESKS.with_borrow(|ds|for desk in ds {
            let id=key(&desk.dir);
            if list.iter().any(|p|p.trees.iter().any(|t|key(&t.dir)==id)) || !recoverable(desk) { continue }
            let primary=self.tree_index.get(&id).map(|&(i,_)|self.list[i].root().to_owned()).filter(|p|key(p)!=id);
            missing.insert(id);
            projects::insert(&mut list,Tree { dir:desk.dir.clone(),branch:crate::language::tr("目录失效 · 找回","Missing · Recover").into(),main:primary.is_none(),primary });
        });
        if list==self.list && missing==self.missing { return }
        let same_trees=self.list.len()==list.len() && self.list.iter().zip(&list).all(|(a,b)|{
            a.title==b.title && a.trees.len()==b.trees.len() && a.trees.iter().zip(&b.trees).all(|(l,r)|l.dir==r.dir && l.primary==r.primary && l.main==r.main)
        });
        if same_trees && self.query.is_empty() {
            // 仅分支变化时保留项目顺序、滚动、悬停和拖放状态。
            self.missing=missing;
            for (project,updated) in self.list.iter_mut().zip(list) {
                for (t,next) in project.trees.iter_mut().zip(updated.trees) {
                    if t.branch!=next.branch { t.branch=next.branch; }
                }
            }
            self.label_projects();
            self.title();
            unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
            monitor::invalidate();
            return
        }
        // 用项目身份和目录恢复第一条可见记录，不让新增项目把视口推回当前项目。
        let first=self.shelf.rows.get(self.top+self.fixed()).map(|&r|self.shelf.identity(r));
        let path=|n|self.found.1.get(n).map(|&(i,j):&(usize,usize)|key(&self.list[i].trees[j].dir));
        let (tree,highlight)=(path(self.tree_top),path(self.highlight));
        self.missing=missing;
        self.list=list;
        self.shift.clear();
        self.shelf.sync(&self.list,true);
        self.label_projects();
        self.refilter();
        if let Some(row)=first.and_then(|k|self.shelf.rows.iter().position(|&r|self.shelf.identity(r)==k)) { self.top=row.saturating_sub(self.fixed()); }
        self.top=self.top.min(self.shelf.rows.len().saturating_sub(self.capacity()));
        let index=|id:String|self.found.1.iter().position(|&(i,j)|key(&self.list[i].trees[j].dir)==id);
        self.tree_top=tree.and_then(index).unwrap_or(self.tree_top).min(self.found.1.len().saturating_sub(self.tree_capacity()));
        self.highlight=highlight.and_then(index).unwrap_or_default();
        if !self.title() { screens::title(&format!("Deckline    /    {}    ·    目录失效",projects::name(&self.selected)),None); }
        unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
        monitor::invalidate();
    }

    fn update(&mut self,mut list:Vec<Project>) {
        // 刷新期间新打开的目录、磁盘上被移走的工作树仍要能返回查看未发草稿。
        for path in dirs() { projects::add_open(&mut list,path); }
        self.list=list;
        self.shift.clear();
        self.undo=None;
        self.shelf.sync(&self.list,true);
        self.label_projects();
        self.reveal();
    }

    fn label_projects(&mut self) {
        self.labels.clear();
        self.tree_index.clear();
        for (i,project) in self.list.iter().enumerate() {
            let name=self.project_name(i).to_owned();
            for (j,t) in project.trees.iter().enumerate() {
                self.tree_index.entry(key(&t.dir)).or_insert((i,j));
                let mut label=name.clone();
                let tree=t.label();
                if tree!=label { label+=&format!(" / {tree}"); }
                if !t.branch.is_empty() { label+=&format!(" · {}",t.branch); }
                self.labels.insert(t.dir.clone(),label);
            }
        }
    }

    fn reveal(&mut self) {
        if !self.title() { return }
        self.refilter();
        self.keep_visible();
    }

    fn title(&mut self)->bool {
        let selected=key(&self.selected);
        let Some((p,t))=self.list.iter().enumerate().find_map(|(i,p)|p.trees.iter().find(|t|key(&t.dir)==selected).map(|t|(i,t))) else { return false };
        let project=&self.list[p];
        self.recent.insert(key(project.root()),self.selected.clone());
        let title=if t.branch.is_empty() { format!("Deckline    /    {}",self.project_name(p)) }
            else { format!("Deckline    /    {}    /    {}    ·    {}",self.project_name(p),t.label(),t.branch) };
        screens::title(&title,self.labels.get(&self.selected).map(String::as_str));
        true
    }

    fn refilter(&mut self) {
        self.found=self.matches();
        self.highlight=0;
        self.shelf.arrange(&self.found.0,!self.query.is_empty());
        self.hover=None;
        self.pulse=None;
    }

    fn keep_visible(&mut self) {
        if self.size==(1,1) { return }
        let selected=key(&self.selected);
        if let Some(i)=self.hit_selected() {
            self.reveal_row(i);
        }
        if let Some(i)=self.found.1.iter().position(|&(idx,n)|key(&self.list[idx].trees[n].dir)==selected) {
            self.tree_top=visible(self.tree_top,i,self.tree_capacity());
        }
    }

    fn matches(&self) -> (Vec<usize>,Vec<(usize,usize)>) {
        let mut projects=Vec::new();
        let mut trees=Vec::new();
        let active=key(&self.selected);
        for (i,p) in self.list.iter().enumerate() {
            let title=self.query.is_empty() || p.title.to_lowercase().contains(&self.query) || self.project_name(i).to_lowercase().contains(&self.query);
            let selected=p.trees.iter().any(|t|key(&t.dir)==active);
            let before=trees.len();
            if !self.query.is_empty() || selected {
                for (j,t) in p.trees.iter().enumerate() {
                    if title || t.branch.to_lowercase().contains(&self.query) || key(&t.dir).contains(&self.query) {
                        trees.push((i,j));
                    }
                }
            }
            if title || trees.len()>before { projects.push(i); }
        }
        (projects,trees)
    }

    fn tab(&self) -> Tab { if self.query.is_empty() { self.feed.tab } else { Tab::Trees } }
    fn row_height(&self) -> f32 { if self.size.1 as f32/self.scale<420. { SIZE.get().compact } else { SIZE.get().row } }
    fn layout(&self)->SidebarLayout {
        let h=self.size.1 as f32/self.scale;
        SidebarLayout::new(h,self.row_height(),self.overview(),self.shelf.rows.len(),splitter::current_layout().rows,self.heat.height(h,separated()))
    }
    fn capacity(&self)->usize { self.layout().rows }
    fn project_end(&self)->f32 { self.layout().project_end }
    fn tab_y(&self)->f32 { self.layout().tabs }
    fn tree_y(&self)->f32 { self.layout().list }
    fn list_height(&self)->f32 { let l=self.layout(); l.list_end-l.list }
    fn item_capacity(&self) -> usize { (self.list_height()/SIZE.get().item).floor().max(1.) as usize }
    fn tree_capacity(&self) -> usize { (self.list_height()/SIZE.get().tree).floor().max(1.) as usize }

    fn scroll(&mut self,x:f32,y:f32,steps:isize) {
        let l=self.layout();
        if y>=l.list_end || x<self.project_width() && y>=l.heatmap { return }
        let project=if self.overview() { x<self.list_left() } else { y<self.tab_y() };
        if project {
            self.shift.clear();
            self.top=self.top.saturating_add_signed(steps).min(self.shelf.rows.len().saturating_sub(self.capacity()));
            self.hover=self.hit(x,y);
            self.sync_drag(x,y);
        }
        else if self.tab()!=Tab::Trees {
            if x<self.list_left()+self.feed_width() { self.feed.top=self.feed.top.saturating_add_signed(steps); }
        }
        else { self.tree_top=self.tree_top.saturating_add_signed(steps).min(self.found.1.len().saturating_sub(self.tree_capacity())); }
    }

    fn chosen_tree(&self,index:usize)->Option<&Tree> {
        let p=self.list.get(index)?;
        if !self.query.is_empty() {
            if let Some(&(i,j))=self.found.1.get(self.highlight) && i==index { return p.trees.get(j) }
            let &(_,j)=self.found.1.iter().find(|&&(i,_)|i==index)?;
            return p.trees.get(j)
        }
        let recent=self.recent.get(&self.shelf.ids[index]);
        p.trees.iter().find(|t|Some(&t.dir)==recent).or_else(||p.trees.first())
    }

    fn header(&self)->impl Iterator<Item=(f32,f32,&'static str,Action)> {
        let right=self.project_width()-10.;
        [(right-if self.detached() { 34. } else { 72. },34.,"＋",Action::Pick),(right-34.,34.,"‹",Action::Toggle)]
            .into_iter().take(if self.detached() { 1 } else { 2 })
    }

    fn footer(&self)->Vec<(f32,f32,&'static str,Action)> {
        use crate::language::tr;
        let mut entries=Vec::new();
        if self.editors.contains(&true) { entries.push((tr("编辑器 ▾","Editor ▾"),Action::Editors)); }
        entries.push((tr("进度","Tasks"),Action::Monitor));
        if !self.docked() || self.usage.height(self.size.1 as f32/self.scale)<=0. { entries.push((tr("额度","Usage"),Action::Quota)); }
        entries.push(("\u{e713}",Action::More));
        let width=(self.project_width()-20.)/entries.len() as f32;
        entries.into_iter().enumerate().map(|(i,(label,action))|(10.+i as f32*width,width-METRICS.gap,label,action)).collect()
    }

    fn hover_control(&self,x:f32,y:f32)->Option<[f32;4]> {
        if !self.expanded() || self.gesture.is_some() || self.tree_drag.is_some() { return None }
        let pw=self.project_width();
        let h=self.size.1 as f32/self.scale;
        let hit=|l:f32,top:f32,w:f32,height:f32|
            ((l..l+w).contains(&x) && (top..top+height).contains(&y)).then_some([l,top,w,height]);
        if self.docked() && x>=pw+self.list_width() {
            return self.monitor.control(x,y,pw+self.list_width())
        }
        if x<pw {
            for (l,w,_,_) in self.header() {
                if let Some(rect)=hit(l,9.,w,29.) { return Some(rect) }
            }
            for (l,w,_,_) in self.footer() {
                if let Some(rect)=hit(l,self.layout().buttons,w,29.) { return Some(rect) }
            }
            if self.undo.is_some() && let Some(rect)=hit(pw-73.,h-77.,63.,29.) { return Some(rect) }
            if self.overview() || y<self.tab_y() { return None }
        }
        for (l,w,_) in self.tabs() {
            if let Some(rect)=hit(l,self.tab_y()+5.,w,29.) { return Some(rect) }
        }
        if y<self.tree_y() { return None }
        let trees=self.tab()==Tab::Trees;
        let step=if trees { SIZE.get().tree } else { SIZE.get().item };
        let n=((y-self.tree_y())/step) as usize;
        if trees && (n>=self.tree_capacity() || n+self.tree_top>=self.found.1.len()) || !trees && n>=self.feed.shown.len() { return None }
        hit(self.list_left()+10.,self.tree_y()+step*n as f32,self.feed_width()-20.,step-5.)
    }

    fn click(&mut self,x:f32,y:f32) -> Option<Action> {
        let h=self.size.1 as f32/self.scale;
        let pw=self.project_width();
        if !self.expanded() { return Some(if (h-58. ..h-8.).contains(&y) { Action::Quota } else { Action::Toggle }) }
        if x<pw && (h-78. ..h-49.).contains(&y) && self.undo.is_some() {
            return (x>=pw-73.).then_some(Action::Organize(Command::Undo))
        }
        if self.docked() && x>=pw+self.list_width() {
            let local=x-pw-self.list_width();
            if self.monitor.toggle_at(local,y) { return None }
            if monitor::bell(local,y) { return Some(Action::Bell) }
            if self.monitor.refresh_at(local,y) { return Some(Action::RefreshUsage) }
            return self.monitor.target(local,y).map(Action::Visit)
        }
        let l=self.layout();
        if x<pw && (l.heatmap..l.footer).contains(&y) {
            self.heat.click(x,y-l.heatmap,pw,l.footer-l.heatmap,separated());
            self.keep_visible();
            return None
        }
        if self.overview() && x>=pw { return self.list_click(x,y) }
        let dx=pw-WIDTH;
        let control=x-dx;
        if (9. ..38.).contains(&y) {
            return self.header().find(|(l,width,_,_)|(*l..*l+width).contains(&x)).map(|v|v.3)
        }
        if (48. ..83.).contains(&y) {
            if self.naming.is_some() { return Some(Action::Organize(if x>=pw-49. { Command::Cancel } else { Command::Accept })) }
            self.search.focus(true);
        }
        if (87. ..TOP).contains(&y) && self.query.is_empty() && self.shelf.deck.groups().next().is_some() && (74. ..self.columns().0).contains(&x) {
            return Some(Action::Organize(Command::FoldAll))
        }
        if (self.layout().buttons..self.layout().buttons+29.).contains(&y) {
            return self.footer().into_iter().find(|&(l,w,_,_)|(l..l+w).contains(&x)).map(|(_,_,_,action)|action)
        }
        if (TOP ..self.project_end()).contains(&y) {
            let row=self.row_at(x,y)?;
            if x>=pw-34. { return Some(Action::Options(self.shelf.identity(row),(x,y))) }
            let Row::Project(index)=row else { return Some(Action::Organize(Command::Toggle(self.shelf.identity(row)))) };
            let p=&self.list[index];
            let (left,step)=self.columns();
            if (left..left+3.*step).contains(&x) {
                let rank=((x-left)/step).floor().min(2.) as usize;
                let root=key(p.root());
                let any=DESKS.with_borrow(|desks|desks.iter().any(|d|p.trees.iter().any(|t|key(&t.dir)==key(&d.dir)) &&
                    d.apps.iter().any(|a|a.try_borrow().is_ok_and(|a|activity(&a)[rank]>0))));
                if any { return Some(Action::Filter(root,rank)) }
            }
            return Some(Action::Open(self.chosen_tree(index)?.dir.clone()))
        }
        if self.feed.back.is_some() && (h-76. ..h-49.).contains(&y) && control>=163. { return Some(Action::Back) }
        if (h-76. ..h-49.).contains(&y) && self.notice.is_empty() && self.naming.is_none() && self.tab()!=Tab::Inbox && !self.docked() && let Some((target,..))=&self.alert { return Some(Action::Visit(*target)) }
        if self.overview() { return None }
        self.list_click(x,y)
    }

    fn tree_at(&self,x:f32,y:f32) -> Option<PathBuf> {
        if self.tab()!=Tab::Trees || !self.expanded() || x<self.list_left() || x>=self.list_left()+self.list_width() ||
            !(self.tree_y()..self.tree_y()+self.tree_capacity() as f32*SIZE.get().tree).contains(&y) { return None }
        let &(i,j)=self.found.1.get(self.tree_top+((y-self.tree_y())/SIZE.get().tree) as usize)?;
        Some(self.list[i].trees[j].dir.clone())
    }

    fn list_click(&mut self,x:f32,y:f32) -> Option<Action> {
        if (self.tab_y()+5. ..self.tab_y()+34.).contains(&y) {
            for (left,width,tab) in self.tabs() {
                if (left..left+width).contains(&x) { return Some(Action::Page(tab)) }
            }
        }
        let list_end=self.list_left()+self.feed_width();
        if self.tab()!=Tab::Trees && x>=list_end && let Some(row)=&self.feed.peek {
            let end=self.list_left()+self.list_width();
            if (self.tree_y()-32. ..self.tree_y()-3.).contains(&y) {
                if (end-88. ..end-10.).contains(&x) { self.feed.peek=None; }
                else if (end-188. ..end-94.).contains(&x) { return Some(Action::Visit(row.target)) }
            }
            return None
        }
        if self.tab()==Tab::Chats && self.editing.is_some() {
            if (self.tree_y()-32. ..self.tree_y()-3.).contains(&y) {
                if x>=list_end-100. { return Some(Action::RenameChat(x<list_end-54.)) }
                self.chat_input.focus(false);
            }
            return None
        }
        if self.tab()==Tab::Chats && (self.tree_y()-32. ..self.tree_y()-3.).contains(&y) && x<list_end-88. {
            if x>=list_end-143. {
                self.feed.archived=!self.feed.archived;
                self.feed.peek=None;
                self.feed.shown.clear();
                self.feed.top=0;
                self.notice.clear();
            } else if x>=list_end-193. {
                self.feed.collaboration=!self.feed.collaboration;
                self.feed.peek=None;
                self.feed.shown.clear();
                self.feed.top=0;
            } else { self.chat_input.focus(false); }
            return None
        }
        if (self.tree_y()-32. ..self.tree_y()-3.).contains(&y) && (list_end-88. ..list_end-10.).contains(&x) {
            match self.tab() {
                Tab::Inbox if self.feed.filter.is_some()=>return Some(Action::Page(Tab::Inbox)),
                Tab::Inbox=>return Some(Action::Next),
                Tab::Chats=>{
                    self.feed.all_projects=!self.feed.all_projects;
                    self.feed.top=0;
                    self.feed.shown.clear();
                    self.feed.peek=None;
                }
                Tab::Log=>self.feed.pause(),
                Tab::Trees=>{}
            }
        }
        if self.tab()!=Tab::Trees {
            if y>=self.tree_y() {
                let i=((y-self.tree_y())/SIZE.get().item) as usize;
                let row=self.feed.shown.get(i)?;
                let offset=(y-self.tree_y())%SIZE.get().item;
                if offset>=SIZE.get().item-4. || x<self.list_left()+10. || x>list_end-10. { return None }
                if (2. ..23.).contains(&offset) && (list_end-94. ..list_end-15.).contains(&x) && let Some(target)=row.assist {
                    return Some(Action::Visit(target))
                }
                let last_line=offset>=SIZE.get().item-28.;
                if row.children>0 && last_line && x<list_end-99. {
                    let k=row.target.session;
                    if !self.feed.expanded.remove(&k) { self.feed.expanded.insert(k); }
                    self.feed.shown.clear();
                    return None
                }
                if self.tab()==Tab::Chats && last_line && x>=list_end-48. { return self.chat_options(x,y) }
                if self.feed.peek.is_some() || last_line && x>=list_end-if self.tab()==Tab::Chats { 99. } else { 65. } {
                    self.feed.peek=Some(row.clone());
                    return None
                }
                return Some(Action::Visit(row.target))
            }
            return None
        }
        self.tree_at(x,y).map(Action::Open)
    }
}

fn visible(top:usize,i:usize,capacity:usize) -> usize { top.min(i).max((i+1).saturating_sub(capacity)) }

fn pick(frame:HWND,root:bool) -> Option<PathBuf> {
    unsafe {
        let dialog:IFileOpenDialog=CoCreateInstance(&FileOpenDialog,None,CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(FOS_PICKFOLDERS|FOS_FORCEFILESYSTEM|FOS_PATHMUSTEXIST|FOS_DONTADDTORECENT|FOS_NOCHANGEDIR).ok()?;
        dialog.SetTitle(if root { w!("添加扫描根目录") } else { w!("打开项目或工作树目录") }).ok()?;
        dialog.Show(Some(frame)).ok()?;
        let raw=dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path=raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

pub(super) fn clock_zone()->String {
    access(|b|b.shelf.reserved.get("clock_tz2").cloned()).flatten().unwrap_or_default()
}

pub(super) fn set_clock_zone(zone:String) {
    access(|b|{
        if zone.is_empty() { b.shelf.reserved.remove("clock_tz2"); }
        else { b.shelf.reserved.insert("clock_tz2".into(),zone); }
        b.save_later();
    });
}

pub(super) fn context(dir:&Path) -> Option<String> { access(|b|b.labels.get(dir).cloned()).flatten() }
pub(super) fn drop_side() -> Option<usize> { access(|b|b.drop_side).flatten() }
pub(super) fn can_return() -> bool { access(|b|b.feed.back.is_some()).unwrap_or(false) }

pub(super) fn return_from_visit() -> bool {
    if !can_return() { return false }
    run_action(Action::Back);
    true
}

fn refresh_panes() {
    if let Some(pair)=panes::visible() {
        for p in pair {
            with_app(p.hwnd,|a|a.git=projects::repository(&a.directory));
            unsafe { let _=InvalidateRect(Some(p.hwnd),None,false); }
        }
    }
}

pub(super) fn selected(dir:PathBuf) {
    let overlay=access(|b|b.overlay)==Some(true);
    let search=access(|b| {
        b.selected=dir;
        b.shift.clear();
        let page=if b.tab()==Tab::Chats { Tab::Chats } else { Tab::Trees };
        b.feed.select(page);
        b.editing=None;
        b.chat_input.clear();
        b.feed.back=None;
        b.feed.last=None;
        b.overlay=false;
        b.query.clear();
        b.notice.clear();
        if b.labels.contains_key(&b.selected) { b.reveal(); }
        else { let list=std::mem::take(&mut b.list); b.update(list); b.scan(); }
        b.pulse=b.hit_selected();
        if b.pulse.is_some() { b.motion.start(b.hwnd); }
        b.search.hwnd
    });
    if let Some(edit)=search && unsafe { GetWindowTextLengthW(edit)>0 } {
        unsafe { let _=SetWindowTextW(edit,w!("")); }
    }
    if overlay { let _=screens::resize(); }
    refresh_panes();
    notify();
}

fn open_in(dir:PathBuf,side:Option<usize>) {
    if !dir.is_dir() && !dirs().iter().any(|d|key(d)==key(&dir)) { return error("目录不存在，请刷新列表") }
    let opened=if side.is_none() { activate(&dir) } else { panes::open(&dir,side) };
    if opened.is_err() { return error("无法打开工作树，原对话已保留") }
    selected(dir);
}

fn appearance(theme:Theme,large:bool,save:bool)->Result<()> {
    let previous=PAL.theme();
    let metrics=Metrics::for_size(large);
    let fonts=if metrics.body!=SIZE.get().body { Rc::new(Fonts::from_metrics(metrics)?) } else { access(|b|b.fonts.clone()).unwrap() };
    SIZE.set(metrics);
    PAL.set(theme);
    let gfx=access(|b|{
        b.fonts=fonts.clone();
        if save {
            b.shelf.reserved.insert("theme".into(),theme.key().into());
            b.shelf.reserved.insert("font_size".into(),if large { "large" } else { "standard" }.into());
            b.dirty=true;
            b.flush();
        }
        b.gfx.clone()
    }).unwrap();
    DESKS.with_borrow(|ds|for desk in ds {
        for app in &desk.apps { app.borrow_mut().fonts=fonts.clone(); }
    });
    changes::restyle(&fonts);
    skills::restyle(&fonts);
    monitor::restyle(&fonts);
    desktop::restyle(&fonts,previous);
    screens::restyle(&gfx);
    if save && previous!=theme && !cfg!(test) {
        // 确认窗可能属于独立的命令守卫。只发外观变动通知，不传操作或决定。
        unsafe {
            let mut last=None;
            while let Ok(h)=FindWindowExW(None,last,w!("DecklineGitPrompt"),windows::core::PCWSTR::null()) {
                let _=PostMessageW(Some(h),crate::style::THEME_CHANGED,WPARAM(0),LPARAM(0));
                last=Some(h);
            }
        }
    }
    Ok(())
}

fn run_action(action:Action) {
    let Some((frame,path))=access(|b|(b.frame,b.selected.clone())) else { return };
    match action {
        Action::ChatOptions(t,point)=>library::options(t,point),
        Action::RenameChat(save)=>library::finish(save),
        Action::Bell=>{ let _=menu::bell(); }
        Action::Reminder(mode)=>monitor::reminder(mode),
        Action::Sound=>monitor::sound(),
        Action::RefreshUsage=>refresh_usage(),
        Action::Monitor=>if monitor::toggle().is_err() { error("无法打开任务进度") },
        Action::Quota=>if monitor::show_panel(true).is_err() { error("无法打开额度") },
        Action::Options(id,point)=>organize::menu(id,point),
        Action::Organize(cmd)=>organize::apply(cmd),
        Action::Displays=>if let Some(hwnd)=window() { pick_layout(hwnd); },
        Action::Refresh=>refresh(),
        Action::Next=>next_item(),
        Action::Visit(t)=>{
            if let Err(e)=feed::visit(t,None) { error(e); }
        }
        Action::Back=>{
            if let Some(place)=access(|b|b.feed.back).flatten() && let Err(e)=feed::visit(place.target,Some(place)) { error(e); }
        }
        Action::Page(tab)=>{
            restore::changed();
            if let Some(edit)=access(|b| {
                b.notice.clear();
                b.shift.clear();
                b.motion.change_page(b.hwnd);
                b.feed.select(tab);
                b.editing=None;
                b.chat_input.clear();
                b.search.hwnd
            }) { unsafe { let _=SetWindowTextW(edit,w!("")); } }
        }
        Action::Filter(root,rank)=>{
            run_action(Action::Page(Tab::Inbox));
            access(|b|{
                let project=b.tree_index.get(&root).map(|&(i,_)|b.shelf.ids[i].clone()).unwrap_or(root);
                b.feed.filter=Some((project,rank));
            });
        }
        Action::More=>if menu::settings().is_err() { error("无法打开设置"); },
        Action::Appearance(theme,large)=>if appearance(theme,large,true).is_err() { error("无法更新显示设置"); },
        Action::Language(en)=>{
            crate::language::set(en);
            access(|b|{ b.shelf.english=en; b.save_later(); });
            refresh_panes();
            unsafe {
                for h in [frame,screens::diff_host()] {
                    chrome::resize(h);
                    let _=RedrawWindow(Some(h),None,None,RDW_INVALIDATE|RDW_FRAME|RDW_ALLCHILDREN);
                }
            }
        }
        Action::Forget(dir)=>{
            access(|b|{
                b.shelf.roots.retain(|p|key(p)!=key(&dir));
                b.save_later();
                b.refresh();
            });
        }
        Action::Roots=>{ let _=menu::roots(); }
        Action::Editors=>{ let _=menu::editors(); }
        Action::Pick|Action::AddRoot=>{
            let add=matches!(action,Action::AddRoot);
            let parent=window().map(|h|unsafe { GetAncestor(h,GA_ROOT) }).unwrap_or(frame);
            if let Some(dir)=pick(parent,add) {
                if !add { return run_action(Action::Open(dir)) }
                access(|b|{
                    if !b.shelf.roots.iter().any(|p|key(p)==key(&dir)) {
                        b.shelf.roots.push(dir.clone());
                        b.save_later();
                    }
                });
                refresh();
            }
        }
        Action::Open(dir)=>open_in(dir,None),
        Action::OpenIn(dir,i)=>open_in(dir,Some(i)),
        Action::Toggle=>{
            access(|b|if b.narrow { b.overlay=!b.overlay; } else { b.collapsed=!b.collapsed; });
            let _=screens::resize();
        }
        Action::Copy=>error(if copy(frame,&path.display().to_string()).is_ok() { "已复制当前工作树路径" } else { "无法复制，请重试" }),
        Action::Editor(editor)=>{
            if !path.is_dir() { return error("目录不存在，请刷新列表") }
            if !links::launch_editor(editor,&path,None) { error("未找到编辑器或无法启动"); }
        }
    }
    redraw();
}

pub(super) fn key_down(msg:&MSG,ctrl:bool) -> bool {
    if library::key_down(msg,ctrl) { return true }
    if organize::key_down(msg,ctrl) { return true }
    if msg.wParam.0==27 && access(|b|b.tab()!=Tab::Trees && b.feed.peek.take().is_some())==Some(true) {
        redraw(); return true
    }
    let Some(edit)=access(|b|b.search.hwnd) else { return false };
    if ctrl && msg.wParam.0==0x4b {
        access(|b|if !b.overview() { b.collapsed=false; b.overlay=b.narrow; });
        let _=screens::resize();
        if separated() { screens::show_target(edit); }
        if let Some(hwnd)=access(|b|b.hwnd) { unsafe { let _=UpdateWindow(hwnd); } }
        access(|b|b.search.focus(true));
        redraw();
        return true
    }
    if msg.hwnd!=edit { return false }
    match msg.wParam.0 {
        0x5d|0x79 if msg.wParam.0==0x5d || unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 }=>{
            if let Some(Some((id,point)))=access(|b| {
                let i=if b.query.is_empty() { b.hit_selected()? } else {
                    let &(project,_)=b.found.1.get(b.highlight)?;
                    b.shelf.rows.iter().position(|&r|r==Row::Project(project))?
                };
                b.reveal_row(i);
                let slot=(0..b.capacity()).find(|&n|b.row_index(n)==i)?;
                Some((b.shelf.identity(b.shelf.rows[i]),(b.project_width()-34.,TOP+slot as f32*b.row_height())))
            }) { organize::menu(id,point); }
        }
        38|40 if access(|b|!b.query.is_empty())==Some(true)=>{
            access(|b| {
                let delta=if msg.wParam.0==38 { -1 } else { 1 };
                b.highlight=b.highlight.saturating_add_signed(delta).min(b.found.1.len().saturating_sub(1));
                b.tree_top=visible(b.tree_top,b.highlight,b.tree_capacity());
                if let Some(&(idx,_))=b.found.1.get(b.highlight) && let Some(row)=b.found.0.iter().position(|&i|i==idx) {
                    b.reveal_row(row);
                }
            });
            redraw();
        }
        13=>{
            if let Some(Some(path))=access(|b|if b.query.is_empty() { None } else { b.found.1.get(b.highlight).map(|&(i,j)|b.list[i].trees[j].dir.clone()) }) { run_action(Action::Open(path)); }
        }
        27=>{
            unsafe { let _=SetWindowTextW(edit,w!("")); }
            panes::clear_focus_search();
            access(|b|b.overlay=false);
            let _=screens::resize();
        }
        0x41 if ctrl=>unsafe { SendMessageW(edit,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); },
        _=>return false,
    }
    true
}

extern "system" fn side_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM) -> LRESULT {
    unsafe {
        // 拖动结束后再替换列表，避免拖动中的索引指向另一项目。
        if msg==WM_CAPTURECHANGED && access(|b|b.loading.is_some())==Some(true) {
            let _=PostMessageW(Some(hwnd),SCANNED,WPARAM(0),LPARAM(0));
        }
        if splitter::event(hwnd,msg,lp) { return LRESULT(1) }
        if msg==WM_LBUTTONDBLCLK { return LRESULT(0) }
        match msg {
            WM_CTLCOLOREDIT=>return edit::background(HDC(wp.0 as _)),
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                access(|b| { let _=b.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_SIZE=>{
                access(|b|b.motion.hover(hwnd,None));
                redraw();
            }
            watch::CHANGED=>{ SetTimer(Some(hwnd),watch::RESCAN,300,None); }
            WM_TIMER if matches!(wp.0,watch::RESCAN|watch::FOCUS)=>{
                let _=KillTimer(Some(hwnd),wp.0);
                access(Sidebar::scan);
            }
            SCANNED=>if GetCapture()!=hwnd { access(Sidebar::receive); }
            WM_COMMAND if wp.0>>16==0x300 && access(|b|b.chat_input.hwnd.0 as isize)==Some(lp.0)=>{
                access(|b|if b.editing.is_none() {
                    b.feed.search=b.chat_input.text().trim().to_lowercase();
                    b.feed.top=0;
                    b.feed.peek=None;
                    b.feed.shown.clear();
                });
                redraw();
            }
            WM_COMMAND if wp.0>>16==0x300 && access(|b|b.search.hwnd.0 as isize)==Some(lp.0)=>{
                access(|b| {
                    let query=b.search.text().trim().to_lowercase();
                    if b.query==query { return }
                    b.query=query;
                    b.shift.clear();
                    b.top=0;
                    b.tree_top=0;
                    if b.query.is_empty() { b.reveal(); } else { b.refilter(); }
                });
                redraw();
            }
            WM_COMMAND if matches!(wp.0>>16,0x100|0x200)=>redraw(),
            heat::READY=>{ access(|b|b.heat.receive()); redraw(); }
            usage::READY=>{
                access(|b|b.usage.receive());
                SetTimer(Some(hwnd),COOLDOWN,15_000,None);
                progress();
            }
            WM_TIMER if wp.0==COOLDOWN=>{
                let _=KillTimer(Some(hwnd),COOLDOWN);
                progress();
            }
            WM_TIMER if wp.0==usage::TIMER=>refresh_usage(),
            crate::gfx::WM_APP_FRAME | WM_TIMER if msg==crate::gfx::WM_APP_FRAME || wp.0==RUNNING=>{
                if msg==WM_TIMER { let _=KillTimer(Some(hwnd),RUNNING); }
                let active=access(|b|{
                    if msg==crate::gfx::WM_APP_FRAME { b.frame_pending=false; }
                    b.animation.is_some()
                })==Some(true);
                if screens::minimized() || IsIconic(GetAncestor(hwnd,GA_ROOT)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                    access(|b|b.animation=None);
                } else if active {
                    let background=GetForegroundWindow()!=GetAncestor(hwnd,GA_ROOT);
                    if msg==crate::gfx::WM_APP_FRAME && (background || wp.0==0) {
                        SetTimer(Some(hwnd),RUNNING,if background { 33 } else { 16 },None);
                    } else { progress(); }
                }
            }
            WM_TIMER if wp.0==motion::TICK=>if access(|b| {
                let changed=b.motion.tick(hwnd);
                if b.motion.progress()>=1. { b.shift.clear(); }
                changed
            })==Some(true) { redraw(); },
            WM_TIMER if wp.0==UNDO=>{
                let _=KillTimer(Some(hwnd),UNDO);
                access(|b|b.undo=None);
                redraw();
            }
            WM_TIMER if wp.0==desktop::TIMER=>desktop::flush(hwnd),
            WM_TIMER if wp.0==ALERT=>{
                let _=KillTimer(Some(hwnd),ALERT);
                access(|b|b.alert=None);
                redraw();
            }
            WM_TIMER if wp.0==SAVE=>{
                let _=KillTimer(Some(hwnd),SAVE);
                access(|b|b.flush());
                redraw();
            }
            WM_LBUTTONDOWN|WM_LBUTTONUP|WM_MOUSEMOVE|WM_RBUTTONUP|WM_CAPTURECHANGED|WM_CANCELMODE|0x02a3=>organize::pointer(hwnd,msg,lp),
            WM_MOUSEWHEEL=>{
                let mut p=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
                let _=ScreenToClient(hwnd,&mut p);
                let delta=-((wp.0>>16) as i16 as i32);
                if access(|b| {
                    let x=p.x as f32/b.scale;
                    if b.docked() && x>=b.list_left()+b.list_width() { return b.monitor.scroll(delta) }
                    b.scroll(x,p.y as f32/b.scale,delta as isize/40);
                    true
                })==Some(true) { redraw(); }
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
        LRESULT(0)
    }
}
