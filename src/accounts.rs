//! 本机的多个 Claude 账号。当前账号就是 Claude Code 正在用的：~/.claude/.credentials.json 加 ~/.claude.json 里的 oauthAccount。
//! 其他账号各占数据目录下 accounts 里的一个目录，目录就是那个账号的 CLAUDE_CONFIG_DIR（添加账号时在这个目录里跑 claude auth login）。
//!
//! 切换：先把当前账号的凭证和 oauthAccount 存回它的目录（没有就按邮箱建一个），再把目标账号的拷进 ~/.claude。
//! 当前账号的凭证由 Claude Code 刷新，它目录里那份可能是旧的，所以账号列表里不列当前账号的目录。
//!
//! 打卡：5 小时窗口没在跑时，用这个账号发一条最小的消息（haiku、--safe-mode、不带工具，约 3k token），人不在时窗口也开始计时。
//! 刷新登录：登录过期时用这个账号跑一次 /usage（本地命令，不调模型），Claude Code 会先刷新凭证再查额度。

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::config::tr;
use crate::json::{self, Json};
use crate::quota::{CREDS, Fetch, Kind};
use crate::sys;

/// 账号目录里 Claude Code 的全局配置（存着 oauthAccount）
const GLOBAL: &str = ".claude.json";
const OAUTH: &str = "oauthAccount";

/// Claude Code 的全局配置在哪：用默认目录 ~/.claude 时在 ~/.claude.json，设了 CLAUDE_CONFIG_DIR 时在那个目录里
pub fn global_json(claude: &Path, home: &Path) -> PathBuf {
    if claude == home.join(".claude") { home.join(GLOBAL) } else { claude.join(GLOBAL) }
}

/// 全局配置 `global` 里登录的邮箱
pub fn email(global: &Path) -> Option<String> {
    let j = Json::parse(&std::fs::read_to_string(global).ok()?)?;
    j.get(OAUTH).get("emailAddress").str().map(str::to_string)
}

/// 账号目录 `dir` 里登着的是哪个邮箱：有凭证文件、全局配置里读得出 oauthAccount 时才有
pub fn signed_in(dir: &Path) -> Option<String> {
    dir.join(CREDS).is_file().then(|| email(&dir.join(GLOBAL))).flatten()
}

/// `root`（accounts 目录）下登录过的账号目录和邮箱，按邮箱排
pub fn load(root: &Path) -> Vec<(PathBuf, String)> {
    let mut v: Vec<_> = std::fs::read_dir(root).into_iter().flatten().flatten().filter_map(|e| Some((e.path(), signed_in(&e.path())?))).collect();
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

/// 把 JSON 文件 `path` 的 oauthAccount 换成 `raw`，其他内容原样保留；文件不存在就新建。整份替换：Claude Code 不会读到写了一半的文件
fn set_oauth(path: &Path, raw: &str) -> std::io::Result<()> {
    let s = std::fs::read_to_string(path).unwrap_or_default();
    let out = match json::span(&s, OAUTH) {
        Some(r) => format!("{}{raw}{}", &s[..r.start], &s[r.end..]),
        None => match s.find('{') {
            Some(i) if s[i + 1..].trim_start().starts_with('"') => format!("{}\"{OAUTH}\":{raw},{}", &s[..=i], &s[i + 1..]),
            _ => format!("{{\"{OAUTH}\":{raw}}}"),
        },
    };
    sys::save_file(path, &out)
}

/// 切到账号目录 `to` 里的账号：`claude` 是 Claude Code 用的目录，`global` 是它的全局配置，`root` 是 accounts 目录。
/// 当前登着账号时先把它存回它的账号目录；有凭证却认不出是谁时不切（不然它的凭证就被盖掉了）。切不成时返回给用户看的原因
pub fn switch(claude: &Path, global: &Path, root: &Path, to: &Path) -> Result<(), String> {
    let failed = tr("没切成：账号文件读写失败", "Could not switch: account files could not be read or written").to_string();
    let t = std::fs::read_to_string(to.join(GLOBAL)).map_err(|_| failed.clone())?;
    let new = &t[json::span(&t, OAUTH).ok_or_else(|| failed.clone())?];
    let g = std::fs::read_to_string(global).unwrap_or_default();
    let creds = std::fs::read(claude.join(CREDS)).ok();
    if let Some(c) = &creds {
        let (Some(r), Some(e)) = (json::span(&g, OAUTH), email(global)) else {
            return Err(tr("认不出当前登录的是哪个账号，没切：先在 Claude Code 里重新登录", "Could not tell which account is signed in; sign in again in Claude Code first").into());
        };
        let dir = load(root).into_iter().find(|(_, m)| *m == e).map_or_else(|| root.join(e.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_")), |(d, _)| d);
        std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(CREDS), c)).and_then(|()| set_oauth(&dir.join(GLOBAL), &g[r])).map_err(|_| failed.clone())?;
    }
    // 凭证和全局配置有一样没换成就把凭证换回去；全局配置是整份替换的，没换成时还是原样
    let put = std::fs::copy(to.join(CREDS), claude.join(CREDS)).and_then(|_| set_oauth(global, new));
    if put.is_err() {
        let _ = match &creds {
            Some(c) => std::fs::write(claude.join(CREDS), c),
            None => std::fs::remove_file(claude.join(CREDS)),
        };
    }
    put.map_err(|_| failed)
}

/// claude.exe 在哪：原生安装在 ~/.local/bin；npm 安装时 PATH 里只有 claude.cmd，要用包里的 claude.exe
pub fn claude_exe(home: &Path) -> PathBuf {
    let npm = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"npm\node_modules\@anthropic-ai\claude-code\bin\claude.exe"));
    [Some(home.join(".local").join("bin").join("claude.exe")), npm].into_iter().flatten().find(|p| p.is_file()).unwrap_or_else(|| "claude".into())
}

