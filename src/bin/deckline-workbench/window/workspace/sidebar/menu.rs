//! 窄副屏上子菜单在原位翻页。父级保留光标，返回时不必重新找项目。
use super::*;

const WIDTH_MENU:f32=238.;
const FIRST:f32=45.;
const STEP:f32=32.;
const MARGIN:f32=8.;
const BACK:usize=usize::MAX;

fn row_at(y:f32,first:usize,capacity:usize,total:usize)->Option<usize> {
    if y<FIRST { return None }
    let slot=((y-FIRST)/STEP) as usize;
    (slot<capacity && first+slot<total).then_some(first+slot)
}

#[test]
fn wheel_and_pointer_leave_keyboard_selection_alone_in_submenus() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    let desk=current().unwrap();
    let (gfx,fonts)={ let app=desk.apps[0].borrow(); (app.gfx.clone(),app.fonts.clone()) };
    let rows=(0..30).map(|i|Entry::action(format!("条目 {i}"),Command::Cancel)).collect();
    show(frame,gfx,fonts,crate::language::tr("协作","Team").into(),vec![Entry::page("选择会话",rows)],(20.,20.),1.,300.).unwrap();
    MENU.with_borrow_mut(|slot|{
        let m=slot.as_mut().unwrap();
        m.page(Some(0)).unwrap();
        m.event(WM_MOUSEMOVE,WPARAM(0),LPARAM(17<<16));
        assert_eq!(m.hover,Some(BACK));
        m.event(WM_MOUSEWHEEL,WPARAM((-120i32<<16) as usize),LPARAM(0));
        m.event(WM_MOUSEMOVE,WPARAM(0),LPARAM(55<<16));
        assert_eq!((m.first,m.selected,m.hover),(3,0,Some(3)));
        assert!(m.event(WM_KEYDOWN,WPARAM(13),LPARAM(0)).is_none());
        assert_eq!(m.selected,3);
        assert!(m.event(WM_KEYDOWN,WPARAM(13),LPARAM(0)).is_some());
    });
    dismiss();
}

#[test]
fn appearance_menu_keeps_the_other_choice_and_marks_the_active_value() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let choose=|page:usize,index:usize,checked:usize|{
        settings().unwrap();
        let action=MENU.with_borrow_mut(|slot|{
            let menu=slot.as_mut().unwrap();
            menu.page(Some(page)).unwrap();
            assert_eq!(menu.rows().iter().position(|r|r.checked),Some(checked));
            menu.selected=index;
            let Some(Selection::Settings(action))=menu.event(WM_KEYDOWN,WPARAM(13),LPARAM(0)) else { panic!("菜单无响应") };
            action
        });
        dismiss();
        run_action(action);
    };
    choose(6,2,0);
    choose(7,1,0);
    assert_eq!(PAL.theme(),Theme::Paper);
    assert_eq!(SIZE.get().body,17.);
    choose(6,1,2);
    access(|b|{
        assert_eq!(b.shelf.reserved["theme"],"ink");
        assert_eq!(b.shelf.reserved["font_size"],"large");
    }).unwrap();
    choose(7,0,1);
    choose(6,0,1);
}

#[test]
fn bottom_padding_never_selects_hidden_entries() {
    assert_eq!(row_at(FIRST+11.*STEP+2.,0,11,12),None);
    assert_eq!(row_at(FIRST+11.*STEP-1.,1,11,12),Some(11));
}

enum Selection {
    Settings(Action),
    Close(HWND,u64,sessions::Close),
    Tab(HWND,u64,TabCommand),
    Link(links::Item,links::Action),
    Session(Target,library::Edit),
    Organize(Command),
    Deliver(handoff::Delivery),
    Relay(relay::Action),
}

struct Entry {
    title:String,
    command:Option<Selection>,
    children:Vec<Entry>,
    swatch:Option<u32>,
    checked:bool,
}

impl Entry {
    fn action(title:String,command:Command)->Self {
        Self { title,command:Some(Selection::Organize(command)),children:Vec::new(),swatch:None,checked:false }
    }
    fn page(title:&str,children:Vec<Entry>)->Self {
        Self { title:title.into(),command:None,children,swatch:None,checked:false }
    }
}

