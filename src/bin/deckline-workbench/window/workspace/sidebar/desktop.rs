//! 桌面通知只展示项目、助手和简短状态，不泄露正文或审批参数。计时到期时重新查询，已处理的事项直接撤回。
use super::*;
use std::time::Duration;
pub(super) const TIMER:usize=29;
const MERGE:Duration=Duration::from_millis(2500);

#[derive(Default)]
pub(super) struct Notices {
    // 延迟弹窗会到期，任务栏标记只在用户点到对应目标或请求失效时撤下。
    marks:Vec<(Target,Change)>,
    showing:bool,
    scheduled:bool,
    pending:Vec<(Target,Change)>,
    start:Option<Instant>,
    last_sound:Option<Instant>,
}
// 后台接力超时与审批、失败同属需要人看的事件，进入桌面延迟提醒口径。
pub(super) fn urgent(c:Change)->bool { matches!(c,Change::Request(..)|Change::RelayDecision|Change::Asking|Change::Failed|Change::Closed|Change::Partial|Change::Delayed) }
impl Notices {
    pub(super) fn clear(&mut self) { self.pending.clear(); self.start=None; }
    pub(super) fn seen(&mut self,key:u64) { self.pending.retain(|(t,_)|t.session!=key || t.request.is_some()); }
    fn mark(&mut self,t:Target,c:Change) {
        self.marks.retain(|(old,_)|old.session!=t.session || old.turn==t.turn && old.request!=t.request);
        self.marks.push((t,c));
    }

    pub(super) fn schedule(&mut self,hwnd:HWND) {
        if !self.scheduled && (self.showing || !self.marks.is_empty()) {
            self.scheduled=unsafe { PostMessageW(Some(hwnd),UPDATE,WPARAM(0),LPARAM(0)).is_ok() };
        }
    }

    pub(super) fn visit(&mut self,key:u64,request:Option<u64>) {
        self.marks.retain(|(t,_)|t.session!=key || t.request!=request);
        self.pending.retain(|(t,_)|t.session!=key || t.request!=request);
    }

    fn push(&mut self,now:Instant,t:Target,c:Change) {
        self.pending.retain(|(old,_)|old.session!=t.session || old.turn==t.turn && old.request!=t.request && t.request.is_some());
        self.start.get_or_insert(now);
        self.pending.push((t,c));
    }
    fn take(&mut self,now:Instant,silent:bool,valid:impl Fn(Target,Change)->bool)->Option<(Vec<(Target,Change)>,bool)> {
        if now.saturating_duration_since(self.start?)<MERGE { return None }
        self.start=None;
        let mut events=std::mem::take(&mut self.pending);
        events.retain(|&(t,c)|valid(t,c));
        if events.is_empty() { return None }
        let ring=!silent && events.iter().any(|&(_,c)|urgent(c)) && self.last_sound.is_none_or(|t|now.saturating_duration_since(t)>=Duration::from_secs(10));
        if ring { self.last_sound=Some(now); }
        Some((events,ring))
    }
}

/// 测试用：当前等待合并发出的桌面通知。
#[cfg(test)]
pub(in crate::window) fn queued()->Vec<Change> { access(|b|b.feed.notices.pending.iter().map(|v|v.1).collect()).unwrap_or_default() }
/// 测试用：到期发出前仍通过有效性核对的桌面通知，以及单条发出时的状态字。
#[cfg(test)]
pub(in crate::window) fn deliverable()->Vec<(Change,String)> {
    let pending=access(|b|b.feed.notices.pending.clone()).unwrap_or_default();
    pending.into_iter().filter(|&(t,c)|valid(t,c)).map(|(t,c)|(c,headline(&[(t,c)]))).collect()
}

pub(super) const UPDATE:u32=WM_APP+44;

