//! 全部会话：开着的、已关闭的、已归档的都列在这里，不分项目和左右栏，选中就过去。
//! 标签、分栏或侧栏一时看不到某条会话时，从这里总能找回来，不用重启。
use super::*;
use crate::language::tr;
use crate::window::{agent_icon,workspace::restore::catalog};

const HEAD:f32=54.;
const FOOT:f32=30.;
const LEFT:f32=42.;
const REFRESH:usize=1;
fn row()->f32 { let m=SIZE.get(); ((m.project*1.55).ceil()+(m.small*1.55).ceil()+8.).max(52.) }

struct Item {
    key:u64,
    /// 开着的会话在哪。已关闭的没有。
    target:Option<Target>,
    agent:Agent,
    title:String,
    /// 用户最近说的一句话。
    last:String,
    place:String,
    state:(String,u32),
    asks:bool,
    /// 正看着的那条。
    here:bool,
    /// 协作专用会话：等确认或搜到时才列。
    peer:bool,
    activity:u64,
    words:String,
}

struct Finder {
    hwnd:HWND,
    parent:HWND,
    /// 打开前光标在哪，关掉时还回去。
    focus:HWND,
    query:edit::Edit,
    text:String,
    body:fulltext::Search,
    items:Vec<Item>,
    found:Vec<usize>,
    selected:usize,
    top:usize,
    hover:Option<usize>,
    wheel:crate::window::ListWheel,
    grip:Option<f32>,
    rows:usize,
    /// 没能过去的原因。
    failed:String,
    gfx:Rc<Gfx>,
    fonts:Rc<Fonts>,
    surface:Surface,
    scale:f32,
    width:f32,
    motion:motion::Motion,
}

thread_local! {
    static FINDER:RefCell<Option<Finder>>=const { RefCell::new(None) };
    /// 正在看的和在它之前看的那条。
    static LOOKED:Cell<[u64;2]>=const { Cell::new([0;2]) };
}

/// 用户正看着这条会话。
pub(in crate::window::workspace) fn looked(key:u64) { let [now,_]=LOOKED.get(); if now!=key { LOOKED.set([key,now]); } }

fn agent_of(name:&str)->Agent { Agent::ALL.into_iter().find(|a|a.name()==name).unwrap_or(Agent::ALL[0]) }

/// 所有会话，等确认的在最前，其余按最近活动从新到旧。空白标签不列，只有草稿的照列。
fn gather(b:&Sidebar)->Vec<Item> {
    let mut items=Vec::new();
    let mut open=std::collections::HashSet::new();
    let mut shown=std::collections::HashSet::new();
    let here=panes::focus().and_then(|(p,_)|with_app(p.hwnd,|a|a.chat.key));
    let place=|dir:&Path,agent:&str,number:u32|{
        let name=b.labels.get(dir).cloned().unwrap_or_else(||projects::name(dir));
        let lost=if b.in_scope(dir).1 { format!("{} · ",tr("失效目录","Missing folder")) } else { String::new() };
        format!("{agent} #{number} · {lost}{name}")
    };
    let clip=|s:&str|s.lines().find(|s|!s.trim().is_empty()).unwrap_or("").trim().chars().take(120).collect::<String>();
    DESKS.with_borrow(|ds|for desk in ds {
        for cell in &desk.apps {
            let Ok(a)=cell.try_borrow() else { continue };
            for i in 0..=a.sessions.others.len() {
                let c=a.slot(i);
                let id=catalog::session_id(c);
                if !id.is_empty() { open.insert((key(&desk.dir),c.agent(),id)); }
                if !a.filled(c) && !a.has_unsent(c) { continue }
                let peer=c.relay.background();
                let kind=c.display(a.slot_draft(c));
                let target=Target::display(a.hwnd,c,kind);
                if !peer && let Change::Request(k,_)=kind { shown.insert(k); }
                let place=place(&desk.dir,c.agent(),c.number);
                let (title,last)=(clip(a.slot_title(c)),clip(a.last_words(c)));
                items.push(Item {
                    key:c.key,target:Some(target),agent:agent_of(c.agent()),state:(kind.label().0.into(),kind.label().1),asks:kind.priority()==0,here:here==Some(c.key),
                    peer,activity:c.activity.get(),words:format!("{title} {last} {place} {}",c.relay.task_number().unwrap_or_default()).to_lowercase(),title,last,place,
                });
            }
        }
    });
    catalog::each(|e|{
        if open.contains(&(key(&e.space),e.agent.as_str(),e.id.clone())) { return }
        let agent=agent_of(&e.agent);
        let place=place(&e.space,agent.name(),e.number);
        let (title,last)=(clip(if e.marks.name.is_empty() { &e.title } else { &e.marks.name }),clip(&e.last));
        items.push(Item {
            key:e.key,target:None,agent,state:(if e.marks.archived { tr("已归档","Archived") } else { tr("已关闭","Closed") }.into(),PAL.muted),asks:false,here:false,peer:false,
            activity:e.activity,words:format!("{title} {last} {place}").to_lowercase(),title,last,place,
        });
    });
    // 队友等的那次确认，主会话那一行已经替它列出来了。
    for i in &mut items { if i.peer && i.target.and_then(|t|t.request).is_some_and(|k|shown.contains(&k)) { i.asks=false; } }
    items.sort_by_key(|i|(!i.asks,std::cmp::Reverse(i.activity)));
    items
}

