//! 窄副屏上子菜单在原位翻页。父级保留光标，返回时不必重新找项目。
use super::*;

const WIDTH_MENU:f32=238.;
const FIRST:f32=45.;
const STEP:f32=32.;
const MARGIN:f32=8.;
const BACK:usize=usize::MAX;
/// 高屏一次最多展示的行数。低于这个高度时按窗口可用高度收缩。
const MAX_ROWS:usize=18;
/// 自适应宽度的上限。更长的标题仍以省略号收尾。
const MAX_WIDTH:f32=560.;

fn text_width(fonts:&Fonts,fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,text:&str)->f32 {
    let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
    unsafe {
        fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,4096.,64.)
            .and_then(|layout|layout.GetMetrics(&mut m)).map_or(0.,|_|m.widthIncludingTrailingWhitespace)
    }
}

/// 按标题实测宽度放宽菜单，给定宽度按字号等比放大作为下限。路径行会另行中间截断，不参与测量。
fn fit_width(fonts:&Fonts,caption:&str,entries:&[Entry],width:f32)->f32 {
    let base=width*fonts.metrics.body/METRICS.body;
    let mut need=text_width(fonts,&fonts.bold,caption)+31.;
    for e in entries.iter().chain(entries.iter().flat_map(|e|&e.children)) {
        if root_path(e).is_some() { continue }
        let left=if e.swatch.is_some() || e.bitmap.is_some() { 41. } else { 18. };
        need=need.max(text_width(fonts,&fonts.project,&e.title)+left+38.);
    }
    base.max(need.min(MAX_WIDTH)).ceil()
}

fn row_at(y:f32,first:usize,capacity:usize,total:usize)->Option<usize> {
    if y<FIRST { return None }
    let slot=((y-FIRST)/STEP) as usize;
    (slot<capacity && first+slot<total).then_some(first+slot)
}