fn keep_mark(mut t:Target,kind:Change)->bool {
    feed::chase(&mut t);
    let Some((desk,index))=owner(t.pane) else { return false };
    let Ok(a)=desk.apps[index].try_borrow() else { return true };
    let Some(c)=std::iter::once(&a.chat).chain(&a.sessions.others).find(|c|c.key==t.session && c.turn==t.turn) else { return false };
    match kind {
        Change::Request(id,_)=>!c.stopping && (c.git_request().is_some_and(|(k,_)|k==id) || c.tasks.items().any(|(k,..)|k==id) || c.cli_request().is_some_and(|(k,_)|k==id)),
        Change::RelayDecision|Change::Asking=>c.display(false)==kind,
        Change::Delayed=>c.relay.overdue(c.key,c.turn),
        _=>true,
    }
}

// 处理完本轮窗口消息再查待办，避免在请求移除前读取旧状态。窗口和 Shell 调用都放在借用之外。
pub(super) fn update(force:bool) {
    let Some((frame,on))=access(|b|{
        let q=&mut b.feed.notices;
        q.scheduled=false;
        q.marks.retain(|&(t,k)|keep_mark(t,k) && match b.shelf.reminders {
            Reminders::All=>true,Reminders::Important=>urgent(k),Reminders::Mute=>false,
        });
        let on=!q.marks.is_empty();
        let changed=std::mem::replace(&mut q.showing,on)!=on;
        (changed || force).then_some((b.frame,on))
    }).flatten() else { return };
    unsafe {
        use windows::Win32::UI::Shell::{ITaskbarList3,TaskbarList};
        let Ok(module)=GetModuleHandleW(None) else { return };
        let icon=|id:usize,size|LoadImageW(Some(module.into()),windows::core::PCWSTR(id as *const u16),IMAGE_ICON,size,size,LR_SHARED).map(|h|HICON(h.0));
        for (kind,size) in [(ICON_SMALL,16),(ICON_BIG,32)] {
            if let Ok(i)=icon(if on { 2 } else { 1 },size) {
                SendMessageW(frame,WM_SETICON,Some(WPARAM(kind as _)),Some(LPARAM(i.0 as _)));
            }
        }
        if cfg!(test) { return }
        if let Ok(shell)=CoCreateInstance::<_,ITaskbarList3>(&TaskbarList,None,CLSCTX_INPROC_SERVER)
            && shell.HrInit().is_ok() {
            let badge=if on { icon(3,16).unwrap_or_default() } else { HICON::default() };
            let description=windows::core::HSTRING::from(if on { crate::language::tr("有未查看的通知","Unread notifications") } else { "" });
            let _=shell.SetOverlayIcon(frame,badge,&description);
        }
        if !on || GetForegroundWindow()!=frame {
            let flash=FLASHWINFO { cbSize:std::mem::size_of::<FLASHWINFO>() as u32,hwnd:frame,
                dwFlags:if on { FLASHW_TRAY } else { FLASHW_STOP },uCount:2,dwTimeout:0 };
            let _=FlashWindowEx(&flash);
        }
    }
}

pub(super) fn record(b:&mut Sidebar,c:&chat::Chat,t:Target,kind:Change) {
    let q=&mut b.feed.notices;
    if matches!(kind,Change::Running|Change::Stopped) {
        q.pending.retain(|(k,_)|k.session!=c.key);
        q.marks.retain(|(k,_)|k.session!=c.key);
    }
    // 只通知需要人处理的分支和最终汇总。归档、换新、分支回执均不产生桌面事件。
    if !urgent(kind) && kind!=Change::Done || b.shelf.reminders==Reminders::Mute ||
        !urgent(kind) && b.shelf.reminders==Reminders::Important { return }
    if matches!(kind,Change::Done|Change::Closed|Change::Failed|Change::Partial) && c.relay.worker(c.key) { return }
    let reading=reading(t.pane,c);
    if urgent(kind) || !reading { q.mark(t,kind); }
    if reading { return }
    let arm=q.start.is_none();
    q.push(Instant::now(),t,kind);
    if arm && unsafe { SetTimer(Some(b.hwnd),TIMER,MERGE.as_millis() as u32,None) }==0 { q.clear(); }
}

