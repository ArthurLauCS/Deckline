//! 设置窗口：左边一列分页，右边是内容，工作台能改的都在这里。
//! 是主窗口上面的独立窗口，开着时会话照常能用，记住上次的位置和大小。
use super::*;
use crate::{kit::{Help,Piece},language::tr,profile::Flow,roles::{Duty,Reading,Roles}};
use std::{collections::HashSet,sync::Arc};
mod inventory;
mod history;
mod hooks;
mod share;
mod context;
mod settings;
mod start;
mod prompts;
mod view;
use history::Log;
use inventory::{Inventory,Load,Reports};
use view::Row;
pub(super) use history::{start as watch_skills,turn_ended};

const READY:u32=WM_APP+61;

/// 换下来的内容放在团队目录里的哪个文件夹。
fn shelf()->&'static str { crate::profile::folder().map_or(tr("旧版","Older versions"),|d|crate::kit::shelf(&d)) }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(in crate::window) enum Tab { Start, Look, Layout, General, Roles, Prompts, Skills, Hooks, Context, About }

impl Tab {
    const ALL:[Self;10]=[Self::Start,Self::Look,Self::Layout,Self::General,Self::Roles,Self::Prompts,Self::Skills,Self::Hooks,Self::Context,Self::About];
    fn label(self)->&'static str {
        match self {
            Self::Start=>tr("开始使用","Get started"),Self::Prompts=>tr("提示词","Prompts"),Self::Hooks=>tr("钩子","Hooks"),
            Self::Look=>tr("外观","Appearance"),Self::Layout=>tr("窗口","Window"),Self::General=>tr("通用","General"),Self::Roles=>tr("团队","Team"),
            Self::Skills=>tr("技能","Skills"),Self::Context=>tr("上下文","Context"),Self::About=>tr("关于","About"),
        }
    }
    /// 内容从硬盘读来、可以重新读的几页。
    fn reads(self)->bool { self.asks() || matches!(self,Self::Start|Self::Hooks) }
    /// 还要去问三家客户端的几页。
    fn asks(self)->bool { matches!(self,Self::Roles|Self::Skills|Self::Context) }
    /// 用哪一个滚动位置。
    fn slot(self)->usize { match self { Self::Skills=>0,Self::Roles=>2,Self::Context=>3,_=>4 } }
    fn glyph(self)->&'static str {
        match self {
            Self::Start=>"\u{e80f}",Self::Prompts=>"\u{e8a5}",Self::Hooks=>"\u{e945}",
            Self::Look=>"\u{e790}",Self::Layout=>"\u{e78b}",Self::General=>"\u{e713}",Self::Roles=>"\u{e716}",
            Self::Skills=>"\u{e8f1}",Self::Context=>"\u{e9d9}",Self::About=>"\u{e946}",
        }
    }
    /// 左边一列里，这一页前面空一格，把同类的隔开。
    fn leads(self)->bool { matches!(self,Self::Look|Self::Roles|Self::About) }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Filter { All, Agent(usize), Team, Off, Twins }

/// 点得到的东西。
#[derive(Clone,Debug,PartialEq)]
enum Act {
    Refresh, Tab(Tab), Filter(Filter), Fold(usize), Pick(usize), Back,
    Folder(PathBuf), File(PathBuf), Isolate(String,bool), Lead(usize), Quiet, Diff(usize),
    Duty(usize,Duty), ReadOnly(usize), Unread(usize,usize), Flow(Option<Flow>), Skills(usize), Shared(PathBuf),
    Set(sidebar::settings::Setting),
    Login(usize), Guide(usize), Join(usize,bool), TeamChat, Ask(Help),
    Starter, ShareAll, Share, Unshare(PathBuf), Adopt(PathBuf),
    Open(Piece), Edit(Piece), Restore(Piece), Keep(Piece), Whole,
}

impl Act {
    /// 点一下只问一声，再点一下才做。
    fn twice(&self)->bool {
        use sidebar::settings::Setting;
        matches!(self,Self::Set(Setting::Forget(_)|Setting::Quit)|Self::ShareAll|Self::Adopt(_)|Self::Restore(_))
    }
}

enum Answer { Codex(crate::json::Json), Claude(crate::json::Json), Gemini(Vec<(String,String)>), Failed(usize) }
enum News { Disk(Box<Inventory>), Answer(Answer), Log(PathBuf,Log), Patch(PathBuf,usize,Option<Arc<str>>), Hooks(Vec<hooks::Hook>), Same(PathBuf,Vec<(PathBuf,Option<bool>)>), Shared(String) }

