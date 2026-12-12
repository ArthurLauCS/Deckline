#![windows_subsystem = "windows"]
//! 工作台独立入口。不加载正式版配置、托盘、同步、账号和 Orca 窗口管理。
#[allow(dead_code)]
#[path = "../../gfx.rs"]
mod gfx;
#[allow(dead_code)]
#[path = "../../theme.rs"]
mod theme;
#[allow(dead_code)]
#[path = "../../json.rs"]
mod json;
mod history;
mod pages;
mod reader;
mod style;
mod window;

fn main() {
    if let Err(e) = window::run() {
        let msg = windows::core::HSTRING::from(format!("无法打开工作台\n{e}"));
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(None, &msg, windows::core::w!("Deckline"), windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR);
        }
    }
}
