//! 托管：Deckline 替用户和运行中的 Claude 会话管工作树的那部分判断和记账。
//! - `deckline` 命令：解析命令行小程序送来的请求，按 `--worktree` 或当前目录找到工作树，判断能不能做（`plan`），
//!   能直接做的（取名、隐藏、显示）改设置并记日志（`apply`）；
//! - 定时策略：挑出闲置该休眠的（`idle`）、可以交给 Orca 查分支是否已合并的（`merge_candidates`）、回收站里到期的（`expired`）；
//! - 最近操作的审计日志（数据目录下的 audit.txt，每行一条 JSON，只留最近 `LOG_MAX` 条）和撤销（`undo`）。
//!
//! 这里不碰 Orca、不碰窗口：真去休眠、删除、查状态的是 `sync`，回复命令、触发定时的是界面线程。
//! 主工作区、有代理在跑或等用户处理（待确认、完成未看）的工作树，托管一律不休眠、不删除、不自动隐藏。

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use crate::config::{Binned, Config, colon, paren, quoted, tr};
use crate::json::{Json, quote};
use crate::model::{self, Project, RowState, Snapshot, Worktree};

/// 回收站里放多久才真删（毫秒）
pub const BIN_MS: i64 = 24 * 60 * 60 * 1000;
/// 审计日志文件
const LOG_FILE: &str = "audit.txt";
const LOG_TEMP: &str = "audit.txt.tmp";
/// 审计日志只留最近这么多条
const LOG_MAX: usize = 200;
const HOUR_MS: i64 = 60 * 60 * 1000;
/// 自动隐藏「已合并」的工作树之前，它至少要这么久没有动静：刚建、还没提交的工作树在 Orca 看来和已经并进主线的一样
/// （都没有领先主线的提交，见 `sync` 的 `merged`），等一天免得把刚开始的工作藏起来。Orca 自己的同类规则默认也是一天
pub const MERGED_IDLE_MS: i64 = 24 * HOUR_MS;

/// 谁做的：`deckline` 命令、Deckline 按策略自己做的、用户在界面里点的
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum By {
    Cli,
    Auto,
    User,
}

impl By {
    const CODES: [(By, &'static str); 3] = [(By::Cli, "cli"), (By::Auto, "auto"), (By::User, "user")];

    fn code(self) -> &'static str {
        Self::CODES.iter().find(|(b, _)| *b == self).map_or("user", |(_, c)| c)
    }

    fn from_code(code: &str) -> Option<By> {
        Self::CODES.iter().find(|(_, c)| *c == code).map(|(b, _)| *b)
    }

    /// 日志里显示的来源
    pub fn word(self) -> &'static str {
        match self {
            By::Cli => tr("命令", "Command"),
            By::Auto => tr("自动", "Auto"),
            By::User => tr("手动", "You"),
        }
    }
}

/// 做了什么：取名、隐藏、显示、休眠、删除（先进回收站）、真删掉了、没删（有未提交的改动，要用户确认）
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Name,
    Hide,
    Show,
    Sleep,
    Bin,
    Delete,
    Refused,
}

impl Act {
    const CODES: [(Act, &'static str); 7] =
        [(Act::Name, "name"), (Act::Hide, "hide"), (Act::Show, "show"), (Act::Sleep, "sleep"), (Act::Bin, "bin"), (Act::Delete, "delete"), (Act::Refused, "refused")];

    fn code(self) -> &'static str {
        Self::CODES.iter().find(|(a, _)| *a == self).map_or("name", |(_, c)| c)
    }

    fn from_code(code: &str) -> Option<Act> {
        Self::CODES.iter().find(|(_, c)| *c == code).map(|(a, _)| *a)
    }
}

/// 一条审计日志
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// 这次运行里的序号：撤销按它认（不存进文件，读回来时重新编）
    pub seq: u64,
    /// 什么时候（毫秒）
    pub at: i64,
    pub by: By,
    pub act: Act,
    /// 工作树编号，和当时显示的名字（工作树没了也认得出）
    pub id: String,
    pub label: String,
    /// 取名时是新名字（空是清掉），没删时是原因，自动隐藏时是原因；其余为空
    pub text: String,
    /// 取名之前的名字（撤销取名时改回它；没取过名为空）
    pub before: Option<String>,
    /// 已撤销
    pub undone: bool,
}

impl Entry {
    /// 日志里这一条做了什么的说明
    pub fn summary(&self) -> String {
        match self.act {
            Act::Name if self.text.is_empty() => tr("清除简短名", "Cleared the name").to_string(),
            Act::Name => format!("{}{}", tr("取名", "Named "), quoted(&self.text)),
            Act::Hide if self.text.is_empty() => tr("隐藏", "Hidden").to_string(),
            Act::Hide => format!("{}{}", tr("隐藏", "Hidden"), paren(&self.text)),
            Act::Show => tr("显示", "Shown").to_string(),
            Act::Sleep => tr("休眠", "Slept").to_string(),
            Act::Bin => tr("删除：先进回收站，24 小时后真删", "Deleted: in the bin for 24 hours first").to_string(),
            Act::Delete => tr("已从 Orca 删除（分支保留）", "Removed from Orca (branch kept)").to_string(),
            Act::Refused => format!("{}{}{}", tr("没删", "Not deleted"), colon(), self.text),
        }
    }
}

/// 一条新日志的内容（时刻、序号由 `Log::add` 定）
pub struct New<'a> {
    pub by: By,
    pub act: Act,
    pub id: &'a str,
    pub label: &'a str,
    pub text: &'a str,
    pub before: Option<String>,
}

/// 审计日志：从旧到新，最多 `LOG_MAX` 条
#[derive(Debug, Default)]
pub struct Log {
    pub entries: Vec<Entry>,
    next: u64,
}

