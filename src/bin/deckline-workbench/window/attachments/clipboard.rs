//! 只接管对话输入框。剪贴板由系统持有，复制完原始字节立即释放，再异步解码。
use super::*;
use std::{ffi::OsString,os::windows::ffi::OsStringExt};

thread_local! {
    /// 正在群聊里写话的输入框，占位文字换成插话的说明。
    static TALKING:std::cell::RefCell<std::collections::HashSet<isize>>=Default::default();
}

pub(in crate::window) fn talking(draft:HWND,on:bool) {
    let key=draft.0 as isize;
    if TALKING.with_borrow_mut(|t|if on { t.insert(key) } else { t.remove(&key) }) { unsafe { let _=InvalidateRect(Some(draft),None,true); } }
}

unsafe extern "system" fn draft_proc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM,_:usize,parent:usize) -> LRESULT {
    unsafe {
        if msg==WM_PASTE { return SendMessageW(HWND(parent as _),PASTE,None,None) }
        let result=DefSubclassProc(hwnd,msg,wp,lp);
        if msg==WM_PAINT && GetWindowTextLengthW(hwnd)==0 && !commands::composing(hwnd) {
            let dc=GetDC(Some(hwnd));
            let font=SendMessageW(hwnd,WM_GETFONT,None,None).0;
            let old=SelectObject(dc,HGDIOBJ(font as _));
            let mut rect=RECT::default();
            let _=GetClientRect(hwnd,&mut rect);
            SetTextColor(dc,COLORREF(bgr(crate::style::hint_color())));
            SetBkMode(dc,TRANSPARENT);
            let hint=if TALKING.with_borrow(|t|t.contains(&(hwnd.0 as isize))) { crate::language::tr("插一句话，下一轮两位都会看到","Add your view. Both see it next round") }
                else { crate::language::tr("输入消息 · / 指令 · @ 文件 · $ 技能","Message · / commands · @ files · $ skills") };
            let mut text=hint.encode_utf16().collect::<Vec<_>>();
            rect.left+=5;
            DrawTextW(dc,&mut text,&mut rect,DT_LEFT|DT_SINGLELINE|DT_END_ELLIPSIS|DT_NOPREFIX);
            SelectObject(dc,old);
            ReleaseDC(Some(hwnd),dc);
        }
        if matches!(msg,WM_CUT|WM_CLEAR|WM_UNDO|0xc7) || msg==WM_CHAR && matches!(wp.0,24|26) {
            SendMessageW(HWND(parent as _),SYNC_BLOCKS,None,None);
        }
        result
    }
}

pub(in crate::window) fn hook(parent:HWND,draft:HWND) -> Result<()> {
    unsafe { SetWindowSubclass(draft,Some(draft_proc),1,parent.0 as usize).ok() }
}

pub(super) fn paths(drop:HDROP) -> Checked<Vec<PathBuf>> {
    let count=unsafe { DragQueryFileW(drop,u32::MAX,None) };
    if count==0 || count as usize>MAX_ITEMS { return Err(crate::language::tr("请一次添加 1 到 32 个文件","Add 1 to 32 files at once").into()) }
    (0..count).map(|i| unsafe {
        let mut name=vec![0;DragQueryFileW(drop,i,None) as usize+1];
        let n=DragQueryFileW(drop,i,Some(&mut name));
        if n==0 { return Err(crate::language::tr("无法读取文件名","Cannot read filename").into()) }
        Ok(PathBuf::from(OsString::from_wide(&name[..n as usize])))
    }).collect()
}

enum Data { Files(Vec<PathBuf>), Text(String), Image(Vec<u8>,bool) }

pub(in crate::window) fn terminal_text(hwnd:HWND)->Option<String> {
    if let Data::Text(s)=clipboard(hwnd).ok()? { Some(s) } else { None }
}