struct Menu {
    hwnd:HWND,
    focus:HWND,
    gfx:Rc<Gfx>,
    fonts:Rc<Fonts>,
    surface:Surface,
    scale:f32,
    width:f32,
    caption:String,
    entries:Vec<Entry>,
    capacity:usize,
    page:Option<usize>,
    selected:usize,
    hover:Option<usize>,
    wheel:ListWheel,
    first:usize,
    motion:motion::Motion,
}

thread_local! { static MENU:RefCell<Option<Menu>>=const {RefCell::new(None)}; }

pub(in crate::window::workspace) fn dismiss() {
    if let Some(m)=MENU.with_borrow_mut(Option::take) {
        unsafe {
            let restore=GetFocus()==m.hwnd;
            let _=DestroyWindow(m.hwnd);
            if restore && IsWindowVisible(m.focus).as_bool() { let _=SetFocus(Some(m.focus)); }
        }
    }
}

pub(in crate::window::workspace) fn input(msg:&MSG)->bool {
    let Some(hwnd)=MENU.with_borrow(|m|m.as_ref().map(|m|m.hwnd)) else { return false };
    if msg.message==WM_MOUSEWHEEL {
        if unsafe { WindowFromPoint(msg.pt) }!=hwnd { return false }
        unsafe { SendMessageW(hwnd,WM_MOUSEWHEEL,Some(msg.wParam),None); }
        return true
    }
    if matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_NCLBUTTONDOWN) && msg.hwnd!=hwnd {
        dismiss();
        return msg.message!=WM_NCLBUTTONDOWN
    }
    if matches!(msg.message,WM_KEYDOWN|WM_SYSKEYDOWN) {
        if msg.message==WM_SYSKEYDOWN { dismiss(); return false }
        if msg.wParam.0==13 && (msg.lParam.0&(1<<30)!=0 || unsafe {
            GetKeyState(VK_CONTROL.0 as i32)<0 || GetKeyState(VK_SHIFT.0 as i32)<0
        }) { return true }
        unsafe { SendMessageW(hwnd,WM_KEYDOWN,Some(msg.wParam),None); }
        return true
    }
    false
}

pub(super) fn open(id:Key,options:Vec<(String,Command)>,point:(f32,f32))->Result<()> {
    dismiss();
    let Some((parent,gfx,fonts,caption,selected,scale))=access(|b|{
        let (title,selected)=match &id {
            Key::Project(path)=>(b.shelf.by_id.get(path).map(|&i|b.project_name(i)).unwrap_or(crate::language::tr("项目","Projects")),b.shelf.colors.get(path).copied()),
            Key::Group(id)=>(b.shelf.deck.groups().find(|g|&g.id==id).map(|g|g.name.as_str()).unwrap_or("分组"),None),
        };
        (unsafe { GetAncestor(b.hwnd,GA_ROOT) },b.gfx.clone(),b.fonts.clone(),title.to_owned(),selected,b.scale)
    }) else { return Ok(()) };
    let mut entries=Vec::new();
    let mut groups=Vec::new();
    for (label,cmd) in options {
        if matches!(cmd,Command::Place(..)) { groups.push(Entry::action(label,cmd)); }
        else { entries.push(Entry::action(label,cmd)); }
    }
    if let Key::Project(path)=id {
        let mut colors=Vec::new();
        for (i,(tone,name)) in std::iter::once((0,"自动区分")).chain(view::COLORS).enumerate() {
            let value=i.checked_sub(1);
            let mut entry=Entry::action(name.into(),Command::Color(path.clone(),value));
            entry.swatch=value.map(|_|tone);
            entry.checked=selected==value;
            colors.push(entry);
        }
        let pos=entries.iter().position(|e|matches!(e.command,Some(Selection::Organize(Command::Rename(_))))).map_or(entries.len(),|i|i+1);
        let (current,tone)=access(|b|(b.shelf.icons.get(&path).cloned().unwrap_or_default(),view::project_tone(&path,b.shelf.colors.get(&path)))).unwrap_or_default();
        let icons=std::iter::once(("","恢复首字母")).chain(view::icons::choices()).map(|(name,label)|{
            let mut entry=Entry::action(label.into(),Command::Icon(path.clone(),name.into()));
            if !name.is_empty() { entry.swatch=Some(tone); }
            entry.checked=name==current;
            entry
        }).collect();
        entries.insert(pos,Entry::page("项目标记色",colors));
        entries.insert(pos,Entry::page("项目图标",icons));
        if !groups.is_empty() { entries.push(Entry::page("移入分组",groups)); }
    }
    show(parent,gfx,fonts,caption,entries,point,scale,WIDTH_MENU)
}