struct Page {
    hwnd:HWND,
    gfx:Rc<Gfx>,
    fonts:Rc<Fonts>,
    surface:Surface,
    size:(u32,u32),
    scale:f32,
    motion:motion::Motion,
    tab:Tab,
    dir:PathBuf,
    home:PathBuf,
    serial:u64,
    tx:mpsc::Sender<(u64,News)>,
    rx:Receiver<(u64,News)>,
    /// 只看硬盘得到的清单，三家的回答每到一份就在它上面重算一遍。
    disk:Inventory,
    all:Inventory,
    reports:Reports,
    failed:[bool;3],
    waiting:[bool;3],
    loaded:bool,
    query:edit::Edit,
    filter:Filter,
    folded:HashSet<usize>,
    rows:Vec<Row>,
    picked:Option<usize>,
    /// 窄窗口里正看着右边那半页。
    detail:bool,
    logs:std::collections::HashMap<PathBuf,Log>,
    /// 和选中的那个同名的几份，内容是不是一样，比不了的是空的。
    same:std::collections::HashMap<PathBuf,Option<bool>>,
    /// 用户自己放的、还不是三家都能用的技能。
    apart:Vec<(PathBuf,[Load;3])>,
    hooks:Vec<hooks::Hook>,
    scanned:bool,
    /// 问过三家没有。
    asked:bool,
    /// 「提示词」里展开着的那一份，和给队长的全文开没开。
    opened:Option<Piece>,
    whole:bool,
    pieces:Vec<(Piece,crate::kit::State)>,
    guide:String,
    lead:&'static str,
    /// 正在用的那条会话停在 CLI 那一面。
    cli:bool,
    /// 读好的东西是什么时候读的，和三家现在能不能用、剩多少额度、有没有查到登录、上下文占用。
    read:Option<std::time::Instant>,
    crew:[Option<crate::members::Trouble>;3],
    lineup:String,
    left:[String;3],
    out:[bool;3],
    /// 正在后台共用或替换技能，做完以前不接着做下一件。
    busy:bool,
    used:[context::Usage;3],
    quiet:bool,
    /// 展开着的那条更新记录，和它改了什么。
    shown:Option<usize>,
    patch:Option<Arc<str>>,
    /// 技能列表、技能详情、团队、上下文和其余设置各自滚到哪里，和各自的总高。
    top:[f32;5],
    tall:[f32;5],
    drag:Option<(usize,f32,f32)>,
    hits:Vec<([f32;4],Act)>,
    bars:Vec<(usize,[f32;4],f32)>,
    press:Option<Act>,
    /// 移除目录和彻底退出要点两下，这里是点过一下的那个。
    armed:Option<Act>,
    /// 电脑上装了哪些编辑器，切到「通用」时找一次。
    editors:Vec<links::Editor>,
    roles:Roles,
    notes:[edit::Edit;3],
    hint:String,
    team:Vec<String>,
    flow:Option<Flow>,
    chats:Vec<(crate::style::Agent,String,Option<(u64,u64,u64)>)>,
}

thread_local! {
    static PAGE:RefCell<Option<Page>>=const { RefCell::new(None) };
    /// 问过的结果留着，再打开时先显示，后台再问一遍。
    static CACHE:RefCell<Option<(PathBuf,Inventory,Reports)>>=const { RefCell::new(None) };
    static LAST:Cell<Tab>=const { Cell::new(Tab::Start) };
}

fn access<T>(f:impl FnOnce(&mut Page)->T)->Option<T> { PAGE.with(|s|Some(f(s.try_borrow_mut().ok()?.as_mut()?))) }
/// 额度和登录有了新结果。
pub(super) fn refreshed() { access(|p|p.reread()); repaint(); }
fn repaint() { if let Some(h)=window() { unsafe { let _=InvalidateRect(Some(h),None,false); } } }

pub(super) fn window()->Option<HWND> { access(|p|p.hwnd) }
pub(super) fn is_open()->bool { PAGE.with(|s|s.try_borrow().is_ok_and(|p|p.is_some())) }

/// 选文件夹、复制这类要找个窗口当主人的，设置开着就用它。
pub(super) fn owner()->HWND { window().unwrap_or_else(screens::frame) }

pub(super) fn toggle() { if is_open() { close(); } else if open(LAST.get()).is_err() { sidebar::error(tr("暂时打不开设置","Could not open settings")); } }

/// 直接看某一家能用的技能。
pub(in crate::window) fn open_skills(agent:usize)->Result<()> { open(Tab::Skills)?; act(Act::Skills(agent)); Ok(()) }

/// 三家各能用多少个装在电脑上的技能，不算客户端自带的。第一次问时在后台数，数完重画 `hwnd`；装了新的要等下次换项目或重开才更新。
pub(in crate::window) fn counts(hwnd:HWND,dir:&Path)->Option<[usize;3]> {
    static COUNTS:std::sync::Mutex<Option<(PathBuf,Option<[usize;3]>)>>=std::sync::Mutex::new(None);
    let count=|all:&Inventory|std::array::from_fn(|i|all.skills.iter().filter(|s|s.path.is_some() && (s.loads[i].usable() || s.loads[i]==Load::Asking)).count());
    // 打开过设置页的，用三家自己报的结果，两边数字一致。
    if let Some(n)=CACHE.with_borrow(|c|c.as_ref().filter(|c|c.0==dir).map(|(_,disk,reports)|{ let mut all=disk.clone(); all.apply(&std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default(),reports); count(&all) })) { return Some(n) }
    let mut saved=COUNTS.lock().ok()?;
    if let Some((d,n))=&*saved && d==dir { return *n }
    *saved=Some((dir.to_owned(),None));
    let (dir,target)=(dir.to_owned(),hwnd.0 as isize);
    std::thread::spawn(move ||{
        let home=std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        let n=count(&Inventory::scan(&dir,&home,crate::profile::folder().as_deref()));
        if let Ok(mut s)=COUNTS.lock() && s.as_ref().is_some_and(|s|s.0==dir) { *s=Some((dir,Some(n))); }
        unsafe { let _=InvalidateRect(Some(HWND(target as _)),None,false); }
    });
    None
}

