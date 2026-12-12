#![windows_subsystem = "windows"]
//! 独立工作台，不加载正式版的配置和 Orca 同步。用户主动发送后再连接本机 Codex。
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
mod codex;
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