pub(in crate::window::workspace) fn handoff_menu(source:HWND,caption:String,options:Vec<handoff::OptionRow>)->Result<()> {
    let mut entries=Vec::new();
    for mut row in options {
        if let Some((_,action))=row.actions.pop() {
            entries.push(Entry { title:row.title.clone(),command:Some(Selection::Deliver(action)),children:vec![],swatch:None,checked:false });
        }
        let children:Vec<Entry>=row.actions.into_iter().map(|(title,action)|Entry {
            title:title.into(),command:Some(Selection::Deliver(action)),children:Vec::new(),swatch:None,checked:false,
        }).collect();
        if children.is_empty() { entries.push(Entry::page(&row.title,children)); }
        else { entries.push(Entry::page(&format!("{} · {}",crate::language::tr("附上要求","Add instructions"),row.title),children)); }
    }
    pane_menu(source,caption,entries,316.)
}

pub(in crate::window::workspace) fn relay_menu(source:HWND,caption:String,rows:Vec<relay::Row>)->Result<()> {
    fn entry(row:relay::Row)->Entry {
        Entry {title:row.title,command:row.command.map(Selection::Relay),children:row.children.into_iter().map(entry).collect(),swatch:None,checked:false}
    }
    pane_menu(source,caption,rows.into_iter().map(entry).collect(),408.)
}

pub(in crate::window) fn link_menu(item:links::Item,mut point:POINT)->Result<()> {
    dismiss();
    let source=item.hwnd;
    let Some((gfx,fonts,scale))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale)) else { return Ok(()) };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut point)); }
    let entries=item.options().into_iter().map(|(title,action)|Entry {
        title:title.into(),command:Some(Selection::Link(item.clone(),action)),children:Vec::new(),swatch:None,checked:false,
    }).collect();
    show(parent,gfx,fonts,item.title(),entries,(point.x as f32/scale,point.y as f32/scale),scale,238.)
}

fn entry(title:impl Into<String>,action:Action,checked:bool)->Entry {
    Entry { title:title.into(),command:Some(Selection::Settings(action)),children:vec![],swatch:None,checked }
}

fn options(caption:&str,entries:Vec<Entry>,width:f32)->Result<()> {
    let Some((hwnd,gfx,fonts,scale))=access(|b|(b.hwnd,b.gfx.clone(),b.fonts.clone(),b.scale)) else { return Ok(()) };
    let parent=unsafe { GetAncestor(hwnd,GA_ROOT) };
    let mut pos=POINT::default();
    unsafe { GetCursorPos(&mut pos)?; let _=ScreenToClient(parent,&mut pos); }
    show(parent,gfx,fonts,caption.into(),entries,(pos.x as f32/scale,pos.y as f32/scale),scale,width)
}

pub(super) fn bell()->Result<()> {
    let Some((mode,silent))=access(|b|(b.shelf.reminders,b.shelf.silent)) else { return Ok(()) };
    let mut rows=[("全部提醒",Reminders::All),("仅重要提醒",Reminders::Important),("静默",Reminders::Mute)].into_iter()
        .map(|(title,m)|entry(title,Action::Reminder(m),mode==m)).collect::<Vec<_>>();
    rows.push(entry("提示音",Action::Sound,!silent));
    options("提醒方式",rows,210.)
}