pub(in crate::window) fn open(tab:Tab)->Result<()> {
    LAST.set(tab);
    if let Some(hwnd)=window() {
        act(Act::Tab(tab));
        unsafe { if IsIconic(hwnd).as_bool() { let _=ShowWindow(hwnd,SW_RESTORE); } let _=SetForegroundWindow(hwnd); }
        return Ok(())
    }
    let Some((gfx,fonts,dir))=current().and_then(|d|{ let a=d.apps[0].try_borrow().ok()?; Some((a.gfx.clone(),a.fonts.clone(),a.directory.clone())) }) else { return Err(E_ACCESSDENIED.into()) };
    let frame=screens::frame();
    unsafe {
        let wc=WNDCLASSW { style:CS_DBLCLKS,lpfnWndProc:Some(page_proc),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_ARROW)?,lpszClassName:w!("DecklineSkillCenter"),..Default::default() };
        RegisterClassW(&wc);
        let [x,y,width,height]=bounds(frame);
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,&windows::core::HSTRING::from(tr("设置","Settings")),WS_POPUP|WS_CAPTION|WS_THICKFRAME|WS_SYSMENU|WS_CLIPCHILDREN,x,y,width,height,Some(frame),None,Some(wc.hInstance),None)?;
        screens::colors(hwnd);
        let init=||->Result<_>{ Ok((gfx.pane_surface(hwnd)?,edit::Edit::new(hwnd,false)?,[edit::Edit::new(hwnd,true)?,edit::Edit::new(hwnd,true)?,edit::Edit::new(hwnd,true)?])) };
        let (surface,query,notes)=match init() { Ok(v)=>v,Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) } };
        let (tx,rx)=mpsc::channel();
        let roles=crate::roles::load();
        for (n,r) in notes.iter().zip(&roles) { n.replace(&r.note.replace('\n',"\r\n")); }
        let mut page=Page { hwnd,gfx,fonts,surface,size:(1,1),scale:GetDpiForWindow(hwnd).max(1) as f32/96.,motion:Default::default(),tab,dir,home:std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default(),
            serial:0,tx,rx,disk:Default::default(),all:Default::default(),reports:Default::default(),failed:[false;3],waiting:[false;3],loaded:false,query,filter:Filter::All,folded:HashSet::new(),rows:vec![],picked:None,detail:false,
            logs:Default::default(),same:Default::default(),apart:vec![],hooks:vec![],scanned:false,asked:false,opened:None,whole:false,pieces:vec![],guide:String::new(),lead:"Claude",cli:false,read:None,crew:[None;3],lineup:String::new(),left:Default::default(),out:[false;3],busy:false,used:Default::default(),quiet:false,shown:None,patch:None,top:[0.;5],tall:[0.;5],drag:None,hits:vec![],bars:vec![],press:None,armed:None,editors:vec![],roles,notes,hint:String::new(),team:team_skills(),flow:None,chats:vec![] };
        CACHE.with_borrow_mut(|c|if let Some((dir,disk,reports))=c.take() && dir==page.dir { (page.disk,page.reports,page.loaded)=(disk,reports,true); });
        page.name_inputs();
        page.merge();
        page.show(tab);
        PAGE.set(Some(page));
        let _=ShowWindow(hwnd,if cfg!(test) { SW_SHOWNOACTIVATE } else { SW_SHOW });
        let _=SetFocus(Some(hwnd));
    }
    chrome::refresh();
    chrome::redraw();
    sidebar::redraw();
    access(|p|p.motion.start(p.hwnd));
    Ok(())
}

/// 上次关掉时的位置和大小；没开过，或那块屏幕已经不在，就放在主窗口正中。
fn bounds(frame:HWND)->[i32;4] {
    unsafe {
        let scale=GetDpiForWindow(frame).max(1) as f32/96.;
        let (mut main,mut old)=(RECT::default(),RECT::default());
        let _=GetWindowRect(frame,&mut main);
        let saved=sidebar::settings_place();
        if let Some([x,y,w,h])=saved { old=RECT { left:x,top:y,right:x+w,bottom:y+h }; }
        let seen=saved.is_some() && !MonitorFromRect(&old,MONITOR_DEFAULTTONULL).is_invalid();
        let area=screens::work_area(if seen { MonitorFromRect(&old,MONITOR_DEFAULTTONEAREST) } else { MonitorFromWindow(frame,MONITOR_DEFAULTTONEAREST) }).unwrap_or(main);
        let (width,height)=if seen { (old.right-old.left,old.bottom-old.top) } else { ((1080.*scale) as i32,(740.*scale) as i32) };
        let (width,height)=(width.min(area.right-area.left),height.min(area.bottom-area.top));
        let (x,y)=if seen { (old.left,old.top) } else { ((main.left+main.right-width)/2,(main.top+main.bottom-height)/2) };
        [x.min(area.right-width).max(area.left),y.min(area.bottom-height).max(area.top),width,height]
    }
}