/// 子进程的环境：`dir` 为空时用默认目录（当前账号），代理照 ~/.claude/settings.json 给（账号目录里没有 settings.json）
fn env(c: &mut Command, dir: Option<&Path>, proxy: Option<&str>) {
    match dir {
        Some(d) => c.env("CLAUDE_CONFIG_DIR", d),
        None => c.env_remove("CLAUDE_CONFIG_DIR"),
    };
    if let Some(p) = proxy {
        c.env("HTTPS_PROXY", p);
    }
}

/// 5 小时窗口没在跑（或登录过期、读不到窗口）：该打卡了
pub fn idle(q: &Fetch, now: i64) -> bool {
    match q {
        Fetch::Ok(ws) => ws.iter().find(|w| w.kind == Kind::Session).is_none_or(|w| w.resets.is_none_or(|r| r <= now)),
        Fetch::Expired => true,
        _ => false,
    }
}

/// 打卡，返回成没成功
pub fn ping(exe: &Path, dir: Option<&Path>, proxy: Option<&str>) -> bool {
    run(exe, dir, proxy, "hi")
}

/// 刷新登录。跑完还过期没有，由调用方重查额度判断
pub fn refresh(exe: &Path, dir: Option<&Path>, proxy: Option<&str>) {
    run(exe, dir, proxy, "/usage");
}

/// 用这个账号跑一次 claude -p，`input` 从标准输入给（`/usage` 当参数会被 Git Bash 改成路径），返回成没成功。最多 5 分钟，阻塞，在后台线程里跑
fn run(exe: &Path, dir: Option<&Path>, proxy: Option<&str>, input: &str) -> bool {
    let work = std::env::temp_dir().join("claude-ping");
    let _ = std::fs::create_dir_all(&work);
    let mut c = Command::new(exe);
    // --safe-mode 不载入 CLAUDE.md / skills / 插件 / hooks / MCP，加上不带工具和极短的系统提示，打卡约 3k token
    c.args(["-p", "--model", "haiku", "--effort", "low", "--safe-mode", "--no-session-persistence", "--tools", "", "--system-prompt", "Reply ok."]).current_dir(&work);
    env(&mut c, dir, proxy);
    sys::run(&mut c, Some(input), Duration::from_secs(300)).is_ok_and(|r| r.ok)
}