impl Log {
    /// 读回数据目录 `dir` 下的审计日志；文件不在、读不了时是空的，认不出的行跳过
    pub fn load(dir: &Path) -> Log {
        let text = std::fs::read_to_string(dir.join(LOG_FILE)).unwrap_or_default();
        let mut log = Log::default();
        for j in text.lines().filter_map(Json::parse) {
            let (Some(at), Some(by), Some(act), Some(id)) = (j.get("at").num(), j.get("by").str().and_then(By::from_code), j.get("act").str().and_then(Act::from_code), j.get("id").str()) else {
                continue;
            };
            let entry = Entry {
                seq: log.next,
                at: at as i64,
                by,
                act,
                id: id.to_string(),
                label: j.get("label").str().unwrap_or_default().to_string(),
                text: j.get("text").str().unwrap_or_default().to_string(),
                before: j.get("before").str().map(String::from),
                undone: j.get("undone").bool(),
            };
            log.next += 1;
            log.entries.push(entry);
        }
        log.trim();
        log
    }

    /// 写进数据目录 `dir` 下的审计日志：先写临时文件再整个换过去，写不了时不报错
    pub fn save(&self, dir: &Path) {
        let mut s = String::new();
        for e in &self.entries {
            let before = e.before.as_deref().map_or_else(|| "null".to_string(), quote);
            s += &format!(
                "{{\"at\":{},\"by\":\"{}\",\"act\":\"{}\",\"id\":{},\"label\":{},\"text\":{},\"before\":{before},\"undone\":{}}}\n",
                e.at,
                e.by.code(),
                e.act.code(),
                quote(&e.id),
                quote(&e.label),
                quote(&e.text),
                e.undone
            );
        }
        let _ = std::fs::create_dir_all(dir);
        let tmp = dir.join(LOG_TEMP);
        // 先落盘再换过去：换完马上断电也不会留下空的、残缺的日志（和设置文件一样）
        if std::fs::File::create(&tmp).and_then(|mut f| f.write_all(s.as_bytes()).and_then(|()| f.sync_all())).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(LOG_FILE));
        }
    }

    /// 记一条，返回它的序号
    pub fn add(&mut self, at: i64, n: New) -> u64 {
        let seq = self.next;
        self.next += 1;
        self.entries.push(Entry { seq, at, by: n.by, act: n.act, id: n.id.to_string(), label: n.label.to_string(), text: n.text.to_string(), before: n.before, undone: false });
        self.trim();
        seq
    }

    fn trim(&mut self) {
        if self.entries.len() > LOG_MAX {
            self.entries.drain(..self.entries.len() - LOG_MAX);
        }
    }
}

/// 这一条现在还能撤销（没撤销过）：手动取名的，名字还是那次取的（之后又改过就不撤销，免得冲掉后来的名字；自动取的名字不撤销）；
/// 隐藏的，还隐藏着、也不在回收站里（在回收站里的要从回收站拿回）；显示的都能；删除的，还在回收站里（真删掉了就不能了）
pub fn can_undo(e: &Entry, cfg: &Config) -> bool {
    let binned = cfg.bin.iter().any(|b| b.id == e.id);
    !e.undone
        && match e.act {
            Act::Name => e.by != By::Auto && cfg.names.get(&e.id).map_or("", String::as_str) == e.text,
            Act::Hide => cfg.hidden.contains(&e.id) && !binned,
            Act::Show => true,
            Act::Bin => binned,
            Act::Sleep | Act::Delete | Act::Refused => false,
        }
}

/// 撤销序号为 `seq` 的那一条：照它改回设置（取名改回原来的名字；隐藏改回显示，自动隐藏的之后不再自动隐藏；显示改回隐藏；
/// 删除从回收站拿回来），记下已撤销。撤销了返回真
pub fn undo(log: &mut Log, cfg: &mut Config, seq: u64) -> bool {
    let Some(i) = log.entries.iter().position(|e| e.seq == seq && can_undo(e, cfg)) else { return false };
    let e = &mut log.entries[i];
    match e.act {
        Act::Name => {
            cfg.set_name(&e.id, e.before.as_deref().unwrap_or(""));
        }
        Act::Hide => {
            cfg.hidden.remove(&e.id);
            if e.by == By::Auto {
                cfg.kept.insert(e.id.clone());
            }
        }
        Act::Show => {
            cfg.hidden.insert(e.id.clone());
        }
        Act::Bin => {
            restore(cfg, &e.id);
        }
        Act::Sleep | Act::Delete | Act::Refused => return false,
    }
    e.undone = true;
    true
}

/// 从回收站拿回来：不再删，也不再隐藏。原来在回收站里返回真
pub fn restore(cfg: &mut Config, id: &str) -> bool {
    let had = cfg.bin.iter().any(|b| b.id == id);
    cfg.bin.retain(|b| b.id != id);
    cfg.hidden.remove(id);
    had
}

/// 工作树真从 Orca 删掉了：回收站、隐藏、简短名（手动的和自动取的）、不再自动隐藏的记号里都不再留它
pub fn forget(cfg: &mut Config, id: &str) {
    cfg.bin.retain(|b| b.id != id);
    cfg.hidden.remove(id);
    cfg.kept.remove(id);
    cfg.names.remove(id);
    cfg.autos.remove(id);
}

/// 这个工作树现在可以删：不是主工作区，没有代理在跑或在等用户处理
pub fn deletable(w: &Worktree) -> bool {
    !w.main && !model::busy(w)
}

/// 工作区有未提交的改动、没有删时的说法；`binned` 时它原来在回收站里，已经拿出来了
pub fn dirty(binned: bool) -> &'static str {
    if binned {
        tr("有未提交的改动或未跟踪的文件，没删，已拿出回收站", "it has uncommitted or untracked changes; not deleted, taken out of the bin")
    } else {
        tr("有未提交的改动或未跟踪的文件，没有删除，要用户先处理", "it has uncommitted or untracked changes; not deleted, the user has to handle them first")
    }
}