#[test]
fn shrinking_frame_dismisses_menu_and_outside_click_is_consumed() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    let show_menu=||{
        let desk=current().unwrap();
        let app=desk.apps[0].borrow();
        show(frame,app.gfx.clone(),app.fonts.clone(),String::new(),vec![Entry::action("测试".into(),Command::Cancel)],(1100.,500.),1.,300.).unwrap();
        MENU.with_borrow(|m|m.as_ref().unwrap().hwnd)
    };
    let menu=show_menu();
    unsafe { SetWindowPos(frame,None,0,0,944,500,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE).unwrap(); }
    assert!(MENU.with_borrow(Option::is_none));
    assert!(!unsafe { IsWindow(Some(menu)).as_bool() });
    show_menu();
    assert!(input(&MSG {hwnd:frame,message:WM_LBUTTONDOWN,..Default::default()}));
    assert!(MENU.with_borrow(Option::is_none));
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
fn diagnostics_and_right_click_diff_are_native_menu_actions() {
    let (frame,[pane,_])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    pane.draw();
    let (point,key)=pane.inspect(|a|{
        let [x,y,w,h]=a.header_layout(a.size.0 as f32/a.scale).area(tabs::Hit::Changes);
        (LPARAM((((y+h/2.)*a.scale) as isize)<<16|(((x+w/2.)*a.scale) as isize)),a.chat.key)
    });
    unsafe { SendMessageW(pane.hwnd,WM_RBUTTONUP,None,Some(point)); }
    MENU.with_borrow(|m|{
        let rows=m.as_ref().unwrap().rows();
        assert_eq!(rows.len(),2);
        for (entry,turn) in rows.iter().zip([true,false]) {
            assert!(matches!(entry.command,Some(Selection::Source(h,k,t)) if h==pane.hwnd && k==key && t==turn));
        }
    });
    dismiss();
    settings().unwrap();
    MENU.with_borrow(|m|{
        let menu=m.as_ref().unwrap();
        assert!(menu.rows().iter().any(|e|matches!(e.command,Some(Selection::Settings(Action::Diagnostics)))));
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
fn menus_widen_for_long_titles_mark_groups_and_start_without_a_selection() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let fonts=access(|b|b.fonts.clone()).unwrap();
    let short=vec![Entry::action("短".into(),Command::Cancel)];
    assert_eq!(fit_width(&fonts,"",&short,238.),238.);
    let long=vec![Entry::action("Quit and stop all tasks · a much longer English title".into(),Command::Cancel)];
    let wide=fit_width(&fonts,"",&long,238.);
    assert!(wide>238. && wide<=MAX_WIDTH);
    let large=Fonts::from_metrics(Metrics::for_size(true)).unwrap();
    assert!(fit_width(&large,"",&short,238.)>=238.*17./15.-0.5);
    settings().unwrap();
    MENU.with_borrow_mut(|slot|{
        let m=slot.as_mut().unwrap();
        assert!(!m.keyboard && m.capacity<=MAX_ROWS);
        assert!(m.width>=310.);
        let quit=m.entries.iter().find(|e|matches!(e.command,Some(Selection::Settings(Action::Shutdown)))).unwrap();
        assert!(quit.danger && quit.separator);
        assert!(m.entries.iter().filter(|e|e.separator).count()>=3);
        m.draw().unwrap();
        assert!(m.event(WM_KEYDOWN,WPARAM(40),LPARAM(0)).is_none());
        assert_eq!((m.keyboard,m.selected),(true,0));
        m.event(WM_KEYDOWN,WPARAM(40),LPARAM(0));
        assert_eq!(m.selected,1);
    });
    dismiss();
}

#[test]
fn clock_zone_menu_is_drawn_in_theme_and_applies_the_choice() {
    let (frame,_)=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    let row=|title:&str,key:&str,checked|ZoneRow { title:title.into(),key:key.into(),checked };
    zone_menu(frame,vec![row("本地时间 · UTC+08:00 · 10:00","",true),row("UTC · UTC+00:00 · 02:00","UTC",false)],
        vec![row("UTC-08:00 · Pacific · 18:00","Pacific Standard Time",false)],POINT { x:900,y:34 }).unwrap();
    MENU.with_borrow_mut(|slot|{
        let m=slot.as_mut().unwrap();
        assert_eq!(m.entries.len(),3);
        assert!(m.entries[2].separator && m.entries[2].children.len()==1);
        m.draw().unwrap();
        m.selected=1;
    });
    let hwnd=MENU.with_borrow(|m|m.as_ref().unwrap().hwnd);
    unsafe { SendMessageW(hwnd,WM_KEYDOWN,Some(WPARAM(13)),None); }
    assert!(MENU.with_borrow(Option::is_none));
    assert_eq!(clock_zone(),"UTC");
    set_clock_zone(String::new());
}

#[test]
fn bottom_padding_never_selects_hidden_entries() {
    assert_eq!(row_at(FIRST+11.*STEP+2.,0,11,12),None);
    assert_eq!(row_at(FIRST+11.*STEP-1.,1,11,12),Some(11));
}

enum Selection {
    Source(HWND,u64,bool),
    Settings(Action),
    Close(HWND,u64,sessions::Close),
    Tab(HWND,u64,TabCommand),
    Link(links::Item,links::Action),
    Rule(HWND,String,open_with::Rule),
    Session(Target,library::Edit),
    Organize(Command),
    Deliver(handoff::Delivery),
    Relay(relay::Action),
    Zone(HWND,String),
    /// 退出确认：主窗、原始关闭消息与参数，以及是否确认退出。
    Exit(HWND,u32,usize,bool),
    /// 正文选区右键：会话、动作与打开菜单时的选中文字。
    Text(HWND,u64,crate::window::btw::TextAction,String),
}

struct Entry {
    title:String,
    command:Option<Selection>,
    children:Vec<Entry>,
    bitmap:Option<ID2D1Bitmap1>,
    swatch:Option<u32>,
    /// 在本行上方画分组细线，不占行高，命中区不变。
    separator:bool,
    /// 退出、停止扫描、关闭其他等不可轻易撤回的操作统一用警示红。
    danger:bool,
    checked:bool,
}

impl Entry {
    fn action(title:String,command:Command)->Self {
        Self { title,command:Some(Selection::Organize(command)),children:Vec::new(),bitmap:None,swatch:None,separator:false,danger:false,checked:false }
    }
    fn page(title:&str,children:Vec<Entry>)->Self {
        Self { title:title.into(),command:None,children,bitmap:None,swatch:None,separator:false,danger:false,checked:false }
    }
    fn split(mut self)->Self { self.separator=true; self }
    fn warn(mut self)->Self { self.danger=true; self }
}

/// 时区菜单的一行。标题已含 UTC 偏移与该时区当前时刻。
pub(in crate::window::workspace) struct ZoneRow { pub title:String,pub key:String,pub checked:bool }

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
    /// 鼠标打开时不预选第 0 行；按过方向键后才画键盘选中条。
    keyboard:bool,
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

/// 测试用：当前弹出菜单的标题与各行（文字、是否警示红）。
#[cfg(test)]
pub(in crate::window::workspace) fn shown()->Option<(String,Vec<(String,bool)>)> {
    MENU.with_borrow(|m|m.as_ref().map(|m|(m.caption.clone(),m.entries.iter().map(|e|(e.title.clone(),e.danger)).collect())))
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
            Key::Group(id)=>(b.shelf.deck.groups().find(|g|&g.id==id).map(|g|shelf::group_label(&g.name)).unwrap_or(crate::language::tr("分组","Group")),None),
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
        let stale=access(|b|b.shelf.by_id.get(&path).map_or(0,|&i|b.list[i].prunable)).unwrap_or(0);
        if stale>0 {
            use crate::language::tr;
            let title=format!("{}{stale}{}",tr("发现 ",""),tr(" 个悬空工作树"," stale worktrees"));
            let hints=[tr("先在主仓库预览","Preview in main repo"),"git worktree prune -n",tr("核对后再手动清理","Review before removal")];
            entries.insert(0,Entry::page(&title,hints.into_iter().map(|s|Entry::page(s,Vec::new())).collect()));
        }
        let mut colors=Vec::new();
        for (i,(tone,name)) in std::iter::once((0,crate::language::tr("自动区分","Automatic"))).chain(view::COLORS).enumerate() {
            let value=i.checked_sub(1);
            let name=value.map_or(name,|j|crate::language::tr(name,["Sky","Grass","Pink","Amber","Lilac","Teal","Orange","Indigo","Magenta","Lime"][j]));
            let mut entry=Entry::action(name.into(),Command::Color(path.clone(),value));
            entry.swatch=value.map(|_|view::shown_tone(tone));
            entry.checked=selected==value;
            colors.push(entry);
        }
        let pos=entries.iter().position(|e|matches!(e.command,Some(Selection::Organize(Command::Rename(_))))).map_or(entries.len(),|i|i+1);
        let (current,tone)=access(|b|(b.shelf.icons.get(&path).cloned().unwrap_or_default(),view::project_tone(&path,b.shelf.colors.get(&path)))).unwrap_or_default();
        let icons=std::iter::once(("",crate::language::tr("恢复首字母","Use initials"))).chain(view::icons::choices()).map(|(name,label)|{
            // 英文界面显示首字母大写的名称，不直接露出存储用的小写键名。
            let label:String=if name.is_empty() || !crate::language::is_en() { label.into() } else { name[..1].to_uppercase()+&name[1..] };
            let mut entry=Entry::action(label,Command::Icon(path.clone(),name.into()));
            if !name.is_empty() { entry.swatch=Some(tone); }
            entry.checked=name==current;
            entry
        }).collect();
        entries.insert(pos,Entry::page(crate::language::tr("项目标记色","Project color"),colors));
        entries.insert(pos,Entry::page(crate::language::tr("项目图标","Project icon"),icons));
        if !groups.is_empty() { entries.push(Entry::page(crate::language::tr("移入分组","Move to group"),groups)); }
    }
    show(parent,gfx,fonts,caption,entries,point,scale,WIDTH_MENU)
}

pub(in crate::window::workspace) fn handoff_menu(source:HWND,caption:String,options:Vec<handoff::OptionRow>)->Result<()> {
    let mut entries=Vec::new();
    for mut row in options {
        if let Some((_,action))=row.actions.pop() {
            entries.push(Entry { title:row.title.clone(),command:Some(Selection::Deliver(action)),children:vec![],bitmap:None,swatch:None,separator:false,danger:false,checked:false });
        }
        let children:Vec<Entry>=row.actions.into_iter().map(|(title,action)|Entry {
            title:title.into(),command:Some(Selection::Deliver(action)),children:Vec::new(),bitmap:None,swatch:None,separator:false,danger:false,checked:false,
        }).collect();
        if children.is_empty() { entries.push(Entry::page(&row.title,children)); }
        else { entries.push(Entry::page(&format!("{} · {}",crate::language::tr("附上要求","Add instructions"),row.title),children)); }
    }
    pane_menu(source,caption,entries,316.)
}

pub(in crate::window::workspace) fn relay_menu(source:HWND,caption:String,rows:Vec<relay::Row>)->Result<()> {
    fn entry(row:relay::Row)->Entry {
        Entry {title:row.title,command:row.command.map(Selection::Relay),children:row.children.into_iter().map(entry).collect(),bitmap:None,swatch:None,separator:false,danger:false,checked:false}
    }
    pane_menu(source,caption,rows.into_iter().map(entry).collect(),408.)
}

fn application_rows(owner:HWND,apps:&links::Options,item:Option<&links::Item>,icons:&[Option<ID2D1Bitmap1>])->Vec<Entry> {
    use crate::language::tr;
    use open_with::Rule;
    let rule=|cmd|Selection::Rule(owner,apps.ext.clone(),cmd);
    let mut rows=Vec::new();
    for (i,app) in apps.choices.iter().enumerate() {
        let command=match item {
            Some(item)=>Selection::Link(item.clone(),links::Action::Once(app.program.clone())),
            None=>rule(Rule::Set(app.program.clone())),
        };
        let mut row=Entry::page(&app.name,vec![]);
        row.command=Some(command);
        row.checked=apps.checked==Some(i);
        row.bitmap=icons.get(i).cloned().flatten();
        rows.push(row);
    }
    if item.is_none() {
        let mut reset=Entry::page(tr("恢复跟随系统","Follow system default"),vec![]);
        reset.command=Some(rule(Rule::Reset));
        rows.push(reset);
    }
    if !apps.restricted {
        let mut other=Entry::page(tr("选择其他应用…","Choose another app…"),vec![]);
        other.command=Some(match item {
            Some(item)=>Selection::Link(item.clone(),links::Action::Choose),
            None=>rule(Rule::Browse),
        });
        rows.push(other);
    }
    rows
}

pub(super) fn rule_menu(owner:HWND,ext:&str,x:f32,y:f32)->Result<()> {
    dismiss();
    let Some((gfx,fonts))=access(|b|(b.gfx.clone(),b.fonts.clone())) else { return Ok(()) };
    let scale=unsafe { GetDpiForWindow(owner) } as f32/96.;
    let apps=links::options(Path::new(&format!("file{ext}")),None,true);
    let icons=apps.choices.iter().map(|app|app.bitmap(&gfx,scale)).collect::<Vec<_>>();
    show(owner,gfx,fonts,ext.into(),application_rows(owner,&apps,None,&icons),(x,y),scale,320.)
}

pub(in crate::window) fn link_menu(item:links::Item,mut point:POINT)->Result<()> {
    use crate::language::tr;
    dismiss();
    let source=item.panel.unwrap_or(item.hwnd);
    let Some((gfx,fonts))=with_app(item.hwnd,|a|(a.gfx.clone(),a.fonts.clone())) else { return Ok(()) };
    let scale=unsafe { GetDpiForWindow(source) } as f32/96.;
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut point)); }
    let mut entries=Vec::new();
    for (title,action) in item.options() {
        if action==links::Action::Copy && let Some(apps)=item.applications() {
            let icons=apps.choices.iter().map(|app|app.bitmap(&gfx,scale)).collect::<Vec<_>>();
            entries.push(Entry::page(tr("打开方式","Open with"),application_rows(parent,&apps,Some(&item),&icons)));
            if !apps.ext.is_empty() {
                let title=tr("设为 {} 默认软件","Set default for {}").replace("{}",&apps.ext);
                entries.push(Entry::page(&title,application_rows(parent,&apps,None,&icons)));
            }
        }
        entries.push(Entry { title:title.into(),command:Some(Selection::Link(item.clone(),action)),children:Vec::new(),bitmap:None,swatch:None,separator:false,danger:false,checked:false });
    }
    show(parent,gfx,fonts,item.title(),entries,(point.x as f32/scale,point.y as f32/scale),scale,310.)
}

