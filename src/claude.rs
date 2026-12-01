//! 用本机的 Claude Code 问模型一句：自动取名（`naming`）和清理报告（`cleanup`）共用。
//! 调 `claude -p`：不给它任何工具、不连 MCP、不留会话、不读用户的设置和钩子，只回文字；在调用方另起的线程里跑，最多等给定的时长。

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::json::{Json, quote};
use crate::sys;

/// 问模型没成的原因
#[derive(Debug, PartialEq)]
pub enum AskFail {
    NoClaude,
    Failed(String),
}

/// 问模型的办法：说明和问题进，回复出。正式运行是调用方包一层 `ask`（定好模型和最多等多久），测试里换成按脚本回答的
pub type Ask<'a> = dyn Fn(&str, &str) -> Result<String, AskFail> + 'a;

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

/// Claude Code 的设置目录：有 CLAUDE_CONFIG_DIR 用它，否则是用户目录下的 .claude
fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".claude")))
}

/// 这次调用带的设置：关掉全部钩子；用户设置里配的代理照样带上（不读用户设置，否则钩子、插件都会跟着跑）
fn call_settings() -> String {
    let user = config_dir().and_then(|d| std::fs::read_to_string(d.join("settings.json")).ok()).and_then(|t| Json::parse(&t)).unwrap_or(Json::Null);
    let pass: Vec<String> = ["HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY"].iter().filter_map(|k| user.get("env").get(k).str().map(|v| format!("{}:{}", quote(k), quote(v)))).collect();
    format!("{{\"env\":{{{}}},\"disableAllHooks\":true}}", pass.join(","))
}

/// 用 Claude Code 问模型 `model`（如 haiku、sonnet）一句：说明是 `system`，问题是 `text`（从标准输入交给它：命令行有长度上限，几十个工作树的事实放不下）。
/// 不给工具、不连 MCP、不留会话、不读用户设置；不带 Orca 终端的身份（ORCA_ 开头的环境变量），免得这次调用算到用户的面板上。最多等 `timeout`，超时就结束它
pub fn ask(model: &str, timeout: Duration, system: &str, text: &str) -> Result<String, AskFail> {
    let exe = find().ok_or(AskFail::NoClaude)?;
    let mut cmd = Command::new(exe);
    cmd.args(["-p", "--model", model, "--tools", "", "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence", "--setting-sources", ""]);
    cmd.args(["--settings", &call_settings(), "--system-prompt", system]);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("ORCA_") {
            cmd.env_remove(key);
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        cmd.current_dir(home);
    }
    let ran = sys::run(&mut cmd, Some(text), timeout).map_err(AskFail::Failed)?;
    if ran.ok {
        Ok(ran.out)
    } else {
        let why = if ran.err.trim().is_empty() { ran.out } else { ran.err };
        Err(AskFail::Failed(format!("exit {:?}: {}", ran.code, why.trim().chars().take(200).collect::<String>())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_call_passes_only_proxy_settings_and_turns_hooks_off() {
        let j = Json::parse(&call_settings()).expect("设置是 JSON");
        assert!(j.get("disableAllHooks").bool());
        assert!(matches!(j.get("env"), Json::Obj(_)));
    }
}
