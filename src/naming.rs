//! 自动取名：代理（Claude 或 AGY）一轮回复结束时，Deckline 自己用 Claude Code 调一次 haiku，给附加工作树取一个不超过 12 字的中文简短名，
//! 同一个名字也写到 Orca 左侧卡片的标题上（写卡片在 `sync`，卡片被用户手动改过名的不写）。设置里的「自动取名」开着才做，默认关。
//! - 什么时候取（`Namer::next`，在界面线程上，只看 Orca 交来的状态和设置，不调模型判断）：还没取过、有一轮回复已经结束的；
//!   分支变了的，立即重取；开了新会话、新会话这一轮已经结束、离上次取名超过两小时的，重取。用户手动改过简短名的（锁定）、
//!   主工作区、文件夹项目、回收站里的都不取。每批挑最多 `BATCH` 个，一个接一个交给后台，上一个回来才交下一个。
//! - 依据：Orca 报来的提问、回复和分支名。Deckline 记下第一次见到的提问当作首轮提问，取名时配上最近结束的那一轮；看不到整段对话。
//! - 问模型（`take`，在 `sync` 另起的线程里）：调 `claude -p`，不给它任何工具、不读用户的设置和钩子，从回复里读出名字。

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::config::{AutoName, Config};
use crate::json::{Json, quote};
use crate::model::{Agent, AgentKind, AgentState, Snapshot, Worktree};

/// 每批最多挑几个，免得一次排上太多模型调用
const BATCH: usize = 3;
/// 开了新会话时，离上次取名至少隔这么久才重取（毫秒）
const COOLDOWN_MS: i64 = 2 * 60 * 60 * 1000;
/// 取名没成（多半是网络）之后隔多久再试（毫秒）：第一次没成等这么久，之后每次翻倍，最多翻到 `RETRY_DOUBLINGS` 次
const RETRY_MS: i64 = 30 * 60 * 1000;
const RETRY_DOUBLINGS: u32 = 4;
/// 名字最多占几格宽（一个汉字两格），即 12 个汉字
const NAME_WIDTH: usize = 24;
/// 回复比这还宽很多（超过 `NAME_WIDTH` 加这么多格）就不是名字了
const NAME_SLACK: usize = 8;
/// 提问、回复各最多带几个字给模型
const TEXT_MAX: usize = 400;
/// 一次模型调用最多等多久
const ASK_TIMEOUT: Duration = Duration::from_secs(90);
/// 模型调用结束后，等它的输出读完最多再等多久（它留下的子进程还拿着输出管道时不至于一直等）
const PIPE_GRACE: Duration = Duration::from_secs(5);
/// 子进程不开控制台窗口
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 交给模型的说明：依据是分支名、首轮提问和最近一轮
const SYSTEM: &str = "You label git worktrees in a sidebar so the user can tell them apart at a glance. \
Reply with one short Simplified Chinese note (at most 12 Chinese characters) naming the feature or task the worktree is for, and nothing else: \
no quotes, no prefix such as 分支 or 功能分支, no trailing punctuation, no explanation, never English sentences. \
Translate the branch name's words into what they mean (fix/login-crash means 修复登录崩溃); a prefix such as feat/, fix/, prep/ or local/ says the kind of work. \
The first request says what the worktree was opened for; the latest request and reply say what is being done in it now. \
Never reply with the repo or folder name itself, and never invent a topic the branch and requests don't name. \
Keep a code identifier only when it has no natural Chinese name. When nothing names what it is for, reply 无.";

/// 一次取名要的全部依据，和取完之后要记下的东西
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: String,
    /// 项目名、工作树的目录、分支
    pub project: String,
    pub path: String,
    pub branch: String,
    /// 首轮提问，和最近结束的那一轮的提问、回复
    pub first: String,
    pub prompt: String,
    pub reply: String,
    /// 此刻工作树里的代理会话：取完记下，之后出现的才算新会话
    pub sessions: Vec<String>,
    /// Deckline 上次写到 Orca 卡片标题上的名字
    pub orca: Option<String>,
}

/// 一次取名的结果
#[derive(Debug, PartialEq)]
pub enum Took {
    /// 取到了（模型说没有可取的为空）；`orca` 是这之后 Deckline 写在 Orca 卡片标题上的名字（卡片被用户手动改过名时为空）
    Named { name: String, orca: Option<String> },
    /// 找不到 Claude Code
    NoClaude,
    /// 没成：模型调用出错、超时，或回的不像名字
    Failed(String),
}