fn valid(mut t:Target,kind:Change)->bool {
    // 提醒攒着的几秒里，会话可能已经搬到另一栏。
    feed::chase(&mut t);
    with_app(t.pane,|a|{
        let Some(c)=std::iter::once(&a.chat).chain(&a.sessions.others).find(|c|c.key==t.session && c.turn==t.turn) else { return false };
        if reading(t.pane,c) { return false }
        match kind {
            Change::Done=>c.unread,
            Change::Request(..)|Change::RelayDecision|Change::Asking=>{
                let mut pending=false;
                task_states(c,|k,_|pending|=k==kind);
                pending
            }
            Change::Closed=>c.disconnected || c.outcome==Some(kind),
            Change::Delayed=>c.relay.overdue(c.key,c.turn),
            _=>c.outcome==Some(kind),
        }
    }).unwrap_or(false)
}

const W:f32=332.;
const H:f32=80.;
const DISMISS:[f32;4]=[W-40.,8.,30.,30.];
const BAR_INSET:f32=12.;

/// 通知左侧色条：失败红、待确认金、完成绿。
fn notice_tone(failed:bool,urgent:bool)->u32 { if failed { PAL.neg } else if urgent { PAL.gold } else { PAL.pos } }
struct Card {
    hwnd:HWND,target:Option<Target>,gfx:Rc<Gfx>,fonts:Rc<Fonts>,surface:Surface,scale:f32,
    title:String,summary:String,tone:u32,hover:Option<bool>,fade:Option<Instant>,
}
impl Card {
    fn draw(&self)->Result<()> {
        self.gfx.bind(&self.surface.swap,self.scale*96.)?;
        let dc=&self.gfx.dc;
        // 浅色主题外框用 edge，深色沿用细线，卡片不会融进桌面背景。
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(if PAL.light { PAL.edge } else { PAL.line }))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:None };
        p.fill(1.,1.,W-2.,H-2.,if self.hover.is_some() { PAL.hover } else { PAL.popup });
        // 色条上下内收，避开系统圆角的斜切。
        p.round(1.,BAR_INSET,3.,H-2.*BAR_INSET,1.5,self.tone);
        let [(nx,nw),(sx,sw)]=title_layout(&self.title,p.fonts.metrics.project);
        let (name,suffix)=split_title(&self.title);
        p.label(19.+nx,14.,nw,name,&p.fonts.project,PAL.text);
        if !suffix.is_empty() { p.label(19.+sx,14.,sw,suffix,&p.fonts.project,PAL.text); }
        p.paragraph(rect(19.,41.,W-42.,24.),&self.summary,&p.fonts.single,PAL.muted);
        let [x,y,w,h]=DISMISS;
        if self.hover==Some(true) { p.round(x,y,w,h,5.,PAL.menu_hover); }
        p.paragraph(rect(x,y,w,h),"×",&p.fonts.action,PAL.text);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }
}
thread_local! { static POPUP:RefCell<Option<Card>>=const {RefCell::new(None)}; }
pub(super) fn restyle(fonts:&Rc<Fonts>,old:Theme) {
    POPUP.with_borrow_mut(|slot|if let Some(c)=slot {
        c.fonts=fonts.clone();
        c.tone=notice_tone(c.tone==old.palette().neg,c.tone==old.palette().gold);
        unsafe { let _=InvalidateRect(Some(c.hwnd),None,false); }
    });
}
pub(super) fn close() {
    if let Some(card)=POPUP.take() { unsafe { let _=DestroyWindow(card.hwnd); } }
}
pub(super) fn flush(hwnd:HWND) {
    unsafe { let _=KillTimer(Some(hwnd),TIMER); }
    let Some((events,ring))=access(|b|{
        let q=&mut b.feed.notices;
        let result=q.take(Instant::now(),b.shelf.silent,valid);
        if q.start.is_some() { unsafe { SetTimer(Some(hwnd),TIMER,50,None); } }
        result
    }).flatten() else { return };
    if cfg!(test) { return }
    let (t,_)=events[0];
    let one=events.len()==1;
    use crate::language::tr;
    let label=headline(&events);
    if ring {
        use windows::Win32::Media::Audio::*;
        unsafe { let _=PlaySoundW(w!("Notification.Default"),None,SND_ALIAS|SND_ASYNC|SND_NODEFAULT|SND_SYSTEM); }
    }
    let title=if one {
        owner(t.pane).and_then(|(d,_)|{
            let name=access(|b|b.task_title(&d.dir).to_owned())?;
            with_app(t.pane,|a|std::iter::once(&a.chat).chain(&a.sessions.others).find(|c|c.key==t.session)
                .map(|c|format!("{name} · {} #{}",c.agent(),c.number))).flatten()
        }).unwrap_or_else(||"Deckline".into())
    } else { tr("Deckline · 工作台","Deckline · Workbench").into() };
    let tone=notice_tone(events.iter().any(|(_,s)|matches!(s,Change::Failed|Change::Partial|Change::Closed)),events.iter().any(|(_,s)|urgent(*s)));
    let _=show(one.then_some(t),&title,&format!("{label} · {}",if one { tr("点击查看会话","Open chat") } else { tr("点击查看待处理","Open inbox") }),tone);
}