pub(super) fn editors()->Result<()> {
    let list=access(|b|Editor::ALL.into_iter().enumerate().filter(|(i,_)|b.editors[*i])
        .map(|(_,ed)|entry(ed.short(),Action::Editor(ed),false)).collect()).unwrap_or_default();
    options("编辑器",list,190.)
}

pub(super) fn roots()->Result<()> {
    use crate::language::tr;
    let mut rows=vec![entry(tr("＋ 添加根目录","Add root"),Action::AddRoot,false)];
    for dir in access(|b|b.shelf.roots.clone()).unwrap_or_default() {
        let path=dir.display().to_string();
        rows.push(Entry::page(&path,vec![entry(tr("确认停止扫描此目录","Stop scanning this folder"),Action::Forget(dir),false)]));
    }
    options(tr("项目根目录","Project folders"),rows,520.)
}

pub(super) fn settings()->Result<()> {
    use crate::language::{is_en,tr};
    let large=SIZE.get().body>METRICS.body;
    let theme=PAL.theme();
    let entries=vec![entry(tr("打开目录","Open folder"),Action::Pick,false),entry(tr("＋ 添加根目录","Add root"),Action::AddRoot,false),
        entry(tr("项目根目录 ›","Project folders ›"),Action::Roots,false),
        entry(tr("复制当前路径","Copy current path"),Action::Copy,false),
        entry(tr("刷新工作树","Refresh worktrees"),Action::Refresh,false),
        entry(tr("双屏 / 合屏","Displays"),Action::Displays,false),
        Entry::page(tr("主题","Theme"),[
            (Theme::Warm,tr("暖炭橙黑","Warm charcoal")),
            (Theme::Ink,tr("深墨青蓝","Midnight teal")),
            (Theme::Paper,tr("暖纸浅色","Warm paper")),
        ].into_iter().map(|(t,label)|entry(label,Action::Appearance(t,large),theme==t)).collect()),
        Entry::page(tr("字号","Font size"),vec![
            entry(tr("标准","Standard"),Action::Appearance(theme,false),!large),
            entry(tr("偏大","Large"),Action::Appearance(theme,true),large)]),
        Entry::page("语言 / Language",vec![entry("中文 / Chinese",Action::Language(false),!is_en()),entry("English",Action::Language(true),is_en())])];
    options(tr("设置","Settings"),entries,310.)
}

fn root_path(row:&Entry)->Option<&Path> {
    if let Some(Selection::Settings(Action::Forget(dir)))=row.children.first()?.command.as_ref() { Some(dir) } else { None }
}

fn root_label(dir:&Path,width:f32,fonts:&Fonts)->String {
    let fits=|s:&str|unsafe {
        let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        fonts.dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),&fonts.single,100000.,30.)
            .and_then(|layout|layout.GetMetrics(&mut m)).is_ok() && m.width<=width-2.
    };
    let path=dir.display().to_string();
    let name=projects::name(dir);
    let full=format!("{name}   {path}");
    if fits(&full) { return full }
    let chars=path.chars().collect::<Vec<_>>();
    let clip=|n:usize|format!("{name}   {}…{}",chars[..n/2].iter().collect::<String>(),chars[chars.len()-n.div_ceil(2)..].iter().collect::<String>());
    let (mut low,mut high)=(0,chars.len());
    while low<high {
        let n=(low+high).div_ceil(2);
        if fits(&clip(n)) { low=n; } else { high=n-1; }
    }
    clip(low)
}

pub(in crate::window) fn close_menu(source:HWND,key:u64,lp:LPARAM)->Result<()> {
    use sessions::Close::*;
    let Some((gfx,fonts,scale))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale)) else { return Ok(()) };
    let entries=[("关闭当前",Current),("关闭左侧",Left),("关闭右侧",Right),("关闭其他",Others)].into_iter()
        .map(|(title,cmd)|Entry { title:title.into(),command:Some(Selection::Close(source,key,cmd)),children:vec![],swatch:None,checked:false }).collect();
    let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut pt)); }
    show(parent,gfx,fonts,"标签页".into(),entries,(pt.x as f32/scale,pt.y as f32/scale),scale,196.)
}

