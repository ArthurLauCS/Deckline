#![windows_subsystem = "windows"]
//! 独立工作台，项目和会话设置与主程序隔离。
#[allow(dead_code)]
#[path = "../../editors.rs"]
mod editors;
mod projects;
mod language;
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
#[allow(dead_code)]
#[path = "../../json.rs"]
mod json;
mod history;
mod protected;
mod relay_text;
mod dispatch;
mod guard;
mod codex;
#[path = "../../claude/executable.rs"]
mod claude_exe;
mod claude;
mod gemini;
mod reader;
mod style;
mod window;

fn main() {
    if std::env::args_os().nth(1).is_some_and(|a|a=="--dispatch") {
        if !dispatch::submit() { eprintln!("派单未受理，请在原会话核对。"); std::process::exit(2); }
        println!("工作台已收件。请结束本轮，结果由工作台送回。");
        return
    }
    if std::env::args_os().nth(1).is_some_and(|a|a=="--gemini-hook") {
        let mut args=std::env::args().skip(2);
        gemini::gate::hook(&args.next().unwrap_or_default(),&args.next().unwrap_or_default());
        return
    }
    if std::env::args_os().nth(1).is_some_and(|a|a=="--claude-hook") {
        if !claude::project::hook() { std::process::exit(2); }
        return
    }
    fonts::register();
    if let Err(e) = window::run() {
        let msg = windows::core::HSTRING::from(format!("无法打开工作台\n{e}"));
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(None, &msg, windows::core::w!("Deckline"), windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR);
        }
    }
}