/// 设置里记着（回收站、隐藏、不再自动隐藏的记号、手动的和自动取的简短名）、Orca 里却已经没有了的工作树：在 Deckline 之外删掉了。
/// 同一路径以后再建的工作树编号相同，不清掉的话新建的会沿用旧名字、一出生就是隐藏的，回收站里的到期还会被删；自动取名的记录也会一直攒下去。
/// Orca 的工作树编号是「项目编号::路径」：只有它的项目在列表里、项目的主工作区也列出来了，它却既不在列表里也不在归档里，才算删掉了。
/// 项目在 Orca 里被隐藏、移出，或 Orca 刚启动还没列全、工作树多到 Orca 只给了一部分时，认不出来，都不算
pub fn vanished(snap: &Snapshot, cfg: &Config) -> Vec<String> {
    if snap.partial {
        return Vec::new();
    }
    let listed = |id: &str| snap.archived.iter().any(|a| a == id) || snap.projects.iter().flat_map(|p| &p.rows).any(|w| w.id == id);
    let judged = |id: &str| id.split_once("::").and_then(|(project, _)| snap.projects.iter().find(|p| p.id == project)).is_some_and(|p| p.rows.iter().any(|w| w.main));
    let mut ids: BTreeSet<&str> = cfg.bin.iter().map(|b| b.id.as_str()).collect();
    ids.extend(cfg.hidden.iter().chain(&cfg.kept).chain(cfg.names.keys()).chain(cfg.autos.keys()).map(String::as_str));
    ids.into_iter().filter(|id| judged(id) && !listed(id)).map(String::from).collect()
}

/// 回给命令行、写在底栏的一句话：先说是哪个工作树，再说怎么样了
pub fn about(label: &str, text: &str) -> String {
    format!("{label}{}{text}", colon())
}

/// 正交给后台处理（休眠、查工作区、删除）、先不接别的命令时的说法
pub fn in_hand(label: &str) -> String {
    about(label, tr("正在处理它，请稍后再试", "already being handled; try again shortly"))
}

/// 有代理在跑或在等用户处理、没有删除时的说法
pub fn busy_not_deleted() -> &'static str {
    tr("有代理在跑或在等你处理，没有删除", "an agent is running or waiting for you; not deleted")
}

/// 日志里和回复里显示的名字：项目名 · 简短名（手动的或自动取的；都没有时是目录名）
pub fn label(p: &Project, w: &Worktree, cfg: &Config) -> String {
    format!("{} · {}", p.name, cfg.shown_name(&w.id).map_or(w.dir.as_str(), |(name, _)| name))
}

/// 闲置自动休眠该休眠的工作树（编号和它的最近活动时间）：策略开着；不是主工作区；Orca 里开着它的终端；没有代理在跑、待确认或完成未看；
/// 最近活动（有的话）早于阈值。`tried` 是休眠没成功过的（编号和当时的最近活动时间）：活动时间变了才再试，免得每次都去碰它
pub fn idle(snap: &Snapshot, cfg: &Config, now: i64, tried: &[(String, i64)]) -> Vec<(String, i64)> {
    let Some(hours) = cfg.policy.sleep_hours else { return Vec::new() };
    let limit = i64::from(hours) * HOUR_MS;
    snap.projects
        .iter()
        .flat_map(|p| &p.rows)
        .filter(|w| !w.main && !w.inactive && !model::busy(w) && w.last_activity > 0 && now - w.last_activity >= limit)
        .filter(|w| !tried.iter().any(|(id, at)| *id == w.id && *at == w.last_activity))
        .map(|w| (w.id.clone(), w.last_activity))
        .collect()
}

/// 可以交给 Orca 查分支是否已合并的工作树：策略开着；Git 项目里不是主工作区的；没隐藏、没进回收站；
/// 用户没在自动隐藏之后又把它显示出来；眼下没有代理在跑、待确认或完成未看
pub fn merge_candidates(snap: &Snapshot, cfg: &Config, now: i64) -> Vec<String> {
    if !cfg.policy.hide_merged {
        return Vec::new();
    }
    snap.projects
        .iter()
        .filter(|p| !p.folder)
        .flat_map(|p| &p.rows)
        .filter(|w| !w.main && !model::busy(w) && !cfg.hidden.contains(&w.id) && !cfg.kept.contains(&w.id) && now - w.last_activity >= MERGED_IDLE_MS)
        .map(|w| w.id.clone())
        .collect()
}

/// Orca 查出已合并的工作树里，现在还可以自动隐藏的（查的那一阵可能有代理动起来了，或用户已经处理过）
pub fn still_hideable<'a>(snap: &'a Snapshot, cfg: &Config, merged: &[String], now: i64) -> Vec<(&'a Project, &'a Worktree)> {
    let candidates = merge_candidates(snap, cfg, now);
    snap.projects.iter().flat_map(|p| p.rows.iter().map(move |w| (p, w))).filter(|(_, w)| merged.contains(&w.id) && candidates.contains(&w.id)).collect()
}

/// 回收站里到期、现在可以真删的：这期间在 Orca 里又有代理在跑、在等用户处理的先不删，留在回收站里下一分钟再看
pub fn expired(snap: &Snapshot, cfg: &Config, now: i64) -> Vec<Binned> {
    let held = |id: &str| snap.projects.iter().flat_map(|p| &p.rows).any(|w| w.id == id && !deletable(w));
    cfg.bin.iter().filter(|b| now - b.at >= BIN_MS && !held(&b.id)).cloned().collect()
}

