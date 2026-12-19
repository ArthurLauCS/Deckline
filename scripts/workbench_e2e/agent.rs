// Claude 和 Gemini 需要原生 exe 入口，原样转发标准流。
fn main() {
    let e=std::env::current_exe().unwrap();
    let name=e.file_stem().unwrap();
    let mut c=std::process::Command::new(std::env::var_os("LAB_PY").unwrap());
    let result=c.arg("-u").arg(std::env::var_os("LAB_AGENT").unwrap()).arg(name).args(std::env::args_os().skip(1)).status().unwrap();
    std::process::exit(result.code().unwrap_or(1));
}