fn entry(title:impl Into<String>,action:Action,checked:bool)->Entry {
    Entry { title:title.into(),command:Some(Selection::Settings(action)),children:vec![],bitmap:None,swatch:None,separator:false,danger:false,checked }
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
    let mut rows=[(crate::language::tr("全部提醒","All alerts"),Reminders::All),(crate::language::tr("仅重要提醒","Important only"),Reminders::Important),(crate::language::tr("静默","Mute"),Reminders::Mute)].into_iter()
        .map(|(title,m)|entry(title,Action::Reminder(m),mode==m)).collect::<Vec<_>>();
    rows.push(entry(crate::language::tr("提示音","Sound"),Action::Sound,!silent));
    options(crate::language::tr("提醒方式","Notifications"),rows,210.)
}

/// 窄侧栏会话页把归属范围与归档开关收进一个菜单，勾选状态即当前筛选。
pub(super) fn chat_filters()->Result<()> {
    use crate::language::tr;
    let Some(rows)=access(|b|{
        let mut rows=feed::Scope::ALL.into_iter().map(|s|entry(s.label(),Action::ChatScope(s),b.feed.scope==s)).collect::<Vec<_>>();
        rows.push(entry(tr("查看已归档","Show archived"),Action::ChatFilter(library::ChatButton::Archive),b.feed.archived).split());
        rows
    }) else { return Ok(()) };
    options(tr("会话筛选","Chat filters"),rows,200.)
}