/// 桌面提醒的状态字：单条按事件写明，超时只是仍在等待回复，不能写成任务失败。
fn headline(events:&[(Target,Change)])->String {
    use crate::language::tr;
    let [(_,c)]=events else { return format!("{} {}",events.len(),tr("条更新","updates")) };
    match c {
        Change::Request(..)|Change::RelayDecision|Change::Asking=>tr("待确认","Review needed"),
        Change::Done=>tr("已完成","Done"),
        Change::Closed=>tr("连接断开","Disconnected"),
        Change::Delayed=>tr("仍在等待回复","Still waiting for a reply"),
        _=>tr("任务失败","Task failed"),
    }.into()
}

/// 标题里「项目 · Claude #21」的助手与编号后缀，长项目名先省略项目名，后缀保持完整。
fn split_title(title:&str)->(&str,&str) {
    match title.rfind(" · ") {
        Some(at) if title[at+3..].contains(" #")=>(&title[..at],&title[at..]),
        _=>(title,""),
    }
}

/// 标题两段的 (起点, 宽度)，相对左边距。全等宽字体按字宽估算。
fn title_layout(title:&str,size:f32)->[(f32,f32);2] {
    let room=W-66.;
    let (name,suffix)=split_title(title);
    if suffix.is_empty() { return [(0.,room),(room,0.)] }
    let tail=(crate::style::mono_width(suffix,size)+2.).ceil().min(room-40.);
    let head=(crate::style::mono_width(name,size)+2.).round().min(room-tail);
    [(0.,head),(head,tail)]
}