/// 回收站里这一个还剩几小时（向上取整，至少 1）
pub fn hours_left(b: &Binned, now: i64) -> i64 {
    ((BIN_MS - (now - b.at)).max(0) + HOUR_MS - 1).div_euclid(HOUR_MS).max(1)
}

/// `deckline` 命令
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// 列出全部工作树（见 `list`）
    List,
    /// 对一个工作树做的事
    On(Command),
}

/// 对一个工作树做的事
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// 当场做完的（见 `apply`）
    Now(Quick),
    /// 交给 Orca 休眠
    Sleep,
    /// 交给 Orca 删除（先查工作区）
    Delete,
}

/// 当场就能做完的：取名（空是清掉）、隐藏、显示
#[derive(Clone, Debug, PartialEq)]
pub enum Quick {
    Name(String),
    Hide,
    Show,
}

/// 命令的用法（认不出命令时回给命令行）
fn usage() -> String {
    tr(
        "用法：deckline <list | name <简短名> | name --clear | hide | show | sleep | delete> [--worktree <路径、编号或名字>]\n不写 --worktree 时作用于当前目录所在的工作树；用 name 取的名字自动取名不再改，name --clear 之后可以再自动取",
        "Usage: deckline <list | name <short name> | name --clear | hide | show | sleep | delete> [--worktree <path, id or name>]\nWithout --worktree it acts on the worktree that holds the current directory; auto naming leaves a name set with name alone until name --clear",
    )
    .to_string()
}

/// 解析命令行小程序送来的一行请求 `{"args":[…],"cwd":"…"}`：返回命令、`--worktree`（或 `-w`）指定的工作树和当前目录；认不出时是用法说明
pub fn parse(line: &str) -> Result<(Request, Option<String>, String), String> {
    let j = Json::parse(line.trim()).ok_or_else(usage)?;
    let cwd = j.get("cwd").str().unwrap_or_default().to_string();
    let mut words = Vec::new();
    let mut want = None;
    let mut args = j.get("args").arr().iter().filter_map(Json::str);
    while let Some(a) = args.next() {
        if a == "--worktree" || a == "-w" {
            want = Some(args.next().ok_or_else(usage)?.to_string());
        } else {
            words.push(a);
        }
    }
    let cmd = match words.as_slice() {
        ["list" | "ls"] => return Ok((Request::List, want, cwd)),
        ["name", "--clear"] => Command::Now(Quick::Name(String::new())),
        ["name", rest @ ..] if !rest.is_empty() => Command::Now(Quick::Name(rest.join(" "))),
        ["hide"] => Command::Now(Quick::Hide),
        ["show"] => Command::Now(Quick::Show),
        ["sleep"] => Command::Sleep,
        ["delete" | "rm"] => Command::Delete,
        _ => return Err(usage()),
    };
    Ok((Request::On(cmd), want, cwd))
}

/// 路径比较用的写法：Git Bash 的 `/c/…` 换成 `c:\…`，斜杠统一成反斜杠，去掉末尾的反斜杠，不分大小写
fn norm(path: &str) -> String {
    let b = path.as_bytes();
    let path = if b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/') { format!("{}:{}", b[1] as char, &path[2..]) } else { path.to_string() };
    path.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// 当前目录 `cwd` 落在哪个工作树里：取目录最长的那个（工作树可以套在别的工作树里）
fn at_cwd<'a>(snap: &'a Snapshot, cwd: &str) -> Option<(&'a Project, &'a Worktree)> {
    let cwd = norm(cwd);
    snap.projects
        .iter()
        .flat_map(|p| p.rows.iter().map(move |w| (p, w)))
        .filter(|(_, w)| {
            let path = norm(&w.path);
            !path.is_empty() && (cwd == path || cwd.starts_with(&format!("{path}\\")))
        })
        .max_by_key(|(_, w)| w.path.len())
}

/// 找命令要作用的工作树：指定了 `want` 时按编号、目录路径，再按简短名（手动的或自动取的）、目录名、分支名（只有一个对得上时）认；
/// 没指定时按当前目录 `cwd` 认
fn find<'a>(snap: &'a Snapshot, cfg: &Config, want: Option<&str>, cwd: &str) -> Result<(&'a Project, &'a Worktree), String> {
    let all = || snap.projects.iter().flat_map(|p| p.rows.iter().map(move |w| (p, w)));
    let Some(want) = want else {
        return at_cwd(snap, cwd).ok_or_else(|| tr("当前目录不在 Orca 的任何工作树里，请用 --worktree 指定", "The current directory is not inside any Orca worktree; use --worktree").to_string());
    };
    // 脚本里变量是空的（`-w "$WT"`）：不能拿它去对分支名为空的那个
    let want = want.trim();
    if want.is_empty() {
        return Err(usage());
    }
    if let Some(found) = all().find(|(_, w)| w.id == want || (!w.path.is_empty() && norm(&w.path) == norm(want))) {
        return Ok(found);
    }
    let key = want.to_lowercase();
    let named: Vec<_> = all().filter(|(_, w)| cfg.shown_name(&w.id).is_some_and(|(n, _)| n.to_lowercase() == key) || w.dir.to_lowercase() == key || w.branch.to_lowercase() == key).collect();
    match named.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("{}{}{want}", tr("找不到这个工作树", "No such worktree"), colon())),
        many => Err(format!("{} {} {}{}{want}{}{}", tr("有", "There are"), many.len(), tr("个工作树都叫这个名字", "worktrees with this name"), colon(), tr("，", "; "), tr("请用路径或编号指定", "use its path or id"))),
    }
}

/// 状态的说法（命令行列表用）
fn state_word(s: RowState) -> &'static str {
    match s {
        RowState::Confirm => tr("待确认", "confirm"),
        RowState::Unseen => tr("完成未看", "unread"),
        RowState::Running => tr("运行中", "running"),
        RowState::Idle => tr("空闲", "idle"),
        RowState::Asleep => tr("休眠", "asleep"),
    }
}