/// 记下现在的位置，下次开在原处。
fn keep_place(hwnd:HWND) {
    let mut r=RECT::default();
    if unsafe { !IsIconic(hwnd).as_bool() && !IsZoomed(hwnd).as_bool() && GetWindowRect(hwnd,&mut r).is_ok() } { sidebar::save_settings_place([r.left,r.top,r.right-r.left,r.bottom-r.top]); }
}

pub(super) fn close() {
    let Some(mut p)=PAGE.with(|s|s.try_borrow_mut().ok()?.take()) else { return };
    p.keep_roles();
    if p.loaded { CACHE.set(Some((p.dir.clone(),std::mem::take(&mut p.disk),std::mem::take(&mut p.reports)))); }
    keep_place(p.hwnd);
    // 先让主窗口回到前面，再收掉这个窗口，免得别的程序被推上来。
    let front=unsafe { GetForegroundWindow()==p.hwnd };
    if front { unsafe { let _=SetForegroundWindow(screens::frame()); } }
    unsafe { let _=DestroyWindow(p.hwnd); }
    drop(p);
    chrome::refresh();
    chrome::redraw();
    sidebar::redraw();
    if let Some(pair)=panes::visible() { for pane in pair { unsafe { let _=InvalidateRect(Some(pane.hwnd),None,false); } } }
    if front { panes::locate(panes::side()); }
}

pub(super) fn shutdown() { if let Some(mut p)=PAGE.take() { p.keep_roles(); unsafe { let _=DestroyWindow(p.hwnd); } } }
pub(super) fn restyle(fonts:&Rc<Fonts>) {
    if let Some(hwnd)=access(|p|{ p.fonts=fonts.clone(); p.name_inputs(); p.hwnd }) {
        screens::colors(hwnd);
        unsafe { let _=SetWindowTextW(hwnd,&windows::core::HSTRING::from(tr("设置","Settings"))); }
    }
    repaint();
}

pub(super) fn revive(gfx:&Rc<Gfx>,fonts:&Rc<Fonts>)->Result<()> {
    access(|p|{ gfx.adopt(&mut p.gfx,&mut p.surface,p.hwnd)?; p.fonts=fonts.clone(); p.size=(1,1); Ok(()) }).unwrap_or(Ok(()))
}

impl Page {
    /// 输入框里的淡色提示，换了语言要重写一遍。
    fn name_inputs(&self) {
        for n in &self.notes { n.hint("补充要求","Extra instructions"); }
        self.query.hint("搜技能名或介绍","Search name or description");
    }

    /// 换到某个标签。几个设置标签共用一个滚动位置，换过去从头看。
    fn show(&mut self,tab:Tab) {
        if self.tab==Tab::Roles { self.keep_roles(); }
        (self.tab,self.armed,self.top[4])=(tab,None,0.);
        LAST.set(tab);
        if tab==Tab::General && self.editors.is_empty() {
            self.editors=links::installed();
            if self.editors.is_empty() { self.editors.push(links::Editor::Notepad); }
        }
        self.reread();
        // 只看外观这些不用读，也不用去问三家，第一次用到时才做。
        if tab.reads() && self.serial==0 { self.load(); }
        if tab.asks() && !self.asked { self.ask(); }
    }

    fn send(&self,news:impl FnOnce()->News+Send+'static) {
        let (tx,id,target)=(self.tx.clone(),self.serial,self.hwnd.0 as usize);
        std::thread::spawn(move ||if tx.send((id,news())).is_ok() { unsafe { let _=PostMessageW(Some(HWND(target as _)),READY,WPARAM(0),LPARAM(0)); } });
    }

    /// 重新读硬盘上的技能和钩子。
    fn load(&mut self) {
        self.serial+=1;
        self.logs.clear();
        self.same.clear();
        self.read_log();
        let (dir,home,team)=(self.dir.clone(),self.home.clone(),crate::profile::folder());
        self.send(move ||News::Disk(Box::new(Inventory::scan(&dir,&home,team.as_deref()))));
        let (dir,home)=(self.dir.clone(),self.home.clone());
        self.send(move ||News::Hooks(hooks::scan(&home,&dir)));
        // 前一次问的回答作废了，问过的要再问。
        if self.asked { self.ask(); }
    }

    /// 分头去问三家各加载了哪些技能。
    fn ask(&mut self) {
        self.asked=true;
        (self.failed,self.waiting)=([false;3],[true;3]);
        if cfg!(test) { self.waiting=[false;3]; return }
        use commands::native;
        let dir=self.dir.clone();
        self.send(move ||News::Answer(native::codex_skills(&dir).map_or(Answer::Failed(0),Answer::Codex)));
        let dir=self.dir.clone();
        self.send(move ||News::Answer(native::claude_context(&dir).map_or(Answer::Failed(1),Answer::Claude)));
        let dir=self.dir.clone();
        self.send(move ||News::Answer(native::gemini_skills(&dir).map_or(Answer::Failed(2),Answer::Gemini)));
    }