/// 问模型没成的原因
#[derive(Debug, PartialEq)]
pub enum AskFail {
    NoClaude,
    Failed(String),
}

/// 问模型的办法：说明和问题进，回复出。正式运行是 `ask`，测试里换成按脚本回答的
pub type Ask = dyn Fn(&str, &str) -> Result<String, AskFail>;

/// 界面线程上的取名状态（不存进设置）
#[derive(Debug, Default)]
pub struct Namer {
    /// 还没取过名的工作树第一次见到的提问（按工作树编号）
    firsts: HashMap<String, String>,
    /// 这一批里还没交出去的，最该取的在前
    queue: VecDeque<Job>,
    /// 交给后台、还没回来的那一个
    running: Option<String>,
    /// 没取成的工作树：最近一次没成的时刻，和连着没成了几次
    failed: HashMap<String, (i64, u32)>,
    /// 已经在底栏说过找不到 Claude Code（每次运行只说一次）
    warned: bool,
}

/// 会算作对话的代理会话：Claude 或 AGY，问过话的
fn talks(w: &Worktree) -> impl Iterator<Item = &Agent> {
    w.agents.iter().filter(|a| a.kind != AgentKind::Other && !a.prompt.trim().is_empty())
}

/// 这一轮回复已经结束的会话里最近的那个
fn latest_done<'a>(agents: impl Iterator<Item = &'a Agent>) -> Option<&'a Agent> {
    agents.filter(|a| a.state == AgentState::Done).max_by_key(|a| a.since)
}

/// 工作树里此刻的各个代理会话（Claude 或 AGY）
fn sessions(w: &Worktree) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in w.agents.iter().filter(|a| a.kind != AgentKind::Other && !a.session.is_empty()) {
        if !out.contains(&a.session) {
            out.push(a.session.clone());
        }
    }
    out
}

/// 能自动取名的工作树和它所在项目的名字：Git 项目里的附加工作树，用户没手动改过简短名，不在回收站里
fn nameable<'a>(snap: &'a Snapshot, cfg: &'a Config) -> impl Iterator<Item = (&'a str, &'a Worktree)> {
    snap.projects
        .iter()
        .filter(|p| !p.folder)
        .flat_map(|p| p.rows.iter().map(move |w| (p.name.as_str(), w)))
        .filter(|(_, w)| !w.main && !cfg.names.contains_key(&w.id) && !cfg.bin.iter().any(|b| b.id == w.id))
}

impl Namer {
    /// 下一个该交给后台取名的，交出去就记成在取。先记下首轮提问；开关关着（这一批剩下的也丢掉）、上一个还没回来时为空。
    /// 这一批还有没交出去的，先看它现在还能不能取（用户这期间可能锁定了它、它可能没了），不能就跳过；这一批交完了再挑下一批
    pub fn next(&mut self, snap: &Snapshot, cfg: &Config, now: i64) -> Option<Job> {
        self.observe(snap, cfg);
        if !cfg.auto_name {
            self.queue.clear();
            return None;
        }
        if self.running.is_some() {
            return None;
        }
        if self.queue.is_empty() {
            self.queue = self.batch(snap, cfg, now).into();
        }
        while let Some(job) = self.queue.pop_front() {
            if nameable(snap, cfg).any(|(_, w)| w.id == job.id) {
                self.running = Some(job.id.clone());
                return Some(job);
            }
        }
        None
    }

    /// 记下还没取过名的工作树第一次见到的提问（会话里最早动起来的那个的提问）
    fn observe(&mut self, snap: &Snapshot, cfg: &Config) {
        for (_, w) in nameable(snap, cfg) {
            if cfg.autos.contains_key(&w.id) || self.firsts.contains_key(&w.id) {
                continue;
            }
            if let Some(a) = talks(w).min_by_key(|a| a.since) {
                self.firsts.insert(w.id.clone(), clip(&a.prompt));
            }
        }
    }