/// `deckline list`：每个工作树一行，状态、名字（自动取的标出来）、隐藏或在回收站、目录；当前目录所在的那个标出来
pub fn list(snap: &Snapshot, cfg: &Config, cwd: &str) -> String {
    let here = at_cwd(snap, cwd).map(|(_, w)| w.id.as_str());
    let mut out = Vec::new();
    for p in &snap.projects {
        for w in &p.rows {
            let mut line = format!("[{}] {}", state_word(model::row_state(w)), label(p, w, cfg));
            if w.main {
                line += &format!(" ({})", tr("主", "main"));
            }
            if cfg.shown_name(&w.id).is_some_and(|(_, auto)| auto) {
                line += &format!(" ({})", tr("自动取名", "auto-named"));
            }
            if cfg.bin.iter().any(|b| b.id == w.id) {
                line += &format!(" ({})", tr("在回收站", "in bin"));
            } else if cfg.hidden.contains(&w.id) {
                line += &format!(" ({})", tr("已隐藏", "hidden"));
            }
            line += &format!("  {}", w.path.replace('/', "\\"));
            if here == Some(w.id.as_str()) {
                line += &format!("  ← {}", tr("当前目录", "current directory"));
            }
            out.push(line);
        }
    }
    if out.is_empty() {
        return tr("Orca 里没有工作树", "No worktrees in Orca").to_string();
    }
    out.join("\n")
}

/// 判断完的命令：直接回给命令行的话（成功或失败），或要对哪个工作树做什么
#[derive(Debug, PartialEq)]
pub enum Plan {
    Reply(Result<String, String>),
    Do { cmd: Command, id: String, label: String },
}

/// 判断对一个工作树的命令能不能做：找到工作树，按它现在的样子挡掉不该做的（主工作区不隐藏、不删除；有代理在跑或等用户处理的不休眠、不删除），
/// 已经是那样的直接说明
pub fn plan(cmd: Command, want: Option<&str>, cwd: &str, snap: &Snapshot, cfg: &Config) -> Plan {
    let (p, w) = match find(snap, cfg, want, cwd) {
        Ok(found) => found,
        Err(e) => return Plan::Reply(Err(e)),
    };
    let label = label(p, w, cfg);
    let say = |ok: bool, zh: &'static str, en: &'static str| {
        let text = about(&label, tr(zh, en));
        Plan::Reply(if ok { Ok(text) } else { Err(text) })
    };
    let binned = cfg.bin.iter().find(|b| b.id == w.id);
    match &cmd {
        Command::Now(Quick::Name(name)) if cfg.names.get(&w.id).map_or("", String::as_str) == name.trim() => say(true, "简短名没变", "the name is unchanged"),
        Command::Now(Quick::Hide) if w.main => say(false, "主工作区不能隐藏", "the main worktree cannot be hidden"),
        Command::Now(Quick::Hide) if cfg.hidden.contains(&w.id) => say(true, "已经是隐藏的", "already hidden"),
        Command::Now(Quick::Show) if binned.is_none() && !cfg.hidden.contains(&w.id) => say(true, "本来就显示着", "already shown"),
        Command::Sleep if model::busy(w) => say(false, "有代理在跑或在等你处理，没有休眠", "an agent is running or waiting for you; not slept"),
        Command::Sleep if w.inactive => say(true, "没有开着的终端，不用休眠", "no open terminals; nothing to sleep"),
        Command::Delete if w.main => say(false, "主工作区不能删除", "the main worktree cannot be deleted"),
        Command::Delete if model::busy(w) => Plan::Reply(Err(about(&label, busy_not_deleted()))),
        Command::Delete if binned.is_some() => say(true, "已经在回收站里", "already in the bin"),
        _ => Plan::Do { cmd, id: w.id.clone(), label },
    }
}

/// 做取名、隐藏、显示（显示回收站里的就是拿回来，不删了）：改设置、记日志，返回回给命令行的话。
/// 显示过的工作树之后不再自动隐藏
pub fn apply(act: &Quick, id: &str, label: &str, by: By, now: i64, cfg: &mut Config, log: &mut Log) -> String {
    match act {
        Quick::Name(name) => {
            let before = cfg.names.get(id).cloned();
            cfg.set_name(id, name);
            let after = cfg.names.get(id).cloned().unwrap_or_default();
            log.add(now, New { by, act: Act::Name, id, label, text: &after, before });
            if after.is_empty() { about(label, tr("已清除简短名", "name cleared")) } else { about(label, &format!("{}{}", tr("已取名", "named "), quoted(&after))) }
        }
        Quick::Hide => {
            cfg.hidden.insert(id.to_string());
            log.add(now, New { by, act: Act::Hide, id, label, text: "", before: None });
            about(label, tr("已隐藏", "hidden"))
        }
        Quick::Show => {
            let was_binned = restore(cfg, id);
            cfg.kept.insert(id.to_string());
            log.add(now, New { by, act: Act::Show, id, label, text: "", before: None });
            about(label, if was_binned { tr("已从回收站拿回，不删了", "taken back from the bin; not deleted") } else { tr("已显示", "shown") })
        }
    }
}