    fn receive(&mut self) {
        while let Ok((id,news))=self.rx.try_recv() {
            // 共用做完了总要重读一遍，哪怕中间刷新过。
            if id!=self.serial && !matches!(news,News::Shared(_)) { continue }
            match news {
                News::Disk(all)=>{ self.disk=*all; self.loaded=true; self.merge(); }
                News::Answer(answer)=>{
                    let i=match answer {
                        Answer::Codex(j)=>{ self.reports.codex=Some(j); 0 }
                        Answer::Claude(j)=>{ self.reports.claude=Some(j); 1 }
                        Answer::Gemini(v)=>{ self.reports.gemini=Some(v); 2 }
                        Answer::Failed(i)=>{ self.failed[i]=true; i }
                    };
                    self.waiting[i]=false;
                    self.merge();
                }
                News::Log(folder,log)=>{ self.logs.insert(folder,log); }
                News::Hooks(all)=>{ self.hooks=all; self.scanned=true; }
                // 比完以前可能已经换了一个看，对不上的不要。
                News::Same(of,all)=>if self.chosen()==Some(of) { self.same.extend(all); },
                News::Shared(hint)=>{ self.busy=false; self.changed(); self.hint=hint; }
                News::Patch(of,n,p)=>if self.shown==Some(n) && self.chosen()==Some(of) {
                    if p.is_none() { self.hint=tr("这次更新没有能显示的文字改动","Nothing to show for this update").into(); }
                    self.patch=p;
                }
            }
        }
    }

    /// 重算谁能用什么，选中的那一个保持不动。
    fn merge(&mut self) {
        self.apart=share::apart(&self.disk,&self.home);
        let key=|s:&inventory::Skill|(s.name.clone(),s.path.clone(),s.place);
        let old=self.picked.and_then(|i|self.all.skills.get(i)).map(key);
        self.all=self.disk.clone();
        self.all.apply(&self.home,&self.reports);
        for i in 0..3 { if self.failed[i] && !self.waiting[i] { self.all.give_up(i); } }
        self.picked=old.and_then(|k|self.all.skills.iter().position(|s|key(s)==k));
        self.rebuild();
        if self.tab==Tab::Context { self.reread(); }
    }

    /// 选中的那个技能的文件夹。
    fn chosen(&self)->Option<PathBuf> { self.picked.and_then(|i|self.all.skills.get(i)).and_then(|s|s.folder()).map(Path::to_owned) }

    fn rebuild(&mut self) {
        self.rows=view::rows(&self.all,self.filter,&self.query.text(),&self.folded,&self.team);
        if self.picked.is_none() && self.loaded { self.pick(self.rows.iter().find_map(|r|if let Row::Item(i)=r { Some(*i) } else { None })); }
    }

    fn pick(&mut self,i:Option<usize>) {
        if i==self.picked { return }
        self.picked=i;
        (self.top[1],self.quiet,self.shown,self.patch)=(0.,false,None,None);
        self.same.clear();
        self.read_log();
    }

    /// 读选中那个技能的更新记录，读过的不再读。
    fn read_log(&self) {
        let Some(folder)=self.chosen() else { return };
        let name=&self.all.skills[self.picked.unwrap()].name;
        let others=self.all.skills.iter().filter(|t|t.name.eq_ignore_ascii_case(name)).filter_map(|t|t.folder()).filter(|f|*f!=folder && !self.same.contains_key(*f)).map(Path::to_owned).collect::<Vec<_>>();
        if !others.is_empty() { let folder=folder.clone(); self.send(move ||{ let all=others.into_iter().map(|o|{ let same=share::same(&folder,&o); (o,same) }).collect(); News::Same(folder,all) }); }
        if !self.logs.contains_key(&folder) { self.send(move ||{ let log=history::log(&folder); News::Log(folder,log) }); }
    }

    /// 技能的放法变了：旧的回答对不上了，全部重新读。
    fn changed(&mut self) {
        self.reports=Default::default();
        self.load();
    }

    /// 上下键换技能，选中的那一行保持在眼前。
    fn step(&mut self,n:isize) {
        let items=self.rows.iter().enumerate().filter_map(|(r,row)|if let Row::Item(i)=row { Some((r,*i)) } else { None }).collect::<Vec<_>>();
        if items.is_empty() { return }
        let at=items.iter().position(|x|Some(x.1)==self.picked).map_or(0,|i|i.saturating_add_signed(n).min(items.len()-1));
        self.pick(Some(items[at].1));
        let (y,h)=view::row_span(&self.rows,items[at].0,&self.fonts);
        let page=self.bars.iter().find(|b|b.0==0).map_or(400.,|b|b.1[3]);
        self.top[0]=self.top[0].min((y-40.).max(0.)).max(y+h-page);
    }