fn show(target:Option<Target>,title:&str,summary:&str,tone:u32)->Result<()> {
    use windows::Win32::Graphics::Dwm::*;
    close();
    let Some((gfx,fonts))=access(|b|(b.gfx.clone(),b.fonts.clone())) else { return Ok(()) };
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(proc),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_HAND)?,
            lpszClassName:w!("DecklineNotice"),..Default::default() };
        RegisterClassW(&wc);
        // 跟随主窗所在屏；主窗最小化或已失效时回到主显示器，不落到最近的副屏边角。
        let host=screens::host(0);
        let monitor=if IsWindow(Some(host)).as_bool() && !IsIconic(host).as_bool() { MonitorFromWindow(host,MONITOR_DEFAULTTONEAREST) }
            else { MonitorFromPoint(POINT::default(),MONITOR_DEFAULTTOPRIMARY) };
        let mut mon=MONITORINFO { cbSize:std::mem::size_of::<MONITORINFO>() as u32,..Default::default() };
        GetMonitorInfoW(monitor,&mut mon).ok()?;
        let (mut dpi,mut dy)=(96,96);
        GetDpiForMonitor(monitor,MDT_EFFECTIVE_DPI,&mut dpi,&mut dy)?;
        let scale=dpi as f32/96.;
        let px=|v:f32|(v*scale).round() as i32;
        let (w,h,margin)=(px(W),px(H),px(16.));
        let hwnd=CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TOPMOST|WS_EX_NOREDIRECTIONBITMAP,wc.lpszClassName,&windows::core::HSTRING::from(title),WS_POPUP,
            mon.rcWork.right-w-margin,mon.rcWork.bottom-h-margin,w,h,None,None,Some(wc.hInstance),None)?;
        let pref=DWMWCP_ROUND;
        if DwmSetWindowAttribute(hwnd,DWMWA_WINDOW_CORNER_PREFERENCE,(&pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),std::mem::size_of_val(&pref) as u32).is_err() {
            round_window(hwnd,w,h,scale);
        }
        let _=DwmExtendFrameIntoClientArea(hwnd,&windows::Win32::UI::Controls::MARGINS { cxLeftWidth:1,cxRightWidth:1,cyTopHeight:1,cyBottomHeight:1 });
        let surface=match gfx.surface_at(hwnd,w as u32,h as u32,false) { Ok(s)=>s,Err(e)=>{ let _=DestroyWindow(hwnd); return Err(e) } };
        let card=Card { hwnd,target,gfx,fonts,surface,scale,title:title.into(),summary:summary.into(),tone,hover:None,fade:None };
        if let Err(e)=card.draw() { let _=DestroyWindow(hwnd); return Err(e) }
        POPUP.set(Some(card));
        if !cfg!(test) { let _=ShowWindow(hwnd,SW_SHOWNOACTIVATE); }
        SetTimer(Some(hwnd),1,6000,None);
    }
    Ok(())
}

extern "system" fn proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT { shield(hwnd,msg,wp,lp,card_event) }

fn card_event(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    unsafe {
        let dismiss=|c:&Card|tabs::inside(DISMISS,lp.0 as i16 as f32/c.scale,(lp.0>>16) as i16 as f32/c.scale);
        match msg {
            WM_PAINT=>{
                let mut ps=PAINTSTRUCT::default();
                BeginPaint(hwnd,&mut ps);
                POPUP.with_borrow(|v|if let Some(c)=v { let _=c.draw(); });
                let _=EndPaint(hwnd,&ps);
            }
            WM_MOUSEMOVE|0x02a3=>POPUP.with_borrow_mut(|v|if let Some(c)=v {
                let next=(msg==WM_MOUSEMOVE).then(||dismiss(c));
                if next!=c.hover {
                    c.hover=next;
                    if c.fade.take().is_some() { let _=c.gfx.surface_opacity(&c.surface,1.); }
                    if next.is_some() {
                        let _=KillTimer(Some(hwnd),1);
                        let mut track=TRACKMOUSEEVENT { cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,dwFlags:TME_LEAVE,hwndTrack:hwnd,..Default::default() };
                        let _=TrackMouseEvent(&mut track);
                    } else { SetTimer(Some(hwnd),1,1800,None); }
                    let _=InvalidateRect(Some(hwnd),None,false);
                }
            }),
            WM_LBUTTONUP=>{
                if let Some((target,cancel))=POPUP.with_borrow(|v|v.as_ref().map(|c|(c.target,dismiss(c)))) {
                    close();
                    if cancel { return LRESULT(0) }
                    if changes::zen() { changes::dismiss(); }
                    if let Some(t)=target { screens::show_target(t.pane); run_action(Action::Visit(t)); }
                    else {
                        if let Some(bar)=access(|b|{ b.collapsed=false; b.overlay=true; b.feed.filter=None; b.hwnd }) { screens::show_target(bar); }
                        run_action(Action::Page(Tab::Inbox));
                        let _=screens::resize();
                    }
                }
            }
            WM_TIMER=>{
                let done=POPUP.with_borrow_mut(|v|{
                    let Some(c)=v else { return false };
                    if c.hover.is_some() { return false }
                    if !motion::enabled() { return true }
                    if c.fade.is_none() { SetTimer(Some(hwnd),1,16,None); }
                    let alpha=1.-c.fade.get_or_insert_with(Instant::now).elapsed().as_secs_f32()/0.15;
                    alpha<=0. || c.gfx.surface_opacity(&c.surface,alpha).is_err()
                });
                if done { close(); }
            }
            WM_CLOSE=>close(),
            _=>return DefWindowProcW(hwnd,msg,wp,lp),
        }
    }
    LRESULT(0)
}