enum TabCommand {
    Add(&'static str,sessions::Mode),Access(Permission),History,ClaudeHistory,
}

pub(in crate::window::workspace) fn tab_menu(source:HWND,permission:bool,x:f32)->Result<()> {
    use sessions::Mode;
    dismiss();
    use crate::language::tr;
    let Some((gfx,fonts,scale,key,width,current,agent))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale,a.chat.key,a.size.0,a.chat.mode(),a.chat.agent())) else { return Ok(()) };
    let entry=|title:String,cmd,checked|Entry { title,command:Some(Selection::Tab(source,key,cmd)),children:Vec::new(),swatch:None,checked };
    let modes=[Permission::Read,Permission::Review,Permission::Full];
    let label=|p:Permission,agent:&str|format!("{}  ·  {}",p.label(),p.hint(agent));
    let (caption,entries)=if permission {
        (tr("当前会话权限","Conversation access").to_owned(),modes.into_iter().map(|p|entry(label(p,agent),TabCommand::Access(p),p.label()==current)).collect())
    } else {
        let mut rows=Vec::new();
        for agent in [Agent::Claude,Agent::Codex,Agent::Gemini].map(Agent::name) {
            let options=[Mode::Full,Mode::Confirm,Mode::Saved,Mode::Temporary].into_iter().filter(|m|m.supports(agent))
                .map(|m|{
                    let text=match m {
                        Mode::Saved=>label(Permission::Read,agent),Mode::Confirm=>label(Permission::Review,agent),Mode::Full=>label(Permission::Full,agent),
                        Mode::Temporary=>tr("临时对话 · 不保存历史","Temporary · No history").into(),
                    };
                    entry(text,TabCommand::Add(agent,m),false)
                }).collect();
            let status=access(|b|b.usage.readiness(agent)).unwrap_or("");
            rows.push(Entry::page(&format!("{agent}   ·   {status}"),options));
        }
        rows.push(entry(crate::language::tr("Codex 工作区历史","Codex history").into(),TabCommand::History,false));
        rows.push(entry(crate::language::tr("Claude 已保存会话","Claude history").into(),TabCommand::ClaudeHistory,false));
        (tr("新建对话","New chat").into(),rows)
    };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    let mut point=POINT { x:(x*scale).min(width as f32-244.*scale).max(0.) as i32,y:(if permission { HEADER } else { tabs::TOP }*scale) as i32 };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut point)); }
    show(parent,gfx,fonts,caption,entries,(point.x as f32/scale,point.y as f32/scale),scale,if crate::language::is_en() { 462. } else { 350. })
}

fn pane_menu(source:HWND,caption:String,entries:Vec<Entry>,menu_width:f32)->Result<()> {
    dismiss();
    let Some((gfx,fonts,scale,width))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale,a.size.0)) else { return Ok(()) };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    let mut point=POINT { x:(width as i32-((14.+menu_width)*scale) as i32).max(0),y:(HEADER*scale) as i32 };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut point)); }
    show(parent,gfx,fonts,caption,entries,(point.x as f32/scale,point.y as f32/scale),scale,menu_width)
}

pub(super) fn session_menu(target:Target,point:(f32,f32),rows:Vec<(&str,library::Edit)>)->Result<()> {
    dismiss();
    let Some((parent,gfx,fonts,scale))=access(|b|(unsafe { GetAncestor(b.hwnd,GA_ROOT) },b.gfx.clone(),b.fonts.clone(),b.scale)) else { return Ok(()) };
    let entries=rows.into_iter().map(|(label,cmd)|Entry {
        title:label.into(),command:Some(Selection::Session(target,cmd)),children:Vec::new(),swatch:None,checked:false,
    }).collect();
    show(parent,gfx,fonts,"整理会话".into(),entries,point,scale,184.)
}