pub(super) fn editors()->Result<()> {
    let list=access(|b|{
        let mut editors=b.editors.clone();
        editors.sort_by_key(|&ed|ed!=b.shelf.editor);
        editors.into_iter().enumerate().map(|(i,ed)|entry(ed.label(),if i==0 { Action::OpenEditor } else { Action::Editor(ed) },i==0)).collect()
    }).unwrap_or_default();
    options(crate::language::tr("编辑器","Editor"),list,190.)
}

pub(super) fn roots()->Result<()> {
    use crate::language::tr;
    let mut rows=vec![entry(tr("＋ 添加根目录","Add root"),Action::AddRoot,false)];
    for dir in access(|b|b.shelf.roots.clone()).unwrap_or_default() {
        let path=dir.display().to_string();
        rows.push(Entry::page(&path,vec![entry(tr("确认停止扫描此目录","Stop scanning this folder"),Action::Forget(dir),false).warn()]));
    }
    options(tr("项目根目录","Project folders"),rows,520.)
}

pub(super) fn settings()->Result<()> {
    use crate::language::{is_en,tr};
    let large=SIZE.get().body>METRICS.body;
    let theme=PAL.theme();
    let system=follows_system();
    let preferred=access(|b|b.shelf.editor).unwrap_or_default();
    let mut editors=links::installed();
    access(|b|b.editors=editors.clone());
    if editors.is_empty() { editors.push(Editor::Notepad); }
    let checked=if editors.contains(&preferred) { preferred } else { editors[0] };
    let entries=vec![entry(tr("打开目录","Open folder"),Action::Pick,false),entry(tr("＋ 添加根目录","Add root"),Action::AddRoot,false),
        entry(tr("项目根目录 ›","Project folders ›"),Action::Roots,false),
        entry(tr("复制当前路径","Copy current path"),Action::Copy,false),
        entry(tr("刷新工作树","Refresh worktrees"),Action::Refresh,false),
        entry(tr("双屏 / 合屏","Displays"),Action::Displays,false).split(),
        Entry::page(tr("主题","Theme"),[
            (Theme::Warm,tr("暖炭橙黑","Warm charcoal")),
            (Theme::Ink,tr("深墨青蓝","Midnight teal")),
            (Theme::Paper,tr("暖纸浅色","Warm paper")),
        ].into_iter().map(|(t,label)|entry(label,Action::Appearance(t,large),!system && theme==t)).chain([entry(tr("跟随系统","System"),Action::SystemTheme,system)]).collect()),
        Entry::page(tr("字号","Font size"),vec![
            entry(tr("标准","Standard"),Action::FontSize(false),!large),
            entry(tr("偏大","Large"),Action::FontSize(true),large)]),
        Entry::page(tr("阅读字体","Reading font"),vec![
            entry(tr("阅读双字体（默认）","Prose + mono (default)"),Action::ReadingFont(true),crate::style::PROSE.get()),
            entry(tr("纯等宽","Mono only"),Action::ReadingFont(false),!crate::style::PROSE.get())]),
        Entry::page("语言 / Language",vec![entry("中文 / Chinese",Action::Language(false),!is_en()),entry("English",Action::Language(true),is_en())]),
        entry(tr("复制诊断摘要","Copy diagnostics"),Action::Diagnostics,false).split(),
        Entry::page(tr("默认代码编辑器","Default code editor"),editors.into_iter().map(|ed|entry(ed.label(),Action::DefaultEditor(ed),ed==checked)).collect()),
        entry(tr("默认打开方式…","Default apps…"),Action::OpenWith,false),
        entry(tr("默认立即调整","Steer by default"),Action::DefaultRedirect(!redirect()),redirect()),
        // 阶段 1 规则 6：全局统一的自动归档，按最近活动时间对所有项目、所有主会话生效。
        Entry::page(tr("自动归档","Auto-archive"),restore::catalog::PERIODS.into_iter().map(|days|{
            let title=if days==0 { tr("关闭（仅手动）","Off (manual only)").to_owned() }
                else if crate::language::is_en() { format!("After {days} day{} without activity",if days==1 { "" } else { "s" }) }
                else { format!("{days} 天无活动后") };
            entry(title,Action::AutoArchive(days),archive_days()==days)
        }).collect()),
        entry(tr("彻底退出（停止全部后台任务）","Quit and stop all tasks"),Action::Shutdown,false).split().warn()];
    options(tr("设置","Settings"),entries,310.)
}

fn root_path(row:&Entry)->Option<&Path> {
    if let Some(Selection::Settings(Action::Forget(dir)))=row.children.first()?.command.as_ref() { Some(dir) } else { None }
}

/// 抬头只给一行：放不下时从开头省略，保住能认出目录的尾部。
fn path_head(path:&str,width:f32,fonts:&Fonts)->String {
    keep_tail(path,|s|text_width(fonts,&fonts.single,s)<=width-2.)
}

fn keep_tail(text:&str,fits:impl Fn(&str)->bool)->String {
    if fits(text) { return text.into() }
    let chars=text.chars().collect::<Vec<_>>();
    let clip=|n:usize|format!("…{}",chars[chars.len()-n..].iter().collect::<String>());
    let (mut low,mut high)=(0,chars.len());
    while low<high {
        let n=(low+high).div_ceil(2);
        if fits(&clip(n)) { low=n; } else { high=n-1; }
    }
    clip(low)
}

#[test]
fn long_scan_paths_stay_on_one_line_and_keep_their_tail() {
    let fonts=crate::style::Fonts::from_metrics(crate::style::Metrics::for_size(true)).unwrap();
    let path=format!("C:\\{}\\deckline-project",["very-long-folder-name";12].join("\\"));
    let head=path_head(&path,214.,&fonts);
    assert!(head.starts_with('…') && head.ends_with("deckline-project"),"{head}");
    assert!(text_width(&fonts,&fonts.single,&head)<=212.);
    let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
    unsafe {
        let layout=fonts.dw.CreateTextLayout(&head.encode_utf16().collect::<Vec<_>>(),&fonts.single,214.,38.).unwrap();
        layout.GetMetrics(&mut m).unwrap();
    }
    assert_eq!(m.lineCount,1);
    assert_eq!(keep_tail("C:\\a",|_|true),"C:\\a");
    assert_eq!(keep_tail("abcdef",|s|s.chars().count()<=4),"…def");
}

