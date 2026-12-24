use crate::style::{PAL,bgr,blend,Theme,settings_path,THEME_CHANGED};
use std::time::Instant;
use super::Decision;
use std::{path::{Path,PathBuf},sync::atomic::{AtomicIsize,AtomicU8,Ordering::{Acquire,Release,AcqRel,Relaxed}}};
use crate::language::tr;

fn mapping(agent:&str,id:&str)->Option<String> {
    if !matches!(agent,"Codex"|"Claude"|"Gemini") || id.is_empty() || id.len()>128 || !id.bytes().all(|c|c.is_ascii_alphanumeric() || c==b'-' || c==b'_') { return None }
    Some(format!("Local\\Deckline.Workbench.Git2.{agent}.{id}"))
}

pub const CHANGED:u32=0x8000+94;

// 同一轮的并发弹窗各占一槽。共享状态只用于提示和暂停交接，不授予执行权限。
#[repr(C)]
struct Waiting { hwnd:AtomicIsize,summary:[AtomicU8;128] }
#[repr(C)]
struct Shared {
    main:AtomicIsize,pane:AtomicIsize,title:[AtomicU8;512],dir:[AtomicU8;4096],
    last:AtomicU8,blocked:AtomicU8,waiting:[Waiting;16],
}
pub struct Session(*mut Shared,isize);

#[link(name="kernel32")]
unsafe extern "system" {
    fn CreateFileMappingW(file:isize,security:usize,protect:u32,high:u32,low:u32,name:*const u16)->isize;
    fn OpenFileMappingW(access:u32,inherit:i32,name:*const u16)->isize;
    fn MapViewOfFile(file:isize,access:u32,hi:u32,lo:u32,size:usize)->*mut Shared;
    fn UnmapViewOfFile(p:*mut Shared)->i32;
    fn CloseHandle(file:isize)->i32;
    fn GetLastError()->u32;
}
#[link(name="user32")]
unsafe extern "system" {
    fn PostMessageW(hwnd:isize,msg:u32,w:usize,l:isize)->i32;
}
impl Drop for Session {
    fn drop(&mut self) { unsafe { UnmapViewOfFile(self.0); CloseHandle(self.1); } }
}

fn put(dst:&[AtomicU8],s:&str) {
    let len=s.floor_char_boundary(s.len().min(dst.len()-1));
    for (cell,byte) in dst.iter().zip(s.bytes().take(len).chain([0])) { cell.store(byte,Relaxed); }
}
fn get(src:&[AtomicU8])->String {
    let bytes=src.iter().map(|b|b.load(Relaxed)).take_while(|&b|b!=0).collect::<Vec<_>>();
    String::from_utf8_lossy(&bytes).into_owned()
}

// 映射在 Session 存活期间有效，跨线程和跨进程的字段均按原子访问。
unsafe impl Sync for Session {}