pub(super) fn restyle(fonts:&Rc<Fonts>) {
    // 字号变了行高也变，关掉重开最省事。
    if FINDER.with_borrow(|s|s.as_ref().is_some_and(|f|!Rc::ptr_eq(&f.fonts,fonts))) { dismiss(); }
}

pub(in crate::window::workspace) fn dismiss() {
    if let Some(f)=FINDER.with_borrow_mut(Option::take) {
        unsafe {
            let restore=[f.hwnd,f.query.hwnd].contains(&GetFocus());
            let _=DestroyWindow(f.hwnd);
            if restore && IsWindowVisible(f.focus).as_bool() { let _=SetFocus(Some(f.focus)); }
        }
    }
}

pub(in crate::window::workspace) fn input(msg:&MSG)->bool {
    if !matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_NCLBUTTONDOWN|WM_MOUSEWHEEL|WM_KEYDOWN|WM_SYSKEYDOWN) { return false }
    let Some((popup,edit))=FINDER.with_borrow(|s|s.as_ref().map(|f|(f.hwnd,f.query.hwnd))) else { return false };
    unsafe {
        if msg.message==WM_MOUSEWHEEL {
            let hit=WindowFromPoint(msg.pt);
            if hit!=popup && hit!=edit { return false }
            SendMessageW(popup,WM_MOUSEWHEEL,Some(msg.wParam),None);
            return true
        }
        if msg.hwnd!=popup && msg.hwnd!=edit || matches!(msg.message,WM_NCLBUTTONDOWN|WM_SYSKEYDOWN) {
            dismiss();
            return matches!(msg.message,WM_LBUTTONDOWN|WM_RBUTTONDOWN)
        }
        if msg.message!=WM_KEYDOWN || msg.hwnd==edit && commands::composing(edit) { return false }
        let ctrl=GetKeyState(VK_CONTROL.0 as i32)<0;
        match msg.wParam.0 {
            13 if msg.lParam.0&(1<<30)!=0 || ctrl=>{}
            13|27|38|40|33|34=>{ SendMessageW(popup,WM_KEYDOWN,Some(msg.wParam),None); }
            // 再按一次 Ctrl+P 往下选一条。
            0x50 if ctrl=>{ SendMessageW(popup,WM_KEYDOWN,Some(WPARAM(40)),None); }
            0x41 if ctrl=>{ SendMessageW(edit,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); }
            _=>return false,
        }
    }
    true
}

/// 快捷键在哪个窗口按下就在哪个窗口打开。设置窗口里按的，开在主窗口。
pub(in crate::window::workspace) fn open(from:HWND)->Result<()> {
    let root=unsafe { GetAncestor(from,GA_ROOT) };
    let parent=if [screens::host(0),screens::host(1)].contains(&root) { root } else { screens::frame() };
    show(parent,"","")
}

