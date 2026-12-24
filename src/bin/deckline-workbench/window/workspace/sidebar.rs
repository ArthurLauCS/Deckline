//! 项目和工作树分别滚动。状态更新只变数字和颜色，不改变项目顺序。
use super::*;
use projects::{Project,Tree};
use links::{Editor,Program};
use std::collections::HashMap;
mod view;
pub(super) use view::icons::file_icon;
pub(super) mod shelf;
pub(super) mod open_with;
mod organize;
pub(super) mod menu;
pub(super) mod monitor;
mod usage;
mod heat;
mod watch;
use shelf::{Shelf,Row,Reminders};
mod desktop;
#[cfg(test)]
pub(in crate::window) use desktop::{queued as queued_notices,deliverable as deliverable_notices};
use organize::{Gesture,Command};
use crate::deck::{Key,Target as DropTo};
mod feed;
mod fulltext;
mod library;
use feed::{Feed,Tab};
use crate::profile::Flow;
pub(super) use feed::Target;
pub(in crate::window) use feed::{Change,record};
pub(super) use feed::next_item;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod feed_tests;
#[cfg(test)]
mod cli_tests;
#[cfg(test)]
mod stage1_tests;

pub(super) const WIDTH:f32=278.;
pub(super) const HOME_WIDTH:f32=312.;
pub(super) const RAIL:f32=36.;
const SCANNED:u32=WM_APP+40;
const SAVE:usize=21;
const ALERT:usize=22;
const UNDO:usize=23;
const RUNNING:usize=24;
const COOLDOWN:usize=26;
const INSPECT_TREES:usize=33;
const INSPECT_MS:u32=45_000;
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
    editors:Vec<Editor>,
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
    /// 底部提示条的语义色，只在文字仍是当时那条提示时生效。
    notice_tone:Option<(String,Tone)>,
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
    Diagnostics,
    DefaultRedirect(bool),
    Shutdown,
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
    Editors,
    Toggle,
    Editor(Editor),
    OpenEditor,
    DefaultEditor(Editor),
    OpenWith,
    Copy,
    More,
    Language(bool),
    Appearance(Theme,bool),
    SystemTheme,
    FontSize(bool),
    /// 规则 5：true 为阅读双字体（默认），false 为纯等宽。
    ReadingFont(bool),
    Forget(PathBuf),
    ChatFilters,
    ChatFilter(library::ChatButton),
    /// 阶段 1 规则 1：窄栏筛选菜单直接选归属范围。
    ChatScope(feed::Scope),
    /// 阶段 1 规则 5：从会话列表重新打开已关闭的主会话（会话目录里的列表身份）。
    Reopen(u64),
    /// 阶段 1 规则 6：自动归档期限（天），0 为关闭。
    AutoArchive(u8),
}

fn access<T>(f:impl FnOnce(&mut Sidebar)->T) -> Option<T> {
    BAR.with(|b|b.try_borrow_mut().ok()?.as_mut().map(f))
}