    /// 现在该取名的，最多 `BATCH` 个，最该取的在前
    fn batch(&self, snap: &Snapshot, cfg: &Config, now: i64) -> Vec<Job> {
        let mut found: Vec<(i64, Job)> = Vec::new();
        for (project, w) in nameable(snap, cfg) {
            if self.failed.get(&w.id).is_some_and(|&(at, times)| now - at < RETRY_MS << (times.max(1) - 1).min(RETRY_DOUBLINGS)) {
                continue;
            }
            let auto = cfg.autos.get(&w.id);
            // 依据和先后：还没取过的，等有一轮结束；分支变了的立即重取（排最前；游离头不算，比如变基中途）；
            // 开了新会话的，等它这一轮结束、过了冷却期
            let (urgency, round) = match auto {
                None => match latest_done(talks(w)) {
                    Some(a) => (a.since, Some(a)),
                    None => continue,
                },
                Some(auto) if !w.branch.is_empty() && auto.branch != w.branch => (i64::MAX, latest_done(talks(w)).or_else(|| talks(w).max_by_key(|a| a.since))),
                Some(auto) => match latest_done(talks(w).filter(|a| !auto.sessions.contains(&a.session))) {
                    Some(a) if now - auto.at >= COOLDOWN_MS => (a.since, Some(a)),
                    _ => continue,
                },
            };
            let first = auto
                .map(|a| a.first.clone())
                .filter(|f| !f.is_empty())
                .or_else(|| self.firsts.get(&w.id).cloned())
                .or_else(|| round.map(|a| clip(&a.prompt)))
                .unwrap_or_default();
            let job = Job {
                id: w.id.clone(),
                project: project.to_string(),
                path: w.path.clone(),
                branch: w.branch.clone(),
                first,
                prompt: round.map_or_else(String::new, |a| clip(&a.prompt)),
                reply: round.map_or_else(String::new, |a| clip(&a.reply)),
                sessions: sessions(w),
                orca: auto.and_then(|a| a.orca.clone()),
            };
            found.push((urgency, job));
        }
        found.sort_by_key(|(urgency, _)| std::cmp::Reverse(*urgency));
        found.into_iter().take(BATCH).map(|(_, j)| j).collect()
    }

    /// 一个工作树取完了（`ok` 为假是没取成，过一阵再试，连着没成的越等越久）
    pub fn finish(&mut self, id: &str, ok: bool, now: i64) {
        if self.running.as_deref() == Some(id) {
            self.running = None;
        }
        if ok {
            self.firsts.remove(id);
            self.failed.remove(id);
        } else {
            let times = self.failed.get(id).map_or(0, |&(_, times)| times);
            self.failed.insert(id.to_string(), (now, times + 1));
        }
    }

    /// 交给后台没交成（后台线程不在了）：不再算在取
    pub fn abandon(&mut self) {
        self.running = None;
    }

    /// 找不到 Claude Code 这件事这次运行里还没说过：返回真，并记成说过了
    pub fn warn_once(&mut self) -> bool {
        !std::mem::replace(&mut self.warned, true)
    }
}

/// 取到的名字记进设置（取名的依据一起记下，下次据此判断要不要重取）。模型这次说没有可取的，已经有的名字留着；
/// 游离头（分支为空）不记成分支。显示的自动简短名变了、而且不是空的，返回真
pub fn record(cfg: &mut Config, job: &Job, name: &str, orca: Option<String>, now: i64) -> bool {
    let before = cfg.autos.get(&job.id).cloned().unwrap_or_default();
    let changed = !name.is_empty() && name != before.name;
    let auto = AutoName {
        name: if name.is_empty() { before.name } else { name.to_string() },
        at: now,
        branch: if job.branch.is_empty() { before.branch } else { job.branch.clone() },
        sessions: job.sessions.clone(),
        first: job.first.clone(),
        orca,
    };
    cfg.autos.insert(job.id.clone(), auto);
    changed
}

/// 一段话最多留 `TEXT_MAX` 个字，去掉首尾空白
fn clip(text: &str) -> String {
    text.trim().chars().take(TEXT_MAX).collect()
}

/// 交给模型的依据：项目、分支、目录、首轮提问，和最近一轮的提问、回复（和首轮一样的提问不重复）
fn prompt(job: &Job) -> String {
    let branch = if job.branch.is_empty() { "(detached)" } else { &job.branch };
    let mut s = format!("Repo: {}\nBranch: {branch}\nFolder: {}\n", job.project, job.path.replace('\\', "/"));
    if !job.first.is_empty() {
        s += &format!("First request: {}\n", job.first);
    }
    if !job.prompt.is_empty() && job.prompt != job.first {
        s += &format!("Latest request: {}\n", job.prompt);
    }
    if !job.reply.is_empty() {
        s += &format!("Latest reply: {}\n", job.reply);
    }
    if job.first.is_empty() && job.prompt.is_empty() {
        s += "No conversation yet.\n";
    }
    s
}

