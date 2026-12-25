use super::*;
use crate::json::Json;

thread_local! { static SAVED:RefCell<Option<Json>>=const { RefCell::new(None) }; }

pub(in crate::window::workspace) fn capture()->String {
    let hosts=HOSTS.get();
    let encode=|hwnd:HWND|{
        let mut p=WINDOWPLACEMENT { length:size_of::<WINDOWPLACEMENT>() as u32,..Default::default() };
        if hwnd.is_invalid() || unsafe { GetWindowPlacement(hwnd,&mut p) }.is_err() { return "null".to_owned() }
        if hwnd==hosts.second && let Some(saved)=DIFF_PLACEMENT.get() { p=saved; }
        let r=p.rcNormalPosition;
        let zoom=p.showCmd==SW_SHOWMAXIMIZED.0 as u32 || p.flags.0&WPF_RESTORETOMAXIMIZED.0!=0;
        format!("[{},{},{},{},{zoom}]",r.left,r.top,r.right,r.bottom)
    };
    format!(r#"{{"mode":{},"main":{},"second":{}}}"#,hosts.mode as usize,encode(hosts.main),encode(hosts.second))
}

pub(in crate::window::workspace) fn remember(j:&Json) { SAVED.set(Some(j.clone())); }

/// 正在重开，等一下会话还要分到两个窗口。
pub(in crate::window::workspace) fn parting()->bool { SAVED.with_borrow(|s|s.as_ref().is_some_and(|j|j.get("mode").u64()==Mode::Chats as u64)) && sidebar::columns().is_some() }

fn apply_to(hwnd:HWND,j:&Json) {
    let [l,t,r,b,zoom]=j.arr() else { return };
    let coord=|n:&Json|n.num().unwrap_or_default().clamp(-100000.,100000.) as i32;
    let mut rect=RECT { left:coord(l),top:coord(t),right:coord(r),bottom:coord(b) };
    let (width,height)=(rect.right-rect.left,rect.bottom-rect.top);
    if width<200 || height<180 { return }
    unsafe {
        let monitor=MonitorFromRect(&rect,MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() { return }
        let Some(area)=work_area(monitor) else { return };
        let w=width.min(area.right-area.left);
        let h=height.min(area.bottom-area.top);
        rect.left=rect.left.clamp(area.left,area.right-w);
        rect.top=rect.top.clamp(area.top,area.bottom-h);
        rect.right=rect.left+w;
        rect.bottom=rect.top+h;
        let p=WINDOWPLACEMENT { length:size_of::<WINDOWPLACEMENT>() as u32,rcNormalPosition:rect,
            showCmd:if zoom.bool() { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL }.0 as u32,..Default::default() };
        let _=SetWindowPlacement(hwnd,&p);
    }
}

pub(in crate::window::workspace) fn reopen()->Result<()> {
    let saved=SAVED.take().unwrap_or(Json::Null);
    apply_to(HOSTS.get().main,saved.get("main"));
    // 以前会自动占用第二块屏幕。没选过布局的先回到一个窗口、一栏会话，想要双屏再从布局菜单里选。
    if sidebar::columns().is_none() {
        sidebar::save_columns(true);
        dock::forget();
        return Ok(())
    }
    let mode=match saved.get("mode").u64() {
        2=>Mode::Chats,
        1=>Mode::Overview,
        _ if dock::reopen()=>Mode::Overview,
        _=>return Ok(()),
    };
    switch(mode)?;
    if !dock::locked() { apply_to(HOSTS.get().second,saved.get("second")); }
    Ok(())
}
