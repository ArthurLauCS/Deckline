use std::path::PathBuf;

/// Claude Code 的程序：PATH 里的 claude.exe；原生安装的默认位置；npm 全局安装时 claude.cmd 旁边 node_modules 里的那个，和 npm 的默认目录。
/// 只认 exe：npm 的 .cmd 要经命令解释器转一手，提问里的字可能被它当成命令
pub fn find() -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let npm_exe = |dir: PathBuf| dir.join("node_modules").join("@anthropic-ai").join("claude-code").join("bin").join("claude.exe");
    let mut tries: Vec<PathBuf> = dirs.iter().map(|d| d.join("claude.exe")).collect();
    if let Some(home) = std::env::var_os("USERPROFILE") {
        tries.push(PathBuf::from(home).join(".local").join("bin").join("claude.exe"));
    }
    tries.extend(dirs.iter().filter(|d| d.join("claude.cmd").is_file()).map(|d| npm_exe(d.clone())));
    if let Some(appdata) = std::env::var_os("APPDATA") {
        tries.push(npm_exe(PathBuf::from(appdata).join("npm")));
    }
    tries.into_iter().find(|p| p.is_file())
}
