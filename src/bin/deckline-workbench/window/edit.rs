//! 交给系统处理输入法、插入点、选区、粘贴和撤销。正文重绘时不改输入框文字。
use super::*;

// EDIT 的位置按 UTF-16 计数。中文连续成段，英数标识符成段，路径分隔符和标点各自停靠。
fn word_target(text:&str,at:u32,right:bool)->u32 {
    let mut pos=0;
    let mut previous=None;
    let mut left=0;
    for ch in text.chars() {
        let group=if ch.is_whitespace() { 1 } else if ch.is_ascii_alphanumeric() { 2 }
            else if ch.is_alphanumeric() { 3 } else { 0 };
        if group==0 || previous!=Some(group) {
            if pos>=at && !right { return left }
            if pos>at { return pos }
            left=pos;
        }
        previous=Some(group);
        pos+=ch.len_utf16() as u32;
    }
    if right { pos } else { left }
}

pub struct Edit {
    pub hwnd: HWND,
    font: HFONT,
    dpi: u32,
    font_px:i32,
    multi:bool,
    theme:Theme,
    bounds: [i32;4],
}

// EDIT 没有系统滚动条时自己累计触控板的小步滚动，滚动不移动插入点或选区。
unsafe extern "system" fn multiline(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM,_:usize,parent:usize)->LRESULT {
    unsafe {
        if msg==WM_MOUSEWHEEL {
            let delta=GetWindowLongPtrW(hwnd,GWLP_USERDATA)-(wp.0>>16) as i16 as isize*3;
            SetWindowLongPtrW(hwnd,GWLP_USERDATA,delta%120);
            if delta/120!=0 {
                SendMessageW(hwnd,0xb6,None,Some(LPARAM(delta/120))); // EM_LINESCROLL
            }
            return LRESULT(0)
        }
        let result=DefSubclassProc(hwnd,msg,wp,lp);
        if matches!(msg,0xb6|WM_VSCROLL|WM_KEYDOWN|WM_CHAR|WM_LBUTTONUP|WM_SETTEXT|0xb1|0xc2) {
            let _=InvalidateRect(Some(HWND(parent as _)),None,false);
        }
        result
    }
}

impl Edit {
    pub fn new(parent: HWND, multi: bool) -> Result<Self> {
        unsafe {
            let flags = if multi { ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN } else { ES_AUTOHSCROLL };
            let hwnd = CreateWindowExW(WS_EX_LAYERED,w!("EDIT"),w!(""),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(flags as u32),0,0,1,1,Some(parent),None,Some(GetModuleHandleW(None)?.into()),None)?;
            SetLayeredWindowAttributes(hwnd,COLORREF(0),255,LWA_ALPHA)?;
            if multi { SetWindowSubclass(hwnd,Some(multiline),2,parent.0 as usize).ok()?; }
            // EM_SETLIMITTEXT，允许粘贴长代码。
            SendMessageW(hwnd,0x00c5,Some(WPARAM(if multi { 0 } else { 4096 })),None);
            Ok(Self { hwnd,font: HFONT::default(),dpi:0,font_px:0,multi,theme:PAL.theme(),bounds:[0;4] })
        }
    }