fn show(parent:HWND,gfx:Rc<Gfx>,fonts:Rc<Fonts>,caption:String,entries:Vec<Entry>,point:(f32,f32),scale:f32,width:f32)->Result<()> {
    if entries.is_empty() { return Ok(()) }
    unsafe {
        let mut r=RECT::default();
        GetClientRect(parent,&mut r)?;
        let capacity=(((r.bottom as f32/scale-FIRST-3.*MARGIN)/STEP).floor() as usize).clamp(1,11);
        let width=width.min((r.right as f32/scale-12.).max(1.));
        let w=(width*scale).round() as i32;
        let h=|n:usize|((FIRST+STEP*n.min(capacity) as f32+MARGIN)*scale).round() as i32;
        let x=(point.0*scale) as i32;
        let y=(point.1*scale) as i32;
        let wc=WNDCLASSW { lpfnWndProc:Some(proc_menu),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_ARROW)?,
            lpszClassName:w!("DecklineProjectMenu"),..Default::default() };
        RegisterClassW(&wc);
        let height=h(entries.len());
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("整理项目"),WS_CHILD|WS_CLIPSIBLINGS,
            x.min(r.right-w-6).max(0),y.min(r.bottom-height-6).max(0),w,height,Some(parent),None,Some(wc.hInstance),None)?;
        let surface=match gfx.surface_at(hwnd,w as u32,height as u32,false) {
            Ok(s)=>s,
            Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) }
        };
        let mut entries=entries;
        for e in &mut entries {
            if let Some(dir)=root_path(e) { e.title=root_label(dir,width-52.,&fonts); }
        }
        let m=Menu {hwnd,focus:GetFocus(),gfx,fonts,surface,scale,width,caption,entries,capacity,page:None,selected:0,hover:None,first:0,wheel:Default::default(),motion:Default::default()};
        MENU.with_borrow_mut(|slot|*slot=Some(m));
        SetWindowPos(hwnd,Some(HWND_TOP),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_SHOWWINDOW|SWP_NOACTIVATE)?;
        let _=SetFocus(Some(hwnd));
        round_window(hwnd,w,height,scale);
        MENU.with_borrow_mut(|slot|if let Some(m)=slot { m.motion.change_page(hwnd); });
    }
    Ok(())
}