fn show(parent:HWND,filter:&str,failed:&str)->Result<()> {
    dismiss();
    menu::dismiss();
    skills::dismiss();
    let Some((gfx,fonts))=access(|b|(b.gfx.clone(),b.fonts.clone())) else { return Ok(()) };
    unsafe {
        let mut r=RECT::default();
        GetClientRect(parent,&mut r)?;
        let dpi=GetDpiForWindow(parent);
        let scale=dpi as f32/96.;
        let (room,tall)=(r.right as f32/scale,r.bottom as f32/scale);
        let y=chrome::height(parent) as f32/scale+8.;
        let width=(room-24.).clamp(120.,680.);
        let rows=(((tall-y-HEAD-FOOT-12.)/row()).floor() as usize).clamp(1,10);
        let px=|n:f32|(n*scale).round() as i32;
        let (w,h)=(px(width),px(HEAD+rows as f32*row()+FOOT));
        let wc=WNDCLASSW { lpfnWndProc:Some(finder_proc),hInstance:GetModuleHandleW(None)?.into(),
            hCursor:LoadCursorW(None,IDC_ARROW)?,lpszClassName:w!("DecklineFinder"),..Default::default() };
        RegisterClassW(&wc);
        let focus=GetFocus();
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,w!("Chats"),WS_CHILD|WS_CLIPSIBLINGS|WS_CLIPCHILDREN,
            (r.right-w)/2,px(y),w,h,Some(parent),None,Some(wc.hInstance),None)?;
        let init=||->Result<_>{
            let surface=gfx.surface_at(hwnd,w as u32,h as u32,false)?;
            let mut query=edit::Edit::new(hwnd,false)?;
            query.hint("标题、说过的话、项目、分支","Title, message, project or branch");
            query.place(dpi,44.,18.,width-68.,21.)?;
            if !filter.is_empty() { query.replace(filter); }
            Ok((surface,query))
        };
        let (surface,query)=match init() { Ok(v)=>v,Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) } };
        let edit=query.hwnd;
        round_window(hwnd,w,h,scale);
        let mut f=Finder { hwnd,parent,focus,query,text:String::new(),body:Default::default(),items:Vec::new(),found:Vec::new(),selected:0,top:0,hover:None,wheel:Default::default(),
            grip:None,rows,failed:failed.into(),gfx,fonts,surface,scale,width,motion:Default::default() };
        f.refresh();
        f.search();
        FINDER.with_borrow_mut(|slot|*slot=Some(f));
        if let Err(e)=SetWindowPos(hwnd,Some(HWND_TOP),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_SHOWWINDOW|SWP_NOACTIVATE) {
            dismiss();
            return Err(e)
        }
        if GetForegroundWindow()!=parent && !cfg!(test) { let _=SetForegroundWindow(parent); }
        let _=SetFocus(Some(edit));
        SetTimer(Some(hwnd),REFRESH,1000,None);
        FINDER.with_borrow_mut(|s|if let Some(f)=s { f.motion.change_page(hwnd); });
    }
    Ok(())
}

enum Action { Close, Go(u64,Option<Target>) }

impl Finder {
    /// 重新读一遍各会话的状态，选中的那条不变。
    fn refresh(&mut self) {
        self.resift(|f|if let Some(items)=access(|b|gather(b)) { f.items=items; });
    }

    /// 换过内容以后重新筛一遍，选中的还是那一条。用户滚到别处看的，不拉回选中的那行。
    fn resift(&mut self,change:impl FnOnce(&mut Self)) {
        let chosen=self.found.get(self.selected).map(|&i|self.items[i].key);
        let seen=(self.top..self.top+self.rows).contains(&self.selected);
        change(self);
        self.filter();
        if let Some(i)=chosen.and_then(|k|self.found.iter().position(|&i|self.items[i].key==k)) { self.selected=i; }
        self.selected=self.selected.min(self.found.len().saturating_sub(1));
        if seen { self.keep(); } else { self.top=self.top.min(self.found.len().saturating_sub(self.rows)); }
    }

    fn filter(&mut self) {
        let words=self.text.split_whitespace().collect::<Vec<_>>();
        self.found=(0..self.items.len()).filter(|&i|{
            let item=&self.items[i];
            if words.is_empty() { return !item.peer || item.asks }
            words.iter().all(|w|item.words.contains(w)) || self.body.hits.contains_key(&item.key)
        }).collect();
    }

