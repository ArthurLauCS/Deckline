//! OLE 提供进入、离开通知。只接收资源管理器的文件列表，永远只返回复制效果。
use super::*;
use std::{cell::Cell,ffi::c_void};
use windows::{core::{GUID,HRESULT,IUnknown,IUnknown_Vtbl,Interface},Win32::{Foundation::{POINTL,S_OK,E_NOINTERFACE,E_POINTER},System::{
    Com::{FORMATETC,IDataObject,DVASPECT_CONTENT,TYMED_HGLOBAL},Ole::*,SystemServices::MODIFIERKEYS_FLAGS,
}}};

type Raw=*mut c_void;
#[repr(C)]
struct Target {
    table:&'static IDropTarget_Vtbl,
    refs:Cell<u32>,
    hwnd:HWND,
    accepts:Cell<bool>,
}

const FILES:FORMATETC=FORMATETC { cfFormat:15,ptd:std::ptr::null_mut(),dwAspect:DVASPECT_CONTENT.0,lindex:-1,tymed:TYMED_HGLOBAL.0 as u32 };

// 仅在注册它的 STA 窗口线程中使用，引用从 1 开始，注销后由最后一次 Release 回收。
unsafe extern "system" fn query(this:Raw,id:*const GUID,out:*mut Raw)->HRESULT {
    unsafe {
        if id.is_null() || out.is_null() { return E_POINTER }
        *out=std::ptr::null_mut();
        if *id!=IUnknown::IID && *id!=IDropTarget::IID { return E_NOINTERFACE }
        add_ref(this);
        *out=this;
        S_OK
    }
}
unsafe extern "system" fn add_ref(this:Raw)->u32 {
    let t=unsafe { &*this.cast::<Target>() };
    let n=t.refs.get()+1;
    t.refs.set(n);
    n
}
unsafe extern "system" fn release(this:Raw)->u32 {
    let t=unsafe { &*this.cast::<Target>() };
    let n=t.refs.get()-1;
    t.refs.set(n);
    if n==0 { unsafe { drop(Box::from_raw(this.cast::<Target>())); } }
    n
}

fn highlight(hwnd:HWND,on:bool) {
    with_app(hwnd,|a|{
        if a.drop_hover!=on {
            a.drop_hover=on;
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
        }
    });
}
unsafe extern "system" fn enter(this:Raw,data:Raw,keys:MODIFIERKEYS_FLAGS,pt:POINTL,effect:*mut DROPEFFECT)->HRESULT {
    unsafe {
        let t=&*this.cast::<Target>();
        t.accepts.set(IDataObject::from_raw_borrowed(&data).is_some_and(|d|d.QueryGetData(&FILES)==S_OK));
        over(this,keys,pt,effect)
    }
}
unsafe extern "system" fn over(this:Raw,_:MODIFIERKEYS_FLAGS,_:POINTL,effect:*mut DROPEFFECT)->HRESULT {
    unsafe {
        if effect.is_null() { return E_POINTER }
        let t=&*this.cast::<Target>();
        let accept=t.accepts.get() && (*effect&DROPEFFECT_COPY)==DROPEFFECT_COPY;
        *effect=if accept { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
        highlight(t.hwnd,accept);
        S_OK
    }
}
unsafe extern "system" fn leave(this:Raw)->HRESULT {
    let t=unsafe { &*this.cast::<Target>() };
    t.accepts.set(false);
    highlight(t.hwnd,false);
    S_OK
}
unsafe extern "system" fn receive(this:Raw,data:Raw,_:MODIFIERKEYS_FLAGS,pt:POINTL,effect:*mut DROPEFFECT)->HRESULT {
    unsafe {
        if effect.is_null() { return E_POINTER }
        let hwnd=(*this.cast::<Target>()).hwnd;
        let _=leave(this);
        let allowed=(*effect&DROPEFFECT_COPY)==DROPEFFECT_COPY;
        *effect=DROPEFFECT_NONE;
        if !allowed { return S_OK }
        let Some(data)=IDataObject::from_raw_borrowed(&data) else { return E_POINTER };
        let Ok(mut medium)=data.GetData(&FILES) else { return S_OK };
        let paths=(medium.tymed==TYMED_HGLOBAL.0 as u32).then(||clipboard::paths(HDROP(medium.u.hGlobal.0)));
        ReleaseStgMedium(&mut medium);
        let Some(paths)=paths else { return S_OK };
        let mut p=POINT {x:pt.x,y:pt.y};
        if !ScreenToClient(hwnd,&mut p).as_bool() { return S_OK }
        with_app(hwnd,|a|{
            let height=a.size.1 as f32/a.scale;
            match paths.and_then(|files|a.accept_files(hwnd,files,p.y,height-FOOT-a.composer(height))) {
                Ok(())=>*effect=DROPEFFECT_COPY,
                Err(e)=>a.info=e,
            }
            let _=InvalidateRect(Some(hwnd),None,false);
        });
        S_OK
    }
}

static TABLE:IDropTarget_Vtbl=IDropTarget_Vtbl {
    base__:IUnknown_Vtbl { QueryInterface:query,AddRef:add_ref,Release:release },
    DragEnter:enter,DragOver:over,DragLeave:leave,Drop:receive,
};

fn interface(hwnd:HWND)->IDropTarget {
    let target=Box::new(Target { table:&TABLE,refs:Cell::new(1),hwnd,accepts:Cell::new(false) });
    unsafe { IDropTarget::from_raw(Box::into_raw(target).cast()) }
}

pub(in crate::window) fn register(hwnd:HWND) {
    let interface=interface(hwnd);
    // 旧式 WM_DROPFILES 仍可在 OLE 注册失败的环境中使用。
    unsafe { let _=RegisterDragDrop(hwnd,&interface); }
}

#[test]
fn shell_file_hover_offers_copy_only_and_leaving_resets_it() {
    unsafe {
        OleInitialize(None).unwrap();
        let hwnd=create().unwrap();
        let target=interface(hwnd);
        RegisterDragDrop(hwnd,&target).unwrap();
        let path=windows::core::HSTRING::from(std::env::current_exe().unwrap().as_os_str());
        let item:IShellItem=SHCreateItemFromParsingName(&path,None).unwrap();
        let data:IDataObject=item.BindToHandler(None,&BHID_DataObject).unwrap();
        let point=POINTL::default();
        let mut effect=DROPEFFECT_MOVE|DROPEFFECT_COPY;
        target.DragEnter(&data,Default::default(),point,&mut effect).unwrap();
        assert_eq!(effect,DROPEFFECT_COPY);
        target.DragLeave().unwrap();
        target.DragOver(Default::default(),point,&mut effect).unwrap();
        assert_eq!(effect,DROPEFFECT_NONE);
        RevokeDragDrop(hwnd).unwrap();
        drop((target,data,item));
        DestroyWindow(hwnd).unwrap();
        OleUninitialize();
    }
}
