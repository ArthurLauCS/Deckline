// 与 rustc 直接编译的命令入口共用，仅声明本窗口用到的系统接口。
pub type Handle=isize;
#[repr(C)]
pub struct Class {
    pub style:u32, pub proc:extern "system" fn(Handle,u32,usize,isize)->isize,
    pub class_extra:i32,pub window_extra:i32,pub instance:Handle,pub icon:Handle,pub cursor:Handle,
    pub background:Handle,pub menu:*const u16,pub name:*const u16,
}
#[repr(C)]
#[derive(Default)]
pub struct Msg {
    pub hwnd:Handle,pub id:u32,pub w:usize,pub l:isize,pub time:u32,pub pt:[i32;2],pub private:u32,
}
#[repr(C)]
pub struct Flash { pub size:u32,pub hwnd:Handle,pub flags:u32,pub count:u32,pub timeout:u32 }
pub type Rect=[i32;4];
#[repr(C)]
pub struct Track { pub size:u32,pub flags:u32,pub hwnd:Handle,pub hover:u32 }
#[repr(C)]
pub struct MonitorInfo { pub size:u32,pub monitor:Rect,pub work:Rect,pub flags:u32 }

#[link(name="kernel32")]
unsafe extern "system" {
    pub fn GetModuleHandleW(name:*const u16)->Handle;
    pub fn GetTickCount()->u32;
}
#[link(name="user32")]
unsafe extern "system" {
    pub fn RegisterClassW(class:&Class)->u16;
    pub fn LoadCursorW(instance:Handle,cursor:usize)->Handle;
    pub fn CreateWindowExW(ex:u32,class:*const u16,title:*const u16,style:u32,x:i32,y:i32,w:i32,h:i32,parent:Handle,menu:Handle,instance:Handle,param:usize)->Handle;
    pub fn DestroyWindow(hwnd:Handle)->i32;
    pub fn DefWindowProcW(hwnd:Handle,id:u32,w:usize,l:isize)->isize;
    pub fn GetWindowLongPtrW(hwnd:Handle,index:i32)->isize;
    pub fn SetWindowLongPtrW(hwnd:Handle,index:i32,value:isize)->isize;
    pub fn SetWindowPos(hwnd:Handle,after:Handle,x:i32,y:i32,w:i32,h:i32,flags:u32)->i32;
    pub fn FlashWindowEx(info:&Flash)->i32;
    pub fn SendMessageW(hwnd:Handle,id:u32,w:usize,l:isize)->isize;
    pub fn SetTimer(hwnd:Handle,id:usize,ms:u32,proc:usize)->usize;
    pub fn GetMessageW(msg:&mut Msg,hwnd:Handle,min:u32,max:u32)->i32;
    pub fn DispatchMessageW(msg:&Msg)->isize;
    pub fn InvalidateRect(hwnd:Handle,rect:*const Rect,erase:i32)->i32;
    pub fn GetClientRect(hwnd:Handle,rect:&mut Rect)->i32;
    pub fn GetDC(hwnd:Handle)->Handle;
    pub fn ReleaseDC(hwnd:Handle,dc:Handle)->i32;
    pub fn ValidateRect(hwnd:Handle,rect:*const Rect)->i32;
    pub fn FillRect(dc:Handle,rect:&Rect,brush:Handle)->i32;
    pub fn DrawTextW(dc:Handle,s:*const u16,n:i32,rect:&mut Rect,format:u32)->i32;
    pub fn SetCapture(hwnd:Handle)->Handle;
    pub fn ReleaseCapture()->i32;
    pub fn GetMessageTime()->i32;
    pub fn SystemParametersInfoW(action:u32,param:u32,out:&mut Rect,flags:u32)->i32;
    pub fn ShowScrollBar(hwnd:Handle,bar:i32,show:i32)->i32;
    pub fn SetThreadDpiAwarenessContext(context:Handle)->Handle;
    pub fn IsWindow(hwnd:Handle)->i32;
    pub fn MonitorFromWindow(hwnd:Handle,flags:u32)->Handle;
    pub fn GetMonitorInfoW(monitor:Handle,info:&mut MonitorInfo)->i32;
    pub fn GetDpiForWindow(hwnd:Handle)->u32;
    pub fn TrackMouseEvent(track:&mut Track)->i32;
}
#[link(name="gdi32")]
unsafe extern "system" {
    pub fn CreateFontW(height:i32,width:i32,esc:i32,orient:i32,weight:i32,italic:u32,underline:u32,strike:u32,charset:u32,out:u32,clip:u32,quality:u32,pitch:u32,name:*const u16)->Handle;
    pub fn SelectObject(dc:Handle,obj:Handle)->Handle;
    pub fn CreateSolidBrush(color:u32)->Handle;
    pub fn DeleteObject(obj:Handle)->i32;
    pub fn SetTextColor(dc:Handle,color:u32)->u32;
    pub fn SetBkColor(dc:Handle,color:u32)->u32;
    pub fn SetBkMode(dc:Handle,mode:i32)->i32;
    pub fn CreateCompatibleDC(dc:Handle)->Handle;
    pub fn CreateCompatibleBitmap(dc:Handle,w:i32,h:i32)->Handle;
    pub fn BitBlt(dst:Handle,x:i32,y:i32,w:i32,h:i32,src:Handle,sx:i32,sy:i32,rop:u32)->i32;
    pub fn DeleteDC(dc:Handle)->i32;
    pub fn CreatePen(style:i32,width:i32,color:u32)->Handle;
    pub fn RoundRect(dc:Handle,l:i32,t:i32,r:i32,b:i32,w:i32,h:i32)->i32;
    pub fn GetTextFaceW(dc:Handle,n:i32,name:*mut u16)->i32;
}
#[link(name="uxtheme")]
unsafe extern "system" {
    pub fn SetWindowTheme(hwnd:Handle,theme:*const u16,classes:*const u16)->i32;
}
#[link(name="dwmapi")]
unsafe extern "system" {
    pub fn DwmSetWindowAttribute(hwnd:Handle,attr:u32,value:&i32,size:u32)->i32;
}