pub(in crate::window) fn file_preferences(path:&Path)->(Editor,Option<Program>) {
    access(|b|{
        let exe=path.extension().and_then(|e|e.to_str()).and_then(shelf::extension).and_then(|ext|b.shelf.extensions.get(&ext).cloned());
        (b.shelf.editor,exe)
    }).unwrap_or_default()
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

/// 新会话沿用上次选的工作方式，没选过就是单人。
pub(in crate::window) fn flow()->Option<Flow> {
    access(|b|b.shelf.reserved.get("team_flow").and_then(|s|Flow::parse(s))).flatten()
}

pub(in crate::window) fn remember_flow(flow:Option<Flow>) {
    access(|b|{
        let next=flow.map_or("solo",Flow::key).to_owned();
        if b.shelf.reserved.get("team_flow")!=Some(&next) {
            if flow.is_some() { b.shelf.reserved.insert("team_last".into(),next.clone()); }
            b.shelf.reserved.insert("team_flow".into(),next);
            b.save_later();
        }
    });
}

/// 从单人切回团队时接着用上次的流程。
pub(in crate::window) fn last_flow()->Flow {
    access(|b|b.shelf.reserved.get("team_last").and_then(|s|Flow::parse(s))).flatten().unwrap_or_default()
}

/// 用户平时停在哪一面：新会话直接开在那一面。
pub(in crate::window) fn prefers_cli()->bool { access(|b|b.shelf.reserved.get("face").is_some_and(|s|s=="cli")).unwrap_or(false) }

pub(in crate::window) fn remember_face(cli:bool) {
    access(|b|{
        let next=if cli { "cli" } else { "chat" };
        if b.shelf.reserved.get("face").map(String::as_str)!=Some(next) { b.shelf.reserved.insert("face".into(),next.into()); b.save_later(); }
    });
}

/// 只在团队会话里出现的技能名。
pub(in crate::window) fn team_skills()->Vec<String> {
    access(|b|b.shelf.team_skills()).unwrap_or_default()
}

/// 把一个技能设为团队专用，或放回所有会话。
pub(in crate::window) fn set_team_skill(name:&str,team:bool) {
    let Some(name)=crate::profile::skill_name(name) else { return };
    access(|b|{
        let mut names=b.shelf.team_skills();
        if names.contains(&name)==team { return }
        if team { names.push(name); } else { names.retain(|n|*n!=name); }
        b.shelf.reserved.insert("team_skills".into(),names.join(","));
        b.save_later();
    });
}

pub(in crate::window) fn branch(dir:&Path)->String {
    access(|b|b.project(dir).map(|(_,tree)|tree.branch.clone())).flatten().unwrap_or_default()
}

fn build_info(online:bool,bits:u64)->[String;3] {
    use crate::{language::tr,wire::caps};
    let stamp=|ms:u64|sessions::local_time(ms/1000).map_or_else(||ms.to_string(),|t|
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",t.wYear,t.wMonth,t.wDay,t.wHour,t.wMinute,t.wSecond,ms%1000));
    let ui=caps::current_build();
    let id=bits>>caps::BUILD_SHIFT;
    let host=(online && bits&caps::BUILD!=0 && id!=0).then_some(id);
    let status=match host {
        Some(id) if id==ui=>tr("构建一致","Matching builds"),
        Some(_)=>tr("构建不同，请核对版本","Different builds. Check versions."),
        None if online=>tr("后台未提供构建信息","Host build unknown"),
        None=>tr("后台未连接","Host offline"),
    };
    [format!("{} · {}",tr("工作台构建","Workbench build"),stamp(ui)),
        format!("{} · {}",tr("后台构建","Host build"),host.map_or_else(||"—".into(),stamp)),status.into()]
}

// 只允许固定状态进入剪贴板。日志详情、请求文本和 CLI 路径均留在本机。
fn diagnostic_summary(scale:f32,online:bool,available:[bool;3],recent:Option<Change>)->String {
    use crate::language::tr;
    let mut lines=vec![format!("Deckline {} · {} {:.0}%",env!("CARGO_PKG_VERSION"),tr("缩放","Scale"),scale*100.),
        format!("Host · {}",if online { tr("已连接","Connected") } else if crate::bridge::incompatible() { tr("版本不兼容","Incompatible") } else { tr("未连接","Disconnected") })];
    lines.extend(build_info(online,crate::bridge::caps()));
    let active=DESKS.with_borrow(|ds|ds.iter().flat_map(|d|&d.apps).filter_map(|a|a.try_borrow().ok())
        .map(|a|std::iter::once(&a.chat).chain(&a.sessions.others).filter(|c|c.working()).count()).sum::<usize>());
    lines.push(format!("{} v{} · {} {active}",tr("后台协议","Host protocol"),crate::bridge::protocol(),tr("活跃会话","Active sessions")));
    for (agent,found) in ["Claude","Codex","Gemini"].into_iter().zip(available) {
        lines.push(format!("{agent} CLI · {}",if found { tr("已找到","Found") } else { tr("未找到","Not found") }));
    }
    let reason=recent.filter(|s|matches!(s,Change::Closed|Change::Failed|Change::Partial|Change::Interrupted|Change::Denied))
        .map_or(tr("无","None"),|s|s.label().0);
    lines.push(format!("{} · {reason}",tr("最近错误","Latest error")));
    lines.join("\r\n")
}

pub(in crate::window) fn redirect()->bool {
    access(|b|b.shelf.redirect).unwrap_or_default()
}

/// 阶段 1 规则 6：全局自动归档期限（天），0 为关闭（仅手动）。对所有项目、所有主会话统一生效。
pub(in crate::window) fn archive_days()->u8 {
    access(|b|b.shelf.archive_days).unwrap_or_default()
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
        monitor:monitor::List::default(),usage:Default::default(),heat:heat::Heat::start(hwnd),animation:None,clock:None,frame_pending:false,alert:None,notice_tone:None,
        feed:Feed::default(),chat_input:edit::Edit::new(hwnd,false)?,editing:None,
        frame,hwnd,search:edit::Edit::new(hwnd,false)?,surface:gfx.pane_surface(hwnd)?,gfx,fonts:desk.apps[0].borrow().fonts.clone(),
        size:(1,1),scale:1.,collapsed:false,before_zen:None,narrow:false,overlay:false,loading:None,watching:None,rescan:false,missing:Default::default(),
        list:Vec::new(),query:String::new(),highlight:0,
        selected:desk.dir.clone(),recent:HashMap::new(),top:0,tree_top:0,notice:String::new(),
    };
    crate::language::set(bar.shelf.english);
    bar.search.hint("项目或分支 · Ctrl+K","Project or branch · Ctrl+K");
    bar.chat_input.hint(library::SEARCH_HINT.0,library::SEARCH_HINT.1);
    chrome::resize(frame);
    splitter::init(bar.shelf.layouts);
    screens::dock::init(bar.shelf.dock);
    motion::enable(!bar.shelf.still);
    bar.list=opened();
    bar.shelf.sync(&bar.list,false);
    bar.heat.toggle=["heat_single","heat_dual"].map(|k|bar.shelf.reserved.get(k).and_then(|v|v.parse().ok()));
    bar.monitor.all=bar.shelf.reserved.get("monitor_all").is_some_and(|v|v=="true");
    bar.label_projects();
    bar.reveal();
    BAR.with_borrow_mut(|b|*b=Some(bar));
    if let Some(single)=columns() { screens::restore_columns(single); }
    columns::restore_main_side(access(|b|b.shelf.reserved.get("main_side").is_some_and(|v|v=="right"))==Some(true));
    // 首屏的会话早于设置建好，读到设置后补上默认的工作方式。
    for cell in &desk.apps { cell.borrow_mut().chat.flow=chat::initial_flow(); }
    let (theme,large,prose)=access(|b|{
        let value=|k|b.shelf.reserved.get(k).map(String::as_str).unwrap_or_default();
        (Theme::parse(value("theme")),value("font_size")=="large",value("reading_font")!="mono")
    }).unwrap();
    crate::style::PROSE.set(prose);
    if follows_system() || theme!=Theme::Warm || large || !prose || crate::language::is_en() { appearance(if follows_system() { system_theme() } else { theme },large,false)?; }
    if !cfg!(test) {
        unsafe {
            SetTimer(Some(hwnd),usage::TIMER,usage::INTERVAL as u32*1000,None);
            SetTimer(Some(hwnd),INSPECT_TREES,INSPECT_MS,None);
        }
        refresh_usage();
    }
    Ok(())
}

pub(in crate::window) fn quota_summary(agent:&str)->String { access(|b|b.usage.summary(agent)).unwrap_or_default() }

pub(in crate::window) fn refresh_usage() {
    access(|b|b.usage.refresh(b.hwnd));
    progress();
}

pub(super) fn refresh() { access(|b|b.refresh()); }

pub(super) fn activated() {
    changes::refresh();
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

/// 侧边栏收着，只剩一条窄边。
pub(super) fn folded()->bool { access(|b|!b.expanded()).unwrap_or(false) }

/// 收起或展开侧边栏。
pub(super) fn fold() {
    access(|b|if b.narrow { b.overlay=!b.overlay; } else { b.collapsed=!b.collapsed; });
    let _=screens::resize();
    chrome::resize(screens::frame());
    redraw();
}

/// 右侧改动栏要不要常开，默认开。
pub(super) fn review()->bool { access(|b|b.shelf.reserved.get("review").map_or(!cfg!(test),|v|v!="0")).unwrap_or(false) }

pub(super) fn save_review(open:bool) {
    if review()!=open { access(|b|{ b.shelf.reserved.insert("review".into(),(open as u8).to_string()); b.save_later(); }); }
}

/// 没存过选择的都从一个窗口、一栏会话开始，以后按用户选的来。
pub(super) fn columns()->Option<bool> { access(|b|b.shelf.reserved.get("columns").map(|v|v!="2")).flatten() }

pub(super) fn save_columns(single:bool) {
    access(|b|{ b.shelf.reserved.insert("columns".into(),if single { "1" } else { "2" }.into()); b.save_later(); });
}

/// 团队分栏时主对话放哪边。
pub(super) fn save_main_side(right:bool) {
    access(|b|{ b.shelf.reserved.insert("main_side".into(),if right { "right" } else { "left" }.into()); b.save_later(); });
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

/// 会话区至少要这么宽。
fn chats_width()->f32 { if splitter::paired() { 912. } else { 456. } }

fn max_width(width:f32) -> f32 {
    let room=if screens::mode()==screens::Mode::Overview { WIDTH } else { chats_width() };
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

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Tone { Good, Warn, Bad }

pub(super) fn error(message:&str) { note(message,Tone::Bad); }

/// 带语义色的底部提示：成功绿、警告金、错误红，未标注的普通提示用正文色。
pub(super) fn note(message:&str,tone:Tone) {
    access(|b|b.set_notice(message,tone));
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
    if let Some(mut bar)=BAR.with_borrow_mut(Option::take) { bar.usage.close(); bar.flush(); }
    view::icons::release();
}

pub(super) fn revive(gfx:&Rc<Gfx>,fonts:&Rc<Fonts>)->Result<()> {
    desktop::close();
    monitor::close();
    open_with::close();
    view::icons::release();
    access(|b|{
        gfx.adopt(&mut b.gfx,&mut b.surface,b.hwnd)?;
        b.fonts=fonts.clone();
        b.size=(1,1);
        Ok(())
    }).unwrap_or(Ok(()))
}

pub(in crate::window) fn main_frame()->HWND { access(|b|b.frame).unwrap_or_default() }

pub(in crate::window) fn visited(key:u64,request:Option<u64>) {
    access(|b|{
        b.feed.notices.visit(key,request);
        b.feed.notices.schedule(b.hwnd);
    });
}

pub(super) fn taskbar_ready() { desktop::update(true); }

pub(super) fn redraw() {
    access(|b|unsafe {
        b.feed.notices.schedule(b.hwnd);
        let _=InvalidateRect(Some(b.hwnd),None,false);
    });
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
        let needed=if zen { 640. } else { chats_width() };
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
            a.has_unsent(c) || a.btw_running(c) || c.queued() || c.reviews.pending()
            || c.tasks.pending().is_some() || c.busy || c.loading || c.terminal.is_some() || c.agents>0 || c.relay.live() || c.relay.needs_decision(c.key))
    })
}

fn opened()->Vec<Project> {
    let mut list=Vec::new();
    for path in dirs() { projects::add_open(&mut list,path); }
    list
}

impl Sidebar {
    fn wants_animation(&self,foreground:bool)->bool {
        let monitoring=monitor::window().is_some();
        if !motion::enabled() { return false }
        // 运行中的任务一直动，收成窄边条也一样。未读仍有静态绿框，前台、进度窗或新提醒可见时才需要流动描边。
        let animate_unread=(self.expanded() || monitoring) && (foreground || monitoring || self.alert.is_some());
        DESKS.with_borrow(|ds|ds.iter().flat_map(|d|&d.apps).any(|a|a.try_borrow().is_ok_and(|app|{
            let [_,unread,busy]=activity(&app);
            busy>0 || animate_unread && unread>0
        })))
    }

    fn update_animation(&mut self) {
        let foreground=unsafe { GetWindowThreadProcessId(GetForegroundWindow(),None)==GetWindowThreadProcessId(self.hwnd,None) };
        let animate=self.wants_animation(foreground);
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

    pub(super) fn set_notice(&mut self,text:&str,tone:Tone) {
        self.notice=text.into();
        self.notice_tone=Some((text.into(),tone));
    }

    /// 当前提示文字的颜色。普通提示不再画灰，悬停与拖放说明仍用弱色。
    pub(super) fn notice_color(&self)->u32 {
        match self.notice_tone.as_ref().filter(|(text,_)|*text==self.notice).map(|v|v.1) {
            Some(Tone::Good)=>PAL.pos,Some(Tone::Warn)=>PAL.gold,Some(Tone::Bad)=>PAL.neg,None=>PAL.text,
        }
    }

    fn flush(&mut self) {
        if self.dirty && let Err(e)=self.shelf.save() {
            let text=if e.kind()==std::io::ErrorKind::AlreadyExists { crate::language::tr("其他窗口已改布局，本窗口未覆盖","Layout changed in another window. Changes kept there.") } else { crate::language::tr("布局未能保存，本次使用仍有效","Layout could not be saved. Active until restart.") };
            self.set_notice(text,Tone::Warn);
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
        self.labels.get(dir).map_or(crate::language::tr("本地项目","Local project"),|s|s.split(" · ").next().unwrap_or(s))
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
        let base=self.shelf.worktree_root.clone();
        std::thread::spawn(move || {
            use windows::Win32::System::Threading::{SetThreadPriority,GetCurrentThread,THREAD_MODE_BACKGROUND_BEGIN};
            unsafe { let _=SetThreadPriority(GetCurrentThread(),THREAD_MODE_BACKGROUND_BEGIN); }
            let list=projects::scan(&roots,open.clone());
            let targets=watch::Targets::new(&roots,&list,base.as_deref());
            let repositories=open.iter().filter(|p|projects::real(p).is_dir() && projects::repository(projects::real(p))).map(|p|key(p)).collect();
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
        if self.notice.is_empty() && !scan.roots.is_empty() {
            if let Some(path)=scan.roots.iter().find(|p|!p.is_dir()) {
                self.set_notice(&format!("{} · {}",crate::language::tr("根目录失效","Missing root"),path.display()),Tone::Warn);
            } else if scan.list.is_empty() { self.set_notice(crate::language::tr("根目录下没有仓库","No repositories in selected folders"),Tone::Warn); }
        }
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
                project.prunable=updated.prunable;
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
        if !self.title() { screens::title(&format!("Deckline / {} · {}",projects::name(&self.selected),crate::language::tr("目录失效","Folder missing")),None); }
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
        if self.feed.filter.as_ref().is_some_and(|(root,_)|!self.shelf.by_id.contains_key(root)) {
            self.feed.filter=None;
            if self.tab()==Tab::Inbox { self.feed.top=0; }
        }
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
        let title=if t.general() { format!("Deckline / {} / {}",self.project_name(p),t.label()) }
            else if t.branch.is_empty() { format!("Deckline / {}",self.project_name(p)) }
            else { format!("Deckline / {} / {} · {}",self.project_name(p),t.label(),t.branch) };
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
                    if title || t.branch.to_lowercase().contains(&self.query) || key(&t.dir).contains(&self.query) || t.general() && t.label().to_lowercase().contains(&self.query) {
                        trees.push((i,j));
                    }
                }
            }
            if title || trees.len()>before { projects.push(i); }
        }
        (projects,trees)
    }

    fn tab(&self) -> Tab { self.feed.tab }

    fn select_page(&mut self,tab:Tab) {
        let old=self.tab();
        self.feed.project_tops[old as usize]=self.top;
        if old==Tab::Trees {
            self.feed.tree_query=self.search.text();
            self.feed.tree_position=(self.tree_top,self.highlight);
        }
        self.feed.select(tab);
        if self.editing.take().is_some() { self.chat_input.hint(library::SEARCH_HINT.0,library::SEARCH_HINT.1); }
        self.chat_input.replace(if self.feed.chat_query.trim().to_lowercase()==self.feed.search { &self.feed.chat_query } else { &self.feed.search });
        let query=if tab==Tab::Trees { self.feed.tree_query.as_str() } else { "" };
        self.search.replace(query);
        self.query=query.trim().to_lowercase();
        self.refilter();
        if tab==Tab::Trees {
            self.tree_top=self.feed.tree_position.0.min(self.found.1.len().saturating_sub(self.tree_capacity()));
            self.highlight=self.feed.tree_position.1.min(self.found.1.len().saturating_sub(1));
        }
        self.top=self.feed.project_tops[tab as usize].min(self.shelf.rows.len().saturating_sub(self.capacity()));
    }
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
        // 点项目头默认回到主工作树，通用对话只在点它自己或最近用过时打开。
        p.trees.iter().find(|t|Some(&t.dir)==recent).or_else(||p.trees.iter().find(|t|!t.general())).or_else(||p.trees.first())
    }

    fn header(&self)->impl Iterator<Item=(f32,f32,&'static str,Action)> {
        let right=self.project_width()-10.;
        [(right-if self.detached() { 34. } else { 72. },34.,"＋",Action::Pick),(right-34.,34.,"‹",Action::Toggle)]
            .into_iter().take(if self.detached() { 1 } else { 2 })
    }

    fn footer(&self)->Vec<(f32,f32,&'static str,Action)> {
        use crate::language::tr;
        let mut entries=Vec::new();
        if !self.editors.is_empty() { entries.push((tr("编辑器 ▾","Editor ▾"),Action::Editors)); }
        entries.push((tr("进度","Tasks"),Action::Monitor));
        if !self.docked() || self.usage.height(self.size.1 as f32/self.scale)<=0. { entries.push((tr("额度","Usage"),Action::Quota)); }
        entries.push(("\u{e713}",Action::More));
        let width=(self.project_width()-20.)/entries.len() as f32;
        entries.into_iter().enumerate().map(|(i,(label,action))|(10.+i as f32*width,width-METRICS.gap,label,action)).collect()
    }

    fn hover_control(&self,x:f32,y:f32)->Option<[f32;4]> {
        if !self.expanded() { return self.rail_control(x,y) }
        if self.gesture.is_some() || self.tree_drag.is_some() { return None }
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

    /// 收起窄边条的悬停区：展开按钮、待办/未读/运行三项与底部额度。
    fn rail_control(&self,x:f32,y:f32)->Option<[f32;4]> {
        let h=self.size.1 as f32/self.scale;
        if !(0. ..RAIL).contains(&x) { return None }
        let area=|top:f32,height:f32|(top..top+height).contains(&y).then_some([3.,top,RAIL-6.,height]);
        if let Some(a)=area(4.,36.) { return Some(a) }
        for i in 0..3 {
            let top=view::rail_item(i);
            if top+42.<=h-56. && let Some(a)=area(top,42.) { return Some(a) }
        }
        area(h-58.,50.)
    }

    fn confirmation(&self)->Option<Target> {
        let items=self.items(false);
        let waiting=&items[..items.partition_point(|r|r.kind.priority()==0)];
        if waiting.is_empty() { return None }
        let next=waiting.iter().position(|r|Some(r.target)==self.feed.last).map_or(0,|n|(n+1)%waiting.len());
        Some(waiting[next].target)
    }

    fn footer_at(&self,x:f32,y:f32)->Option<Action> {
        if !self.expanded() {
            let h=self.size.1 as f32/self.scale;
            return (h-58. ..h-8.).contains(&y).then_some(Action::Quota)
        }
        let top=self.layout().buttons;
        if !(top..top+29.).contains(&y) { return None }
        self.footer().into_iter().find(|&(l,w,_,_)|(l..l+w).contains(&x)).map(|v|v.3)
    }

    fn click(&mut self,x:f32,y:f32) -> Option<Action> {
        let h=self.size.1 as f32/self.scale;
        let pw=self.project_width();
        if !self.expanded() {
            for rank in 0..3 {
                let top=view::rail_item(rank);
                if top+42.<=h-56. && (top..top+42.).contains(&y)
                    && let Some(row)=if rank==2 { self.running_item() } else { self.items(false).into_iter().find(|r|r.kind.rank()==rank) } {
                    return Some(Action::Visit(row.assist.unwrap_or(row.target)))
                }
            }
            return self.footer_at(x,y).or(Some(Action::Toggle))
        }
        if x<pw && (h-78. ..h-49.).contains(&y) && self.undo.is_some() {
            return (x>=pw-73.).then_some(Action::Organize(Command::Undo))
        }
        if self.docked() && x>=pw+self.list_width() {
            let local=x-pw-self.list_width();
            if self.monitor.toggle_at(local,y) { self.shelf.reserved.insert("monitor_all".into(),self.monitor.all.to_string()); self.save_later(); return None }
            if monitor::bell(local,y) { return Some(Action::Bell) }
            if self.monitor.refresh_at(local,y) { return Some(Action::RefreshUsage) }
            return self.monitor.target(local,y).map(Action::Visit)
        }
        let l=self.layout();
        if x<pw && (l.heatmap..l.footer).contains(&y) {
            self.heat.click(x,y-l.heatmap,pw,l.footer-l.heatmap,separated());
            let dual=separated() as usize;
            if let Some(value)=self.heat.toggle[dual] {
                self.shelf.reserved.insert(["heat_single","heat_dual"][dual].into(),value.to_string());
                self.save_later();
            }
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
            if self.naming.is_some() { return Some(Action::Organize(if x>=self.rename_bar()[4]-1. { Command::Cancel } else { Command::Accept })) }
            self.search.focus(true);
        }
        if (87. ..TOP).contains(&y) && self.query.is_empty() && self.shelf.deck.groups().next().is_some() && (74. ..self.columns().0).contains(&x) {
            return Some(Action::Organize(Command::FoldAll))
        }
        if let Some(action)=self.footer_at(x,y) { return Some(action) }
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
                if any { return Some(self.project_action(root,rank)) }
            }
            return Some(Action::Open(self.chosen_tree(index)?.dir.clone()))
        }
        if self.feed.back.is_some() && (h-76. ..h-49.).contains(&y) && control>=163. { return Some(Action::Back) }
        if (h-77. ..h-48.).contains(&y) && self.notice.is_empty() && self.naming.is_none() && self.undo.is_none()
            && let Some(t)=self.confirmation() { return Some(Action::Visit(t)) }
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
                let [open_w,close_w]=library::peek_widths();
                if (end-10.-close_w..end-10.).contains(&x) { self.feed.peek=None; }
                else if (end-16.-close_w-open_w..end-16.-close_w).contains(&x) { return Some(Action::Visit(row.assist.unwrap_or(row.target))) }
            }
            return None
        }
        if self.tab()==Tab::Chats && (self.tree_y()-32. ..self.tree_y()-3.).contains(&y) {
            let pressed=self.chat_bar().buttons.into_iter().find(|&(l,w,_)|(l..l+w).contains(&x)).map(|v|v.2);
            match pressed {
                Some(library::ChatButton::Save)=>return Some(Action::RenameChat(true)),
                Some(library::ChatButton::Cancel)=>return Some(Action::RenameChat(false)),
                Some(library::ChatButton::Filters)=>return Some(Action::ChatFilters),
                Some(b)=>self.toggle_chat_filter(b),
                None=>self.chat_input.focus(false),
            }
            return None
        }
        if self.tab()==Tab::Chats && self.editing.is_some() { return None }
        if (self.tree_y()-32. ..self.tree_y()-3.).contains(&y) && (list_end-10.-library::action_width()..list_end-10.).contains(&x) {
            match self.tab() {
                Tab::Inbox if self.feed.filter.take().is_some()=>{
                    self.feed.top=0;
                    return Some(Action::Page(Tab::Inbox))
                }
                Tab::Inbox=>return Some(Action::Next),
                Tab::Chats=>{
                    self.feed.scope=self.feed.scope.next();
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
                if self.tab()!=Tab::Log && matches!(row.kind,Change::Request(_,s) if s==chat::git_label()) {
                    if self.tab()==Tab::Chats && last_line && x>=list_end-48. { return self.chat_options(x,y) }
                    return Some(Action::Visit(row.assist.unwrap_or(row.target)))
                }
                if row.children>0 && !matches!(row.kind,Change::Request(..)) && last_line && x<list_end-53.-view::view_button().1 {
                    let k=row.target.session;
                    if !self.feed.expanded.remove(&k) { self.feed.expanded.insert(k); }
                    self.feed.shown.clear();
                    return None
                }
                if self.tab()==Tab::Chats && last_line && x>=list_end-48. { return self.chat_options(x,y) }
                // 已关闭的主会话没有预览，点卡片任意处都是重新打开续聊。
                if row.closed { return Some(Action::Reopen(row.target.session)) }
                if self.feed.peek.is_some() || last_line && x>=list_end-19.-view::view_button().1-if self.tab()==Tab::Chats { 34. } else { 0. } {
                    self.feed.peek=Some(row.clone());
                    return None
                }
                return Some(Action::Visit(row.assist.unwrap_or(row.target)))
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
        dialog.SetTitle(&windows::core::HSTRING::from(if root { crate::language::tr("添加扫描根目录","Add scan root") } else { crate::language::tr("打开项目或工作树目录","Open project or worktree") })).ok()?;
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
    access(|b| {
        b.selected=dir;
        b.shift.clear();
        let page=if b.tab()==Tab::Chats { Tab::Chats } else { Tab::Trees };
        b.select_page(page);
        b.feed.back=None;
        b.feed.last=None;
        b.overlay=false;
        b.notice.clear();
        if b.labels.contains_key(&b.selected) {
            if b.query.is_empty() { b.reveal(); } else { b.title(); }
        } else { let list=std::mem::take(&mut b.list); b.update(list); b.scan(); }
        b.pulse=b.hit_selected();
        if b.pulse.is_some() { b.motion.start(b.hwnd); }
    });
    if overlay { let _=screens::resize(); }
    refresh_panes();
    notify();
}

fn open_in(dir:PathBuf,side:Option<usize>) {
    if !projects::real(&dir).is_dir() && !dirs().iter().any(|d|key(d)==key(&dir)) { return error(crate::language::tr("目录不存在，请刷新列表","Folder missing. Refresh the list.")) }
    let opened=if side.is_none() { activate(&dir) } else { panes::open(&dir,side) };
    if opened.is_err() { return error(crate::language::tr("无法打开工作树，原对话已保留","Could not open worktree. Previous chat kept.")) }
    selected(dir);
}

fn follows_system()->bool { access(|b|b.shelf.reserved.get("theme").is_some_and(|v|v=="system")).unwrap_or(false) }

fn system_theme()->Theme {
    use windows::Win32::System::Registry::*;
    let mut light=0u32;
    let mut bytes=4;
    let result=unsafe { RegGetValueW(HKEY_CURRENT_USER,w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),w!("AppsUseLightTheme"),RRF_RT_REG_DWORD,None,Some((&raw mut light).cast()),Some(&mut bytes)) };
    if result.is_ok() && light!=0 { Theme::Paper } else { Theme::Warm }
}

pub(super) fn sync_theme() {
    if follows_system() {
        let theme=system_theme();
        if theme!=PAL.theme() { let _=appearance(theme,SIZE.get().body>METRICS.body,false); }
    }
}

fn appearance(theme:Theme,large:bool,save:bool)->Result<()> {
    let previous=PAL.theme();
    let metrics=Metrics::for_size(large);
    let fonts=Rc::new(Fonts::from_metrics(metrics)?);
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
        for app in &desk.apps {
            let mut app=app.borrow_mut();
            app.chat.meter.close();
            app.fonts=fonts.clone();
        }
    });
    changes::restyle(&fonts);
    center::restyle(&fonts);
    skills::restyle(&fonts);
    monitor::restyle(&fonts);
    open_with::restyle();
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
    let Some((frame,path))=access(|b|(b.frame,projects::real(&b.selected).to_owned())) else { return };
    match action {
        Action::Shutdown=>unsafe { let _=PostMessageW(Some(main_frame()),crate::bridge::QUIT,WPARAM(0),LPARAM(0)); },
        Action::ChatOptions(t,point)=>library::options(t,point),
        Action::RenameChat(save)=>library::finish(save),
        Action::ChatFilters=>{ let _=menu::chat_filters(); }
        Action::ChatFilter(b)=>{ access(|s|s.toggle_chat_filter(b)); redraw(); }
        Action::ChatScope(scope)=>{ access(|s|s.set_scope(scope)); redraw(); }
        Action::Reopen(key)=>{
            if let Err(e)=feed::reopen(key) { error(e); }
            redraw();
        }
        Action::AutoArchive(days)=>{
            access(|b|{ b.shelf.archive_days=days; b.save_later(); });
            auto_archive();
            note(if days==0 { crate::language::tr("自动归档已关闭，仅手动归档","Auto-archive off. Archive manually.") } else { crate::language::tr("自动归档已开启，对所有项目生效","Auto-archive on for all projects") },Tone::Good);
        }
        Action::Bell=>{ let _=menu::bell(); }
        Action::Reminder(mode)=>monitor::reminder(mode),
        Action::Sound=>monitor::sound(),
        Action::RefreshUsage=>refresh_usage(),
        Action::Monitor=>if monitor::toggle().is_err() { error(crate::language::tr("无法打开任务进度","Cannot open tasks")) },
        Action::Quota=>if monitor::show_panel(true).is_err() { error(crate::language::tr("无法打开额度","Cannot open quota")) },
        Action::Options(id,point)=>organize::menu(id,point),
        Action::Organize(cmd)=>organize::apply(cmd),
        Action::Displays=>if let Some(hwnd)=window() { pick_layout(hwnd); },
        Action::Refresh=>refresh(),
        Action::Next=>next_item(),
        Action::Visit(t)=>{
            if let Err(e)=feed::visit(t,None) { error(e); } else { fulltext::locate(t,t.session); }
        }
        Action::Back=>{
            if let Some(place)=access(|b|b.feed.back).flatten() && let Err(e)=feed::visit(place.target,Some(place)) { error(e); }
        }
        Action::Page(tab)=>{
            restore::changed();
            access(|b| {
                b.notice.clear();
                b.shift.clear();
                b.motion.change_page(b.hwnd);
                b.select_page(tab);
            });
        }
        Action::Filter(root,rank)=>{
            run_action(Action::Page(Tab::Inbox));
            access(|b|{
                let project=b.tree_index.get(&root).map(|&(i,_)|b.shelf.ids[i].clone()).unwrap_or(root);
                b.feed.top=0;
                b.feed.filter=Some((project,rank));
            });
        }
        Action::More=>if menu::settings().is_err() { error(crate::language::tr("无法打开设置","Cannot open settings")); },
        Action::Appearance(theme,large)=>if appearance(theme,large,true).is_err() { error(crate::language::tr("无法更新显示设置","Cannot update display settings")); },
        Action::SystemTheme=>{
            access(|b|{ b.shelf.reserved.insert("theme".into(),"system".into()); b.save_later(); });
            sync_theme();
        }
        Action::FontSize(large)=>{
            if appearance(PAL.theme(),large,false).is_ok() {
                access(|b|{ b.shelf.reserved.insert("font_size".into(),if large { "large" } else { "standard" }.into()); b.save_later(); });
            }
        }
        Action::ReadingFont(prose)=>{
            let previous=crate::style::PROSE.replace(prose);
            if appearance(PAL.theme(),SIZE.get().body>METRICS.body,false).is_ok() {
                access(|b|{ b.shelf.reserved.insert("reading_font".into(),if prose { "prose" } else { "mono" }.into()); b.save_later(); });
                refresh_panes();
            } else {
                crate::style::PROSE.set(previous);
                error(crate::language::tr("无法更新显示设置","Cannot update display settings"));
            }
        }
        Action::Language(en)=>{
            crate::language::set(en);
            crate::bridge::control(crate::wire::Action::Language(en));
            let _=appearance(PAL.theme(),SIZE.get().body>16.,false);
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

        Action::Editors=>{ let _=menu::editors(); }
        Action::DefaultEditor(editor)=>{
            if access(|b|{
                let old=std::mem::replace(&mut b.shelf.editor,editor);
                if b.shelf.save().is_ok() { return true }
                b.shelf.editor=old;
                false
            })!=Some(true) { error(crate::language::tr("无法保存默认编辑器","Could not save default editor")); }
        }
        Action::OpenWith=>if open_with::show().is_err() { error(crate::language::tr("无法打开应用设置","Could not open app settings")); },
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
        Action::Toggle=>fold(),
        Action::Diagnostics=>{
            use crate::language::tr;
            let recent=access(|b|b.feed.log.iter().find(|r|r.kind.priority()==1).map(|r|r.kind)).flatten();
            let available=[crate::claude_exe::find().is_some(),crate::codex::executable().is_some(),crate::gemini::acp::executable().is_some()];
            let text=diagnostic_summary(unsafe { GetDpiForWindow(frame) } as f32/96.,crate::bridge::online(),available,recent);
            error(if copy(frame,&text).is_ok() { tr("已复制脱敏诊断摘要","Redacted diagnostics copied") } else { tr("复制失败，请重试","Copy failed. Try again.") });
        }
        Action::DefaultRedirect(value)=>set_redirect(value),
        Action::Copy=>error(if copy(frame,&path.display().to_string()).is_ok() { crate::language::tr("已复制当前工作树路径","Worktree path copied") } else { crate::language::tr("无法复制，请重试","Copy failed. Try again.") }),
        Action::OpenEditor=>{
            if !path.is_dir() { return error(crate::language::tr("目录不存在，请刷新列表","Folder missing. Refresh the list.")) }
            let message=links::open_file(&path,None);
            if !message.is_empty() { error(message); }
        }
        Action::Editor(editor)=>{
            if !path.is_dir() { return error(crate::language::tr("目录不存在，请刷新列表","Folder missing. Refresh the list.")) }
            if !editor.launch(&path,None) { error(crate::language::tr("未找到编辑器或无法启动","Editor missing or failed to start")); }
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
            if let Some(Some(path))=access(|b|if b.query.is_empty() { None } else { b.found.1.get(b.highlight).map(|&(i,j)|b.list[i].trees[j].dir.clone()) }) {
                unsafe { let _=SetWindowTextW(edit,w!("")); }
                run_action(Action::Open(path));
            }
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

extern "system" fn side_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,side_event) }

fn side_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM) -> LRESULT {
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
                if access(|b|b.draw().is_err())==Some(true) { revive::request(); }
                let _=EndPaint(hwnd,&ps);
            }
            WM_SIZE=>{
                access(|b|b.motion.hover(hwnd,None));
                redraw();
            }
            WM_TIMER if wp.0==INSPECT_TREES=>{
                access(|b|{
                    let active=GetForegroundWindow();
                    if (active==b.frame || active==GetAncestor(b.hwnd,GA_ROOT) || [0,1].iter().any(|&i|screens::host(i)==active))
                        && !active.is_invalid() && !screens::minimized() && !IsIconic(active).as_bool() && IsWindowVisible(active).as_bool()
                        && GetCapture().is_invalid() && b.gesture.is_none() && b.tree_drag.is_none() && b.loading.is_none() {
                        b.scan();
                    }
                });
            }
            watch::CHANGED=>{ SetTimer(Some(hwnd),watch::RESCAN,300,None); }
            WM_TIMER if matches!(wp.0,watch::RESCAN|watch::FOCUS)=>{
                let _=KillTimer(Some(hwnd),wp.0);
                access(Sidebar::scan);
            }
            SCANNED=>if GetCapture()!=hwnd { access(Sidebar::receive); }
            WM_TIMER if wp.0==fulltext::SCAN=>{ access(Sidebar::scan_text); }
            WM_COMMAND if wp.0>>16==0x300 && access(|b|b.chat_input.hwnd.0 as isize)==Some(lp.0)=>{
                access(|b|if b.editing.is_none() {
                    b.feed.chat_query=b.chat_input.text();
                    b.feed.search=b.feed.chat_query.trim().to_lowercase();
                    b.queue_search();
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
                    if b.tab()!=Tab::Trees && !query.is_empty() {
                        b.feed.project_tops[b.tab() as usize]=b.top;
                        b.feed.select(Tab::Trees);
                    }
                    b.query=query;
                    b.shift.clear();
                    b.top=0;
                    b.tree_top=0;
                    if b.query.is_empty() { b.reveal(); } else { b.refilter(); }
                });
                redraw();
            }
            WM_COMMAND if matches!(wp.0>>16,0x100|0x200)=>redraw(),
            desktop::UPDATE=>desktop::update(false),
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
            WM_TIMER if wp.0==94=>{
                let mut pt=POINT::default();
                if GetCapture()!=hwnd { let _=KillTimer(Some(hwnd),94); }
                else if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd,&mut pt).as_bool() {
                    if access(|b|{
                        let (x,y)=(pt.x as f32/b.scale,pt.y as f32/b.scale);
                        let tree=b.tree_drag.as_ref().is_some_and(|t|t.3);
                        if !tree && !b.gesture.as_ref().is_some_and(|g|g.dragging) { return false }
                        let (top,bottom)=if tree { (b.tree_y(),b.layout().list_end) } else { (TOP,b.project_end()) };
                        if x<0. || x>b.size.0 as f32/b.scale || !(top..bottom).contains(&y) { return false }
                        let step=if y<top+20. { -1 } else if y>bottom-20. { 1 } else { return false };
                        b.scroll(x,y,step);
                        true
                    })==Some(true) { redraw(); }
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