#[test]
fn reading_and_resolved_requests_do_not_emit_desktop_alerts() {
    let (frame,[left,_])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    let (t,kind)=left.inspect(|a|{
        assert!(reading(a.hwnd,&a.chat));
        super::record(a.hwnd,&a.chat,Change::Done,"不应弹窗");
        access(|b|assert!(b.feed.notices.pending.is_empty()));
        let (request,h)=crate::codex::sample_request("item/tool/requestUserInput",r#"{"turnId":"t","itemId":"q","questions":[{"id":"q","header":"确认","question":"测试","isOther":true}]}"#);
        a.chat.tasks.push(request,h);
        assert!(a.create_slot());
        let c=a.slot(0);
        let (id,label,_)=c.tasks.items().next().unwrap();
        let kind=Change::Request(id,label);
        super::record(a.hwnd,c,kind,"不得放进通知的正文");
        (Target::at(a.hwnd,c,Some(id)),kind)
    });
    assert!(valid(t,kind));
    update(false);
    assert_eq!(access(|b|b.feed.notices.showing),Some(true));
    left.inspect(|a|a.slot_mut(0).tasks.finish());
    assert!(!valid(t,kind));
    update(false);
    assert_eq!(access(|b|b.feed.notices.showing),Some(false));
    access(|b|{
        let q=&mut b.feed.notices;
        assert_eq!(q.pending,[(t,kind)]);
        assert!(q.take(Instant::now()+MERGE,false,valid).is_none());
        assert!(q.last_sound.is_none());
    });
}

#[test]
fn native_popup_click_routes_single_to_chat_and_group_to_inbox() {
    let (frame,[left,_])=build().unwrap();
    let _window=super::super::tests::TestWindow(frame);
    install(frame).unwrap();
    screens::resize().unwrap();
    let t=left.inspect(|a|{
        let t=Target::at(a.hwnd,&a.chat,None);
        assert!(a.create_slot());
        t
    });
    show(Some(t),"Deckline","待确认",PAL.accent).unwrap();
    let (h,scale)=POPUP.with_borrow(|v|{ let card=v.as_ref().unwrap(); (card.hwnd,card.scale) });
    unsafe {
        let monitor=MonitorFromPoint(POINT::default(),MONITOR_DEFAULTTOPRIMARY);
        let mut m=MONITORINFO { cbSize:std::mem::size_of::<MONITORINFO>() as u32,..Default::default() };
        GetMonitorInfoW(monitor,&mut m).ok().unwrap();
        let mut r=RECT::default();
        GetWindowRect(h,&mut r).unwrap();
        assert_eq!(m.rcWork.right-r.right,(16.*scale).round() as i32);
        assert_eq!(m.rcWork.bottom-r.bottom,(16.*scale).round() as i32);
        let xy=LPARAM((((20.*scale) as isize)<<16)|((W-22.)*scale) as isize);
        SendMessageW(h,WM_MOUSEMOVE,None,Some(xy));
        SendMessageW(h,WM_LBUTTONUP,None,Some(xy));
    }
    assert!(POPUP.with_borrow(Option::is_none));
    left.inspect(|a|assert_ne!(a.chat.key,t.session));
    for target in [Some(t),None] {
        show(target,"Deckline","完成",PAL.pos).unwrap();
        let h=POPUP.with_borrow(|v|v.as_ref().unwrap().hwnd);
        unsafe {
            SendMessageW(h,WM_PAINT,None,None);
            SendMessageW(h,WM_LBUTTONUP,None,None);
        }
        assert!(POPUP.with_borrow(Option::is_none));
        if target.is_some() { left.inspect(|a|assert_eq!(a.chat.key,t.session)); }
        else { assert_eq!(page(),1); }
    }
}

#[test]
fn taskbar_retains_other_requests_after_timeouts_and_focus() {
    let mut q=Notices::default();
    let a=Target { pane:HWND::default(),session:8,turn:1,request:Some(12) };
    let b=Target { request:Some(13),..a };
    let c=Target { session:9,request:None,..a };
    for t in [a,b,c,c] { q.mark(t,t.request.map_or(Change::Done,|k|Change::Request(k,"确认"))); }
    q.clear();
    q.seen(9);
    assert_eq!(q.marks.len(),3);
    q.visit(8,Some(12));
    q.visit(9,None);
    assert_eq!(q.marks[0].0,b);
    q.visit(8,Some(13));
    assert!(q.marks.is_empty());
}

#[test]
fn merge_recheck_and_global_sound_cooldown() {
    let mut q=Notices::default();
    let t=Instant::now();
    let a=Target{pane:HWND::default(),session:1,turn:2,request:None};
    let b=Target{session:2,..a};
    q.push(t,a,Change::Done);
    q.push(t,b,Change::Failed);
    q.push(t,b,Change::Failed);
    assert!(q.take(t+Duration::from_secs(2),false,|_,_|true).is_none());
    let (rows,ring)=q.take(t+MERGE,false,|_,_|true).unwrap();
    assert_eq!(rows.len(),2);
    assert!(ring);
    for (s,kind,silent,expect) in [(3,Change::Closed,false,false),(10,Change::Failed,false,true),(21,Change::Done,false,false),(25,Change::Closed,true,false)] {
        let now=t+Duration::from_secs(s);
        q.push(now,b,kind);
        assert_eq!(q.take(now+MERGE,silent,|_,_|true).unwrap().1,expect);
    }
    q.push(t,a,Change::Done);
    q.push(t,b,Change::RelayDecision);
    q.seen(a.session);
    assert!(q.take(t+MERGE,false,|_,_|false).is_none());
}

#[test]
fn notice_bar_is_gold_for_reviews_in_every_theme_and_close_hover_reads() {
    for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
        PAL.set(theme);
        assert_eq!(notice_tone(false,true),PAL.gold);
        assert_eq!(notice_tone(true,true),PAL.neg);
        assert_eq!(notice_tone(false,false),PAL.pos);
        assert!(BAR_INSET>=8. && H-2.*BAR_INSET>=40.);
    }
    PAL.set(Theme::Warm);
}

#[test]
fn long_project_names_shrink_before_the_agent_and_number() {
    let long=format!("{} · Claude #21","very-long-project-name-for-the-desktop-notice");
    for size in [crate::style::METRICS.project,crate::style::Metrics::for_size(true).project] {
        let [(nx,nw),(sx,sw)]=title_layout(&long,size);
        assert_eq!(split_title(&long).1," · Claude #21");
        assert!(sw>=crate::style::mono_width(" · Claude #21",size),"{size}");
        assert!(nx+nw<=sx+0.01 && sx+sw<=W-66.+0.01 && nw>=40.,"{size}");
        let short=title_layout("demo · Claude #2",size);
        assert!(short[0].1<=crate::style::mono_width("demo",size)+2.5);
    }
    assert_eq!(split_title("Deckline · 工作台"),("Deckline · 工作台",""));
}