impl Session {
    pub fn publish(agent:&str,id:&str,title:&str,dir:&Path,main:isize,pane:isize)->Option<Self> {
        let session=Self::open(agent,id,true)?;
        put(&session.data().title,title);
        if let Some(path)=dir.to_str().filter(|s|s.len()<session.data().dir.len()) { put(&session.data().dir,path); }
        session.data().pane.store(pane,Release);
        session.data().main.store(main,Release);
        Some(session)
    }
    pub fn observe(agent:&str,id:&str)->Option<Self> { Self::open(agent,id,false) }
    // 新线程的首条 Git 命令可能先于 Host 处理 Ready。只在独立的 Git 代理进程短等同一编号，
    // 不等用户审批也不阻塞界面。未能关联仍照常弹确认框，绝不把缺少会话当成放行。
    fn for_command(agent:&str,id:&str)->Option<Self> {
        mapping(agent,id)?;
        let started=Instant::now();
        loop {
            let session=Self::observe(agent,id);
            if session.is_some() || agent!="Codex" || started.elapsed()>=std::time::Duration::from_millis(500) {
                return session
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    pub fn locate(&self,main:isize,pane:isize) {
        self.data().pane.store(pane,Release);
        self.data().main.store(main,Release);
    }
    pub fn pending_handle(&self)->Option<isize> {
        self.data().waiting.iter().map(|slot|slot.hwnd.load(Acquire)).find(|&h|!matches!(h,0|-1))
    }
    pub fn pending(&self)->Option<(isize,String)> {
        self.data().waiting.iter().find_map(|slot|{
            let hwnd=slot.hwnd.load(Acquire);
            if matches!(hwnd,0|-1) { return None }
            let summary=get(&slot.summary);
            (slot.hwnd.load(Acquire)==hwnd).then_some((hwnd,summary))
        })
    }
    pub fn blocked(&self)->Option<Decision> {
        match self.data().blocked.load(Acquire) {
            2=>Some(Decision::Denied),3=>Some(Decision::TimedOut),4=>Some(Decision::WindowFailed),5=>Some(Decision::Changed),_=>None,
        }
    }
    fn open(agent:&str,id:&str,create:bool)->Option<Self> {
        let name=mapping(agent,id)?.encode_utf16().chain([0]).collect::<Vec<_>>();
        let size=size_of::<Shared>();
        unsafe {
            let file=if create { CreateFileMappingW(-1,0,4,0,size as u32,name.as_ptr()) } else { OpenFileMappingW(6,0,name.as_ptr()) };
            if file==0 { return None }
            if create && GetLastError()==183 { CloseHandle(file); return None }
            let view=MapViewOfFile(file,6,0,0,size);
            if view.is_null() { CloseHandle(file); None } else { Some(Self(view,file)) }
        }
    }
    fn data(&self)->&Shared { unsafe { &*self.0 } }
    fn notify(&self) {
        let pane=self.data().pane.load(Acquire);
        if pane!=0 { unsafe { PostMessageW(pane,CHANGED,0,0); } }
    }
    fn waiting(&self,hwnd:isize,command:&str) {
        for slot in &self.data().waiting {
            if slot.hwnd.compare_exchange(0,-1,AcqRel,Relaxed).is_err() { continue }
            put(&slot.summary,command.lines().next().unwrap_or_default());
            slot.hwnd.store(hwnd,Release);
            self.notify();
            break
        }
    }
    fn finish(&self,hwnd:isize,result:Decision) {
        let data=self.data();
        if result!=Decision::Approved { data.blocked.store(result as u8,Release); }
        data.last.store(result as u8,Release);
        if hwnd!=0 {
            for slot in &data.waiting {
                if slot.hwnd.compare_exchange(hwnd,0,AcqRel,Relaxed).is_ok() { break }
            }
        }
        self.notify();
    }
}

pub(super) fn confirm(agent:&str,id:&str,command:&str,dir:&Path)->Decision {
    let session=Session::for_command(agent,id);
    let title=session.as_ref().map(|s|get(&s.data().title)).unwrap_or_else(||id.to_owned());
    let base=session.as_ref().map(|s|PathBuf::from(get(&s.data().dir))).filter(|p|p.is_absolute());
    let repo=super::target(command,dir);
    let scope=super::Scope::capture(&repo);
    let details=super::details(agent,&title,command,dir,base.as_deref().unwrap_or(dir));
    if command.contains('\0') || details.contains('\0') || details.len()+command.len()>16384 {
        if let Some(s)=&session { s.finish(0,Decision::WindowFailed); }
        Decision::WindowFailed
    } else {
        let decision=show(details,command.to_owned(),session.as_ref());
        if decision==Decision::Approved && scope!=super::Scope::capture(&repo) {
            if let Some(s)=session { s.finish(0,Decision::Changed); }
            Decision::Changed
        } else { decision }
    }
}

#[test]
fn early_codex_command_links_to_its_turn_even_if_ready_is_still_in_transit() {
    use std::{thread,time::Duration};
    let id=format!("early-{}",std::process::id());
    thread::scope(|scope|{
        let (end,rx)=std::sync::mpsc::channel();
        let key=&id;
        let host=scope.spawn(move ||{
            thread::sleep(Duration::from_millis(45));
            let lease=Session::publish("Codex",key,"#3",Path::new("C:/example"),123,0).unwrap();
            let _=rx.recv_timeout(Duration::from_secs(3));
            lease.blocked()
        });
        let handle=Session::for_command("Codex",&id);
        if let Some(s)=&handle { s.finish(0,Decision::Denied); }
        end.send(()).unwrap();
        assert_eq!(host.join().unwrap(),Some(Decision::Denied),"不能丢失第一步的拒绝");
    });
}

#[test]
fn results_and_parallel_waits_are_scoped_to_one_turn() {
    let id=format!("test-{}",std::process::id());
    let lease=Session::publish("Codex",&id,"#8 · 示范",Path::new("C:/demo"),123,0).unwrap();
    let other=Session::open("Codex",&id,false).unwrap();
    assert_eq!(get(&other.data().title),"#8 · 示范");
    assert_eq!(other.data().main.load(Acquire),123);
    assert!(Session::open("Claude",&id,false).is_none());
    let mut reasons=std::collections::HashSet::new();
    for (result,tag) in [(Decision::Approved,"allow"),(Decision::Denied,"deny"),(Decision::TimedOut,"timeout"),(Decision::WindowFailed,"error"),(Decision::Changed,"changed")] {
        assert!(reasons.insert(result.reason()));
        let key=match result {
            Decision::Approved=>tr("已批准","approved"),
            Decision::Denied=>tr("拒绝","denied"),
            Decision::TimedOut=>tr("不要自动重试","Do not retry automatically"),
            Decision::Changed=>tr("分支","branch"),
            Decision::WindowFailed=>tr("手动执行","manually"),
        };
        assert!(result.reason().contains(key));
        assert_eq!(result.tag(),tag);
        other.waiting(42,"git push");
        other.waiting(43,"git merge");
        assert_eq!(lease.pending(),Some((42,"git push".into())));
        other.finish(42,result);
        assert_eq!(lease.data().last.load(Acquire),result as u8);
        assert_eq!(lease.pending().unwrap().0,43);
        other.finish(43,Decision::Approved);
        assert_eq!(lease.pending(),None);
        assert_eq!(lease.blocked(),(result!=Decision::Approved).then_some(result));
    }
    drop(other);
    drop(lease);
    assert!(Session::open("Codex",&id,false).is_none());
}

const COOL:u64=1200;
const LIMIT:u64=120_000;
const DOWN:u32=0x201;
const UP:u32=0x202;

// 只接受同一次鼠标按下、松开。窗口没有默认按钮，也不处理键盘模拟的命令消息。
#[derive(Default)]
struct Choice { pressed:Option<bool> }

mod native;
use native::*;
use std::{cell::Cell,ptr::null};

impl Choice {
    fn event(&mut self,msg:u32,buttons:usize,hit:Option<bool>,ms:u64)->Option<bool> {
        if ms>=LIMIT { return Some(false) }
        if ms<COOL { self.pressed=None; return None }
        match msg {
            DOWN if buttons&1!=0=>self.pressed=hit,
            UP=>return self.pressed.take().filter(|&v|hit==Some(v)),
            0x215|0x1f=>self.pressed=None, // 丢失鼠标捕获或中断拖动
            _=>{}
        }
        None
    }
}

fn wide(s:&str)->Vec<u16> { s.encode_utf16().chain([0]).collect() }

static LARGE:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);

pub(super) fn read_theme() {
    if let Some(text)=settings_path().and_then(|path|std::fs::read_to_string(path).ok()) {
        crate::language::set(text.lines().any(|s|s=="language|en"));
        LARGE.store(text.lines().any(|s|s=="font_size|large"),Relaxed);
        PAL.set(Theme::parse(text.lines().find_map(|s|s.strip_prefix("theme|")).unwrap_or_default()));
    }
}

/// 与工作台同一套字号：标准 15，偏大 17。
fn font_size()->f32 { if LARGE.load(Relaxed) { 17. } else { 15. } }

/// 底部说明：倒计时、冷却期的用意和 Esc。
fn footnote(ms:u64)->(String,&'static str) {
    (format!("{}{}",LIMIT.saturating_sub(ms).div_ceil(1000),tr(" 秒后超时，视为拒绝","s until timeout (denied)")),
        tr("按钮 1.2 秒后可用，防止误点 · Esc 拒绝","Buttons unlock after 1.2s · Esc to deny"))
}

struct View {
    scale:f32,w:i32,h:i32,start:Instant,tick:u32,choice:Cell<Choice>,answer:Cell<Option<bool>>,
    text:Handle,mono:Handle,panel:Cell<Handle>,hover:Cell<Option<bool>>,fields:[Rect;2],
}

impl View {
    fn px(&self,n:i32)->i32 { (self.scale*n as f32).round() as i32 }
    fn elapsed(&self)->u64 { self.start.elapsed().as_millis() as u64 }
    fn hit(&self,l:isize)->Option<bool> {
        let x=l as i16 as i32;
        let y=(l>>16) as i16 as i32;
        [true,false].into_iter().find(|&allow|{
            let [a,b,c,d]=self.button(allow);
            (a..c).contains(&x) && (b..d).contains(&y)
        })
    }
    fn button(&self,allow:bool)->Rect {
        let right=self.w-self.px(if allow {24} else {172});
        [right-self.px(if allow {136} else {92}),self.h-self.px(61),right,self.h-self.px(21)]
    }
    /// 先画进内存位图再一次贴上，定时刷新倒计时不再闪烁。
    fn paint(&self,target:Handle) {
        unsafe {
            let dc=CreateCompatibleDC(target);
            let bitmap=CreateCompatibleBitmap(target,self.w.max(1),self.h.max(1));
            if dc==0 || bitmap==0 {
                if bitmap!=0 { DeleteObject(bitmap); }
                if dc!=0 { DeleteDC(dc); }
                self.draw(target);
                return
            }
            let old=SelectObject(dc,bitmap);
            self.draw(dc);
            BitBlt(target,0,0,self.w,self.h,dc,0,0,0x00cc0020);
            SelectObject(dc,old);
            DeleteObject(bitmap);
            DeleteDC(dc);
        }
    }

    fn draw(&self,dc:Handle) {
        let round=|r:Rect,fill:u32,edge:u32,radius:i32|unsafe {
            let brush=CreateSolidBrush(fill);
            let pen=CreatePen(0,1,edge);
            let (b,p)=(SelectObject(dc,brush),SelectObject(dc,pen));
            RoundRect(dc,r[0],r[1],r[2],r[3],radius,radius);
            SelectObject(dc,b);
            SelectObject(dc,p);
            DeleteObject(brush);
            DeleteObject(pen);
        };
        let label=|mut r:Rect,s:&str,color,center|unsafe {
            SetTextColor(dc,color);
            DrawTextW(dc,wide(s).as_ptr(),-1,&mut r,0x8824|u32::from(center));
        };
        let left=self.px(24);
        let ms=self.elapsed();
        unsafe { SelectObject(dc,self.text); SetBkMode(dc,1); }
        round([-1,-1,self.w+2,self.h+2],bgr(PAL.bg),bgr(PAL.bg),0);
        // 只读框外画一圈细边，和背景分开。
        for [l,t,r,b] in self.fields { round([l-self.px(6),t-self.px(6),r+self.px(6),b+self.px(6)],bgr(PAL.panel),bgr(PAL.edge),self.px(8)); }
        label([left,0,self.w,self.px(44)],tr("会话与项目目录","Session and repository"),bgr(PAL.muted),false);
        label([left,self.px(138),self.w,self.px(168)],tr("待确认的命令","Command to review"),bgr(PAL.accent),false);
        let (timeout,note)=footnote(ms);
        let end=self.button(false)[0]-self.px(12);
        let top=self.h-self.px(64);
        label([left,top,end,top+self.px(22)],&timeout,bgr(PAL.text),false);
        label([left,top+self.px(22),end,top+self.px(46)],note,bgr(PAL.muted),false);
        let choice=self.choice.take();
        let pressed=choice.pressed;
        self.choice.set(choice);
        for allow in [false,true] {
            let r=self.button(allow);
            let hot=self.hover.get()==Some(allow) && ms>=COOL;
            let down=pressed==Some(allow) && ms>=COOL;
            let (bg,fg)=if ms<COOL { (PAL.surface,PAL.muted) } else if allow { (PAL.accent,PAL.bg) } else { (PAL.hover,PAL.text) };
            let bg=if down { blend(bg,PAL.shade,0.22) } else if hot { blend(bg,if PAL.light { PAL.shade } else { PAL.text },0.12) } else { bg };
            round(r,bgr(bg),bgr(if ms<COOL { PAL.edge } else { bg }),self.px(10));
            let countdown=format!("{}{:.1}{}",tr("请等待 ","Wait "),COOL.saturating_sub(ms) as f32/1000.,tr(" 秒","s"));
            let shift=if down { self.px(1) } else { 0 };
            label([r[0],r[1]+shift,r[2],r[3]+shift],if allow && ms<COOL { &countdown } else if allow { tr("允许这一次","Allow once") } else { tr("拒绝","Deny") },bgr(fg),true);
        }
    }
}

extern "system" fn procedure(hwnd:Handle,msg:u32,w:usize,l:isize)->isize {
    unsafe {
        // 指针仅在本线程消息循环期间有效。嵌套窗口消息只通过 Cell 修改决定。
        if let Some(v)=(GetWindowLongPtrW(hwnd,-21) as *const View).as_ref() {
            match msg {
                0x10=>{ v.answer.set(Some(false)); return 0 }
                0x100..=0x109 | 0x111=>return 0,
                0x138|0x133=>{
                    SetBkColor(w as isize,bgr(PAL.panel));
                    SetTextColor(w as isize,bgr(PAL.text));
                    return v.panel.get()
                }
                0xf=>{
                    let dc=GetDC(hwnd);
                    v.paint(dc);
                    ReleaseDC(hwnd,dc);
                    ValidateRect(hwnd,null());
                    return 0
                }
                0x200|0x2a3=>{
                    // 悬停只改按钮底色，不参与决定。
                    let hit=(msg==0x200).then(||v.hit(l)).flatten();
                    if msg==0x200 && v.hover.get().is_none() {
                        TrackMouseEvent(&mut Track { size:size_of::<Track>() as u32,flags:2,hwnd,hover:0 });
                    }
                    if v.hover.replace(hit)!=hit { InvalidateRect(hwnd,null(),0); }
                    return 0
                }
                DOWN|UP|0x215|0x1f=>{
                    let hit=v.hit(l);
                    let mut choice=v.choice.take();
                    // 消息积压时，以按下时刻为准。过期始终以实际时钟为准。
                    let queued=(GetMessageTime() as u32).wrapping_sub(v.tick) as i32;
                    let ms=v.elapsed();
                    let at=if ms>=LIMIT { ms } else { ms.min(queued.max(0) as u64) };
                    if let Some(answer)=choice.event(msg,w,hit,at) { v.answer.set(Some(answer)); }
                    let capture=choice.pressed.is_some();
                    v.choice.set(choice);
                    if msg==DOWN && capture { SetCapture(hwnd); }
                    if msg==UP { ReleaseCapture(); }
                    if matches!(msg,DOWN|UP) { InvalidateRect(hwnd,null(),0); }
                    return 0
                }
                _=>{}
            }
        }
        DefWindowProcW(hwnd,msg,w,l)
    }
}

/// 字体映射器找不到时会换成别的字体，选进设备后读回实际字体名确认。
fn installed(hwnd:Handle,name:&str)->bool {
    unsafe {
        let font=CreateFontW(-16,0,0,0,400,0,0,0,1,0,0,5,0,wide(name).as_ptr());
        if font==0 { return false }
        let dc=GetDC(hwnd);
        let old=SelectObject(dc,font);
        let mut face=[0u16;64];
        let n=GetTextFaceW(dc,face.len() as i32,face.as_mut_ptr());
        SelectObject(dc,old);
        ReleaseDC(hwnd,dc);
        DeleteObject(font);
        n>0 && String::from_utf16_lossy(&face[..(n as usize).min(64)]).trim_end_matches('\0').eq_ignore_ascii_case(name)
    }
}

fn outcome(answer:Option<bool>,elapsed:u64)->Decision {
    if elapsed>=LIMIT { return Decision::TimedOut }
    match answer { Some(true)=>Decision::Approved,Some(false)=>Decision::Denied,None=>Decision::WindowFailed }
}

pub(super) fn show(details:String,command:String,session:Option<&Session>)->Decision {
    let waiting=AtomicIsize::new(0);
    let result=std::thread::scope(|scope|std::thread::Builder::new().spawn_scoped(scope,||unsafe {
        SetThreadDpiAwarenessContext(-4);
        let name=wide("DecklineGitPrompt");
        let instance=GetModuleHandleW(null());
        let class=Class { style:0,proc:procedure,class_extra:0,window_extra:0,instance,icon:0,cursor:LoadCursorW(0,32512),background:0,menu:null(),name:name.as_ptr() };
        RegisterClassW(&class);
        let main=session.map_or(0,|s|s.data().main.load(Acquire));
        let monitor=if IsWindow(main)!=0 { MonitorFromWindow(main,2) } else { MonitorFromWindow(0,1) };
        let mut info=MonitorInfo { size:size_of::<MonitorInfo>() as u32,monitor:[0;4],work:[0;4],flags:0 };
        if GetMonitorInfoW(monitor,&mut info)==0 && SystemParametersInfoW(48,0,&mut info.work,0)==0 { return Decision::WindowFailed }
        let [x,y,r,b]=info.work;
        read_theme();
        // 先在目标屏创建隐藏窗口，按窗口实际 DPI 布局后再显示。
        let title=wide(tr("Deckline · Git 操作确认","Deckline · Confirm Git operation"));
        let hwnd=CreateWindowExW(0x40000,name.as_ptr(),title.as_ptr(),0x02c80000,x+(r-x)/2,y+(b-y)/2,1,1,0,0,instance,0);
        if hwnd==0 { return Decision::WindowFailed }
        let scale=GetDpiForWindow(hwnd).max(96) as f32/96.;
        let width=((720.*scale) as i32).min(r-x);
        let height=((530.*scale) as i32).min(b-y);
        if SetWindowPos(hwnd,0,x+(r-x-width)/2,y+(b-y-height)/2,width,height,0x14)==0 {
            DestroyWindow(hwnd);
            return Decision::WindowFailed
        }
        DwmSetWindowAttribute(hwnd,20,&i32::from(!PAL.light),4);
        let mut rect=[0;4];
        GetClientRect(hwnd,&mut rect);
        // 守卫是独立的小程序，不内嵌字库：系统装有 Maple Mono NF CN 时与工作台同款，否则退回雅黑与 Consolas。字号跟随标准、偏大设置。
        let make=|name:&str|CreateFontW(-(font_size()*scale).round() as i32,0,0,0,400,0,0,0,1,0,0,5,0,wide(name).as_ptr());
        let maple=installed(hwnd,"Maple Mono NF CN");
        let font=|name:&str|make(if maple { "Maple Mono NF CN" } else { name });
        let px=|n:i32|(scale*n as f32).round() as i32;
        let fields=[[px(24),px(44),rect[2]-px(24),px(132)],[px(24),px(176),rect[2]-px(24),rect[3]-px(84)]];
        let mut v=View { scale,w:rect[2],h:rect[3],start:Instant::now(),tick:0,choice:Cell::default(),answer:Cell::new(None),
            text:font("Microsoft YaHei UI"),mono:font("Consolas"),panel:Cell::new(CreateSolidBrush(bgr(PAL.panel))),hover:Cell::new(None),fields };
        let mut edits=Vec::new();
        let mut field=|s:&str,top:i32,end:i32,font| {
            let data=wide(s);
            let edit=CreateWindowExW(0,wide("EDIT").as_ptr(),data.as_ptr(),0x50200844,v.px(24),top,v.w-v.px(48),end-top,hwnd,0,instance,0);
            let line=(font_size()*1.6*v.scale).round() as i32;
            if edit==0 || SendMessageW(edit,14,0,0) as usize!=data.len()-1 { return false }
            edits.push(edit);
            SetWindowTheme(edit,wide(if PAL.light { "Explorer" } else { "DarkMode_Explorer" }).as_ptr(),null());
            SendMessageW(edit,0x30,font as usize,0);
            SendMessageW(edit,0xd3,3,(v.px(10)*65537) as isize);
            if SendMessageW(edit,0xba,0,0) as i32*line<=end-top { ShowScrollBar(edit,1,0); }
            true
        };
        let command=command.replace("\r\n","\n").replace(['\r','\n'],"\r\n");
        let ready=v.w>=v.px(470) && v.h>=v.px(320) && v.panel.get()!=0 && v.text!=0 && v.mono!=0
            && field(&details,v.fields[0][1],v.fields[0][3],v.text) && field(&command,v.fields[1][1],v.fields[1][3],v.mono)
            && SetTimer(hwnd,1,100,0)!=0;
        if ready {
            SetWindowLongPtrW(hwnd,-21,(&v as *const View) as isize);
            if SetWindowPos(hwnd,-1,0,0,0,0,0x53)!=0 {
                v.start=Instant::now();
                v.tick=GetTickCount();
                waiting.store(hwnd,Release);
                if let Some(s)=session { s.waiting(hwnd,&command); }
                FlashWindowEx(&Flash { size:std::mem::size_of::<Flash>() as u32,hwnd,flags:2,count:4,timeout:0 });
                let mut msg=Msg::default();
                let mut last=(false,0);
                while v.answer.get().is_none() && v.elapsed()<LIMIT && GetMessageW(&mut msg,0,0,0)>0 {
                    if msg.id==0x100 && msg.w==27 { v.answer.set(Some(false)); break }
                    if (0x100..=0x109).contains(&msg.id) { continue }
                    if msg.id==THEME_CHANGED {
                        read_theme();
                        let brush=CreateSolidBrush(bgr(PAL.panel));
                        if brush!=0 { DeleteObject(v.panel.replace(brush)); }
                        DwmSetWindowAttribute(hwnd,20,&i32::from(!PAL.light),4);
                        for &edit in &edits {
                            SetWindowTheme(edit,wide(if PAL.light { "Explorer" } else { "DarkMode_Explorer" }).as_ptr(),null());
                            InvalidateRect(edit,null(),1);
                        }
                        InvalidateRect(hwnd,null(),0);
                        continue
                    }
                    // Git 确认期间主窗可能已换屏或重启，保持同一个待确认窗口，不重新计时。
                    if msg.id==0x113 && let Some(s)=session {
                        let anchor=s.data().main.load(Acquire);
                        if IsWindow(anchor)!=0 {
                            let monitor=MonitorFromWindow(anchor,2);
                            if monitor!=MonitorFromWindow(hwnd,2) && GetMonitorInfoW(monitor,&mut info)!=0 {
                                let [x,y,r,b]=info.work;
                                SetWindowPos(hwnd,0,x+(r-x-width)/2,y+(b-y-height)/2,0,0,0x15);
                            }
                        }
                    }
                    DispatchMessageW(&msg);
                    let ms=v.elapsed();
                    let next=(ms>=COOL,if ms<COOL { ms/100 } else { ms/1000 });
                    if next!=last { InvalidateRect(hwnd,null(),0); last=next; }
                }
            }
            SetWindowLongPtrW(hwnd,-21,0);
        }
        DestroyWindow(hwnd);
        for obj in [v.text,v.mono,v.panel.get()] { DeleteObject(obj); }
        outcome(v.answer.get(),v.elapsed())
    }).ok().and_then(|t|t.join().ok()).unwrap_or(Decision::WindowFailed));
    if let Some(s)=session { s.finish(waiting.load(Acquire),result); }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeout_is_distinct_from_close_and_creation_failure() {
        assert_eq!(LIMIT,120_000);
        assert_eq!(outcome(Some(true),LIMIT-1),Decision::Approved);
        assert_eq!(outcome(Some(false),10),Decision::Denied);
        assert_eq!(outcome(None,LIMIT),Decision::TimedOut);
        assert_eq!(outcome(None,0),Decision::WindowFailed);
    }
    #[test]
    #[ignore="在每块显示器短暂显示原生测试弹窗，不执行命令"]
    fn native_prompt_tracks_monitor_and_clears_wait() {
        use windows::Win32::{Foundation::{HWND,LPARAM,RECT,WPARAM},Graphics::Gdi::{HDC,HMONITOR,EnumDisplayMonitors},UI::WindowsAndMessaging as ui};
        unsafe extern "system" fn collect(m:HMONITOR,_:HDC,_:*mut RECT,data:LPARAM)->windows::core::BOOL {
            unsafe { (*(data.0 as *mut Vec<isize>)).push(m.0 as isize); }
            true.into()
        }
        unsafe {
            SetThreadDpiAwarenessContext(-4);
            let mut monitors=Vec::<isize>::new();
            let _=EnumDisplayMonitors(None,None,Some(collect),LPARAM(&mut monitors as *mut _ as isize));
            assert!(!monitors.is_empty());
            for monitor in monitors {
                let mut info=MonitorInfo {size:size_of::<MonitorInfo>() as u32,monitor:[0;4],work:[0;4],flags:0};
                assert_ne!(GetMonitorInfoW(monitor,&mut info),0);
                let [x,y,r,b]=info.work;
                let anchor=CreateWindowExW(0,wide("STATIC").as_ptr(),null(),0x80000000,x+20,y+20,100,100,0,0,GetModuleHandleW(null()),0);
                assert_ne!(anchor,0);
                let id=format!("monitor-{}",std::process::id());
                let session=Session::publish("Codex",&id,"#1",std::path::Path::new("C:/demo"),anchor,0).unwrap();
                std::thread::scope(|scope|{
                    let thread=scope.spawn(||show("Deckline test".into(),"git status".into(),Some(&session)));
                    let start=Instant::now();
                    let handle=loop {
                        if let Some((h,_))=session.pending() { break h }
                        assert!(!thread.is_finished() && start.elapsed().as_secs()<5);
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    };
                    let hwnd=HWND(handle as _);
                    let mut rect=RECT::default();
                    let measured=ui::GetWindowRect(hwnd,&mut rect);
                    let dpi=GetDpiForWindow(handle);
                    let found=MonitorFromWindow(handle,2);
                    let _=ui::ShowWindow(hwnd,ui::SW_SHOWMINNOACTIVE);
                    let restored=crate::window::focus_guard(handle);
                    let until=Instant::now()+std::time::Duration::from_millis(400);
                    while ui::GetForegroundWindow()!=hwnd && Instant::now()<until {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    let foreground=ui::GetForegroundWindow()==hwnd;
                    let visible=ui::IsWindowVisible(hwnd).as_bool() && !ui::IsIconic(hwnd).as_bool();
                    let topmost=ui::GetWindowLongW(hwnd,ui::GWL_EXSTYLE) as u32 & ui::WS_EX_TOPMOST.0!=0;
                    ui::PostMessageW(Some(hwnd),ui::WM_CLOSE,WPARAM(0),LPARAM(0)).unwrap();
                    assert_eq!(thread.join().unwrap(),Decision::Denied);
                    assert_eq!(session.pending(),None);
                    measured.unwrap();
                    eprintln!("work={:?} dpi={dpi} rect={rect:?} foreground={foreground} visible={visible} topmost={topmost}",info.work);
                    assert!(restored && visible && topmost);
                    assert_eq!(found,monitor);
                    assert_eq!(dpi,GetDpiForWindow(anchor));
                    assert!((rect.left+rect.right-x-r).abs()<=1 && (rect.top+rect.bottom-y-b).abs()<=1);
                });
                DestroyWindow(anchor);
            }
        }
    }

    #[test]
    fn footnote_explains_timeout_cooldown_and_escape() {
        let (timeout,note)=footnote(1000);
        assert!(timeout.starts_with("119") && note.contains("Esc") && note.contains("1.2"));
        assert_eq!(footnote(LIMIT).0.chars().next(),Some('0'));
    }

    #[test]
    fn typing_never_decides() {
        for key in [13,32,27,b'Y',b'N',b'y',b'n'] {
            for msg in [0x100,0x101,0x102,0x104,0x105,0x106,0x111] {
                let mut choice=Choice::default();
                assert_eq!(choice.event(msg,key as usize,Some(true),2000),None);
                assert_eq!(choice.event(UP,0,Some(true),2001),None);
            }
        }
    }
    #[test]
    fn requires_a_fresh_click_after_cooldown() {
        for hit in [Some(false),Some(true)] {
            let mut choice=Choice::default();
            for start in [0,1199] {
                assert_eq!(choice.event(DOWN,1,hit,start),None);
                assert_eq!(choice.event(UP,0,hit,start),None);
                assert_eq!(choice.event(DOWN,1,hit,start),None);
                assert_eq!(choice.event(UP,0,hit,1201),None);
            }
            assert_eq!(choice.event(DOWN,1,hit,1200),None);
            assert_eq!(choice.event(UP,0,hit.map(|v|!v),1210),None);
            assert_eq!(choice.event(DOWN,1,hit,1220),None);
            assert_eq!(choice.event(UP,0,hit,1230),hit);
            assert_eq!(choice.event(DOWN,1,hit,LIMIT-1),None);
            assert_eq!(choice.event(UP,0,hit,LIMIT),Some(false));
        }
    }
}