    /// 换了搜索词。没有搜索词时先选中等确认的，没有就选刚才看的那条，回车就过去。
    fn search(&mut self) {
        self.text=self.query.text().trim().to_lowercase();
        self.body.reset(!self.text.is_empty());
        self.filter();
        self.top=0;
        let first=self.found.iter().position(|&i|!self.items[i].here).unwrap_or(0);
        self.selected=if !self.text.is_empty() { 0 } else if self.found.get(first).is_some_and(|&i|self.items[i].asks) { first }
            else { let looked=LOOKED.get(); self.found.iter().position(|&i|!self.items[i].here && looked.contains(&self.items[i].key)).unwrap_or(first) };
        self.keep();
        unsafe {
            let _=KillTimer(Some(self.hwnd),fulltext::SCAN);
            if self.body.pending { SetTimer(Some(self.hwnd),fulltext::SCAN,16,None); }
        }
    }

    fn keep(&mut self) {
        self.selected=self.selected.min(self.found.len().saturating_sub(1));
        self.top=self.top.min(self.selected).max((self.selected+1).saturating_sub(self.rows));
    }

    fn scan(&mut self)->bool {
        let changed=self.body.step(&self.text,|a,c|!c.temporary && a.filled(c),|_|true);
        if !self.body.pending { unsafe { let _=KillTimer(Some(self.hwnd),fulltext::SCAN); } }
        // 新命中的不抢选中。
        if changed { self.resift(|_|{}); }
        changed
    }

    fn draw(&self)->Result<()> {
        let w=self.width;
        let bottom=HEAD+row()*self.rows as f32;
        self.gfx.bind(&self.surface.swap,self.scale*96.)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.frame))); }
        let f=&self.fonts;
        let p=Paint { gfx:&self.gfx,fonts:f,press:None };
        p.round(1.,1.,w-2.,bottom+FOOT-2.,7.,PAL.popup);
        p.field(12.,12.,w-24.,32.,true);
        p.paragraph(rect(16.,12.,26.,32.),"\u{e721}",&f.icons,PAL.muted);
        let count=self.found.len();
        if count==0 {
            let text=if self.body.pending { tr("正在搜索正文…","Searching messages…") } else if self.text.is_empty() { tr("还没有会话","No chats yet") } else { tr("没有匹配的会话","No matching chats") };
            p.line(LEFT,HEAD+12.,w-2.*LEFT,text,&f.single,PAL.muted);
        }
        let now=catalog::now();
        let name=(f.metrics.project*1.55).ceil();
        for (slot,&i) in self.found.iter().skip(self.top).take(self.rows).enumerate() {
            let e=&self.items[i];
            let y=HEAD+slot as f32*row();
            let at=slot+self.top;
            let (hot,selected)=(self.hover==Some(at),at==self.selected);
            if hot || selected { p.round(8.,y,w-16.,row()-2.,5.,self.motion.menu_color(selected,hot)); }
            if selected { p.round(8.,y+9.,3.,row()-20.,1.5,PAL.accent); }
            // 状态写在右边，图标只说是哪一家。没开着的淡一些。
            let look=agent_icon::Look::of(Change::Session(if e.target.is_some() { "已打开" } else { "已休眠" }),None);
            agent_icon::draw(&p,e.agent,look,26.,y+3.+name/2.,self.scale);
            let soft=if hot { PAL.text } else { PAL.muted };
            // 右边一列：上面是状态和时间，下面是哪家、几号、在哪。
            let mut end=w-20.;
            let time=feed::when(e.activity,now);
            end-=p.line_end(end,y+3.,90.,&time,&f.single,soft);
            if !time.is_empty() { end-=10.; }
            end-=p.line_end(end,y+3.,180.,&e.state.0,&f.single,if hot && e.state.1==PAL.muted { PAL.text } else { e.state.1 });
            let title=if e.peer { format!("↳ {}",e.title) } else { e.title.clone() };
            p.paragraph(rect(LEFT,y+3.,end-LEFT-14.,name),&title,&f.project,if e.target.is_some() { PAL.text } else { blend(PAL.text,PAL.muted,0.45) });
            let place=p.line_end(w-20.,y+3.+name,(w-LEFT-20.)*0.58,&e.place,&f.single,soft);
            let left=w-20.-place-LEFT-16.;
            let hit=self.body.hits.get(&e.key).map(|h|h.0.as_str());
            let line=hit.unwrap_or(if e.last==e.title { "" } else { &e.last });
            p.line(LEFT,y+3.+name,left,line,&f.single,if hit.is_some() { PAL.link } else { soft });
        }
        if count>self.rows {
            let track=bottom-HEAD;
            p.fill(w-5.,HEAD+track*self.top as f32/count as f32,3.,track*self.rows as f32/count as f32,PAL.track);
        }
        p.fill(12.,bottom+1.,w-24.,1.,PAL.line);
        let (note,tone)=if !self.failed.is_empty() { (self.failed.clone(),PAL.neg) }
            else if self.body.pending { (format!("{} · {}",total(count),tr("正在搜索正文…","Searching messages…")),PAL.muted) }
            else { (total(count),PAL.muted) };
        p.line(20.,bottom+5.,w-40.,&note,&f.single,tone);
        p.veil(1.,46.,w-2.,bottom+FOOT-47.,5.,PAL.popup,self.motion.page_offset()*0.7);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }

    fn go(&self,at:usize)->Option<Action> {
        let item=&self.items[*self.found.get(at)?];
        Some(Action::Go(item.key,item.target))
    }

    fn event(&mut self,msg:u32,wp:WPARAM,lp:LPARAM)->Option<Action> {
        if msg!=WM_TIMER { self.hover=None; }
        let count=self.found.len();
        match msg {
            WM_TIMER if wp.0==REFRESH=>self.refresh(),
            WM_COMMAND if wp.0>>16==0x300=>{ self.failed.clear(); self.search(); }
            WM_KEYDOWN if wp.0==27=>return Some(Action::Close),
            WM_KEYDOWN if wp.0==13=>return self.go(self.selected),
            WM_KEYDOWN=>{
                let page=self.rows as isize;
                self.selected=self.selected.saturating_add_signed(match wp.0 { 38=>-1,40=>1,33=>-page,34=>page,_=>0 });
                self.keep();
            }
            WM_MOUSEWHEEL=>self.top=self.wheel.scroll((wp.0>>16) as i16,self.top,count,self.rows),
            WM_LBUTTONUP|WM_CAPTURECHANGED=>self.grip=None,
            WM_LBUTTONDOWN|WM_MOUSEMOVE=>{
                let x=lp.0 as i16 as f32/self.scale;
                let y=(lp.0>>16) as i16 as f32/self.scale;
                let click=msg==WM_LBUTTONDOWN;
                if count>self.rows && (self.grip.is_some() || click && x>self.width-12. && y>=HEAD) {
                    let step=self.rows as f32*row()/count as f32;
                    let bar=step*self.rows as f32;
                    if click {
                        let dy=y-HEAD-step*self.top as f32;
                        self.grip=Some(if (0. ..bar).contains(&dy) { dy } else { bar/2. });
                        unsafe { SetCapture(self.hwnd); }
                    }
                    self.top=(((y-HEAD-self.grip?)/step).round().max(0.) as usize).min(count-self.rows);
                    unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
                    return None
                }
                if y<HEAD { return None }
                let slot=((y-HEAD)/row()) as usize;
                if slot>=self.rows || self.top+slot>=count { return None }
                if click { return self.go(self.top+slot) }
                self.hover=Some(self.top+slot);
            }
            _=>{}
        }
        None
    }
}