fn root_label(dir:&Path,width:f32,fonts:&Fonts)->String {
    let fits=|s:&str|unsafe {
        let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        fonts.dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),&fonts.single,100000.,30.)
            .and_then(|layout|layout.GetMetrics(&mut m)).is_ok() && m.width<=width-2.
    };
    let path=dir.display().to_string();
    let name=projects::name(dir);
    let full=format!("{name} · {path}");
    if fits(&full) { return full }
    let chars=path.chars().collect::<Vec<_>>();
    let clip=|n:usize|format!("{name} · {}…{}",chars[..n/2].iter().collect::<String>(),chars[chars.len()-n.div_ceil(2)..].iter().collect::<String>());
    let (mut low,mut high)=(0,chars.len());
    while low<high {
        let n=(low+high).div_ceil(2);
        if fits(&clip(n)) { low=n; } else { high=n-1; }
    }
    clip(low)
}

pub(in crate::window) fn source_menu(source:HWND,key:u64)->Result<()> {
    use crate::language::tr;
    let entries=[(true,tr("任务改动","Task diff")),(false,tr("工作区改动","Workspace changes"))].into_iter()
        .map(|(turn,label)|Entry { title:label.into(),command:Some(Selection::Source(source,key,turn)),children:vec![],bitmap:None,swatch:None,separator:false,danger:false,checked:false }).collect();
    pane_menu(source,tr("改动来源","Diff source").into(),entries,226.)
}

/// 规则 14：正文选区的轻量右键菜单。只有三项，标题写明不影响主任务。
pub(in crate::window) fn text_menu(source:HWND,key:u64,text:String,lp:LPARAM)->Result<()> {
    use crate::language::tr;
    dismiss();
    let Some((gfx,fonts,scale))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale)) else { return Ok(()) };
    let entries=text_entries(source,key,&text);
    let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut pt)); }
    show(parent,gfx,fonts,tr("选中文字","Selection").into(),entries,(pt.x as f32/scale,pt.y as f32/scale),scale,if crate::language::is_en() { 220. } else { 196. })
}

fn text_entries(source:HWND,key:u64,text:&str)->Vec<Entry> {
    use crate::window::btw::TextAction::*;
    use crate::language::tr;
    [(tr("顺便问 BTW","Ask BTW"),Btw),(tr("复制","Copy"),Copy),(tr("引用到草稿","Quote into draft"),Quote)].into_iter()
        .map(|(title,action)|Entry { title:title.into(),command:Some(Selection::Text(source,key,action,text.to_string())),children:vec![],bitmap:None,swatch:None,separator:false,danger:false,checked:false }).collect()
}

/// 测试用：菜单的标题与动作顺序。
#[cfg(test)]
pub(in crate::window) fn text_menu_rows(source:HWND,key:u64,text:&str)->Vec<(String,crate::window::btw::TextAction)> {
    text_entries(source,key,text).into_iter().filter_map(|e|match e.command { Some(Selection::Text(_,_,a,_))=>Some((e.title,a)),_=>None }).collect()
}

/// 测试用：按菜单项执行，与真实点击走同一分支。
#[cfg(test)]
pub(in crate::window) fn run_text(source:HWND,key:u64,action:crate::window::btw::TextAction,text:String) { apply_text(source,key,action,text) }

fn apply_text(source:HWND,key:u64,action:crate::window::btw::TextAction,text:String) {
    with_app(source,|a|{
        if a.chat.key!=key || !a.chat.active {
            a.info=crate::language::tr("会话已切换，未操作","Chat changed. Nothing done.").into();
            return
        }
        a.text_action(action,text);
    });
    unsafe { let _=InvalidateRect(Some(source),None,false); }
}

pub(in crate::window) fn close_menu(source:HWND,key:u64,lp:LPARAM)->Result<()> {
    use sessions::Close::*;
    use crate::language::tr;
    let Some((gfx,fonts,scale,folded))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale,a.folded_previews())) else { return Ok(()) };
    // 整理页签只收起或关闭标签：不停止任务，不删除历史。停止任务和删除历史不在此菜单。
    let mut entries=[(tr("关闭当前","Close tab"),Current),(tr("关闭其他","Close other tabs"),Others),(tr("关闭左侧","Close tabs to the left"),Left),(tr("关闭右侧","Close tabs to the right"),Right),
        (tr("关闭已完成","Close finished tabs"),Done),(tr("收起全部协作预览","Fold all team previews"),Fold)].into_iter()
        .map(|(title,cmd)|Entry { title:title.into(),command:Some(Selection::Close(source,key,cmd)),children:vec![],bitmap:None,swatch:None,separator:cmd==Done,danger:matches!(cmd,Others),checked:false }).collect::<Vec<_>>();
    if !folded.is_empty() {
        let rows=folded.into_iter().map(|(target,title)|Entry { title,command:Some(Selection::Close(source,target,Reopen)),children:vec![],bitmap:None,swatch:None,separator:false,danger:false,checked:false }).collect();
        entries.push(Entry::page(tr("重新打开已收起的协作记录","Reopen folded team chats"),rows));
    }
    if let Some((marks,turn,archive))=with_app(source,|a|(0..=a.sessions.others.len()).map(|i|a.slot(i)).find(|c|c.key==key && !c.relay.background()).map(|c|(c.marks.clone(),c.turn,library::archivable(a,c)))).flatten() {
        let target=Target {pane:source,session:key,turn,request:None};
        let first=entries.len();
        // 阶段 1 规则 2：临时会话与空白页签不进长期列表，菜单里不给「归档」。
        let mut edits=vec![(tr("重命名","Rename"),library::Edit::Name),
            (if marks.pinned { tr("取消置顶","Unpin") } else { tr("置顶","Pin") },library::Edit::Pin(!marks.pinned))];
        if archive || marks.archived { edits.push((if marks.archived { tr("移出归档","Unarchive") } else { tr("归档","Archive") },library::Edit::Archive(!marks.archived))); }
        for (label,cmd) in edits {
            entries.push(Entry { title:label.into(),command:Some(Selection::Session(target,cmd)),children:vec![],bitmap:None,swatch:None,separator:entries.len()==first,danger:false,checked:false });
        }
    }
    let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut pt)); }
    show(parent,gfx,fonts,tr("整理页签 · 不停止任务，不删历史","Tidy tabs · Tasks keep running, history kept").into(),entries,(pt.x as f32/scale,pt.y as f32/scale),scale,if crate::language::is_en() { 300. } else { 252. })
}