/// 问模型给这个工作树取名，读出名字（模型说没有可取的为空）；回的不像名字也算没成
pub fn take(job: &Job, ask: &Ask) -> Result<String, AskFail> {
    parse_note(&ask(SYSTEM, &prompt(job))?).map_err(AskFail::Failed)
}

/// 一个字占几格：中日韩的字、全角符号两格，其余一格
fn cell_width(c: char) -> usize {
    let u = c as u32;
    let wide = matches!(u, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6) || u > 0xFFFF;
    if wide { 2 } else { 1 }
}

/// 是汉字
fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// 去掉名字两头的引号、星号、空白，和末尾的标点
fn strip(s: &str) -> &str {
    const QUOTES: &[char] = &['"', '\'', '“', '”', '‘', '’', '「', '」', '『', '』', '`', '*'];
    const ENDS: &[char] = &['。', '．', '.', '!', '！', '?', '？', ',', '，', ';', '；', ':', '：'];
    s.trim_start_matches(|c: char| c.is_whitespace() || QUOTES.contains(&c)).trim_end_matches(|c: char| c.is_whitespace() || QUOTES.contains(&c) || ENDS.contains(&c))
}

/// 从模型的回复里读出名字：第一行非空的文字，去掉标签、「名称：」之类的前缀、两头的引号和末尾标点，最多 12 个字宽。
/// 回「无」是没有可取的（空名字）；没有汉字、像是在答话（「我……」「抱歉……」「无法确定」）、比名字长太多的都不算
pub fn parse_note(text: &str) -> Result<String, String> {
    let mut plain = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                plain.push(' ');
            }
            c if !in_tag => plain.push(c),
            _ => {}
        }
    }
    let line = plain.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let mut bare = strip(line);
    for prefix in ["备注", "note", "功能分支", "分支", "工作树", "功能", "名称", "标题"] {
        if let Some(head) = bare.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
            && let Some(rest) = bare[prefix.len()..].trim_start().strip_prefix([':', '：'])
        {
            bare = strip(rest);
            break;
        }
    }
    let no = |why: &str| Err(format!("{why}: {}", text.chars().take(80).collect::<String>()));
    if bare == "无" {
        return Ok(String::new());
    }
    if !bare.chars().any(is_han) {
        return no("没有汉字");
    }
    if ["我", "抱歉", "对不起"].iter().any(|w| bare.starts_with(w)) || ["无法确定", "无法判断"].iter().any(|w| bare.contains(w)) {
        return no("是答话不是名字");
    }
    if bare.chars().map(cell_width).sum::<usize>() > NAME_WIDTH + NAME_SLACK {
        return no("太长");
    }
    let mut used = 0;
    let cut: String = bare
        .chars()
        .take_while(|&c| {
            used += cell_width(c);
            used <= NAME_WIDTH
        })
        .collect();
    Ok(strip(&cut).to_string())
}

/// Claude Code 的程序：PATH 里的 claude.exe；原生安装的默认位置；npm 全局安装时 claude.cmd 旁边 node_modules 里的那个，和 npm 的默认目录。
/// 只认 exe：npm 的 .cmd 要经命令解释器转一手，提问里的字可能被它当成命令
fn find_claude() -> Option<PathBuf> {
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
fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".claude")))
}

/// 这次调用带的设置：关掉全部钩子；用户设置里配的代理照样带上（不读用户设置，否则钩子、插件都会跟着跑）
fn call_settings() -> String {
    let user = claude_dir().and_then(|d| std::fs::read_to_string(d.join("settings.json")).ok()).and_then(|t| Json::parse(&t)).unwrap_or(Json::Null);
    let pass: Vec<String> = ["HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY"].iter().filter_map(|k| user.get("env").get(k).str().map(|v| format!("{}:{}", quote(k), quote(v)))).collect();
    format!("{{\"env\":{{{}}},\"disableAllHooks\":true}}", pass.join(","))
}

