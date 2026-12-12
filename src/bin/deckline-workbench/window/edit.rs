//! 交给系统处理输入法、插入点、选区、粘贴和撤销。正文重绘时不改输入框文字。
use super::*;

pub struct Edit {
    pub hwnd: HWND,
    font: HFONT,
    dpi: u32,
    bounds: [i32;4],
}

impl Edit {
    pub fn new(parent: HWND, multi: bool) -> Result<Self> {
        unsafe {
            let flags = if multi { ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN } else { ES_AUTOHSCROLL };
            let hwnd = CreateWindowExW(WS_EX_LAYERED,w!("EDIT"),w!(""),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(flags as u32),0,0,1,1,Some(parent),None,Some(GetModuleHandleW(None)?.into()),None)?;
            SetLayeredWindowAttributes(hwnd,COLORREF(0),255,LWA_ALPHA)?;
            // EM_SETLIMITTEXT，允许粘贴长代码。
            SendMessageW(hwnd,0x00c5,Some(WPARAM(if multi { 0 } else { 4096 })),None);
            Ok(Self { hwnd,font: HFONT::default(),dpi:0,bounds:[0;4] })
        }
    }

    pub fn place(&mut self, dpi: u32, x: f32, y: f32, width: f32, height: f32) -> Result<()> {
        let px = |v: f32| (v*dpi as f32/96.).round() as i32;
        let bounds = [px(x),px(y),px(width),px(height)];
        unsafe {
            if self.dpi != dpi {
                let font = CreateFontW(-px(14.),0,0,0,FW_NORMAL.0 as i32,0,0,0,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,DEFAULT_PITCH.0 as u32,w!("Microsoft YaHei UI"));
                SendMessageW(self.hwnd,WM_SETFONT,Some(WPARAM(font.0 as usize)),Some(LPARAM(1)));
                if !self.font.is_invalid() { let _ = DeleteObject(self.font.into()); }
                self.font = font;
                self.dpi = dpi;
            }
            if self.bounds != bounds {
                SetWindowPos(self.hwnd,None,bounds[0],bounds[1],bounds[2].max(1),bounds[3].max(1),SWP_NOZORDER|SWP_NOACTIVATE|SWP_SHOWWINDOW)?;
                self.bounds = bounds;
            }
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        if self.bounds!=[0;4] {
            unsafe { let _=ShowWindow(self.hwnd,SW_HIDE); }
            self.bounds=[0;4];
        }
    }

    pub fn text(&self) -> String {
        unsafe {
            let mut data = vec![0;GetWindowTextLengthW(self.hwnd) as usize+1];
            let n = GetWindowTextW(self.hwnd,&mut data);
            String::from_utf16_lossy(&data[..n as usize])
        }
    }

    pub fn clear(&self) { unsafe { let _ = SetWindowTextW(self.hwnd,w!("")); } }

    pub fn selection(&self) -> (u32,u32) {
        let (mut a,mut b)=(0u32,0u32);
        unsafe { SendMessageW(self.hwnd,0xb0,Some(WPARAM(&mut a as *mut _ as usize)),Some(LPARAM(&mut b as *mut _ as isize))); }
        (a,b)
    }

    pub fn select(&self,from:u32,to:u32) {
        unsafe { SendMessageW(self.hwnd,0xb1,Some(WPARAM(from as usize)),Some(LPARAM(to as isize))); }
    }

    pub fn insert(&self,value:&str) {
        let text=windows::core::HSTRING::from(value);
        unsafe { SendMessageW(self.hwnd,0xc2,Some(WPARAM(1)),Some(LPARAM(text.as_ptr() as isize))); }
    }

    pub fn replace(&self, value: &str) {
        let text = windows::core::HSTRING::from(value);
        unsafe {
            let _ = SetWindowTextW(self.hwnd,&text);
            let end=GetWindowTextLengthW(self.hwnd) as u32;
            self.select(end,end);
        }
    }

    pub fn focus(&self, select_all: bool) {
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
            if select_all { SendMessageW(self.hwnd,0xb1,Some(WPARAM(0)),Some(LPARAM(-1))); }
        }
    }
}

impl Drop for Edit {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() { let _ = DestroyWindow(self.hwnd); }
            if !self.font.is_invalid() { let _ = DeleteObject(self.font.into()); }
        }
    }
}

pub fn background(dc: HDC) -> LRESULT {
    let bgr = |rgb: u32| COLORREF(rgb.swap_bytes()>>8);
    unsafe {
        SetBkColor(dc,bgr(SURFACE));
        SetTextColor(dc,bgr(TEXT));
        SetDCBrushColor(dc,bgr(SURFACE));
        LRESULT(GetStockObject(DC_BRUSH).0 as isize)
    }
}