fn clipboard(hwnd:HWND) -> Checked<Data> {
    unsafe {
        OpenClipboard(Some(hwnd)).map_err(|_|crate::language::tr("剪贴板正在使用，请重试","Clipboard busy. Try again."))?;
        struct Close;
        impl Drop for Close { fn drop(&mut self) { unsafe { let _=CloseClipboard(); } } }
        let _close=Close;
        let png=RegisterClipboardFormatW(w!("PNG"));
        // CF_HDROP、PNG、CF_UNICODETEXT、CF_DIBV5、CF_DIB。
        let format=[15,png,13,17,8].into_iter().find(|&id|id!=0 && IsClipboardFormatAvailable(id).is_ok()).ok_or(crate::language::tr("请复制文字、图片或文件","Copy text, an image or files first"))?;
        let handle=GetClipboardData(format).map_err(|_|crate::language::tr("读取剪贴板失败","Cannot read clipboard"))?;
        if format==15 { return paths(HDROP(handle.0)).map(Data::Files) }
        let mem=HGLOBAL(handle.0);
        let len=GlobalSize(mem);
        if len==0 || len>MAX_BYTES { return Err(crate::language::tr("剪贴板为空或超过 48 MB","Clipboard empty or over 48 MB").into()) }
        let ptr=GlobalLock(mem);
        if ptr.is_null() { return Err(crate::language::tr("读取剪贴板失败","Cannot read clipboard").into()) }
        let data=if format==13 {
            let wide=std::slice::from_raw_parts(ptr.cast::<u16>(),(len/2).min(MAX_TEXT*2+1));
            let end=wide.iter().position(|&c|c==0).unwrap_or(wide.len());
            String::from_utf16(&wide[..end]).map(Data::Text).map_err(|_|crate::language::tr("剪贴板文字编码不正确或过长","Clipboard text too long or invalid").into())
        } else {
            Ok(Data::Image(std::slice::from_raw_parts(ptr.cast(),len).to_vec(),format!=png))
        };
        let _=GlobalUnlock(mem);
        data
    }
}

impl App {
    pub(in crate::window) fn paste(&mut self,hwnd:HWND) -> Checked<()> {
        self.can_attach()?;
        match clipboard(hwnd)? {
            Data::Files(files)=>self.attach(hwnd,files),
            Data::Text(text)=>self.paste_text(text),
            Data::Image(data,dib)=>self.files.load(hwnd,1,move |_| {
                let bytes=if dib { picture::bmp(data)? } else { data };
                Ok(vec![Item::Image(crate::language::tr("剪贴板","Clipboard").into(),picture::load(&bytes)?)])
            }),
        }
    }

    pub(in crate::window) fn dropped(&mut self,hwnd:HWND,drop:HDROP,composer:f32) -> Checked<()> {
        let mut point=POINT::default();
        let files=paths(drop);
        unsafe { let _=DragQueryPoint(drop,&mut point); DragFinish(drop); }
        self.accept_files(hwnd,files?,point.y,composer)
    }

    pub(super) fn accept_files(&mut self,hwnd:HWND,files:Vec<PathBuf>,y:i32,composer:f32)->Checked<()> {
        if self.cli_visible() { self.give_cli_files(&files); return Ok(()) }
        if files.len()==1 && (y as f32)<composer*self.scale && files[0].extension().is_some_and(|s|
            s.eq_ignore_ascii_case("jsonl") || s.eq_ignore_ascii_case("ndjson")) {
            self.open(hwnd,files[0].clone());
            return Ok(())
        }
        self.attach(hwnd,files)
    }
}

pub(in crate::window) fn choose_files(hwnd:HWND,skill:bool) -> Option<Vec<PathBuf>> {
    let mut data=vec![0u16;65536];
    let mut dialog=OPENFILENAMEW {
        lStructSize:size_of::<OPENFILENAMEW>() as u32,hwndOwner:hwnd,lpstrFile:PWSTR(data.as_mut_ptr()),nMaxFile:data.len() as u32,
        lpstrTitle:if crate::language::is_en() { w!("Add images or text files · Send file contents") } else { w!("添加图片或文本文件 · 发送文件内容") },
        lpstrFilter:if crate::language::is_en() { w!("Images and text files\0*.*\0Images\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp\0\0") } else { w!("图片和文本文件\0*.*\0图片\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp\0\0") },
        Flags:OFN_ALLOWMULTISELECT|OFN_FILEMUSTEXIST|OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_EXPLORER,
        ..Default::default()
    };
    let folder=std::env::var_os("USERPROFILE").map(PathBuf::from).map(|p|p.join(".claude/skills"))
        .filter(|p|p.is_dir()).map(|p|windows::core::HSTRING::from(p.as_os_str()));
    if skill {
        dialog.lpstrTitle=if crate::language::is_en() { w!("Add only this SKILL.md to the current draft") } else { w!("选择技能 · 仅将这份 SKILL.md 的正文加入当前草稿") };
        dialog.lpstrFilter=if crate::language::is_en() { w!("Skill instructions\0SKILL.md\0\0") } else { w!("技能说明\0SKILL.md\0\0") };
        dialog.Flags=OFN_FILEMUSTEXIST|OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_EXPLORER;
        if let Some(dir)=&folder { dialog.lpstrInitialDir=windows::core::PCWSTR(dir.as_ptr()); }
    }
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() { return None }
    let mut parts=data.split(|&c| c==0).take_while(|s|!s.is_empty()).map(OsString::from_wide);
    let first=PathBuf::from(parts.next()?);
    let mut paths:Vec<_>=parts.map(|file|first.join(file)).collect();
    if paths.is_empty() { paths.push(first); }
    Some(paths)
}