/// 删除放进回收站：隐藏起来，到期再真删；记日志，返回回给命令行的话
pub fn bin(id: &str, label: &str, by: By, now: i64, cfg: &mut Config, log: &mut Log) -> String {
    cfg.hidden.insert(id.to_string());
    cfg.bin.retain(|b| b.id != id);
    cfg.bin.push(Binned { id: id.to_string(), label: label.to_string(), at: now });
    log.add(now, New { by, act: Act::Bin, id, label, text: "", before: None });
    about(label, tr("已删除：先放进回收站，24 小时后才从 Orca 删掉（不强删、保留分支），期间可在 Deckline 的托管里撤销", "deleted: it stays in the bin for 24 hours before Orca removes it (no force, branch kept); undo it from Deckline's Automation panel meanwhile"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Agent, AgentKind, AgentState};

    fn wt(id: &str, main: bool) -> Worktree {
        Worktree {
            id: format!("p1::C:\\src\\{id}"),
            dir: id.into(),
            path: format!("C:\\src\\{id}"),
            branch: format!("feat/{id}"),
            main,
            inactive: false,
            last_activity: 1_000,
            agents: Vec::new(),
        }
    }

    fn agent(state: AgentState, unread: bool) -> Agent {
        Agent { kind: AgentKind::Claude, state, live: true, chat: false, unread, prompt: String::new(), reply: String::new(), since: 1, handle: None, pane: String::new(), session: String::new() }
    }

    fn snap(rows: Vec<Worktree>) -> Snapshot {
        Snapshot { projects: vec![Project { id: "p1".into(), name: "demo".into(), folder: false, rows }], ..Default::default() }
    }

    fn id(dir: &str) -> String {
        format!("p1::C:\\src\\{dir}")
    }

    #[test]
    fn idle_sleeps_only_open_quiet_non_main_worktrees_past_the_threshold_and_skips_failed_ones_until_they_move() {
        let busy = Worktree { agents: vec![agent(AgentState::Working, false)], ..wt("busy", false) };
        let waiting = Worktree { agents: vec![agent(AgentState::Waiting, false)], ..wt("waiting", false) };
        let unread = Worktree { agents: vec![agent(AgentState::Done, true)], ..wt("unread", false) };
        let closed = Worktree { inactive: true, ..wt("closed", false) };
        let fresh = Worktree { last_activity: 3 * HOUR_MS, ..wt("fresh", false) };
        let s = snap(vec![wt("main", true), wt("old", false), busy, waiting, unread, closed, fresh]);
        let mut cfg = Config::default();
        let now = 3 * HOUR_MS + 1_000;
        assert!(idle(&s, &cfg, now, &[]).is_empty(), "策略关着");
        cfg.policy.sleep_hours = Some(2);
        assert_eq!(idle(&s, &cfg, now, &[]), [(id("old"), 1_000)]);
        // 休眠失败过：最近活动没变就不再试，变了再试
        assert!(idle(&s, &cfg, now, &[(id("old"), 1_000)]).is_empty());
        assert_eq!(idle(&s, &cfg, now, &[(id("old"), 999)]).len(), 1);
    }

    #[test]
    fn merge_candidates_leave_out_main_busy_hidden_kept_recent_and_folder_projects() {
        let busy = Worktree { agents: vec![agent(AgentState::Working, false)], ..wt("busy", false) };
        let now = MERGED_IDLE_MS + 1_000;
        let recent = Worktree { last_activity: now - HOUR_MS, ..wt("recent", false) };
        let mut s = snap(vec![wt("main", true), wt("a", false), wt("b", false), wt("c", false), busy, recent]);
        s.projects.push(Project { id: "f".into(), name: "notes".into(), folder: true, rows: vec![wt("loose", false)] });
        let mut cfg = Config::default();
        assert!(merge_candidates(&s, &cfg, now).is_empty(), "策略关着");
        cfg.policy.hide_merged = true;
        cfg.hidden.insert(id("b"));
        cfg.kept.insert(id("c"));
        assert_eq!(merge_candidates(&s, &cfg, now), [id("a")]);
        // 查完回来时 a 有代理动起来了：不隐藏
        let mut moved = s.clone();
        moved.projects[0].rows[1].agents = vec![agent(AgentState::Working, false)];
        assert!(still_hideable(&moved, &cfg, &[id("a")], now).is_empty());
        assert_eq!(still_hideable(&s, &cfg, &[id("a"), id("main"), id("recent")], now).len(), 1);
    }

    #[test]
    fn a_request_names_a_command_an_optional_worktree_and_the_current_directory() {
        let req = |args: &str| parse(&format!(r#"{{"args":[{args}],"cwd":"C:\\src\\a"}}"#));
        let on = |c: Command| Ok(Request::On(c));
        assert_eq!(req(r#""name","缓存","层""#), Ok((Request::On(Command::Now(Quick::Name("缓存 层".into()))), None, r"C:\src\a".into())));
        assert_eq!(req(r#""name","--clear""#).map(|r| r.0), on(Command::Now(Quick::Name(String::new()))));
        assert_eq!(req(r#""hide","-w","feat/b""#).map(|r| (r.0, r.1)), Ok((Request::On(Command::Now(Quick::Hide)), Some("feat/b".into()))));
        assert_eq!(req(r#""--worktree","b","delete""#).map(|r| r.0), on(Command::Delete));
        assert_eq!(req(r#""ls""#).map(|r| r.0), Ok(Request::List));
        for bad in [r#""#, r#""name""#, r#""fly""#, r#""hide","-w""#] {
            assert!(req(bad).unwrap_err().contains("deckline"), "{bad}");
        }
    }

    #[test]
    fn the_target_is_the_worktree_holding_the_current_directory_or_the_one_named() {
        let nested = Worktree { id: "p1::C:\\src\\a\\inner".into(), path: "C:\\src\\a\\inner".into(), dir: "inner".into(), ..wt("x", false) };
        let s = snap(vec![wt("a", true), wt("b", false), nested]);
        let mut cfg = Config::default();
        cfg.set_name(&id("b"), "缓存层");
        let found = |want: Option<&str>, cwd: &str| find(&s, &cfg, want, cwd).map(|(_, w)| w.dir.clone());
        // 当前目录：不分大小写、斜杠方向，Git Bash 的写法也认；套着的取里面那个
        assert_eq!(found(None, r"c:/SRC/b/src/lib"), Ok("b".into()));
        assert_eq!(found(None, "/c/src/b"), Ok("b".into()));
        assert_eq!(found(None, r"C:\src\a\inner\x"), Ok("inner".into()));
        assert_eq!(found(None, r"C:\src\a"), Ok("a".into()));
        assert!(found(None, r"C:\src\ab").is_err(), "名字只是前缀相同");
        // 指定：编号、路径、简短名、目录名、分支名
        assert_eq!(found(Some(&id("b")), ""), Ok("b".into()));
        assert_eq!(found(Some("缓存层"), ""), Ok("b".into()));
        assert_eq!(found(Some("FEAT/B"), ""), Ok("b".into()));
        assert!(found(Some("nope"), "").unwrap_err().contains("nope"));
        // 空的（脚本里变量没赋值）：回用法，不拿它去对名字为空的
        assert!(found(Some(" "), "").unwrap_err().contains("deckline"));
    }

    #[test]
    fn automatic_names_find_label_and_list_a_worktree_and_go_when_it_is_removed() {
        let s = snap(vec![wt("a", true), wt("b", false), wt("c", false)]);
        let mut cfg = Config::default();
        cfg.autos.insert(id("b"), crate::config::AutoName { name: "自动的".into(), ..Default::default() });
        cfg.autos.insert(id("c"), crate::config::AutoName { name: "被盖住的".into(), ..Default::default() });
        cfg.set_name(&id("c"), "手动的");
        // 按自动取的名字也能指定；手动的名字盖住自动的
        assert_eq!(find(&s, &cfg, Some("自动的"), "").map(|(_, w)| w.dir.clone()), Ok("b".into()));
        assert!(find(&s, &cfg, Some("被盖住的"), "").is_err());
        let (p, w) = (&s.projects[0], &s.projects[0].rows[1]);
        assert_eq!(label(p, w, &cfg), "demo · 自动的");
        // 列表里自动取的标出来，手动的不标
        let lines = list(&s, &cfg, "");
        assert!(lines.lines().any(|l| l.contains("demo · 自动的") && l.contains("(自动取名)")), "{lines}");
        assert!(lines.lines().any(|l| l.contains("demo · 手动的") && !l.contains("自动取名")), "{lines}");
        // 工作树真删掉了：自动取名的记录也不留
        forget(&mut cfg, &id("b"));
        assert!(!cfg.autos.contains_key(&id("b")));
    }

    #[test]
    fn plan_refuses_what_the_rules_forbid_and_says_when_nothing_needs_doing() {
        let busy = Worktree { agents: vec![agent(AgentState::Working, false)], ..wt("busy", false) };
        let closed = Worktree { inactive: true, ..wt("closed", false) };
        let s = snap(vec![wt("main", true), wt("b", false), busy, closed]);
        let mut cfg = Config::default();
        cfg.hidden.insert(id("b"));
        let go = |cmd: Command, dir: &str, cfg: &Config| plan(cmd, Some(dir), "", &s, cfg);
        let refused = |p: Plan| matches!(p, Plan::Reply(Err(_)));
        let nothing = |p: Plan| matches!(p, Plan::Reply(Ok(_)));
        let (hide, show) = (Command::Now(Quick::Hide), Command::Now(Quick::Show));
        assert!(refused(go(hide.clone(), "main", &cfg)));
        assert!(refused(go(Command::Delete, "main", &cfg)));
        assert!(refused(go(Command::Sleep, "busy", &cfg)));
        assert!(refused(go(Command::Delete, "busy", &cfg)));
        assert!(nothing(go(hide, "b", &cfg)));
        assert!(nothing(go(show.clone(), "main", &cfg)));
        assert!(nothing(go(Command::Sleep, "closed", &cfg)));
        assert!(nothing(go(Command::Now(Quick::Name(String::new())), "b", &cfg)));
        assert_eq!(go(show.clone(), "b", &cfg), Plan::Do { cmd: show.clone(), id: id("b"), label: "demo · b".into() });
        assert!(matches!(go(Command::Sleep, "b", &cfg), Plan::Do { .. }));
        // 在回收站里的：再删只说明；显示就是拿回来
        cfg.bin.push(Binned { id: id("closed"), label: "x".into(), at: 0 });
        assert!(nothing(go(Command::Delete, "closed", &cfg)));
        assert!(matches!(go(show, "closed", &cfg), Plan::Do { .. }));
        // 列表：状态、名字、隐藏、目录，当前目录那个标出来
        let text = list(&s, &cfg, r"C:\src\b");
        let line_b = text.lines().find(|l| l.contains("demo · b")).unwrap();
        assert!(line_b.contains("已隐藏") && line_b.contains(r"C:\src\b") && line_b.contains("当前目录"), "{line_b}");
        assert!(text.lines().any(|l| l.contains("在回收站")));
    }

    #[test]
    fn apply_bin_and_undo_change_the_settings_and_keep_a_log_that_survives_a_restart() {
        let dir = crate::config::temp_path();
        let _gone = crate::config::TempDir(dir.clone());
        let (mut cfg, mut log) = (Config::default(), Log::default());
        let b = id("b");
        // 取名两次，撤销第二次回到第一次的名字
        apply(&Quick::Name("甲".into()), &b, "demo · b", By::Cli, 1, &mut cfg, &mut log);
        let msg = apply(&Quick::Name("乙".into()), &b, "demo · b", By::Cli, 2, &mut cfg, &mut log);
        assert!(msg.contains("乙"));
        let second = log.entries[1].seq;
        assert!(undo(&mut log, &mut cfg, second));
        assert_eq!(cfg.names.get(&b).map(String::as_str), Some("甲"));
        assert!(!undo(&mut log, &mut cfg, second), "撤销过的不再撤销");
        // 之后在界面里又改过名：不撤销那次取名，免得冲掉后来的名字
        apply(&Quick::Name("丙".into()), &b, "demo · b", By::Cli, 2, &mut cfg, &mut log);
        let third = log.entries.last().unwrap().seq;
        cfg.set_name(&b, "丁");
        assert!(!undo(&mut log, &mut cfg, third));
        cfg.set_name(&b, "");
        // 自动隐藏的撤销：显示出来，之后不再自动隐藏
        cfg.hidden.insert(b.clone());
        let auto = log.add(3, New { by: By::Auto, act: Act::Hide, id: &b, label: "demo · b", text: "分支已合并", before: None });
        assert!(undo(&mut log, &mut cfg, auto));
        assert!(!cfg.hidden.contains(&b) && cfg.kept.contains(&b));
        // 删除进回收站：隐藏、到期前能撤销；真删掉以后不能。在回收站里时，撤销更早的隐藏不算数（要从回收站拿回）
        let hid = log.add(9, New { by: By::Cli, act: Act::Hide, id: &b, label: "demo · b", text: "", before: None });
        bin(&b, "demo · b", By::Cli, 10, &mut cfg, &mut log);
        assert!(cfg.hidden.contains(&b));
        assert!(!undo(&mut log, &mut cfg, hid));
        // 到期才删；又有代理在跑的先不删；在 Deckline 之外已经删掉的不再等
        let quiet = snap(vec![wt("b", false)]);
        assert!(expired(&quiet, &cfg, 10 + BIN_MS - 1).is_empty());
        assert_eq!(expired(&quiet, &cfg, 10 + BIN_MS).len(), 1);
        let working = snap(vec![Worktree { agents: vec![agent(AgentState::Working, false)], ..wt("b", false) }]);
        assert!(expired(&working, &cfg, 10 + BIN_MS).is_empty());
        assert!(vanished(&quiet, &cfg).is_empty());
        assert_eq!(vanished(&snap(vec![wt("main", true)]), &cfg), std::slice::from_ref(&b));
        assert_eq!(hours_left(&cfg.bin[0], 10), 24);
        assert_eq!(hours_left(&cfg.bin[0], 10 + BIN_MS - 1), 1);
        let binned = log.entries.last().unwrap().clone();
        assert!(can_undo(&binned, &cfg));
        forget(&mut cfg, &b);
        assert!(!can_undo(&binned, &cfg));
        assert!(cfg.names.is_empty() && cfg.hidden.is_empty() && cfg.kept.is_empty());
        // 休眠、真删、没删的记录不能撤销
        let slept = log.add(20, New { by: By::Auto, act: Act::Sleep, id: &b, label: "demo · b", text: "", before: None });
        assert!(!undo(&mut log, &mut cfg, slept));
        // 存下读回：内容一样（序号重新编），带引号和竖线的名字也照样
        log.add(21, New { by: By::User, act: Act::Refused, id: &b, label: "名字 \"引号\" | 竖线", text: "有未提交的改动", before: None });
        log.save(&dir);
        let back = Log::load(&dir);
        let strip = |l: &Log| l.entries.iter().map(|e| Entry { seq: 0, ..e.clone() }).collect::<Vec<_>>();
        assert_eq!(strip(&back), strip(&log));
        assert!(back.entries.windows(2).all(|w| w[0].seq < w[1].seq));
    }

    #[test]
    fn records_of_worktrees_deleted_outside_deckline_are_found_only_where_their_project_is_fully_listed() {
        let mut cfg = Config::default();
        cfg.set_name(&id("named"), "手动名");
        cfg.hidden.insert(id("hidden"));
        cfg.kept.insert(id("kept"));
        cfg.autos.insert(id("auto"), crate::config::AutoName { name: "自动名".into(), ..Default::default() });
        cfg.bin.push(Binned { id: id("binned"), label: "demo · binned".into(), at: 0 });
        // 设置里的编号不是 Orca 的写法：认不出它的项目，不算
        cfg.hidden.insert("odd-id".into());
        cfg.set_name(&format!("other::{}", r"C:\src\x"), "别的项目");
        let mut all = ["auto", "binned", "hidden", "kept", "named"].map(id).to_vec();
        all.sort();
        // 项目和主工作区都列出来了、它们不在：都算删掉了；别的项目不在列表里（被隐藏或移出 Orca）的不算
        assert_eq!(vanished(&snap(vec![wt("main", true)]), &cfg), all);
        // 还在的、归档了的不算
        let mut listed = snap(vec![wt("main", true), wt("named", false), wt("hidden", false)]);
        listed.archived = vec![id("auto")];
        assert_eq!(vanished(&listed, &cfg), [id("binned"), id("kept")]);
        // Orca 只给了一部分工作树：列表里没有的不一定不在了，一个都不算
        listed.partial = true;
        assert!(vanished(&listed, &cfg).is_empty());
        // 主工作区没列出来（Orca 刚启动还没列全）、项目不在：一个都不算
        assert!(vanished(&snap(vec![wt("feat", false)]), &cfg).is_empty());
        assert!(vanished(&Snapshot { projects: Vec::new(), ..Default::default() }, &cfg).is_empty());
    }

    #[test]
    fn the_log_keeps_only_the_latest_entries() {
        let mut log = Log::default();
        for i in 0..(LOG_MAX as i64 + 5) {
            log.add(i, New { by: By::Auto, act: Act::Sleep, id: "x", label: "x", text: "", before: None });
        }
        assert_eq!(log.entries.len(), LOG_MAX);
        assert_eq!(log.entries[0].at, 5);
    }
}