    fn keep_roles(&mut self) {
        for (r,n) in self.roles.iter_mut().zip(&self.notes) { r.note=n.text().replace("\r\n","\n").trim().to_owned(); }
        if crate::roles::load()!=self.roles && let Err(e)=crate::roles::save(&self.roles) { self.hint=format!("{} · {e}",tr("分工没存上","Could not save roles")); }
    }

    /// 「团队」那一页改的是哪条会话：正在用的那一栏，队友栏算它的主对话。每次画之前现取。
    fn look_flow(&mut self) {
        let Some((flow,agent,cli))=target().and_then(|h|with_app(h,|a|(a.chat.flow,a.chat.agent(),a.cli_visible()))) else { return };
        let lead=crate::roles::AGENTS.into_iter().find(|a|*a==agent).unwrap_or("Claude");
        if (self.flow,self.lead,self.cli)!=(flow,lead,cli) { (self.flow,self.lead,self.cli)=(flow,lead,cli); self.reread(); }
    }

    /// 打开着的会话各用了多少上下文。每次画之前现取，不另外记。
    fn look(&mut self) {
        let Some(desk)=current() else { return };
        self.chats.clear();
        for a in desk.apps.iter().filter_map(|a|a.try_borrow().ok()) {
            for c in (0..=a.sessions.others.len()).map(|i|a.slot(i)).filter(|c|!c.marks.archived && a.filled(c)) {
                self.chats.push((crate::style::Agent::ALL.into_iter().find(|g|g.name()==c.agent()).unwrap_or(crate::style::Agent::Codex),a.slot_title(c).lines().next().unwrap_or("").to_owned(),c.meter.context()));
            }
        }
    }
}

/// 「这条会话的模式」说的是哪一栏。
fn target()->Option<HWND> { panes::visible().map(|pair|columns::home(pair[panes::side()].hwnd)) }

