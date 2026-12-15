mod command;
// 独立守卫只需要原生控件配色，不链接工作台的绘图设备。
#[allow(dead_code)]
mod style {
    include!("../style/palette.rs");
}
use std::{env,process::{Command,exit}};

fn main() {
    let exe=env::current_exe().unwrap();
    let tool=exe.file_stem().unwrap().to_string_lossy().to_ascii_lowercase();
    let args=env::args_os().skip(1).collect::<Vec<_>>();
    let words=args.iter().map(|s|s.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let Some(real)=env::var_os(format!("DECKLINE_REAL_{}",tool.to_ascii_uppercase())) else { exit(126) };
    if std::path::Path::new(&real)==exe { exit(126) }
    let mut cmd=Command::new(real);
    cmd.args(args);
    if command::dangerous(&tool,&words) && !command::confirm(&format!("{cmd:?}"),&env::current_dir().unwrap()) {
        eprintln!("Deckline 已拦截未授权的 Git 操作");
        exit(126);
    }
    let result=cmd.status().ok().and_then(|s|s.code()).unwrap_or(126);
    exit(result);
}
