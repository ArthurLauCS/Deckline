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

// 规则 27：完整权限的 Codex 进程不装这个入口，所以入口里的高危命令一律确认，不认线程编号或标记文件。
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
        let result=env::current_dir().map_or(command::Decision::WindowFailed,|dir|command::confirm(&display,&dir));
        if result!=command::Decision::Approved {
            eprintln!("{} {}",result.reason(),language::tr("本次 Git 操作未执行。","Git was not started."));
            exit(126);
        }
    }
    let result=match cmd.spawn() {
        Ok(mut child)=>match child.wait().ok().and_then(|s|s.code()) {
            Some(code)=>code,
            None=>{ eprintln!("Deckline Git 已启动，结果未知。请先核对实际状态，不要直接重试。"); 125 }
        },
        Err(_)=>{ eprintln!("Deckline Git 启动失败，未执行。请检查本机命令路径。"); 126 }
    };
    exit(result);
}