impl Menu {
    fn rows(&self)->&[Entry] { self.page.map_or(&self.entries,|i|&self.entries[i].children) }
    fn page(&mut self,page:Option<usize>)->Result<()> {
        self.selected=if page.is_some() { 0 } else { self.page.unwrap_or(0) };
        self.page=page;
        self.hover=None;
        self.wheel=Default::default();
        self.first=self.selected.saturating_sub(self.capacity-1);
        let height=((FIRST+STEP*self.rows().len().min(self.capacity) as f32+MARGIN)*self.scale).round() as i32;
        unsafe {
            let parent=GetParent(self.hwnd)?;
            let mut r=RECT::default();
            GetClientRect(parent,&mut r)?;
            self.width=self.width.min((r.right as f32/self.scale-12.).max(1.));
            let width=(self.width*self.scale).round() as i32;
            let mut pt=POINT::default();
            MapWindowPoints(Some(self.hwnd),Some(parent),std::slice::from_mut(&mut pt));
            self.gfx.resize(&self.surface.swap,width as u32,height as u32)?;
            SetWindowPos(self.hwnd,None,pt.x.min(r.right-width-6).max(0),pt.y.min(r.bottom-height-6).max(0),width,height,SWP_NOACTIVATE|SWP_NOZORDER)?;
            round_window(self.hwnd,width,height,self.scale);
        }
        self.motion.hover(self.hwnd,None);
        self.motion.change_page(self.hwnd);
        Ok(())
    }
    fn draw(&self)->Result<()> {
        let rows=self.rows();
        let height=FIRST+STEP*rows.len().min(self.capacity) as f32+MARGIN;
        self.gfx.bind(&self.surface.swap,self.scale*96.)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.edge))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:None };
        let t=1.-self.motion.page_offset();
        let width=self.width;
        p.round(1.,1.,width-2.,height-2.,8.,PAL.popup);
        let back=self.page.is_some() && self.hover==Some(BACK);
        if back { p.round(7.,4.,width-14.,32.,5.,self.motion.menu_color(false,true)); }
        if let Some(path)=self.hover.and_then(|n|rows.get(n)).and_then(root_path)
            .or_else(||self.page.and_then(|i|root_path(&self.entries[i]))) {
            let indent=if self.page.is_some() { 36. } else { 12. };
            p.paragraph(rect(indent,2.,width-indent-12.,38.),&path.display().to_string(),&self.fonts.small,PAL.text);
        } else if let Some(i)=self.page {
            p.label(36.,10.,width-48.,&self.entries[i].title,&self.fonts.bold,PAL.text);
        } else { p.label(17.,11.,width-31.,&self.caption,&self.fonts.bold,PAL.text); }
        if self.page.is_some() { p.label(16.,9.,19.,"‹",&self.fonts.project,if back { PAL.text } else { PAL.muted }); }
        p.fill(14.,39.,width-28.,1.,PAL.edge);
        for (slot,e) in rows.iter().skip(self.first).take(self.capacity).enumerate() {
            let y=FIRST+slot as f32*STEP;
            let active=self.hover.is_none() && slot+self.first==self.selected;
            let hot=self.hover==Some(slot+self.first);
            if (active || hot) && (e.command.is_some() || !e.children.is_empty()) {
                p.round(7.,y,width-14.,STEP-1.,5.,self.motion.menu_color(active,hot));
            }
            let x=if self.page.is_some() { 10.*(1.-t) } else { 0. };
            if let (Some(c),Some(Selection::Organize(Command::Icon(_,name))))=(e.swatch,&e.command) {
                view::icons::draw(&p,name,c,x+14.,y+STEP/2.,self.scale);
            } else if let Some(c)=e.swatch { p.round(x+17.,y+9.,13.,13.,5.,c); }
            let left=if e.swatch.is_some() { 41. } else { 18. };
            let tone=if e.checked { PAL.text } else if matches!(e.command,Some(Selection::Organize(Command::Split(_)))) { PAL.neg }
                else if e.children.is_empty() && e.command.is_none() { PAL.muted } else { PAL.text };
            if root_path(e).is_some() {
                p.paragraph(rect(x+left,y,width-left-34.,STEP),&e.title,&self.fonts.single,tone);
            } else { p.label(x+left,y+5.,width-left-34.,&e.title,&self.fonts.project,tone); }
            if !e.children.is_empty() { p.chevron(width-24.,y+16.,0.,if hot { blend(PAL.muted,PAL.text,self.motion.hover_ease()) } else { PAL.muted }); }
            if e.checked { p.label(width-33.,y+5.,24.,"✓",&self.fonts.bold,PAL.text); }
        }
        view::scrollbar(&p,width+1.,FIRST,STEP,self.first,self.capacity,rows.len());
        p.veil(1.,1.,width-2.,height-2.,8.,PAL.popup,(1.-t)*0.65);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }
    fn event(&mut self,msg:u32,wp:WPARAM,lp:LPARAM)->Option<Selection> {
        let key=wp.0;
        let y=(lp.0>>16) as i16 as f32/self.scale;
        let n=self.rows().len();
        self.hover=None;
        match msg {
            WM_MOUSEMOVE=>{
                let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:self.hwnd,..Default::default() };
                unsafe { let _=TrackMouseEvent(&mut track); }
                self.hover=if self.page.is_some() && (0. ..FIRST).contains(&y) { Some(BACK) } else { row_at(y,self.first,self.capacity,n) };
                return None
            }
            WM_LBUTTONDOWN if y>=FIRST=>self.selected=row_at(y,self.first,self.capacity,n)?,
            WM_MOUSEWHEEL=>{
                self.first=self.wheel.scroll((key>>16) as i16,self.first,n,self.capacity);
                return None
            }
            WM_KEYDOWN if matches!(key,38|40|13|39) && !(self.first..self.first+self.capacity).contains(&self.selected)=>{
                self.selected=if key==38 { self.first+self.capacity-1 } else { self.first };
                return None
            }
            WM_KEYDOWN if matches!(key,38|40)=>{
                self.selected=(self.selected+if key==38 { n-1 } else { 1 })%n;
                self.first=visible(self.first,self.selected,self.capacity);
                return None
            }
            WM_KEYDOWN if matches!(key,13|39)=>{}
            WM_LBUTTONDOWN|WM_KEYDOWN if self.page.is_some() && (msg==WM_LBUTTONDOWN || matches!(key,27|37))=>{
                let _=self.page(None);
                return None
            }
            _=>return None,
        }
        if !self.rows()[self.selected].children.is_empty() { let _=self.page(Some(self.selected)); return None }
        if msg==WM_KEYDOWN && key==39 { return None }
        let entries=if let Some(i)=self.page { &mut self.entries[i].children } else { &mut self.entries };
        entries[self.selected].command.take()
    }
}