/// 开一个控制台窗口在 `dir` 里登录新账号，窗口关掉后返回。阻塞，在后台线程里跑
pub fn login(exe: &Path, dir: &Path, proxy: Option<&str>) {
    let _ = std::fs::create_dir_all(dir);
    let mut c = Command::new("cmd.exe");
    // cmd /c 后面整串原样交给它解析，exe 路径要自己加引号
    c.raw_arg(format!("/c \"\"{}\" auth login & pause\"", exe.display())).creation_flags(sys::CREATE_NEW_CONSOLE);
    env(&mut c, Some(dir), proxy);
    if let Ok(mut ch) = c.spawn() {
        let _ = ch.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::Window;

    #[test]
    fn an_account_is_idle_when_its_window_has_reset_or_its_login_expired() {
        let q = |r| Fetch::Ok(vec![Window { kind: Kind::Session, pct: 5.0, resets: r }]);
        assert!(!idle(&q(Some(500)), 100));
        assert!(idle(&q(Some(50)), 100));
        assert!(idle(&q(None), 100));
        assert!(idle(&Fetch::Expired, 100));
        assert!(!idle(&Fetch::Err(String::new()), 100));
    }

    #[test]
    fn switching_saves_the_current_account_back_and_keeps_the_rest_of_the_global_config() {
        let t = crate::config::temp_path();
        let (claude, root) = (t.join(".claude"), t.join("accounts"));
        let (global, b) = (global_json(&claude, &t), root.join("new-1"));
        for d in [&claude, &b] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(claude.join(CREDS), "A").unwrap();
        std::fs::write(&global, r#"{"x":1,"oauthAccount":{"emailAddress":"a@x"},"y":[2]}"#).unwrap();
        std::fs::write(b.join(CREDS), "B").unwrap();
        std::fs::write(b.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"b@x"}}"#).unwrap();
        switch(&claude, &global, &root, &b).unwrap();
        assert_eq!(std::fs::read_to_string(claude.join(CREDS)).unwrap(), "B");
        assert_eq!(std::fs::read_to_string(&global).unwrap(), r#"{"x":1,"oauthAccount":{"emailAddress":"b@x"},"y":[2]}"#);
        assert_eq!(load(&root), vec![(root.join("a@x"), "a@x".into()), (b.clone(), "b@x".into())]);
        // 切回去：存回已有的 b 目录，不再新建
        switch(&claude, &global, &root, &root.join("a@x")).unwrap();
        assert_eq!(std::fs::read_to_string(claude.join(CREDS)).unwrap(), "A");
        assert_eq!(email(&global).as_deref(), Some("a@x"));
        assert_eq!(load(&root).len(), 2);
        // 没有 oauthAccount 时插到已有字段前面
        let p = t.join("g.json");
        std::fs::write(&p, r#"{ "k": 1 }"#).unwrap();
        set_oauth(&p, "{}").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), r#"{"oauthAccount":{}, "k": 1 }"#);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn a_switch_that_cannot_finish_leaves_the_current_login_as_it_was() {
        let t = crate::config::temp_path();
        let (claude, root) = (t.join(".claude"), t.join("accounts"));
        let (global, b) = (global_json(&claude, &t), root.join("b"));
        for d in [&claude, &b] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(claude.join(CREDS), "A").unwrap();
        std::fs::write(b.join(CREDS), "B").unwrap();
        std::fs::write(b.join(GLOBAL), r#"{"oauthAccount":{"emailAddress":"b@x"}}"#).unwrap();
        // 全局配置里认不出当前账号：不切，凭证不动
        std::fs::write(&global, r#"{"x":1}"#).unwrap();
        assert!(switch(&claude, &global, &root, &b).is_err());
        assert_eq!(std::fs::read_to_string(claude.join(CREDS)).unwrap(), "A");
        // 换上凭证之后全局配置写不进去（只读）：凭证换回原来的
        std::fs::write(&global, r#"{"oauthAccount":{"emailAddress":"a@x"}}"#).unwrap();
        let mut perm = std::fs::metadata(&global).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&global, perm.clone()).unwrap();
        assert!(switch(&claude, &global, &root, &b).is_err());
        assert_eq!(std::fs::read_to_string(claude.join(CREDS)).unwrap(), "A");
        assert_eq!(email(&global).as_deref(), Some("a@x"));
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&global, perm).unwrap();
        // 默认目录里没登着账号、也没有全局配置：没有要存回的，照样切过去
        std::fs::remove_file(claude.join(CREDS)).unwrap();
        std::fs::remove_file(&global).unwrap();
        switch(&claude, &global, &root, &b).unwrap();
        assert_eq!(std::fs::read_to_string(claude.join(CREDS)).unwrap(), "B");
        assert_eq!(email(&global).as_deref(), Some("b@x"));
        let _ = std::fs::remove_dir_all(&t);
    }
}