/// 点了哪一项。要动别的窗口的，先放开这一页再做。
fn act(action:Act) {
    let outside=access(|p|{
        p.hint.clear();
        if action.twice() && p.armed.as_ref()!=Some(&action) { p.armed=Some(action.clone()); return None }
        p.armed=None;
        match &action {
            Act::Tab(t)=>{ p.show(*t); p.motion.change_page(p.hwnd); }
            Act::Refresh=>{ p.load(); if p.tab==Tab::Start { crate::members::recheck(); return Some(()) } }
            Act::Filter(f)=>{ p.filter=if p.filter==*f && p.tab==Tab::Skills { Filter::All } else { *f }; if p.tab!=Tab::Skills { p.show(Tab::Skills); p.motion.change_page(p.hwnd); } p.top[0]=0.; p.picked=None; p.rebuild(); }
            Act::Skills(i)=>{ p.show(Tab::Skills); p.filter=Filter::Agent(*i); p.top[0]=0.; p.picked=None; p.rebuild(); }
            Act::Fold(i)=>{ if !p.folded.remove(i) { p.folded.insert(*i); } p.rebuild(); }
            Act::Pick(i)=>{ p.pick(Some(*i)); p.detail=true; }
            Act::Back=>p.detail=false,
            Act::Quiet=>p.quiet=!p.quiet,
            Act::Lead(agent)=>{
                let Some(s)=p.picked.and_then(|i|p.all.skills.get(i)) else { return None };
                let Some(path)=s.path.clone() else { return None };
                let list=&mut p.roles[*agent].skills;
                if let Some(i)=list.iter().position(|r|r.path==path) { list.remove(i); } else { list.push(Reading { name:s.name.clone(),path }); }
                p.keep_roles();
            }
            Act::Diff(i)=>{
                let Some(folder)=p.chosen() else { return None };
                let Some(rev)=p.logs.get(&folder).and_then(|l|l.items.get(*i)).cloned() else { return None };
                p.patch=None;
                if p.shown==Some(*i) { p.shown=None; return None }
                p.shown=Some(*i);
                let n=*i;
                p.send(move ||{ let text=history::patch(&folder,&rev).map(Arc::from); News::Patch(folder,n,text) });
            }
            Act::Duty(i,d)=>{ p.roles[*i].duty=*d; p.keep_roles(); }
            Act::Join(i,on)=>{ p.roles[*i].paused=!on; p.keep_roles(); if *on { crate::members::retry(*i); } }
            Act::Open(piece)=>p.opened=if p.opened==Some(*piece) { None } else { Some(*piece) },
            Act::Whole=>p.whole=!p.whole,
            Act::Starter=>{ if let Err(e)=crate::kit::add_skills() { p.hint=format!("{} · {e}",tr("没放进去","Could not add")); } p.load(); }
            Act::Restore(piece)=>if let Err(e)=piece.restore() { p.hint=format!("{} · {e}",tr("没换成","Could not restore")); } else { p.hint=tr("已换好，原来那份在「{}」文件夹","Done. Your version is in the \"{}\" folder").replace("{}",shelf()); },
            Act::Keep(piece)=>if let Err(e)=piece.keep() { p.hint=format!("{} · {e}",tr("没存上","Could not save")); },
            Act::Share|Act::Unshare(_)|Act::Adopt(_)|Act::ShareAll if p.busy=>p.hint=tr("正在处理…","Working…").into(),
            Act::Share|Act::Unshare(_)|Act::Adopt(_)=>{
                let Some(s)=p.picked.and_then(|i|p.all.skills.get(i)) else { return None };
                let Some(folder)=s.folder().map(Path::to_owned) else { return None };
                let (home,loads)=(p.home.clone(),s.loads);
                // 建链接要等系统命令，挪文件夹也可能慢，放到后台做，窗口不卡。
                let work:Box<dyn FnOnce()->std::result::Result<String,String>+Send>=match &action {
                    Act::Share=>Box::new(move ||share::share(&home,&folder,&loads).map(|_|tr("三家读的都是这一份了","All three now read this copy").into())),
                    Act::Unshare(at)=>{ let at=at.clone(); Box::new(move ||share::unshare(&home,&folder,&at).map(|_|tr("已取消，正本还在","Unshared. The original stays").into())) }
                    Act::Adopt(other)=>{
                        let Some(old)=crate::profile::folder().map(|d|d.join(shelf())) else { return None };
                        let other=other.clone();
                        Box::new(move ||share::adopt(&home,&folder,&other,&old).map(|_|tr("换好了，原来那份在「{}」文件夹","Done. The other copy is in the \"{}\" folder").replace("{}",shelf())))
                    }
                    _=>return None,
                };
                (p.busy,p.hint)=(true,tr("正在处理…","Working…").into());
                p.send(move ||News::Shared(work().unwrap_or_else(|e|e)));
            }
            Act::ShareAll=>{
                let (home,list)=(p.home.clone(),std::mem::take(&mut p.apart));
                (p.busy,p.hint)=(true,tr("正在共用…","Sharing…").into());
                p.send(move ||{
                    let bad=list.iter().filter_map(|(f,l)|share::share(&home,f,l).err().map(|e|format!("{}：{e}",projects::name(f)))).collect::<Vec<_>>();
                    News::Shared(match bad.first() { None=>crate::language::many(list.len(),"{} 个技能已共用","{} skill shared","{} skills shared").replace("{}",&list.len().to_string()),Some(e)=>format!("{} · {e}",tr("{} 个没成功","{} failed").replace("{}",&bad.len().to_string())) })
                });
            }
            Act::ReadOnly(i)=>{ p.roles[*i].read_only=!p.roles[*i].read_only; p.keep_roles(); }
            Act::Unread(i,n)=>{ if *n<p.roles[*i].skills.len() { p.roles[*i].skills.remove(*n); } p.keep_roles(); }
            _=>return Some(()),
        }
        None
    }).flatten();
    if outside.is_some() {
        let hint=match &action {
            Act::Folder(p)=>if crate::sys::open(p) { "" } else { tr("打不开这个文件夹","Cannot open the folder") }.into(),
            Act::File(p)|Act::Shared(p)=>links::open_file(p,None).into(),
            Act::Isolate(name,team)=>{
                sidebar::set_team_skill(name,*team);
                access(|p|{ p.team=team_skills(); p.rebuild(); });
                if *team { format!("{name} · {}",tr("仅团队，下一轮生效","Team only, from the next turn")) } else { format!("{name} · {}",tr("全部会话，下一轮生效","All chats, from the next turn")) }
            }
            Act::Flow(f)=>{
                let f=*f;
                let done=target().and_then(|h|with_app(h,|a|{ if !a.chat.temporary { a.set_flow(f); } !a.chat.temporary }));
                restore::changed();
                notify();
                if done==Some(false) && f.is_some() { tr("临时会话不能用团队","Temporary chats cannot use a team").into() } else { String::new() }
            }
            Act::Edit(piece)=>match piece.edit() { Ok(path)=>links::open_file(&path,None).into(),Err(e)=>format!("{} · {e}",tr("打不开这份文件","Cannot open the file")) },
            Act::Refresh=>{ sidebar::refresh_usage(); String::new() }
            Act::Login(i)=>start::login(*i),
            Act::Guide(i)=>start::guide(*i),
            Act::Ask(help)=>start::ask(*help),
            Act::TeamChat=>start::team_chat(),
            Act::Set(s)=>sidebar::settings::set(s.clone()),
            _=>String::new(),
        };
        access(|p|p.hint=hint);
    }
    access(|p|p.reread());
    repaint();
}