extern "system" fn proc_menu(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                MENU.with_borrow(|slot|if let Some(m)=slot { let _=m.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_KILLFOCUS=>{ let _=PostMessageW(Some(hwnd),WM_CLOSE,WPARAM(0),LPARAM(0)); }
            WM_CLOSE|WM_CANCELMODE=>dismiss(),
            WM_KEYDOWN if wp.0==27 && MENU.with_borrow(|s|s.as_ref().is_none_or(|m|m.page.is_none()))=>dismiss(),
            WM_TIMER if wp.0==motion::TICK=>{
                if MENU.with_borrow_mut(|s|s.as_mut().is_some_and(|m|m.motion.tick(hwnd))) { let _=InvalidateRect(Some(hwnd),None,false); }
            }
            WM_KEYDOWN|WM_MOUSEMOVE|WM_LBUTTONDOWN|WM_MOUSEWHEEL|0x02a3=>{
                let cmd=MENU.with_borrow_mut(|slot|{
                    let m=slot.as_mut()?;
                    let before=(m.page,m.first,m.selected,m.hover);
                    let cmd=m.event(msg,wp,lp);
                    if m.hover!=before.3 {
                        let area=m.hover.map(|i|if i==BACK { [7.,4.,m.width-14.,32.] }
                            else { [7.,FIRST+(i-m.first) as f32*STEP,m.width-14.,STEP-1.] });
                        m.motion.hover(hwnd,area);
                    }
                    if before!=(m.page,m.first,m.selected,m.hover) { let _=InvalidateRect(Some(hwnd),None,false); }
                    cmd
                });
                if let Some(cmd)=cmd {
                    dismiss();
                    match cmd {
                        Selection::Close(source,key,which)=>{
                            with_app(source,|a|{ a.close_group(key,which); a.show_header_info(); });
                            restore::changed();
                            notify();
                            let _=InvalidateRect(Some(source),None,false);
                        }
                        Selection::Settings(action)=>run_action(action),
                        Selection::Tab(source,key,action)=>{
                            with_app(source,|a|{
                                if a.chat.key!=key || a.chat.loading || a.details.is_some() {
                                    a.info="会话已变化或正在加载，请稍后重试".into();
                                    a.show_header_info();
                                    return
                                }
                                a.info.clear();
                                if !a.chat.active { a.switch(true); }
                                match action {
                                    TabCommand::Add(agent,mode)=>a.add_agent(agent,mode),
                                    TabCommand::Access(access)=>a.switch_permission(access),
                                    TabCommand::History=>{
                                        if a.chat.claude.is_some() || a.chat.gemini.is_some() {
                                            let codex=(0..=a.sessions.others.len()).find(|&i|a.slot(i).agent()=="Codex");
                                            if let Some(i)=codex { a.select_slot(i); }
                                            else if !a.create_slot() { return }
                                        }
                                        if !a.chat.menu { a.browse(source,None); }
                                    }
                                    TabCommand::ClaudeHistory=>{
                                        if !a.chat.menu { a.browse(source,None); }
                                        if a.chat.menu { a.load_saved(None); }
                                    }
                                }
                                a.show_header_info();
                            });
                            restore::changed();
                            notify();
                            let _=InvalidateRect(Some(source),None,false);
                        }
                        Selection::Session(t,cmd)=>library::apply(t,cmd),
                        Selection::Link(item,action)=>item.apply(action),
                        Selection::Organize(cmd)=>organize::apply(cmd),
                        Selection::Deliver(action)=>action.apply(),
                        Selection::Relay(action)=>action.apply(),
                    }
                }
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
    }
    LRESULT(0)
}
