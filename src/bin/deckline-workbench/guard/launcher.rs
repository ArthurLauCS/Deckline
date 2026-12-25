#[path="../language.rs"]
mod language;
// 发布和读取待办只由工作台调用。
#[allow(dead_code)]
mod command;
// 独立守卫只需要原生控件配色，不链接工作台的绘图设备。
#[allow(dead_code)]
mod style {
    include!("../style/palette.rs");
}
use std::{env,process::{Command,exit}};

#[link(name="kernel32")]
unsafe extern "system" { fn GetCurrentProcess()->isize; fn CloseHandle(h:isize)->i32; }
#[link(name="advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process:isize,access:u32,token:*mut isize)->i32;
    fn IsTokenRestricted(token:isize)->i32;
    fn GetUserNameW(name:*mut u16,size:*mut u32)->i32;
}

/// 在 Codex 的沙盒里。那里用的是另一个系统账号或受限身份，桌面也是单独的，确认窗弹出来用户看不见，只会干等到超时。
fn boxed()->bool {
    unsafe {
        let (mut name,mut n)=([0u16;257],257);
        if GetUserNameW(name.as_mut_ptr(),&mut n)!=0 && String::from_utf16_lossy(&name[..(n as usize).saturating_sub(1)]).starts_with("CodexSandbox") { return true }
        let mut token=0;
        if OpenProcessToken(GetCurrentProcess(),8,&mut token)==0 { return false }
        let limited=IsTokenRestricted(token)!=0;
        CloseHandle(token);
        limited
    }
}

// 写明「permission denied」，Codex 才认得出是沙盒拦的，会去请用户放行、再到沙盒外面跑。
const BOXED:&str="Deckline 没有执行这次 Git 操作：沙盒里弹不出确认窗。需要执行就申请在沙盒外运行这条命令，工作台会请用户确认；只读会话不能执行，请告诉用户。
Git was not started: permission denied inside the sandbox, where Deckline cannot ask the user. Request to run this command outside the sandbox.";

// 完整权限的 Codex 进程不装这个入口，所以入口里的高危命令一律确认，不认线程编号或标记文件。
fn main() {
    let Ok(exe)=env::current_exe() else { exit(126) };
    let Some(name)=exe.file_stem() else { exit(126) };
    let tool=name.to_string_lossy().to_ascii_lowercase();
    let args=env::args_os().skip(1).collect::<Vec<_>>();
    let words=args.iter().map(|s|s.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let Some(real)=env::var_os(format!("DECKLINE_REAL_{}",tool.to_ascii_uppercase())) else { exit(126) };
    if std::path::Path::new(&real)==exe { exit(126) }
    let mut cmd=Command::new(real);
    cmd.args(args);
    let display=std::iter::once(&tool).chain(words.iter()).map(|s|{
        if s.is_empty() || s.contains(char::is_whitespace) || s.contains('"') { format!("\"{}\"",s.replace('"',"\\\"")) } else { s.clone() }
    }).collect::<Vec<_>>().join(" ");
    if command::dangerous(&tool,&words) {
        if boxed() { eprintln!("{BOXED}"); exit(1) }
        let result=env::current_dir().map_or(command::Decision::WindowFailed,|dir|command::confirm(&display,&dir));
        if result!=command::Decision::Approved {
            eprintln!("{} {}",result.reason(),language::tr("本次 Git 操作未执行。","Git was not started."));
            exit(126);
        }
    }
    language::load();
    let result=match cmd.spawn() {
        Ok(mut child)=>match child.wait().ok().and_then(|s|s.code()) {
            Some(code)=>code,
            None=>{ eprintln!("{}",command::UNKNOWN[usize::from(language::is_en())]); 125 }
        },
        Err(_)=>{ eprintln!("{}",language::tr("Deckline Git 启动失败，未执行。请检查本机命令路径。","Deckline Git could not start, so nothing ran. Check the command path on this PC.")); 126 }
    };
    exit(result);
}
