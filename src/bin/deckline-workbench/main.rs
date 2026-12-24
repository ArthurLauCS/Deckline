#![windows_subsystem = "windows"]
//! 独立工作台，项目和会话设置与主程序隔离。
#[allow(dead_code)]
#[path = "../../editors.rs"]
mod editors;
include!("backend.rs");
#[cfg_attr(test,allow(dead_code))]
mod bridge;
#[cfg(test)]
#[allow(dead_code)]
#[path="../deckline-host/server.rs"]
mod host_tests;
#[cfg(test)]
mod journal;
mod fonts;
// 复用正式版的分组、拖放和设置格式，工作台单独保存。
mod config {
    pub use crate::language::{tr,is_en};
    pub type WorkArea=(i32,i32,i32,i32);
    #[cfg(test)]
    pub fn temp_path()->std::path::PathBuf {
        std::env::temp_dir().join(format!("deckline-shared-{:?}",unsafe { windows::Win32::System::Com::CoCreateGuid() }.unwrap()))
    }
    #[cfg(test)]
    pub struct TempDir(pub std::path::PathBuf);
    #[cfg(test)]
    impl Drop for TempDir {
        fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); }
    }
}
// 和 Deckline 主程序共用本机账号的额度查询、重置时间和系统接口。
mod dock { pub type Rect=crate::config::WorkArea; }
#[allow(dead_code)]
#[path = "../../sys.rs"]
mod sys;
#[allow(dead_code)]
#[path = "../../tokens.rs"]
mod tokens;
#[allow(dead_code)]
#[path = "../../clock.rs"]
mod clock;
#[allow(dead_code)]
#[path = "../../quota.rs"]
mod quota;
#[allow(dead_code)]
#[path = "../../agy.rs"]
mod agy;
#[allow(dead_code)]
#[path = "../../deck.rs"]
mod deck;
#[allow(dead_code)]
#[path = "../../gfx.rs"]
mod gfx;
#[allow(dead_code)]
#[path = "../../theme.rs"]
mod theme;
mod relay_text;
mod history;
mod highlight;
mod reader;
mod style;
mod window;

fn isolation()->windows::core::Result<Option<windows::core::HSTRING>> {
    if std::env::var_os("DECKLINE_DATA_DIR").is_none() && std::env::var_os("DECKLINE_HOST_PIPE").is_none() { return Ok(None) }
    Ok(Some(transport::name()?.rsplit('\\').next().unwrap().into()))
}

fn instance()->windows::core::Result<Option<windows::Win32::Foundation::HANDLE>> {
    let id=isolation()?;
    let name=if let Some(id)=&id { format!("Local\\DecklineWorkbench.{id}") } else { "Local\\DecklineWorkbench.Instance".into() };
    acquire(&name,id.as_ref())
}

fn acquire(name:&str,id:Option<&windows::core::HSTRING>)->windows::core::Result<Option<windows::Win32::Foundation::HANDLE>> {
    use windows::{core::w,Win32::{Foundation::*,System::Threading::CreateMutexW,UI::{WindowsAndMessaging::*,Input::KeyboardAndMouse::IsWindowEnabled}}};
    let name=windows::core::HSTRING::from(name);
    unsafe {
        // 彻底退出最多给模型 8 秒清理，再留出窗口销毁和保存时间。
        for _ in 0..240 {
            // 默认安全属性创建不可继承的句柄，Host 和 CLI 都不能延长它的寿命。
            let lock=CreateMutexW(None,false,&name)?;
            if GetLastError()!=ERROR_ALREADY_EXISTS { return Ok(Some(lock)) }
            CloseHandle(lock)?;
            let mut prev=None;
            while let Ok(frame)=FindWindowExW(None,prev,w!("DecklineWorkbench"),None) {
                prev=Some(frame);
                if let Some(id)=id {
                    if GetPropW(frame,id).is_invalid() { continue }
                } else if !GetPropW(frame,w!("Deckline.Isolated")).is_invalid() { continue }
                if !IsWindowEnabled(frame).as_bool() || !GetPropW(frame,w!("Deckline.Closing")).is_invalid() { continue }
                if IsIconic(frame).as_bool() { let _=ShowWindowAsync(frame,SW_RESTORE); }
                if SetForegroundWindow(frame).as_bool() || IsWindowEnabled(frame).as_bool() { return Ok(None) }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Err(windows::core::Error::from(ERROR_TIMEOUT))
    }
}

#[test]
fn reopen_after_frame_destroyed_waits_for_non_inheritable_lock() {
    use windows::Win32::{Foundation::*,System::Threading::CreateMutexW};
    let name=format!("Local\\Deckline.Reopen.{}",std::process::id());
    let old=unsafe { CreateMutexW(None,false,&windows::core::HSTRING::from(&name)).unwrap() }.0 as usize;
    let release=std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        unsafe { CloseHandle(HANDLE(old as _)).unwrap(); }
    });
    let lock=acquire(&name,Some(&windows::core::HSTRING::from(&name))).unwrap();
    release.join().unwrap();
    unsafe {
        let lock=lock.expect("旧窗口销毁后仍需重新抢锁");
        let mut flags=0;
        GetHandleInformation(lock,&mut flags).unwrap();
        assert_eq!(flags & HANDLE_FLAG_INHERIT.0,0);
        CloseHandle(lock).unwrap();
    }
}

fn main() {
    // 旧钩子仍可能指向工作台。继承原标准流，执行逻辑和退出码都由同目录的 Host 提供。
    if std::env::args_os().nth(1).is_some_and(|a|a=="--dispatch" || a=="--gemini-hook") {
        use std::os::windows::process::CommandExt;
        let status=std::env::current_exe().and_then(|exe|std::process::Command::new(exe.with_file_name("deckline-host.exe"))
            .args(std::env::args_os().skip(1)).creation_flags(0x08000000).status());
        std::process::exit(status.ok().and_then(|s|s.code()).unwrap_or(2));
    }
    // 测试根目录只在启动线程设置，所有守卫和子进程继承同一目录。
    if let Some(root)=std::env::var_os("DECKLINE_DATA_DIR").map(std::path::PathBuf::from).filter(|p|p.is_absolute()) {
        unsafe { std::env::set_var("LOCALAPPDATA",root); }
    }
    fault::install("workbench");
    let _instance=match instance() {
        Ok(Some(lock))=>lock,
        Ok(None)=>return,
        Err(e)=>{
            let message=if e.code()==windows::Win32::Foundation::ERROR_TIMEOUT.to_hresult() {
                // 在加载偏好前两种语言都可读。
                language::tr("上个工作台仍在关闭，请稍后再打开。\nThe previous window is still closing. Please try again shortly.",
                    "The previous window is still closing. Please try again shortly.\n上个工作台仍在关闭，请稍后再打开。").to_owned()
            } else { e.to_string() };
            unsafe { windows::Win32::UI::WindowsAndMessaging::MessageBoxW(None,&windows::core::HSTRING::from(message),windows::core::w!("Deckline"),windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR); }
            return
        }
    };
    // 清理守卫目录只由成功持有管道的 Host 执行。
    fonts::register();
    if let Err(e) = window::run() {
        let msg = windows::core::HSTRING::from(format!("无法打开工作台\n{e}"));
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(None, &msg, windows::core::w!("Deckline"), windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR);
        }
    }
}