enum TabCommand {
    Add(&'static str,sessions::Mode),Access(Permission),History,ClaudeHistory,
}

pub(in crate::window::workspace) fn tab_menu(source:HWND,permission:bool,x:f32)->Result<()> {
    use sessions::Mode;
    dismiss();
    use crate::language::tr;
    let Some((gfx,fonts,scale,key,width,current,agent))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale,a.chat.key,a.size.0,a.chat.mode(),a.chat.agent())) else { return Ok(()) };
    let entry=|title:String,cmd,checked|Entry { title,command:Some(Selection::Tab(source,key,cmd)),children:Vec::new(),bitmap:None,swatch:None,separator:false,danger:false,checked };
    let modes=[Permission::Read,Permission::Review,Permission::Full];
    let label=|p:Permission,agent:&str|format!("{} · {}",p.label(),p.hint(agent));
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
            rows.push(Entry::page(&format!("{agent} · {status}"),options));
        }
        rows.push(entry(crate::language::tr("Codex 工作区历史","Codex history").into(),TabCommand::History,false));
        rows.push(entry(crate::language::tr("Claude 已保存会话","Claude history").into(),TabCommand::ClaudeHistory,false));
        (tr("新建对话","New chat").into(),rows)
    };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    let mut point=POINT { x:(x*scale).min(width as f32-244.*scale).max(0.) as i32,y:(if permission { with_app(source,|a|a.header_height()).unwrap_or(HEADER) } else { tabs::TOP }*scale) as i32 };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut point)); }
    show(parent,gfx,fonts,caption,entries,(point.x as f32/scale,point.y as f32/scale),scale,if crate::language::is_en() { 462. } else { 350. })
}

fn pane_menu(source:HWND,caption:String,entries:Vec<Entry>,menu_width:f32)->Result<()> {
    dismiss();
    let Some((gfx,fonts,scale,width))=with_app(source,|a|(a.gfx.clone(),a.fonts.clone(),a.scale,a.size.0)) else { return Ok(()) };
    let parent=unsafe { GetAncestor(source,GA_ROOT) };
    let mut point=POINT { x:(width as i32-((14.+menu_width)*scale) as i32).max(0),y:(with_app(source,|a|a.header_height()).unwrap_or(HEADER)*scale) as i32 };
    unsafe { MapWindowPoints(Some(source),Some(parent),std::slice::from_mut(&mut point)); }
    show(parent,gfx,fonts,caption,entries,(point.x as f32/scale,point.y as f32/scale),scale,menu_width)
}

pub(super) fn session_menu(target:Target,point:(f32,f32),rows:Vec<(&str,library::Edit)>)->Result<()> {
    dismiss();
    let Some((parent,gfx,fonts,scale))=access(|b|(unsafe { GetAncestor(b.hwnd,GA_ROOT) },b.gfx.clone(),b.fonts.clone(),b.scale)) else { return Ok(()) };
    let mut entries:Vec<Entry>=rows.into_iter().map(|(label,cmd)|Entry {
        title:label.into(),command:Some(Selection::Session(target,cmd)),children:Vec::new(),bitmap:None,swatch:None,separator:false,danger:false,checked:false,
    }).collect();
    // 阶段 1 规则 5：删除要在子菜单里再点一次确认，写明不删除 CLI 原始记录。
    entries.push(Entry::page(crate::language::tr("删除会话…","Delete chat…"),vec![Entry {
        title:crate::language::tr("确认删除 · 保留 CLI 原始记录","Delete · keep CLI files").into(),command:Some(Selection::Session(target,library::Edit::Delete)),
        children:Vec::new(),bitmap:None,swatch:None,separator:false,danger:true,checked:false,
    }]).split());
    show(parent,gfx,fonts,crate::language::tr("整理会话","Manage chat").into(),entries,point,scale,184.)
}

/// 标题栏时钟的时区菜单。常用时区在首页，其余按 UTC 偏移排在「全部时区」子页。
pub(in crate::window::workspace) fn zone_menu(bar:HWND,common:Vec<ZoneRow>,all:Vec<ZoneRow>,point:POINT)->Result<()> {
    dismiss();
    let Some((gfx,fonts))=access(|b|(b.gfx.clone(),b.fonts.clone())) else { return Ok(()) };
    let parent=unsafe { GetAncestor(bar,GA_ROOT) };
    let scale=unsafe { GetDpiForWindow(parent) } as f32/96.;
    let row=|z:ZoneRow|{
        let mut e=Entry::page(&z.title,Vec::new());
        e.command=Some(Selection::Zone(bar,z.key));
        e.checked=z.checked;
        e
    };
    let mut entries:Vec<Entry>=common.into_iter().map(row).collect();
    let browse=all.iter().any(|z|z.checked) && !entries.iter().any(|e|e.checked);
    let mut page=Entry::page(crate::language::tr("全部时区","All time zones"),all.into_iter().map(row).collect()).split();
    if browse { page.title=format!("{} ✓",page.title); }
    entries.push(page);
    let mut pt=point;
    unsafe { MapWindowPoints(Some(bar),Some(parent),std::slice::from_mut(&mut pt)); }
    show(parent,gfx,fonts,crate::language::tr("时钟时区","Clock time zone").into(),entries,(pt.x as f32/scale,pt.y as f32/scale),scale,300.)
}

