//! 从 ClaudeTile 一次性迁入（只在用默认数据目录时、第一次跑到这里时做一次）：额度、用量、唤醒并进 Deckline 后，
//! 把它数据目录（%APPDATA%\ClaudeTile）里的热力图历史、其他 Claude 账号、VPS 配对和三项设置复制过来。只复制不删，
//! Deckline 这边已经有的文件不覆盖。复制出来的 SSH 私钥收窄到当前用户、SYSTEM 和 Administrators：
//! 从 %APPDATA% 继承来的其他读权限会让 OpenSSH 说私钥权限太宽，不肯用它。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::json::{self, quote};
use crate::sys;
use crate::waker;

/// ClaudeTile 设置里迁过来的三项：Token 合计算不算缓存读取、额度提醒线（0 是关）、本机空闲自动打卡
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub cache_read: bool,
    pub alert: u32,
    pub ping: bool,
}

/// ClaudeTile 的数据目录：%APPDATA%\ClaudeTile
pub fn source() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("ClaudeTile")
}

/// 把目录 `from` 整个复制成 `to`（含子目录）
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_type()?.is_dir() { copy_dir(&src, &dst)? } else { std::fs::copy(&src, &dst).map(|_| ())? }
    }
    Ok(())
}

/// 路径 `path` 在 `from` 里面时换成 `to` 里的同一个位置（不分大小写、斜杠统一），不在时原样返回
fn moved(path: &str, from: &Path, to: &Path) -> String {
    let (p, f) = (path.replace('/', "\\"), from.to_string_lossy().replace('/', "\\"));
    match p.get(..f.len()).filter(|head| head.eq_ignore_ascii_case(&f)) {
        Some(_) => format!("{}{}", to.to_string_lossy(), &p[f.len()..]),
        None => path.to_string(),
    }
}

/// 配对文件的文字里，密钥和 known_hosts 两个路径从 `from` 换到 `to`，其余一字不动
fn rewrite(text: &str, from: &Path, to: &Path) -> String {
    let mut out = text.to_string();
    for key in ["identity_file", "known_hosts_file"] {
        if let Some(r) = json::span(&out, key)
            && let Some(old) = json::Json::parse(&out[r.clone()]).as_ref().and_then(|j| j.str().map(str::to_string))
        {
            out.replace_range(r, &quote(&moved(&old, from, to)));
        }
    }
    out
}

/// 私钥文件只留当前用户、SYSTEM 和 Administrators 的完全控制，去掉继承来的其他权限
fn narrow(key: &Path) {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let mut c = Command::new("icacls");
    c.arg(key).args(["/inheritance:r", "/grant:r", &format!("{user}:F"), "SYSTEM:F", "Administrators:F"]);
    let _ = sys::run(&mut c, None, Duration::from_secs(10));
}

/// 读 ClaudeTile 的设置文件（每行 键|值）里迁过来的三项；读不到时为空
fn old_settings(from: &Path) -> Option<Settings> {
    let text = std::fs::read_to_string(from.join("config.txt")).ok()?;
    let mut old = Settings { cache_read: false, alert: 80, ping: false };
    for (k, v) in text.trim_start_matches('\u{feff}').lines().filter_map(|l| l.split_once('|')) {
        match k {
            "cache_read" => old.cache_read = v == "1",
            "ping" => old.ping = v == "1",
            "alert" => old.alert = v.parse().unwrap_or(80),
            _ => {}
        }
    }
    Some(old)
}

/// 从 ClaudeTile 的数据目录 `from` 迁到 Deckline 的数据目录 `to`：history.txt、accounts 目录、配对文件连同 waker-ssh 目录
/// （配对文件里的路径改指 `to`，私钥收窄权限），各自在 `to` 里还没有时才复制。返回 ClaudeTile 的三项设置；它没有设置文件时为空
pub fn run(from: &Path, to: &Path) -> Option<Settings> {
    if !from.is_dir() {
        return None;
    }
    let _ = std::fs::create_dir_all(to);
    if !to.join("history.txt").exists() {
        let _ = std::fs::copy(from.join("history.txt"), to.join("history.txt"));
    }
    if !to.join("accounts").exists() && from.join("accounts").is_dir() {
        let _ = copy_dir(&from.join("accounts"), &to.join("accounts"));
    }
    if !to.join(waker::CONFIG).exists()
        && let Ok(text) = std::fs::read_to_string(from.join(waker::CONFIG))
    {
        if from.join("waker-ssh").is_dir() && copy_dir(&from.join("waker-ssh"), &to.join("waker-ssh")).is_ok() {
            narrow(&to.join("waker-ssh").join("id_ed25519"));
        }
        let _ = std::fs::write(to.join(waker::CONFIG), rewrite(&text, from, to));
    }
    old_settings(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_accounts_and_the_vps_pairing_are_copied_once_with_paths_pointing_at_the_new_place() {
        let root = crate::config::temp_path();
        let (from, to) = (root.join("ClaudeTile"), root.join("Deckline"));
        std::fs::create_dir_all(from.join("accounts").join("b@x")).unwrap();
        std::fs::create_dir_all(from.join("waker-ssh")).unwrap();
        std::fs::write(from.join("history.txt"), "20000|p|m|1|2|3|4\n").unwrap();
        std::fs::write(from.join("accounts").join("b@x").join(".credentials.json"), "B").unwrap();
        std::fs::write(from.join("waker-ssh").join("known_hosts"), "kh").unwrap();
        let key = from.join("waker-ssh").join("id_ed25519");
        let pairing = format!(
            "{{\n  \"host\": \"vps.example.invalid\",\n  \"identity_file\": {},\n  \"known_hosts_file\": {}\n}}\n",
            quote(&key.to_string_lossy().to_uppercase()),
            quote(&from.join("waker-ssh").join("known_hosts").to_string_lossy())
        );
        std::fs::write(from.join(waker::CONFIG), &pairing).unwrap();
        std::fs::write(from.join("config.txt"), "\u{feff}topmost|0\ncache_read|1\nping|1\nalert|90\n").unwrap();
        assert_eq!(run(&from, &to), Some(Settings { cache_read: true, alert: 90, ping: true }));
        assert_eq!(std::fs::read_to_string(to.join("history.txt")).unwrap(), "20000|p|m|1|2|3|4\n");
        assert_eq!(std::fs::read_to_string(to.join("accounts").join("b@x").join(".credentials.json")).unwrap(), "B");
        let j = json::Json::parse(&std::fs::read_to_string(to.join(waker::CONFIG)).unwrap()).unwrap();
        assert_eq!(j.get("known_hosts_file").str().map(PathBuf::from), Some(to.join("waker-ssh").join("known_hosts")));
        // 大小写和原来写的不同也认得出在 ClaudeTile 目录里：换掉目录那一截，后面照原样
        assert_eq!(j.get("identity_file").str().map(PathBuf::from), Some(to.join(r"WAKER-SSH\ID_ED25519")));
        assert_eq!(j.get("host").str(), Some("vps.example.invalid"));
        // 已有的不覆盖
        std::fs::write(from.join("history.txt"), "changed").unwrap();
        run(&from, &to);
        assert_eq!(std::fs::read_to_string(to.join("history.txt")).unwrap(), "20000|p|m|1|2|3|4\n");
        // 没装过 ClaudeTile：什么都不做
        assert_eq!(run(&root.join("none"), &to), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
