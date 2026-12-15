use crate::style::{PAL,bgr,Theme,settings_path,THEME_CHANGED};
use std::time::Instant;

const COOL:u64=1200;
const LIMIT:u64=90_000;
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

fn read_theme() {
    if let Some(text)=settings_path().and_then(|path|std::fs::read_to_string(path).ok()) {
        PAL.set(Theme::parse(text.lines().find_map(|s|s.strip_prefix("theme|")).unwrap_or_default()));
    }
}

struct View {
    scale:f32,w:i32,h:i32,start:Instant,tick:u32,choice:Cell<Choice>,answer:Cell<Option<bool>>,
    text:Handle,mono:Handle,panel:Cell<Handle>,
}

impl View {
    fn px(&self,n:i32)->i32 { (self.scale*n as f32).round() as i32 }
    fn elapsed(&self)->u64 { self.start.elapsed().as_millis() as u64 }
    fn button(&self,allow:bool)->Rect {
        let right=self.w-self.px(if allow {24} else {172});
        [right-self.px(if allow {136} else {92}),self.h-self.px(61),right,self.h-self.px(21)]
    }
    fn paint(&self,dc:Handle) {
        let fill=|r:Rect,color|unsafe {
            let brush=CreateSolidBrush(color);
            FillRect(dc,&r,brush);
            DeleteObject(brush);
        };
        let label=|mut r:Rect,s:&str,color,center|unsafe {
            SetTextColor(dc,color);
            DrawTextW(dc,wide(s).as_ptr(),-1,&mut r,0x824|u32::from(center));
        };
        let left=self.px(24);
        let ms=self.elapsed();
        unsafe { SelectObject(dc,self.text); SetBkMode(dc,1); }
        fill([0,0,self.w,self.h],bgr(PAL.bg));
        label([left,0,self.w,self.px(48)],"会话与项目目录",bgr(PAL.muted),false);
        label([left,self.px(114),self.w,self.px(156)],"待确认的命令",bgr(PAL.accent),false);
        label([left,self.h-self.px(61),self.button(false)[0],self.h-self.px(21)],&format!("{} 秒后自动拒绝",LIMIT.saturating_sub(ms).div_ceil(1000)),bgr(PAL.muted),false);
        for allow in [false,true] {
            let r=self.button(allow);
            let (bg,fg)=if ms<COOL { (bgr(PAL.surface),bgr(PAL.muted)) } else if allow { (bgr(PAL.accent),bgr(PAL.bg)) } else { (bgr(PAL.hover),bgr(PAL.text)) };
            fill(r,bg);
            label(r,if allow { "允许这一次" } else { "拒绝" },fg,true);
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
                DOWN|UP|0x215|0x1f=>{
                    let x=l as i16 as i32;
                    let y=(l>>16) as i16 as i32;
                    let hit=[true,false].into_iter().find(|&allow|{
                        let [a,b,c,d]=v.button(allow);
                        (a..c).contains(&x) && (b..d).contains(&y)
                    });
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
                    return 0
                }
                _=>{}
            }
        }
        DefWindowProcW(hwnd,msg,w,l)
    }
}

pub(super) fn show(details:String,command:String)->bool {
    std::thread::Builder::new().spawn(move||unsafe {
        let name=wide("DecklineGitPrompt");
        let instance=GetModuleHandleW(null());
        let class=Class { style:0,proc:procedure,class_extra:0,window_extra:0,instance,icon:0,cursor:LoadCursorW(0,32512),background:0,menu:null(),name:name.as_ptr() };
        RegisterClassW(&class);
        let mut work=[0;4];
        if SystemParametersInfoW(48,0,&mut work,0)==0 { return false }
        let [x,y,r,b]=work;
        let scale=GetDpiForSystem() as f32/96.;
        let width=((720.*scale) as i32).min(r-x);
        let height=((508.*scale) as i32).min(b-y);
        // WS_EX_APPWINDOW，WS_CLIPCHILDREN。SWP_NOACTIVATE 避免把打字焦点带走。
        let hwnd=CreateWindowExW(0x40000,name.as_ptr(),wide("Deckline  ·  Git 操作确认").as_ptr(),0x02c80000,x+(r-x-width)/2,y+(b-y-height)/2,width,height,0,0,instance,0);
        if hwnd==0 { return false }
        read_theme();
        DwmSetWindowAttribute(hwnd,20,&i32::from(!PAL.light),4);
        let mut rect=[0;4];
        GetClientRect(hwnd,&mut rect);
        let font=|name:&str|CreateFontW(-(16.*scale) as i32,0,0,0,400,0,0,0,1,0,0,5,0,wide(name).as_ptr());
        let mut v=View { scale,w:rect[2],h:rect[3],start:Instant::now(),tick:0,choice:Cell::default(),answer:Cell::new(None),
            text:font("Microsoft YaHei UI"),mono:font("Consolas"),panel:Cell::new(CreateSolidBrush(bgr(PAL.panel))) };
        let mut edits=Vec::new();
        let mut field=|s:&str,top:i32,end:i32,font| {
            let data=wide(s);
            let edit=CreateWindowExW(0,wide("EDIT").as_ptr(),data.as_ptr(),0x50200844,v.px(24),top,v.w-v.px(48),end-top,hwnd,0,instance,0);
            if edit==0 || SendMessageW(edit,14,0,0) as usize!=data.len()-1 { return false }
            edits.push(edit);
            SetWindowTheme(edit,wide(if PAL.light { "Explorer" } else { "DarkMode_Explorer" }).as_ptr(),null());
            SendMessageW(edit,0x30,font as usize,0);
            SendMessageW(edit,0xd3,3,(v.px(10)*65537) as isize);
            if SendMessageW(edit,0xba,0,0) as i32*v.px(24)<=end-top { ShowScrollBar(edit,1,0); }
            true
        };
        let command=command.replace("\r\n","\n").replace(['\r','\n'],"\r\n");
        let ready=v.w>=v.px(470) && v.h>=v.px(320) && v.panel.get()!=0 && v.text!=0 && v.mono!=0
            && field(&details,v.px(48),v.px(114),v.text) && field(&command,v.px(156),v.h-v.px(82),v.mono)
            && SetTimer(hwnd,1,100,0)!=0;
        if ready {
            SetWindowLongPtrW(hwnd,-21,(&v as *const View) as isize);
            if SetWindowPos(hwnd,-1,0,0,0,0,0x53)!=0 {
                v.start=Instant::now();
                v.tick=GetTickCount();
                FlashWindowEx(&Flash { size:std::mem::size_of::<Flash>() as u32,hwnd,flags:2,count:4,timeout:0 });
                let mut msg=Msg::default();
                let mut last=(false,0);
                while v.answer.get().is_none() && v.elapsed()<LIMIT && GetMessageW(&mut msg,0,0,0)>0 {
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
                    DispatchMessageW(&msg);
                    let ms=v.elapsed();
                    let next=(ms>=COOL,ms/1000);
                    if next!=last { InvalidateRect(hwnd,null(),0); last=next; }
                }
            }
            SetWindowLongPtrW(hwnd,-21,0);
        }
        DestroyWindow(hwnd);
        for obj in [v.text,v.mono,v.panel.get()] { DeleteObject(obj); }
        v.answer.get()==Some(true) && v.elapsed()<LIMIT
    }).is_ok_and(|thread|thread.join().unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;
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