/// 还有评论未入草稿时的退出确认：工作台自绘的主题弹层，居中在主窗上方三分之一处。
/// 点外部、Esc 或「返回审阅」都只关闭弹层；选「仍要退出」后按原消息重新关闭。
pub(in crate::window::workspace) fn exit_menu(frame:HWND,msg:u32,wp:usize)->Result<()> {
    use crate::language::tr;
    dismiss();
    let Some((gfx,fonts))=access(|b|(b.gfx.clone(),b.fonts.clone())) else { return Ok(()) };
    let scale=unsafe { GetDpiForWindow(frame) }.max(96) as f32/96.;
    let mut r=RECT::default();
    unsafe { GetClientRect(frame,&mut r)?; }
    let caption=tr("还有评论未入草稿，退出吗？","Some comments are not in a draft. Exit?");
    let entries=vec![
        Entry { title:tr("返回继续审阅","Keep reviewing").into(),command:Some(Selection::Exit(frame,msg,wp,false)),children:vec![],bitmap:None,swatch:None,separator:false,danger:false,checked:false },
        Entry { title:tr("仍要退出工作台","Exit anyway").into(),command:Some(Selection::Exit(frame,msg,wp,true)),children:vec![],bitmap:None,swatch:None,separator:true,danger:true,checked:false },
    ];
    let width=fit_width(&fonts,caption,&entries,300.);
    let point=(((r.right as f32/scale-width)/2.).max(0.),(r.bottom as f32/scale/3.).max(0.));
    show(frame,gfx,fonts,caption.into(),entries,point,scale,width)
}

fn show(parent:HWND,gfx:Rc<Gfx>,fonts:Rc<Fonts>,caption:String,entries:Vec<Entry>,point:(f32,f32),scale:f32,width:f32)->Result<()> {
    if entries.is_empty() { return Ok(()) }
    unsafe {
        let mut r=RECT::default();
        GetClientRect(parent,&mut r)?;
        let capacity=(((r.bottom as f32/scale-FIRST-3.*MARGIN)/STEP).floor() as usize).clamp(1,MAX_ROWS);
        let width=fit_width(&fonts,&caption,&entries,width).min((r.right as f32/scale-12.).max(1.));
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
        let m=Menu {hwnd,focus:GetFocus(),gfx,fonts,surface,scale,width,caption,entries,capacity,page:None,selected:0,hover:None,first:0,keyboard:false,wheel:Default::default(),motion:Default::default()};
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
            let room=width-indent-12.;
            p.line(indent,8.,room,&path_head(&path.display().to_string(),room,&self.fonts),&self.fonts.single,PAL.text);
        } else if let Some(i)=self.page {
            p.line(36.,10.,width-48.,&self.entries[i].title,&self.fonts.single_bold,PAL.text);
        } else { p.line(17.,11.,width-31.,&self.caption,&self.fonts.single_bold,PAL.text); }
        if self.page.is_some() { p.label(16.,9.,19.,"‹",&self.fonts.project,if back { PAL.text } else { PAL.muted }); }
        p.fill(14.,39.,width-28.,1.,PAL.edge);
        for (slot,e) in rows.iter().skip(self.first).take(self.capacity).enumerate() {
            let y=FIRST+slot as f32*STEP;
            let active=self.keyboard && self.hover.is_none() && slot+self.first==self.selected;
            if e.separator && slot>0 { p.fill(14.,y-1.,width-28.,1.,PAL.line); }
            let hot=self.hover==Some(slot+self.first);
            if (active || hot) && (e.command.is_some() || !e.children.is_empty()) {
                p.round(7.,y,width-14.,STEP-1.,5.,self.motion.menu_color(active,hot));
            }
            let x=if self.page.is_some() { 10.*(1.-t) } else { 0. };
            if let (Some(c),Some(Selection::Organize(Command::Icon(_,name))))=(e.swatch,&e.command) {
                view::icons::menu_icon(&p,name,c,x+16.,y+STEP/2.,self.scale);
            } else if let Some(c)=e.swatch { p.round(x+17.,y+9.,13.,13.,5.,c); }
            if let Some(icon)=&e.bitmap {
                unsafe { dc.DrawBitmap(icon,Some(&rect(x+15.,y+7.,18.,18.)),1.,D2D1_INTERPOLATION_MODE_LINEAR,None,None); }
            }
            let left=if e.swatch.is_some() || e.bitmap.is_some() { 41. } else { 18. };
            let tone=if e.danger || matches!(e.command,Some(Selection::Organize(Command::Split(_)))) { PAL.neg } else if e.checked { PAL.text }
                else if e.children.is_empty() && e.command.is_none() { PAL.muted } else { PAL.text };
            if root_path(e).is_some() {
                p.paragraph(rect(x+left,y,width-left-34.,STEP),&e.title,&self.fonts.single,tone);
            } else { p.label(x+left,y+5.,width-left-34.,&e.title,&self.fonts.project,tone); }
            if !e.children.is_empty() { p.chevron(width-24.,y+16.,0.,if hot { blend(PAL.muted,PAL.text,self.motion.hover_ease()) } else { PAL.muted }); }
            if e.checked { p.line(width-33.,y+5.,24.,"✓",&self.fonts.single_bold,PAL.text); }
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
                self.keyboard=true;
                self.selected=if key==38 { self.first+self.capacity-1 } else { self.first };
                return None
            }
            WM_KEYDOWN if matches!(key,38|40) && !self.keyboard=>{
                // 首次按方向键只亮出当前行，不跳过第 0 行。
                self.keyboard=true;
                self.first=visible(self.first,self.selected,self.capacity);
                return None
            }
            WM_KEYDOWN if matches!(key,38|40)=>{
                self.selected=(self.selected+if key==38 { n-1 } else { 1 })%n;
                self.first=visible(self.first,self.selected,self.capacity);
                return None
            }
            // 退出确认要先明确选中一项，避免回车直接触发未高亮的首行。
            WM_KEYDOWN if key==13 && !self.keyboard && matches!(self.rows()[self.selected].command,Some(Selection::Exit(..)))=>return None,
            WM_KEYDOWN if matches!(key,13|39)=>{}
            WM_LBUTTONDOWN|WM_KEYDOWN if self.page.is_some() && (msg==WM_LBUTTONDOWN || matches!(key,27|37))=>{
                self.keyboard=msg==WM_KEYDOWN;
                let _=self.page(None);
                return None
            }
            _=>return None,
        }
        if !self.rows()[self.selected].children.is_empty() {
            self.keyboard=msg==WM_KEYDOWN;
            let _=self.page(Some(self.selected));
            return None
        }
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
                    let before=(m.page,m.first,m.selected,m.hover,m.keyboard);
                    let cmd=m.event(msg,wp,lp);
                    if m.hover!=before.3 {
                        let area=m.hover.map(|i|if i==BACK { [7.,4.,m.width-14.,32.] }
                            else { [7.,FIRST+(i-m.first) as f32*STEP,m.width-14.,STEP-1.] });
                        m.motion.hover(hwnd,area);
                    }
                    if before!=(m.page,m.first,m.selected,m.hover,m.keyboard) { let _=InvalidateRect(Some(hwnd),None,false); }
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
                        Selection::Source(source,key,turn)=>changes::select_source(source,key,turn,false),
                        Selection::Settings(action)=>run_action(action),
                        Selection::Tab(source,key,action)=>{
                            with_app(source,|a|{
                                if a.chat.key!=key || a.chat.loading || a.details.is_some() {
                                    a.info=crate::language::tr("会话已变化或正在加载，请稍后重试","Chat changed or loading. Try again.").into();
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
                        Selection::Rule(owner,ext,rule)=>open_with::apply(owner,ext,rule),
                        Selection::Organize(cmd)=>organize::apply(cmd),
                        Selection::Deliver(action)=>action.apply(),
                        Selection::Relay(action)=>action.apply(),
                        Selection::Zone(bar,key)=>{
                            set_clock_zone(key);
                            let _=InvalidateRect(Some(bar),None,false);
                        }
                        Selection::Text(source,key,action,text)=>apply_text(source,key,action,text),
                        Selection::Exit(frame,msg,wp,yes)=>if yes {
                            changes::allow_exit();
                            let _=PostMessageW(Some(frame),msg,WPARAM(wp),LPARAM(0));
                        },
                    }
                }
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
    }
    LRESULT(0)
}