    pub fn place(&mut self, dpi: u32, x: f32, y: f32, width: f32, height: f32) -> Result<()> {
        let px = |v: f32| (v*dpi as f32/96.).round() as i32;
        // 大字号单行输入框向上下各扩一点，保持文字中心和外框对齐。
        let extra=if self.multi { 0. } else { (SIZE.get().project-METRICS.project)*2. };
        let bounds = [px(x),px(y-extra/2.),px(width),px(height+extra)];
        unsafe {
            let size=px(SIZE.get().project);
            let changed=self.dpi!=dpi || self.font_px!=size;
            // 重排前记下首行的字符位置，保留原生控件的选区和撤销栈。
            let anchor=if changed && self.dpi!=0 && GetWindowLongW(self.hwnd,GWL_STYLE)&ES_MULTILINE!=0 {
                let line=SendMessageW(self.hwnd,0xce,None,None);
                Some(SendMessageW(self.hwnd,0xbb,Some(WPARAM(line.0 as usize)),None).0)
            } else { None };
            if changed {
                let font = CreateFontW(-size,0,0,0,FW_NORMAL.0 as i32,0,0,0,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,DEFAULT_PITCH.0 as u32,crate::fonts::FAMILY);
                SendMessageW(self.hwnd,WM_SETFONT,Some(WPARAM(font.0 as usize)),Some(LPARAM(1)));
                if !self.font.is_invalid() { let _ = DeleteObject(self.font.into()); }
                self.font = font;
                self.font_px=size;
                self.dpi = dpi;
            }
            if self.bounds != bounds {
                SetWindowPos(self.hwnd,None,bounds[0],bounds[1],bounds[2].max(1),bounds[3].max(1),SWP_NOZORDER|SWP_NOACTIVATE|SWP_SHOWWINDOW)?;
                self.bounds = bounds;
            }
            if let Some(pos)=anchor.filter(|p|*p>=0) {
                let line=SendMessageW(self.hwnd,0xc9,Some(WPARAM(pos as usize)),None);
                let first=SendMessageW(self.hwnd,0xce,None,None);
                SendMessageW(self.hwnd,0xb6,None,Some(LPARAM(line.0-first.0)));
            }
            // 分层 EDIT 自己保留背景位图。仅重画父窗口不会让它重新查询文字和背景色。
            if self.theme!=PAL.theme() {
                self.theme=PAL.theme();
                let _=RedrawWindow(Some(self.hwnd),None,None,RDW_INVALIDATE|RDW_ERASE|RDW_UPDATENOW);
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

    pub fn scroll_mark(&self,p:&Paint) {
        let [x,y,w,h]=self.bounds;
        if h<=0 || self.dpi==0 { return }
        unsafe {
            let lines=SendMessageW(self.hwnd,0xba,None,None).0 as i32;
            if lines<=1 { return }
            let first=SendMessageW(self.hwnd,0xce,None,None).0 as i32;
            let dc=GetDC(Some(self.hwnd));
            let old=SelectObject(dc,self.font.into());
            let mut metrics=TEXTMETRICW::default();
            let _=GetTextMetricsW(dc,&mut metrics);
            SelectObject(dc,old);
            ReleaseDC(Some(self.hwnd),dc);
            let visible=(h/metrics.tmHeight.max(1)).max(1);
            if visible>=lines { return }
            let scale=96./self.dpi as f32;
            let height=h as f32*scale;
            let thumb=(height*visible as f32/lines as f32).max(7.).min(height);
            let top=(height-thumb)*first.min(lines-visible) as f32/(lines-visible) as f32;
            p.round((x+w) as f32*scale+2.,y as f32*scale+top,3.,thumb,1.5,PAL.edge);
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

    pub fn word(&self,right:bool,extend:bool) {
        let (low,high)=self.selection();
        // EM_GETSEL 会排序。反向选区的光标在左端，必须把另一端保留为锚点。
        let backwards=low!=high && unsafe {
            let mut caret=POINT::default();
            let point=SendMessageW(self.hwnd,0xd6,Some(WPARAM(low as usize)),None).0;
            GetFocus()==self.hwnd && GetCaretPos(&mut caret).is_ok() && point!=-1 &&
                caret.x==point as i16 as i32 && caret.y==(point>>16) as i16 as i32
        };
        let (anchor,at)=if backwards { (high,low) } else { (low,high) };
        let target=word_target(&self.text(),at,right);
        self.select(if extend { anchor } else { target },target);
        unsafe { SendMessageW(self.hwnd,0xb7,None,None); }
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
            if select_all {
                self.select(0,0);
                SendMessageW(self.hwnd,0xb7,None,None); // EM_SCROLLCARET，隐藏时写入的名称可能还停在末尾。
                SendMessageW(self.hwnd,0xb1,Some(WPARAM(0)),Some(LPARAM(-1)));
            }
        }
    }
}

#[test]
fn multiline_wheel_keeps_selection_and_accumulates_small_steps() {
    let hwnd=create().unwrap();
    let mut edit=Edit::new(hwnd,true).unwrap();
    edit.place(96,0.,0.,260.,60.).unwrap();
    edit.replace(&"内容\r\n".repeat(40));
    edit.select(1,2);
    let top=||unsafe { SendMessageW(edit.hwnd,0xce,None,None).0 };
    let wheel=|d:i16|unsafe { SendMessageW(edit.hwnd,WM_MOUSEWHEEL,Some(WPARAM((d as u16 as usize)<<16)),None); };
    let at=top();
    wheel(-20);
    assert_eq!(top(),at);
    wheel(-20);
    assert_eq!(top(),at+1);
    wheel(-120);
    assert_eq!(top(),at+4);
    wheel(120);
    assert_eq!(top(),at+1);
    assert_eq!(edit.selection(),(1,2));
    drop(edit);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn mixed_word_stops_use_native_offsets_in_both_directions() {
    for parts in [
        vec!["检查","Deck2","文件","，","中文","。"," ","ab12","_","3","\r\n","😀","好"],
        vec!["C",":","\\","项目","\\","src","/","my","-","file",".","rs","(","a","[","2","]",")"],
        vec!["「","一段话","」","、","；","：","（","Hello2","）","  \t","世界"],
    ] {
        let s=parts.concat();
        let mut at=0;
        for part in parts {
            let next=at+part.encode_utf16().count() as u32;
            assert_eq!(word_target(&s,at,true),next,"{part}");
            assert_eq!(word_target(&s,next,false),at,"{part}");
            at=next;
        }
        assert_eq!(word_target(&s,0,false),0);
        assert_eq!(word_target(&s,at,true),at);
    }
    assert_eq!(word_target("测试Hello42",4,false),2);
    assert_eq!(word_target("测试Hello42",4,true),9);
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
    let native=|rgb|COLORREF(bgr(rgb));
    unsafe {
        SetBkColor(dc,native(PAL.draft));
        SetTextColor(dc,native(PAL.text));
        SetDCBrushColor(dc,native(PAL.draft));
        LRESULT(GetStockObject(DC_BRUSH).0 as isize)
    }
}