fn total(count:usize)->String { if crate::language::is_en() { format!("{count} chat{}",if count==1 { "" } else { "s" }) } else { format!("{count} 条") } }

/// 过去。没过去就把窗口带着原因重新打开，搜索词留着。
fn follow(parent:HWND,query:String,key:u64,target:Option<Target>) {
    let result=match target { Some(t)=>feed::visit(t,None),None=>feed::reopen(key) };
    if let Err(e)=result { let _=show(parent,&query,e); }
    redraw();
}

extern "system" fn finder_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,finder_event) }

fn finder_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        match msg {
            WM_CTLCOLOREDIT=>return edit::background(HDC(wp.0 as _)),
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                FINDER.with_borrow(|s|if let Some(f)=s { let _=f.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_DESTROY=>{ FINDER.with_borrow_mut(|s|if s.as_ref().is_some_and(|f|f.hwnd==hwnd) { *s=None; }); }
            WM_CLOSE|WM_CANCELMODE=>dismiss(),
            WM_TIMER if wp.0==motion::TICK=>{
                if FINDER.with_borrow_mut(|s|s.as_mut().is_some_and(|f|f.motion.tick(hwnd))) { let _=InvalidateRect(Some(hwnd),None,false); }
            }
            WM_TIMER if wp.0==fulltext::SCAN=>{
                if FINDER.with_borrow_mut(|s|s.as_mut().is_some_and(Finder::scan)) { let _=InvalidateRect(Some(hwnd),None,false); }
            }
            WM_TIMER|WM_COMMAND|WM_KEYDOWN|WM_LBUTTONDOWN|WM_LBUTTONUP|WM_CAPTURECHANGED|WM_MOUSEMOVE|WM_MOUSEWHEEL|0x02a3=>{
                let action=FINDER.with_borrow_mut(|s|{
                    let f=s.as_mut()?;
                    let before=f.hover;
                    let action=f.event(msg,wp,lp);
                    if f.hover!=before { f.motion.hover(hwnd,f.hover.map(|i|[8.,HEAD+i.saturating_sub(f.top) as f32*row(),f.width-16.,row()-2.])); }
                    if msg!=WM_MOUSEMOVE || f.hover!=before { let _=InvalidateRect(Some(hwnd),None,false); }
                    action.map(|a|(f.parent,f.query.text(),a))
                });
                // 放开鼠标会当场再送来一条消息，要等上面用完才放。
                if msg==WM_LBUTTONUP && GetCapture()==hwnd { let _=ReleaseCapture(); }
                if let Some((parent,query,action))=action {
                    dismiss();
                    if let Action::Go(key,target)=action { follow(parent,query,key,target); }
                }
            }
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
pub(in crate::window::workspace) mod probe {
    use super::*;
    /// 列出来的标题，从上到下。
    pub(in crate::window::workspace) fn titles()->Vec<String> { FINDER.with_borrow(|s|s.as_ref().map(|f|f.found.iter().map(|&i|f.items[i].title.clone()).collect()).unwrap_or_default()) }
    pub(in crate::window::workspace) fn states()->Vec<String> { FINDER.with_borrow(|s|s.as_ref().map(|f|f.found.iter().map(|&i|f.items[i].state.0.clone()).collect()).unwrap_or_default()) }
    pub(in crate::window::workspace) fn chosen()->Option<String> { FINDER.with_borrow(|s|s.as_ref().and_then(|f|f.found.get(f.selected).map(|&i|f.items[i].title.clone()))) }
    pub(in crate::window::workspace) fn failed()->String { FINDER.with_borrow(|s|s.as_ref().map(|f|f.failed.clone()).unwrap_or_default()) }
    pub(in crate::window::workspace) fn open()->bool { FINDER.with_borrow(Option::is_some) }
    pub(in crate::window::workspace) fn window()->Option<(HWND,HWND)> { FINDER.with_borrow(|s|s.as_ref().map(|f|(f.hwnd,f.query.hwnd))) }
    pub(in crate::window::workspace) fn search(text:&str) {
        let edit=window().unwrap().1;
        unsafe { let _=SetWindowTextW(edit,&windows::core::HSTRING::from(text)); }
        FINDER.with_borrow_mut(|s|if let Some(f)=s { f.search(); while f.body.pending { f.scan(); std::thread::yield_now(); } });
    }
    pub(in crate::window::workspace) fn draw() { FINDER.with_borrow(|s|s.as_ref().unwrap().draw().unwrap()); }
    /// 选中的是第几条，和列表从第几条开始显示。
    pub(in crate::window::workspace) fn place()->(usize,usize) { FINDER.with_borrow(|s|s.as_ref().map(|f|(f.selected,f.top)).unwrap()) }
    pub(in crate::window::workspace) fn send(msg:u32,wp:usize,x:f32,y:f32) {
        let scale=FINDER.with_borrow(|s|s.as_ref().unwrap().scale);
        finder_event(window().unwrap().0,msg,WPARAM(wp),LPARAM(((y*scale) as isize)<<16 | (x*scale) as isize & 0xffff));
    }
    pub(in crate::window::workspace) fn tick() { finder_event(window().unwrap().0,WM_TIMER,WPARAM(REFRESH),LPARAM(0)); }
    pub(in crate::window::workspace) fn bar()->(f32,f32) { FINDER.with_borrow(|s|s.as_ref().map(|f|(f.width-4.,HEAD+2.)).unwrap()) }
    pub(in crate::window::workspace) fn press(key:usize) { finder_event(window().unwrap().0,WM_KEYDOWN,WPARAM(key),LPARAM(0)); }
}
