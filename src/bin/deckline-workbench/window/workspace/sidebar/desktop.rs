//! 桌面通知只展示项目、助手和简短状态，不泄露正文或审批参数。计时到期时重新查询，已处理的事项直接撤回。
use super::*;
use std::time::Duration;
pub(super) const TIMER:usize=29;
const MERGE:Duration=Duration::from_millis(2500);

#[derive(Default)]
pub(super) struct Notices {
    pending:Vec<(Target,Change)>,
    start:Option<Instant>,
    last_sound:Option<Instant>,
}
fn urgent(c:Change)->bool { matches!(c,Change::Request(..)|Change::RelayDecision|Change::Failed|Change::Closed|Change::Partial) }
impl Notices {
    pub(super) fn clear(&mut self) { self.pending.clear(); self.start=None; }
    pub(super) fn seen(&mut self,key:u64) { self.pending.retain(|(t,_)|t.session!=key || t.request.is_some()); }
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

pub(super) fn record(b:&mut Sidebar,c:&chat::Chat,t:Target,kind:Change) {
    let q=&mut b.feed.notices;
    if matches!(kind,Change::Running|Change::Stopped) { q.pending.retain(|(k,_)|k.session!=c.key); }
    // 只通知需要人处理的分支和最终汇总。归档、换新、分支回执均不产生桌面事件。
    if !urgent(kind) && kind!=Change::Done || b.shelf.reminders==Reminders::Mute ||
        !urgent(kind) && b.shelf.reminders==Reminders::Important || reading(t.pane,c) { return }
    if matches!(kind,Change::Done|Change::Closed|Change::Failed|Change::Partial) && c.relay.worker(c.key) { return }
    let arm=q.start.is_none();
    q.push(Instant::now(),t,kind);
    if arm && unsafe { SetTimer(Some(b.hwnd),TIMER,MERGE.as_millis() as u32,None) }==0 { q.clear(); }
}

fn valid(t:Target,kind:Change)->bool {
    with_app(t.pane,|a|{
        let Some(c)=std::iter::once(&a.chat).chain(&a.sessions.others).find(|c|c.key==t.session && c.turn==t.turn) else { return false };
        if reading(t.pane,c) { return false }
        match kind {
            Change::Done=>c.unread,
            Change::Request(..)|Change::RelayDecision=>{
                let mut pending=false;
                task_states(c,|k,_|pending|=k==kind);
                pending
            }
            Change::Closed=>c.disconnected || c.outcome==Some(kind),
            _=>c.outcome==Some(kind),
        }
    }).unwrap_or(false)
}

const W:f32=332.;
const H:f32=80.;
const DISMISS:[f32;4]=[W-40.,8.,30.,30.];
struct Card {
    hwnd:HWND,target:Option<Target>,gfx:Rc<Gfx>,fonts:Rc<Fonts>,surface:Surface,scale:f32,
    title:String,summary:String,tone:u32,hover:Option<bool>,fade:Option<Instant>,
}
impl Card {
    fn draw(&self)->Result<()> {
        self.gfx.bind(&self.surface.swap,self.scale*96.)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.line))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:None };
        p.fill(1.,1.,W-2.,H-2.,if self.hover.is_some() { PAL.hover } else { PAL.popup });
        p.fill(0.,0.,3.,H,self.tone);
        p.label(19.,14.,W-66.,&self.title,&p.fonts.project,PAL.text);
        p.paragraph(rect(19.,41.,W-42.,24.),&self.summary,&p.fonts.single,PAL.muted);
        let [x,y,w,h]=DISMISS;
        if self.hover==Some(true) { p.round(x,y,w,h,5.,PAL.edge); }
        p.paragraph(rect(x,y,w,h),"×",&p.fonts.action,PAL.text);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }
}
thread_local! { static POPUP:RefCell<Option<Card>>=const {RefCell::new(None)}; }
pub(super) fn restyle(fonts:&Rc<Fonts>,old:Theme) {
    POPUP.with_borrow_mut(|slot|if let Some(c)=slot {
        c.fonts=fonts.clone();
        c.tone=if c.tone==old.palette().neg { PAL.neg } else if c.tone==old.palette().accent { PAL.accent } else { PAL.pos };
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
    let (t,c)=events[0];
    let one=events.len()==1;
    let label=if one { match c {Change::Request(..)|Change::RelayDecision=>"待确认",Change::Done=>"已完成",Change::Closed=>"连接断开",_=>"任务失败"}.into() }
        else { format!("{} 条更新",events.len()) };
    if ring {
        use windows::Win32::Media::Audio::*;
        unsafe { let _=PlaySoundW(w!("Notification.Default"),None,SND_ALIAS|SND_ASYNC|SND_NODEFAULT|SND_SYSTEM); }
    }
    let title=if one {
        owner(t.pane).and_then(|(d,_)|{
            let name=access(|b|b.task_title(&d.dir).to_owned())?;
            with_app(t.pane,|a|std::iter::once(&a.chat).chain(&a.sessions.others).find(|c|c.key==t.session)
                .map(|c|format!("{name}   ·   {} #{}",c.agent(),c.number))).flatten()
        }).unwrap_or_else(||"Deckline".into())
    } else { "Deckline   ·   工作台".into() };
    let tone=if events.iter().any(|(_,s)|matches!(s,Change::Failed|Change::Partial|Change::Closed)) { PAL.neg }
        else if events.iter().any(|(_,s)|urgent(*s)) { PAL.accent } else { PAL.pos };
    let _=show(one.then_some(t),&title,&format!("{label}    ·    点击查看{}",if one { "会话" } else { "待处理" }),tone);
}

fn show(target:Option<Target>,title:&str,summary:&str,tone:u32)->Result<()> {
    use windows::Win32::Graphics::Dwm::*;
    close();
    let Some((gfx,fonts))=access(|b|(b.gfx.clone(),b.fonts.clone())) else { return Ok(()) };
    unsafe {
        let wc=WNDCLASSW { lpfnWndProc:Some(proc),hInstance:GetModuleHandleW(None)?.into(),hCursor:LoadCursorW(None,IDC_HAND)?,
            lpszClassName:w!("DecklineNotice"),..Default::default() };
        RegisterClassW(&wc);
        let monitor=MonitorFromPoint(POINT::default(),MONITOR_DEFAULTTOPRIMARY);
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

extern "system" fn proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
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
                        if let Some(bar)=access(|b|{ b.collapsed=false; b.overlay=true; b.hwnd }) { screens::show_target(bar); }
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
    left.inspect(|a|a.slot_mut(0).tasks.finish());
    assert!(!valid(t,kind));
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