pub(super) fn input(msg:&MSG)->bool {
    let Some((hwnd,query,notes,tab))=access(|p|(p.hwnd,p.query.hwnd,p.notes.each_ref().map(|n|n.hwnd),p.tab)) else { return false };
    let mine=msg.hwnd==hwnd || msg.hwnd==query || notes.contains(&msg.hwnd);
    unsafe {
        if msg.message==WM_MOUSEWHEEL {
            let at=WindowFromPoint(msg.pt);
            if at!=hwnd && !IsChild(hwnd,at).as_bool() { return false }
            SendMessageW(hwnd,WM_MOUSEWHEEL,Some(msg.wParam),Some(msg.lParam));
            return true
        }
        if !mine || !(WM_KEYFIRST..=WM_KEYLAST).contains(&msg.message) { return false }
        // 这个窗口里的按键只归它自己，不触发主窗口的快捷键。
        let pass=||{ let _=TranslateMessage(msg); DispatchMessageW(msg); true };
        if msg.message!=WM_KEYDOWN || commands::composing(msg.hwnd) { return pass() }
        let ctrl=GetKeyState(VK_CONTROL.0 as i32)<0;
        let editing=notes.contains(&msg.hwnd);
        match msg.wParam.0 {
            27 if msg.lParam.0&(1<<30)!=0=>{}
            27 if editing=>{ let _=SetFocus(Some(hwnd)); }
            27 if msg.hwnd==query && GetWindowTextLengthW(query)>0=>{ let _=SetWindowTextW(query,w!("")); }
            27=>if access(|p|std::mem::take(&mut p.detail) && p.narrow())==Some(true) { repaint(); } else { close(); },
            0xbc if ctrl=>if msg.lParam.0&(1<<30)==0 { close(); },
            0x46 if ctrl && tab==Tab::Skills=>{ let _=SetFocus(Some(query)); }
            0x41 if ctrl && msg.hwnd!=hwnd=>{ SendMessageW(msg.hwnd,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); }
            38|40 if tab==Tab::Skills && !editing=>{ access(|p|p.step(if msg.wParam.0==38 { -1 } else { 1 })); repaint(); }
            9 if ctrl || msg.hwnd==hwnd=>{
                let n=Tab::ALL.len();
                let step=if GetKeyState(VK_SHIFT.0 as i32)<0 { n-1 } else { 1 };
                act(Act::Tab(Tab::ALL[(tab as usize+step)%n]));
            }
            _=>return pass(),
        }
    }
    true
}

extern "system" fn page_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,page_event) }

fn page_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_CTLCOLOREDIT=>return edit::background(HDC(wp.0 as _)),
            WM_ERASEBKGND=>return LRESULT(1),
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                if access(|p|p.draw().is_err())==Some(true) { revive::request(); }
                let _=EndPaint(hwnd,&ps);
            }
            READY=>{
                access(|p|p.receive());
                repaint();
            }
            WM_TIMER if wp.0==motion::TICK=>{ if access(|p|p.motion.tick(hwnd))==Some(true) { repaint(); } }
            WM_COMMAND if wp.0>>16==0x300 && access(|p|p.query.hwnd.0 as isize==lp.0)==Some(true)=>{ access(|p|{ p.top[0]=0.; p.picked=None; p.rebuild(); }); repaint(); }
            // 输入框滚出画面时，是在画的过程中失去焦点的，这时还借着这一页，画完再存。
            WM_COMMAND if wp.0>>16==0x200=>{ if access(|p|p.keep_roles()).is_none() { let _=PostMessageW(Some(hwnd),msg,wp,lp); } repaint(); }
            WM_SIZE=>repaint(),
            // 去编辑器改完回来，看到的是改过的样子。
            WM_ACTIVATE if wp.0&0xffff!=0=>{ access(|p|p.reread()); repaint(); return DefWindowProcW(hwnd,msg,wp,lp) }
            WM_CLOSE=>close(),
            WM_EXITSIZEMOVE=>keep_place(hwnd),
            WM_GETMINMAXINFO=>{
                let scale=GetDpiForWindow(hwnd).max(1) as f32/96.;
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize=POINT { x:(660.*scale) as i32,y:(470.*scale) as i32 };
            }
            WM_DPICHANGED=>{
                let r=*(lp.0 as *const RECT);
                let _=SetWindowPos(hwnd,None,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOZORDER|SWP_NOACTIVATE);
                repaint();
            }
            WM_LBUTTONDOWN=>{
                let _=SetFocus(Some(hwnd));
                access(|p|p.mouse_down(lp));
                repaint();
            }
            WM_MOUSEMOVE|0x02a3=>{ if access(|p|p.mouse_move(msg,lp))==Some(true) { repaint(); } }
            WM_LBUTTONUP=>{
                let action=access(|p|p.mouse_up(lp)).flatten();
                let _=ReleaseCapture();
                match action { Some(a)=>act(a),None=>repaint() }
            }
            WM_CAPTURECHANGED=>{ access(|p|{ p.press=None; p.drag=None; p.motion.release(); }); }
            WM_MOUSEWHEEL=>{
                let mut pt=POINT::default();
                let _=GetCursorPos(&mut pt);
                let _=ScreenToClient(hwnd,&mut pt);
                access(|p|p.wheel(pt.x as f32/p.scale-view::NAV,pt.y as f32/p.scale,(wp.0>>16) as i16));
                repaint();
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
    }
    LRESULT(0)
}

/// 会话记到「做完一轮」时顺手看一眼技能有没有变。
pub(super) fn after_turn(chat:&chat::Chat) { turn_ended(chat.agent(),if !chat.marks.name.is_empty() { &chat.marks.name } else if !chat.saved_title.is_empty() { &chat.saved_title } else { &chat.subject },&chat.subject); }

#[cfg(test)]
mod tests;