/// 用 Claude Code 问 haiku 一句：不给工具、不连 MCP、不留会话、不读用户设置；不带 Orca 终端的身份（ORCA_ 开头的环境变量），
/// 免得这次调用算到用户的面板上。最多等 `ASK_TIMEOUT`，超时就结束它
pub fn ask(system: &str, text: &str) -> Result<String, AskFail> {
    let exe = find_claude().ok_or(AskFail::NoClaude)?;
    let mut cmd = Command::new(exe);
    cmd.args(["-p", "--model", "haiku", "--tools", "", "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence", "--setting-sources", ""]);
    cmd.args(["--settings", &call_settings(), "--system-prompt", system, text]);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("ORCA_") {
            cmd.env_remove(key);
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        cmd.current_dir(home);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| AskFail::Failed(e.to_string()))?;
    // 两路输出各一个线程读完（免得一路写满了卡住子进程），读到的经通道送回：第一项为真是标准输出
    let (read_tx, read_rx) = mpsc::channel::<(bool, String)>();
    let pipes: [(bool, Option<Box<dyn Read + Send>>); 2] =
        [(true, child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>)), (false, child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>))];
    for (is_out, pipe) in pipes {
        let tx = read_tx.clone();
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut s);
            }
            let _ = tx.send((is_out, s));
        });
    }
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < ASK_TIMEOUT => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AskFail::Failed("timed out".into()));
            }
        }
    };
    let (mut out, mut err) = (String::new(), String::new());
    let until = Instant::now() + PIPE_GRACE;
    for _ in 0..2 {
        match read_rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok((true, s)) => out = s,
            Ok((false, s)) => err = s,
            Err(_) => break,
        }
    }
    if status.success() {
        Ok(out)
    } else {
        let why = if err.trim().is_empty() { out } else { err };
        Err(AskFail::Failed(format!("exit {:?}: {}", status.code(), why.trim().chars().take(200).collect::<String>())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Project;

    fn agent(session: &str, state: AgentState, prompt: &str, reply: &str, since: i64) -> Agent {
        Agent {
            kind: AgentKind::Claude,
            state,
            live: true,
            chat: false,
            unread: false,
            prompt: prompt.into(),
            reply: reply.into(),
            since,
            handle: None,
            pane: format!("pane-{session}"),
            session: session.into(),
        }
    }

    fn wt(id: &str, branch: &str, main: bool, agents: Vec<Agent>) -> Worktree {
        Worktree { id: id.into(), dir: id.into(), path: format!(r"C:\src\{id}"), branch: branch.into(), main, inactive: false, last_activity: 0, agents }
    }

    fn snap(rows: Vec<Worktree>) -> Snapshot {
        Snapshot { projects: vec![Project { id: "p-demo".into(), name: "demo-app".into(), folder: false, rows }] }
    }

    fn on() -> Config {
        Config { auto_name: true, ..Default::default() }
    }

    /// 一个接一个取完：每交出一个就当它取成了，记下名字；返回交出的先后
    fn drain_all(n: &mut Namer, s: &Snapshot, cfg: &mut Config, now: i64) -> Vec<String> {
        let mut out = Vec::new();
        while let Some(j) = n.next(s, cfg, now) {
            record(cfg, &j, "名字", None, now);
            n.finish(&j.id, true, now);
            out.push(j.id);
        }
        out
    }

    const H: i64 = 60 * 60 * 1000;

    #[test]
    fn a_worktree_is_named_once_a_round_has_ended_and_only_when_the_switch_is_on() {
        let working = snap(vec![wt("wt-a", "feat/cache", false, vec![agent("s1", AgentState::Working, "加一层缓存", "", 10)])]);
        let mut n = Namer::default();
        // 首轮还在跑：不取，但记下首轮提问
        assert_eq!(n.next(&working, &on(), 100), None);
        let done = snap(vec![wt("wt-a", "feat/cache", false, vec![agent("s1", AgentState::Done, "加一层缓存", "缓存已加上", 20)])]);
        // 开关关着：不取
        assert_eq!(n.next(&done, &Config::default(), 100), None);
        let j = n.next(&done, &on(), 100).expect("该取了");
        assert_eq!((j.id.as_str(), j.project.as_str(), j.branch.as_str()), ("wt-a", "demo-app", "feat/cache"));
        assert_eq!((j.first.as_str(), j.prompt.as_str(), j.reply.as_str()), ("加一层缓存", "加一层缓存", "缓存已加上"));
        assert_eq!(j.sessions, ["s1"]);
        // 这一个没回来：不交下一个
        assert_eq!(n.next(&done, &on(), 100), None);
        // 交给后台没交成：不再算在取
        n.abandon();
        assert!(n.next(&done, &on(), 100).is_some());
    }

    #[test]
    fn main_worktrees_folders_locked_binned_and_silent_worktrees_are_left_alone() {
        let done = |id: &str, main: bool| wt(id, "b", main, vec![agent(id, AgentState::Done, "做点事", "好了", 5)]);
        let mut cfg = on();
        cfg.names.insert("wt-locked".into(), "手动的".into());
        cfg.bin.push(crate::config::Binned { id: "wt-binned".into(), label: String::new(), at: 0 });
        let mut s = snap(vec![done("wt-main", true), done("wt-locked", false), done("wt-binned", false), wt("wt-silent", "b", false, vec![agent("x", AgentState::Done, "", "", 5)])]);
        s.projects.push(Project { id: "p-notes".into(), name: "notes".into(), folder: true, rows: vec![done("wt-folder", false)] });
        // AGY 也算，别的代理不算
        let mut other = agent("o", AgentState::Done, "codex 的提问", "", 5);
        other.kind = AgentKind::Other;
        s.projects[0].rows.push(wt("wt-other", "b", false, vec![other]));
        let mut agy = agent("g", AgentState::Done, "AGY 的提问", "", 5);
        agy.kind = AgentKind::Agy;
        s.projects[0].rows.push(wt("wt-agy", "b", false, vec![agy]));
        assert_eq!(drain_all(&mut Namer::default(), &s, &mut cfg, 100), ["wt-agy"]);
    }

    #[test]
    fn a_batch_of_three_goes_out_one_by_one_most_recent_first_and_then_the_next_batch() {
        let rows: Vec<Worktree> = (0..5).map(|i| wt(&format!("wt-{i}"), "b", false, vec![agent(&format!("s{i}"), AgentState::Done, "任务", "好", i)])).collect();
        let s = snap(rows);
        let mut n = Namer::default();
        let mut cfg = on();
        let first = n.next(&s, &cfg, 100).unwrap();
        assert_eq!(first.id, "wt-4");
        assert_eq!(n.queue.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["wt-3", "wt-2"], "这一批里剩下的");
        record(&mut cfg, &first, "名字", None, 100);
        n.finish(&first.id, true, 100);
        assert_eq!(drain_all(&mut n, &s, &mut cfg, 100), ["wt-3", "wt-2", "wt-1", "wt-0"]);
    }

    #[test]
    fn a_queued_worktree_that_was_locked_meanwhile_is_skipped_and_turning_the_switch_off_drops_the_rest() {
        let rows: Vec<Worktree> = (0..3).map(|i| wt(&format!("wt-{i}"), "b", false, vec![agent(&format!("s{i}"), AgentState::Done, "任务", "好", i)])).collect();
        let s = snap(rows);
        let mut n = Namer::default();
        let mut cfg = on();
        let j = n.next(&s, &cfg, 0).unwrap();
        assert_eq!(j.id, "wt-2");
        n.finish(&j.id, true, 0);
        // 排着的 wt-1 这期间被手动改名：跳过它
        cfg.names.insert("wt-1".into(), "手动的".into());
        assert_eq!(n.next(&s, &cfg, 0).map(|j| j.id), Some("wt-0".into()));
        n.finish("wt-0", true, 0);
        // 关掉开关：排着的全丢掉
        let mut n = Namer::default();
        assert!(n.next(&s, &on(), 0).is_some());
        n.finish("wt-2", true, 0);
        assert_eq!(n.next(&s, &Config::default(), 0), None);
        assert!(n.queue.is_empty());
    }

    #[test]
    fn the_first_prompt_seen_is_kept_and_paired_with_the_latest_round() {
        let mut n = Namer::default();
        let start = snap(vec![wt("wt-a", "b", false, vec![agent("s1", AgentState::Working, "第一个问题", "", 1)])]);
        assert_eq!(n.next(&start, &on(), 0), None);
        let later = snap(vec![wt("wt-a", "b", false, vec![agent("s1", AgentState::Done, "第二个问题", "回答二", 2)])]);
        let j = n.next(&later, &on(), 10).unwrap();
        assert_eq!((j.first.as_str(), j.prompt.as_str(), j.reply.as_str()), ("第一个问题", "第二个问题", "回答二"));
        let p = prompt(&j);
        assert!(p.contains("First request: 第一个问题\n") && p.contains("Latest request: 第二个问题\n") && p.contains("Latest reply: 回答二\n"), "{p}");
        assert!(p.contains("Branch: b\n") && p.contains("Folder: C:/src/wt-a\n"), "{p}");
    }

    /// 取过一次名之后的设置：在 `at` 时刻、分支 `branch`、会话 `s1`
    fn named_at(at: i64, branch: &str) -> Config {
        let mut cfg = on();
        cfg.autos.insert("wt-a".into(), AutoName { name: "缓存层".into(), at, branch: branch.into(), sessions: vec!["s1".into()], first: "加一层缓存".into(), orca: Some("缓存层".into()) });
        cfg
    }

    #[test]
    fn a_named_worktree_is_named_again_at_once_when_its_branch_changes_but_not_on_a_detached_head() {
        let cfg = named_at(1_000, "feat/cache");
        let same = snap(vec![wt("wt-a", "feat/cache", false, vec![agent("s1", AgentState::Done, "再改改", "改好了", 2_000)])]);
        // 依据没变：不重取
        assert_eq!(Namer::default().next(&same, &cfg, 1_000 + 5 * H), None);
        // 变基中途是游离头（分支为空）：不算分支变了
        let detached = snap(vec![wt("wt-a", "", false, vec![agent("s1", AgentState::Done, "再改改", "改好了", 2_000)])]);
        assert_eq!(Namer::default().next(&detached, &cfg, 1_001), None);
        // 分支变了：不等冷却、不等这一轮结束，立即重取；首轮提问用记下的那个；卡片上的名字带上
        let moved = snap(vec![wt("wt-a", "feat/cache-v2", false, vec![agent("s1", AgentState::Working, "换个做法", "", 3_000)])]);
        let j = Namer::default().next(&moved, &cfg, 1_001).unwrap();
        assert_eq!((j.first.as_str(), j.prompt.as_str(), j.orca.as_deref()), ("加一层缓存", "换个做法", Some("缓存层")));
    }

    #[test]
    fn a_new_session_renames_after_its_round_ends_and_two_hours_have_passed() {
        let cfg = named_at(0, "b");
        let new_working = snap(vec![wt("wt-a", "b", false, vec![agent("s1", AgentState::Done, "老问题", "老回答", 1), agent("s2", AgentState::Working, "新问题", "", 2)])]);
        assert_eq!(Namer::default().next(&new_working, &cfg, 3 * H), None, "新会话这一轮还没结束");
        let new_done = snap(vec![wt("wt-a", "b", false, vec![agent("s1", AgentState::Done, "老问题", "老回答", 1), agent("s2", AgentState::Done, "新问题", "新回答", 2)])]);
        assert_eq!(Namer::default().next(&new_done, &cfg, 2 * H - 1), None, "冷却期内");
        let j = Namer::default().next(&new_done, &cfg, 2 * H).unwrap();
        // 依据是新会话这一轮；会话都记下
        assert_eq!((j.prompt.as_str(), j.reply.as_str()), ("新问题", "新回答"));
        assert_eq!(j.sessions, ["s1", "s2"]);
    }

    #[test]
    fn a_failed_attempt_waits_longer_each_time_and_a_success_clears_the_first_prompt() {
        let s = snap(vec![wt("wt-a", "b", false, vec![agent("s1", AgentState::Done, "问", "答", 1)])]);
        let mut n = Namer::default();
        assert!(n.next(&s, &on(), 0).is_some());
        n.finish("wt-a", false, 0);
        assert_eq!(n.next(&s, &on(), RETRY_MS - 1), None);
        assert!(n.next(&s, &on(), RETRY_MS).is_some());
        // 第二次没成：等两倍
        n.finish("wt-a", false, RETRY_MS);
        assert_eq!(n.next(&s, &on(), 3 * RETRY_MS - 1), None);
        assert!(n.next(&s, &on(), 3 * RETRY_MS).is_some());
        // 再怎么没成，最多等 2^RETRY_DOUBLINGS 倍
        for k in 0..10 {
            n.finish("wt-a", false, 0);
            let _ = n.next(&s, &on(), (RETRY_MS << RETRY_DOUBLINGS) + k);
        }
        n.finish("wt-a", false, 0);
        assert!(n.next(&s, &on(), RETRY_MS << RETRY_DOUBLINGS).is_some());
        n.finish("wt-a", true, 0);
        assert!(n.firsts.is_empty() && n.failed.is_empty() && n.running.is_none());
        assert!(n.warn_once() && !n.warn_once(), "找不到 Claude Code 只说一次");
    }

    #[test]
    fn recording_keeps_the_basis_and_an_empty_answer_or_a_detached_head_keeps_what_was_there() {
        let job = |branch: &str| Job { id: "wt-a".into(), project: "p".into(), path: String::new(), branch: branch.into(), first: "首".into(), prompt: String::new(), reply: String::new(), sessions: vec!["s1".into()], orca: None };
        let mut cfg = on();
        assert!(record(&mut cfg, &job("b"), "缓存层", Some("缓存层".into()), 5));
        assert_eq!(cfg.autos["wt-a"], AutoName { name: "缓存层".into(), at: 5, branch: "b".into(), sessions: vec!["s1".into()], first: "首".into(), orca: Some("缓存层".into()) });
        assert!(!record(&mut cfg, &job("b"), "缓存层", Some("缓存层".into()), 6), "名字没变");
        // 模型这次说没有可取的：名字留着，依据更新
        assert!(!record(&mut cfg, &job("b"), "", Some("缓存层".into()), 7));
        assert_eq!((cfg.autos["wt-a"].name.as_str(), cfg.autos["wt-a"].at), ("缓存层", 7));
        // 游离头：分支不记成空的
        record(&mut cfg, &job(""), "新名字", None, 8);
        assert_eq!(cfg.autos["wt-a"].branch, "b");
    }

    #[test]
    fn the_name_is_read_from_the_first_line_and_trimmed_to_twelve_characters() {
        assert_eq!(parse_note("修复登录崩溃\n"), Ok("修复登录崩溃".into()));
        assert_eq!(parse_note("「缓存层重构」。"), Ok("缓存层重构".into()));
        assert_eq!(parse_note("名称：  工作树概览"), Ok("工作树概览".into()));
        assert_eq!(parse_note("Note: 修复妖精Validator"), Ok("修复妖精Validator".into()));
        assert_eq!(parse_note("<p>库存系统</p>\n<br>"), Ok("库存系统".into()));
        assert_eq!(parse_note("\n\n  无 \n"), Ok(String::new()));
        // 名字里正常出现的「无法」「我」不算答话
        assert_eq!(parse_note("修复无法登录"), Ok("修复无法登录".into()));
        assert_eq!(parse_note("自我检查工具"), Ok("自我检查工具".into()));
        // 超出 12 个字宽的截掉（不太长时）
        assert_eq!(parse_note("一二三四五六七八九十十一十二"), Ok("一二三四五六七八九十十一".into()));
        assert!(parse_note("Fix the login crash").is_err(), "没有汉字");
        assert!(parse_note("抱歉，我看不出用途").is_err(), "答话");
        assert!(parse_note("我无法确定这个工作树的用途").is_err(), "答话");
        assert!(parse_note("这是一个非常非常非常非常非常长的不像名字的回答内容").is_err(), "太长");
        assert!(parse_note("").is_err());
    }

    #[test]
    fn taking_a_name_asks_with_the_basis_and_reads_the_reply() {
        let j = Job { id: "wt-a".into(), project: "demo".into(), path: r"C:\src\a".into(), branch: "feat/cache".into(), first: "加缓存".into(), prompt: String::new(), reply: String::new(), sessions: vec![], orca: None };
        let echo = |system: &str, text: &str| {
            assert!(system.contains("12 Chinese characters") && text.contains("Branch: feat/cache\n"), "{text}");
            Ok("缓存层\n".to_string())
        };
        assert_eq!(take(&j, &echo), Ok("缓存层".into()));
        assert_eq!(take(&j, &|_, _| Err(AskFail::NoClaude)), Err(AskFail::NoClaude));
        assert!(matches!(take(&j, &|_, _| Ok("I cannot tell".into())), Err(AskFail::Failed(_))));
    }

    #[test]
    fn the_call_passes_only_proxy_settings_and_turns_hooks_off() {
        let j = Json::parse(&call_settings()).expect("设置是 JSON");
        assert!(j.get("disableAllHooks").bool());
        assert!(matches!(j.get("env"), Json::Obj(_)));
    }
}