#[test]
fn file_submenus_distinguish_once_default_reset_and_restricted() {
    use links::{Action as LinkAction,CLICKED};
    use open_with::Rule;
    unsafe { CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok().unwrap(); }
    let (frame,[left,_])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    let tmp=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&tmp.0).unwrap();
    let file=tmp.0.join("settings.txt");
    access(|b|b.shelf=Shelf::load_from(Some(file.clone())));
    for name in ["note.md","note.txt","test.cmd","test.lnk","test.ps1"] {
        std::fs::write(tmp.0.join(name),"").unwrap();
        left.inspect(|a|{
            a.directory=tmp.0.clone();
            let mut h=History::default();
            h.line(history::Kind::Text,name);
            a.reader=Reader::new(h);
        });
        left.draw();
        let y=left.inspect(|a|(81..180).find(|&y|a.reader.link_at(39.,y as f32).is_some()).unwrap()+3);
        let click=|hwnd,msg,x:i32,y:i32|unsafe {
            let scale=GetDpiForWindow(hwnd) as f32/96.;
            SendMessageW(hwnd,msg,None,Some(LPARAM((((y as f32*scale) as isize)<<16)|(x as f32*scale) as isize)));
        };
        let open=||{
            click(left.hwnd,WM_RBUTTONUP,39,y);
            MENU.with_borrow(|slot|{
                let menu=slot.as_ref().unwrap();
                let (once,save)=(&menu.entries[2].children,&menu.entries[3].children);
                let count=once.iter().filter(|r|matches!(r.command,Some(Selection::Link(_,LinkAction::Once(_))))).count();
                assert!(count>0);
                assert!(matches!(save[count].command,Some(Selection::Rule(_,_,Rule::Reset))));
                for i in 0..count {
                    assert_eq!(once[i].title,save[i].title);
                    assert!(matches!(save[i].command,Some(Selection::Rule(_,_,Rule::Set(_)))));
                }
                if links::restricted(&format!(".{}",name.split_once('.').unwrap().1)) {
                    assert_eq!((once.len(),save.len()),(count,count+1));
                    assert!(once.iter().all(|r|matches!(r.command,Some(Selection::Link(_,LinkAction::Once(Program::Editor(_)))))));
                } else {
                    assert!(matches!(once[count].command,Some(Selection::Link(_,LinkAction::Choose))));
                    assert!(matches!(save[count+1].command,Some(Selection::Rule(_,_,Rule::Browse))));
                }
                assert_eq!(once.iter().filter(|r|r.checked).count(),1);
                (menu.hwnd,count)
            })
        };
        let (menu,_)=open();
        click(menu,WM_LBUTTONDOWN,40,50+2*32);
        MENU.with_borrow(|slot|{
            let m=slot.as_ref().unwrap();
            assert_eq!(m.page,Some(2));
            m.draw().unwrap();
            eprintln!("{} {:?}",name,m.rows().iter().map(|e|(&e.title,e.checked,e.bitmap.is_some())).collect::<Vec<_>>());
        });
        click(menu,WM_LBUTTONDOWN,40,50);
        assert!(matches!(CLICKED.take(),Some((_,LinkAction::Once(Program::Editor(_)),_))));
        assert!(file_preferences(Path::new(name)).1.is_none());
        let (menu,_)=open();
        click(menu,WM_LBUTTONDOWN,40,50+3*32);
        click(menu,WM_LBUTTONDOWN,40,50);
        assert!(matches!(file_preferences(Path::new(name)).1,Some(Program::Editor(_))));
        assert!(!Shelf::load_from(Some(file.clone())).extensions.is_empty());
        let (menu,count)=open();
        click(menu,WM_LBUTTONDOWN,40,50+3*32);
        assert!(MENU.with_borrow(|s|s.as_ref().unwrap().rows()[0].checked));
        // 鼠标进入的子页不预选，第一下方向键只亮出第 0 行。
        for _ in 0..=count { unsafe { SendMessageW(menu,WM_KEYDOWN,Some(WPARAM(40)),None); } }
        unsafe { SendMessageW(menu,WM_KEYDOWN,Some(WPARAM(13)),None); }
        assert!(Shelf::load_from(Some(file.clone())).extensions.is_empty());
    }
    unsafe { CoUninitialize(); }
}
