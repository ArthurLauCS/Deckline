//! 清理检查：顶栏「清理」按下后，只读地收集各附加工作树的事实，交给 Claude Code 写一份 Markdown 清理建议报告，存到数据目录的 reports 下，
//! 供用户审阅后自己决定、再让 Claude 按报告条目去清理。这里不删任何东西，也不改 Orca 和 Git 的任何状态。
//! - 事实（`gather`，在 `sync` 另起的线程里）：Orca 清理扫描给的 Git 状态（干不干净、分支里的东西是否都已在主线、有没有没推送的提交），
//!   本机 Git 给的工作树目录还在不在、最后提交时间和远端分支还在不在（`git ls-remote` 直接问远端，不 fetch、不改本机的引用），
//!   和界面线程交来的 Orca 对话状态。
//! - 报告（`report`）：Deckline 写的抬头和原始事实表，中间是模型写的建议。模型不给任何工具（见 `claude::ask`），从做法上保证它什么都删不了。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::claude::{self, Ask, AskFail};
use crate::json::{Json, quote};
use crate::model::RowState;
use crate::orca::{self, Call};
use crate::sys;

/// 写报告用的模型，和最多等多久：几十个工作树的报告比取名长得多
const MODEL: &str = "sonnet";
const ASK_TIMEOUT: Duration = Duration::from_secs(240);
/// 本机 Git 读一项最多等多久；问一次远端最多等多久（网络慢、要登录时不至于一直等）
const GIT_TIMEOUT: Duration = Duration::from_secs(15);
const REMOTE_TIMEOUT: Duration = Duration::from_secs(30);
/// 清理扫描一次最多查这么多个工作树（Orca 的上限）
const SCAN_BATCH: usize = 500;

/// 界面线程交来的一个附加工作树：在 Orca 和 Deckline 里的样子
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub project: String,
    /// 显示的名字：简短名，没有时是目录名
    pub name: String,
    pub path: String,
    /// 分支（游离头为空）
    pub branch: String,
    /// 项目主工作区的路径：问远端在这里问，同一个项目只问一次
    pub repo: String,
    /// Orca 里的对话状态（和列表里这一行的状态一样），和最近活动的时刻（毫秒，没有为 0）
    pub talk: RowState,
    pub last_activity: i64,
    /// 在 Deckline 里隐藏了、在回收站里等着删
    pub hidden: bool,
    pub binned: bool,
}

/// 一次清理检查要的全部：附加工作树、报告存在哪个目录下（数据目录）、此刻（毫秒）、报告用英文还是中文
#[derive(Clone, Debug, PartialEq)]
pub struct Survey {
    pub items: Vec<Item>,
    pub dir: PathBuf,
    pub now: i64,
    pub en: bool,
}

/// 远端分支的情况
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Remote {
    /// 没查到：Git 读不了，远端连不上、要登录、超时，或是游离头
    #[default]
    Unknown,
    /// 分支没有上游：没推送过，或推送时没设上游
    NoUpstream,
    /// 远端还有这个分支
    Present,
    /// 远端已经没有这个分支了（多半是合并后删掉的）
    Gone,
}

/// 一个工作树的 Git 事实，查不到的为空
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Git {
    /// 工作区干净（没有改动、没有未跟踪的文件），和有改动的文件数
    pub clean: Option<bool>,
    pub dirty: Option<u64>,
    /// 分支里的东西都已在主线里（是主线的祖先，或 Git 认出了压缩、变基合并），和主线够不到的提交数
    pub merged: Option<bool>,
    pub ahead: Option<u64>,
    /// 已合并的拉取请求号
    pub review: Option<u64>,
    /// 比上游多的、没推送的提交数
    pub unpushed: Option<u64>,
    /// 最后一次提交的时刻（Unix 秒）
    pub last_commit: Option<i64>,
    pub remote: Remote,
    /// 工作树的目录已经不在、或不再是 Git 的检出，Orca 也读不到它的 Git 状态：文件已经没了，只剩 Orca 里的记录和分支（Git 会把它算作可以修剪的）。
    /// 上一级目录也不在时（拔掉的盘、远程主机上的路径）说不准，不算
    pub gone: bool,
    /// Orca 自己的清理不肯删它的原因（Orca 的代号，如 ignored-files 被忽略的本地文件会丢、unpushed-commits 有不在任何远端上的提交）
    pub blockers: Vec<String>,
}

/// 本机 Git 补上的一个工作树的事实：目录还在不在、最后提交时间、远端分支
struct Local {
    id: String,
    gone: bool,
    last: Option<i64>,
    remote: Remote,
}

/// 生成报告没成的原因
#[derive(Clone, Debug, PartialEq)]
pub enum Unwritten {
    NoClaude,
    Failed(String),
}

/// 一个附加工作树和它的 Git 事实
type Fact<'a> = (&'a Item, Git);

/// 读 Orca 清理扫描给的一个工作树：干不干净、改动的文件数、分支里的东西是否都已在主线、领先主线几个提交、合并了的拉取请求、没推送的提交数，
/// 和 Orca 不肯删它的原因
fn from_scan(c: &Json) -> Git {
    let git = c.get("git");
    let merge = git.get("merge");
    let count = |j: &Json| j.num().filter(|n| *n >= 0.0).map(|n| n as u64);
    let has_merge = matches!(merge, Json::Obj(_));
    Git {
        clean: matches!(git.get("clean"), Json::Bool(_)).then(|| git.get("clean").bool()),
        dirty: count(git.get("dirtyFileCount")),
        merged: has_merge.then(|| merge.get("headInDefaultBranch").bool()),
        ahead: if has_merge { count(merge.get("aheadOfDefault")) } else { None },
        review: count(merge.get("mergedReview").get("number")),
        unpushed: count(git.get("upstreamAhead")),
        blockers: c.get("blockers").arr().iter().filter_map(|b| b.str().map(String::from)).collect(),
        ..Git::default()
    }
}

/// 请 Orca 的清理扫描查这些工作树（只读：Orca 读 Git 状态，不删不改），按工作树编号交回各自的 Git 事实（查不了的没有），
/// 连同没查成的原因：调用没成，或 Orca 说哪个项目出了错。`en` 是原因用英文还是中文写
fn scan<R: Call>(rt: &mut R, ids: &[&str], en: bool) -> (HashMap<String, Git>, Vec<String>) {
    let (mut out, mut errors) = (HashMap::new(), Vec::new());
    for batch in ids.chunks(SCAN_BATCH) {
        let list: Vec<String> = batch.iter().map(|id| quote(id)).collect();
        let r = match rt.call(orca::CLEANUP_SCAN, &format!("{{\"worktreeIds\":[{}]}}", list.join(","))) {
            Ok(r) => r,
            Err(orca::Fail::Refused(code)) => {
                errors.push(code);
                continue;
            }
            Err(orca::Fail::Gone) => {
                errors.push(if en { "Orca did not answer".into() } else { "Orca 没有回应".into() });
                continue;
            }
        };
        for c in r.get("candidates").arr() {
            if let Some(id) = c.get("worktreeId").str() {
                out.insert(id.to_string(), from_scan(c));
            }
        }
        for e in r.get("errors").arr() {
            errors.push(format!("{}: {}", e.get("repoName").str().unwrap_or_default(), e.get("message").str().unwrap_or_default()));
        }
    }
    (out, errors)
}

/// 在 `dir` 里跑一次 Git（只读的子命令），最多等 `timeout`：不弹登录框也不在终端里问密码（要登录的直接失败）。
/// 成功时交回标准输出，否则是原因
fn git(dir: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never").env("LC_ALL", "C");
    let ran = sys::run(&mut cmd, None, timeout)?;
    if ran.ok { Ok(ran.out) } else { Err(ran.err.lines().next().unwrap_or_default().trim().to_string()) }
}

/// 分支 `branch` 的上游：远端名和远端上的完整引用名（refs/heads/…）；没有上游为空，Git 读不了时是原因
fn upstream(path: &str, branch: &str) -> Result<Option<(String, String)>, String> {
    let out = git(path, &["for-each-ref", "--format=%(upstream:remotename)%09%(upstream:remoteref)", &format!("refs/heads/{branch}")], GIT_TIMEOUT)?;
    let line = out.lines().next().and_then(|l| l.split_once('\t'));
    Ok(line.filter(|(remote, refname)| !remote.is_empty() && !refname.is_empty()).map(|(remote, refname)| (remote.to_string(), refname.to_string())))
}

/// 读 `git ls-remote --heads` 的输出：远端上各个分支的完整引用名
fn heads(out: &str) -> BTreeSet<String> {
    out.lines().filter_map(|l| l.split_once('\t').map(|(_, r)| r.trim().to_string())).collect()
}

/// 本机 Git 能补上的事实：一个项目里的这些工作树各自的目录还在不在、最后提交时间和远端分支还在不在。
/// 分支是同一个仓库的各工作树共用的，按分支名在项目主工作区 `repo` 里查（工作树的目录没了也查得到）；游离头只能在它自己的目录里查最后提交。
/// 同一个远端只问一次
fn local_facts(repo: &str, items: &[&Item]) -> Vec<Local> {
    let mut asked: HashMap<String, Option<BTreeSet<String>>> = HashMap::new();
    let mut out = Vec::new();
    for it in items {
        // 工作树的目录里有 .git（指回仓库的那个文件）才还是 Git 的检出；上一级目录也不在时（拔掉的盘、远程主机上的路径）说不准，不算
        let dir = Path::new(&it.path);
        let gone = !dir.join(".git").exists() && dir.parent().is_some_and(Path::exists);
        let branch_ref = format!("refs/heads/{}", it.branch);
        let (dir, rev) = if it.branch.is_empty() { (it.path.as_str(), "HEAD") } else { (repo, branch_ref.as_str()) };
        let last = git(dir, &["log", "-1", "--format=%ct", rev], GIT_TIMEOUT).ok().and_then(|s| s.trim().parse().ok());
        // 游离头没有分支可查
        let up = if it.branch.is_empty() { Err(String::new()) } else { upstream(repo, &it.branch) };
        let remote = match up {
            Err(_) => Remote::Unknown,
            Ok(None) => Remote::NoUpstream,
            Ok(Some((name, refname))) => {
                let found = asked.entry(name.clone()).or_insert_with(|| git(repo, &["ls-remote", "--heads", &name], REMOTE_TIMEOUT).ok().map(|o| heads(&o)));
                match found {
                    Some(heads) if heads.contains(&refname) => Remote::Present,
                    Some(_) => Remote::Gone,
                    None => Remote::Unknown,
                }
            }
        };
        out.push(Local { id: it.id.clone(), gone, last, remote });
    }
    out
}

/// 收集全部事实：Orca 的清理扫描和本机 Git 同时做（Git 按项目各一个线程），合到每个工作树上；连同 Orca 的扫描没查成的原因（见 `scan`）
fn gather<'a, R: Call>(rt: &mut R, items: &'a [Item], en: bool) -> (Vec<Fact<'a>>, Vec<String>) {
    let mut by_repo: BTreeMap<&str, Vec<&Item>> = BTreeMap::new();
    for it in items {
        by_repo.entry(it.repo.as_str()).or_default().push(it);
    }
    let ids: Vec<&str> = items.iter().map(|it| it.id.as_str()).collect();
    let (scanned, local) = std::thread::scope(|s| {
        let workers: Vec<_> = by_repo.iter().map(|(repo, list)| s.spawn(move || local_facts(repo, list))).collect();
        let scanned = scan(rt, &ids, en);
        let local: Vec<Local> = workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect();
        (scanned, local)
    });
    let (mut scanned, errors) = scanned;
    let facts = items
        .iter()
        .map(|it| {
            let mut g = scanned.remove(&it.id).unwrap_or_default();
            if let Some(l) = local.iter().find(|l| l.id == it.id) {
                // Orca 读到了它的 Git 状态，目录就还在（可能只是本机看不到）
                g.gone = l.gone && g.clean.is_none();
                g.last_commit = l.last;
                g.remote = l.remote.clone();
            }
            (it, g)
        })
        .collect();
    (facts, errors)
}

/// 本地时间写成「2026-12-01 03:04」
fn stamp(ms: i64) -> String {
    let [y, mo, d, h, mi, _] = sys::local_time(ms);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

/// 报告的文件名：cleanup-年月日-时分秒.md（本地时间）
fn file_name(ms: i64) -> String {
    let [y, mo, d, h, mi, s] = sys::local_time(ms);
    format!("cleanup-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}.md")
}

/// 离 `now` 多久（毫秒差），写成「3 天前」「5 小时前」「刚刚」
fn since(now: i64, at: i64, en: bool) -> String {
    let mins = (now - at).max(0) / 60_000;
    let (n, zh, unit) = if mins >= 2 * 24 * 60 {
        (mins / (24 * 60), "天前", "d ago")
    } else if mins >= 60 {
        (mins / 60, "小时前", "h ago")
    } else if mins >= 1 {
        (mins, "分钟前", "min ago")
    } else {
        return if en { "just now".into() } else { "刚刚".into() };
    };
    if en { format!("{n} {unit}") } else { format!("{n} {zh}") }
}

/// 交给模型的一行事实（英文，模型读起来最稳）
fn fact_line(n: usize, (it, g): &Fact, now: i64) -> String {
    let talk = match it.talk {
        RowState::Confirm => "an agent is waiting for the user",
        RowState::Unseen => "an agent finished a turn the user has not read yet",
        RowState::Running => "an agent is running",
        RowState::Idle => "idle",
        RowState::Asleep => "asleep (terminals stopped)",
    };
    let activity = if it.last_activity > 0 { format!(", last activity {}", since(now, it.last_activity, true)) } else { String::new() };
    let tree = match (g.clean, g.dirty) {
        _ if g.gone => "folder missing or no longer a Git checkout (its files are already gone; only the Orca entry and the branch remain)".to_string(),
        (Some(true), _) => "clean".to_string(),
        (Some(false), Some(n)) => format!("{n} changed or untracked files"),
        (Some(false), None) => "has changes".to_string(),
        (None, _) => "unknown".to_string(),
    };
    let merged = match (g.merged, g.ahead, g.review) {
        (Some(true), _, Some(pr)) => format!("yes (pull request #{pr} merged)"),
        (Some(true), ..) => "yes".to_string(),
        (Some(false), Some(n), _) => format!("no, {n} commits not in base"),
        (Some(false), None, _) => "no".to_string(),
        (None, ..) => "unknown".to_string(),
    };
    let unpushed = g.unpushed.map_or_else(|| "unknown".to_string(), |n| n.to_string());
    let last = g.last_commit.map_or_else(|| "unknown".to_string(), |s| since(now, s * 1000, true));
    let remote = match g.remote {
        Remote::Unknown => "unknown",
        Remote::NoUpstream => "never pushed (no upstream)",
        Remote::Present => "exists",
        Remote::Gone => "deleted on the remote",
    };
    let mut marks = Vec::new();
    if it.binned {
        marks.push("in Deckline's bin, will be removed within 24 h");
    } else if it.hidden {
        marks.push("hidden in Deckline");
    }
    let marks = if marks.is_empty() { String::new() } else { format!("; {}", marks.join(", ")) };
    let branch = if it.branch.is_empty() { "(detached HEAD)" } else { &it.branch };
    let blocked = if g.blockers.is_empty() { String::new() } else { format!(" | Orca blockers: {}", g.blockers.join(", ")) };
    format!(
        "{n}. {} · {} | path {} | branch {branch} | conversation: {talk}{activity}{marks} | working tree: {tree} | merged into base: {merged} | unpushed commits: {unpushed} | last commit: {last} | remote branch: {remote}{blocked}",
        it.project,
        it.name,
        it.path.replace('\\', "/")
    )
}

/// 交给模型的说明：只按给的事实分组提建议，用哪种语言、分哪几组
fn system(en: bool) -> String {
    let (groups, lang) = if en {
        ("Safe to remove, Remove after one step, Keep, Cannot tell", "English")
    } else {
        ("可以删除, 处理后可删, 建议保留, 无法判断", "Simplified Chinese")
    };
    format!(
        "You review the user's git worktrees for cleanup and write a Markdown report they will read before deciding what to remove. \
You only advise: you cannot run anything and nothing is removed because of this report. Use only the facts given and say so when a fact is unknown; never guess. \
Put every worktree into exactly one of these sections, in this order, each a level-2 heading with its count, leaving out empty sections: {groups}. \
Safe to remove: everything is in the base branch (merged) or nothing beyond it, clean working tree, no unpushed commits, no agent running or waiting and nothing unread. \
Remove after one step: would be safe after one action such as committing, pushing, or reading the finished turn; name the step. \
Keep: work not in the base branch, recent activity, or an agent running, waiting or unread. \
Cannot tell: the facts that decide it are unknown. \
Orca blockers are the reasons Orca's own cleanup would refuse to remove a worktree: ignored-files means ignored local files (such as .env or local settings) would be lost, \
unpushed-commits means commits that are on no remote, dirty-files means uncommitted changes; the others name open terminals, running agents, unsaved editors and the like. \
A worktree with ignored-files, unpushed-commits or dirty-files is never Safe to remove: put it under Remove after one step with that step (such as backing up the ignored files) or under Keep. \
A worktree whose folder is missing has already lost its files: removing it only drops the Orca entry and Git's record of it, so it belongs in Safe to remove unless its branch holds commits that are not in the base branch or not pushed (the branch itself is kept). \
Under each heading list one bullet per worktree: **project · name**, then the path in backticks, the branch, and the reason in a few words. \
The merge facts compare against the local copy of the base branch as of the last fetch (this check did not fetch), while the remote facts come straight from the remote: \
a branch deleted on the remote but shown as not merged was probably merged on the server and deleted there; say so and suggest checking it. \
Begin with one short paragraph giving the counts per section. No preamble, no closing remarks, no commands, no code block around the report. Write it in {lang}."
    )
}

/// 交给模型的问题：此刻的时间和每个工作树一行事实
fn prompt(facts: &[Fact], now: i64) -> String {
    let mut s = format!("Now: {}. Worktrees ({}):\n", stamp(now), facts.len());
    for (i, f) in facts.iter().enumerate() {
        s += &fact_line(i + 1, f, now);
        s.push('\n');
    }
    s
}

/// 表格里的一格：竖线转义，换行换成空格
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\r', '\n'], " ")
}

/// 报告全文：抬头（时间、范围、只读的说明，Orca 的扫描没查成的原因 `errors`）、模型写的建议、原始事实表
fn report(facts: &[Fact], errors: &[String], advice: &str, now: i64, en: bool) -> String {
    let t = |zh: &'static str, e: &'static str| if en { e } else { zh };
    let mut s = format!("# {}\n\n", t("Deckline 清理建议报告", "Deckline cleanup report"));
    s += &if en {
        format!("Generated {} · {} worktrees · read-only check: nothing was removed or changed.\n\n", stamp(now), facts.len())
    } else {
        format!("生成于 {} · 共 {} 个附加工作树 · 只读检查，没有删除或改动任何东西。\n\n", stamp(now), facts.len())
    };
    s += t(
        "远端分支用 git ls-remote 直接问远端（没有 fetch）；是否已合入主线按本机上次 fetch 时的主线判断。看完后，在 Claude 对话里按条目说要清理哪些。\n\n",
        "Remote branches were checked with git ls-remote (no fetch); \"merged\" compares against the base branch as of the last fetch. After reading, tell Claude in a conversation which entries to clean up.\n\n",
    );
    if !errors.is_empty() {
        s += &if en {
            format!("Orca's cleanup scan did not cover everything ({}); the Git state it did not read is shown as unknown.\n\n", errors.join("; "))
        } else {
            format!("Orca 的清理扫描有没查成的（{}），没读到的 Git 状态写作不明。\n\n", errors.join("；"))
        };
    }
    s += advice.trim();
    s += "\n\n## ";
    s += t("附：原始事实", "Appendix: raw facts");
    s += "\n\n";
    s += t(
        "| 项目 · 名字 | 路径 | 分支 | 对话 | 工作区 | 已合入主线 | 未推送 | 最后提交 | 远端分支 | Orca 不肯删的原因 |\n",
        "| Project · name | Path | Branch | Conversation | Working tree | Merged | Unpushed | Last commit | Remote branch | Orca blockers |\n",
    );
    s += "|---|---|---|---|---|---|---|---|---|---|\n";
    let unknown = t("不明", "unknown");
    for (it, g) in facts {
        let talk = match it.talk {
            RowState::Confirm => t("待确认", "waiting"),
            RowState::Unseen => t("完成未看", "unread"),
            RowState::Running => t("运行中", "running"),
            RowState::Idle => t("空闲", "idle"),
            RowState::Asleep => t("休眠", "asleep"),
        };
        let mut talk = talk.to_string();
        if it.last_activity > 0 {
            talk += &format!(" · {}", since(now, it.last_activity, en));
        }
        if it.binned {
            talk += t(" · 回收站", " · bin");
        } else if it.hidden {
            talk += t(" · 已隐藏", " · hidden");
        }
        let tree = match (g.clean, g.dirty) {
            _ if g.gone => t("目录已不在", "folder gone").to_string(),
            (Some(true), _) => t("干净", "clean").to_string(),
            (Some(false), Some(n)) => if en { format!("{n} changed") } else { format!("{n} 处改动") },
            (Some(false), None) => t("有改动", "changed").to_string(),
            (None, _) => unknown.to_string(),
        };
        let merged = match (g.merged, g.ahead, g.review) {
            (Some(true), _, Some(pr)) => format!("{} (#{pr})", t("是", "yes")),
            (Some(true), ..) => t("是", "yes").to_string(),
            (Some(false), Some(n), _) => if en { format!("no, {n} ahead") } else { format!("否，领先 {n}") },
            (Some(false), None, _) => t("否", "no").to_string(),
            (None, ..) => unknown.to_string(),
        };
        let remote = match g.remote {
            Remote::Unknown => unknown,
            Remote::NoUpstream => t("没推送过", "never pushed"),
            Remote::Present => t("还在", "exists"),
            Remote::Gone => t("已删", "deleted"),
        };
        // Orca 没扫到它时不知道有没有
        let blockers = match (g.clean, g.blockers.is_empty()) {
            (None, true) => unknown.to_string(),
            (_, true) => "—".to_string(),
            _ => cell(&g.blockers.join(", ")),
        };
        s += &format!(
            "| {} | `{}` | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            cell(&format!("{} · {}", it.project, it.name)),
            cell(&it.path.replace('\\', "/")),
            cell(if it.branch.is_empty() { t("（游离头）", "(detached)") } else { &it.branch }),
            cell(&talk),
            tree,
            merged,
            g.unpushed.map_or_else(|| unknown.to_string(), |n| n.to_string()),
            g.last_commit.map_or_else(|| unknown.to_string(), |sec| since(now, sec * 1000, en)),
            remote,
            blockers
        );
    }
    s
}

/// 报告存在哪：数据目录下的 reports 目录里，按时间取名
pub fn report_path(dir: &Path, now: i64) -> PathBuf {
    dir.join("reports").join(file_name(now))
}

/// 做一次清理检查：先看有没有 Claude Code，再收集事实、请模型写建议，写成报告文件，交回它的路径。
/// `rt` 调 Orca，`ask` 问模型（正式运行是 `claude::ask`，测试里换成按脚本回答的）
pub fn run<R: Call>(rt: &mut R, survey: &Survey, ask: &Ask) -> Result<PathBuf, Unwritten> {
    if survey.items.is_empty() {
        return Err(Unwritten::Failed(if survey.en { "there are no worktrees to check".into() } else { "没有可检查的附加工作树".into() }));
    }
    let (facts, errors) = gather(rt, &survey.items, survey.en);
    let advice = ask(&system(survey.en), &prompt(&facts, survey.now)).map_err(|e| match e {
        AskFail::NoClaude => Unwritten::NoClaude,
        AskFail::Failed(why) => Unwritten::Failed(why),
    })?;
    let path = report_path(&survey.dir, survey.now);
    let text = report(&facts, &errors, &advice, survey.now, survey.en);
    std::fs::create_dir_all(path.parent().unwrap_or(&survey.dir)).and_then(|()| std::fs::write(&path, text)).map_err(|e| Unwritten::Failed(e.to_string()))?;
    Ok(path)
}

/// 正式运行时问模型的办法：用 Claude Code 问 `MODEL`，最多等 `ASK_TIMEOUT`
pub fn ask(system: &str, text: &str) -> Result<String, AskFail> {
    claude::ask(MODEL, ASK_TIMEOUT, system, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orca::Fail;

    /// 只回清理扫描的假 Orca：按脚本回答，记下请求
    struct Fake {
        reply: String,
        asked: Vec<String>,
    }

    impl Call for Fake {
        fn call(&mut self, method: &str, params: &str) -> Result<Json, Fail> {
            self.asked.push(format!("{method} {params}"));
            Json::parse(&self.reply).ok_or(Fail::Gone)
        }
        fn pid(&self) -> u32 {
            0
        }
    }

    fn item(id: &str, path: &str, branch: &str) -> Item {
        Item {
            id: id.into(),
            project: "demo".into(),
            name: id.into(),
            path: path.into(),
            branch: branch.into(),
            repo: path.into(),
            talk: RowState::Idle,
            last_activity: 0,
            hidden: false,
            binned: false,
        }
    }

    #[test]
    fn the_scan_gives_cleanliness_merge_state_and_unpushed_commits_and_leaves_unknowns_empty() {
        let full = Json::parse(
            r#"{"worktreeId":"a","blockers":["dirty-files","ignored-files"],"git":{"clean":false,"dirtyFileCount":3,"upstreamAhead":2,"merge":{"headInDefaultBranch":true,"aheadOfDefault":0,"mergedReview":{"number":12,"provider":"github","containsHead":true}}}}"#,
        )
        .unwrap();
        let blockers = vec!["dirty-files".to_string(), "ignored-files".to_string()];
        assert_eq!(from_scan(&full), Git { clean: Some(false), dirty: Some(3), merged: Some(true), ahead: Some(0), review: Some(12), unpushed: Some(2), blockers, ..Git::default() });
        let bare = Json::parse(r#"{"worktreeId":"b","git":{"clean":null,"upstreamAhead":null}}"#).unwrap();
        assert_eq!(from_scan(&bare), Git::default());
    }

    #[test]
    fn the_remote_heads_are_read_from_ls_remote_lines() {
        let out = "1111111111111111111111111111111111111111\trefs/heads/main\n2222222222222222222222222222222222222222\trefs/heads/feat/a\n";
        assert_eq!(heads(out), BTreeSet::from(["refs/heads/main".to_string(), "refs/heads/feat/a".to_string()]));
    }

    #[test]
    fn local_git_reads_the_last_commit_and_tells_a_branch_never_pushed_from_one_on_the_remote_and_one_deleted_there() {
        let base = crate::config::temp_path();
        let _dir = crate::config::TempDir(base.clone());
        let (remote, work) = (base.join("remote.git"), base.join("work"));
        let git_ok = |dir: &Path, args: &[&str]| {
            // 图形程序没有常驻控制台，测试建仓也沿用工作台的无窗口启动方式。
            use std::os::windows::process::CommandExt;
            let ok = Command::new("git").creation_flags(0x0800_0000).arg("-C").arg(dir).args(args)
                .env("GIT_AUTHOR_DATE", "2026-11-01T00:00:00Z").env("GIT_COMMITTER_DATE", "2026-11-01T00:00:00Z").output().unwrap();
            assert!(ok.status.success(), "{args:?}：{}，{}", ok.status, String::from_utf8_lossy(&ok.stderr));
        };
        std::fs::create_dir_all(&work).unwrap();
        git_ok(&base, &["init", "-q", "--bare", "remote.git"]);
        git_ok(&work, &["init", "-q", "-b", "main"]);
        git_ok(&work, &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "--allow-empty", "-m", "one"]);
        git_ok(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
        for b in ["kept", "gone", "local"] {
            git_ok(&work, &["branch", b]);
        }
        git_ok(&work, &["push", "-q", "-u", "origin", "main", "kept", "gone"]);
        git_ok(&remote, &["branch", "-D", "gone"]);
        let path = work.to_str().unwrap();
        // 目录已经没了的工作树（分支还在）：分支的事实照样按分支名在主工作区里查到
        let missing = base.join("missing");
        let missing = Item { repo: path.into(), ..item("m", missing.to_str().unwrap(), "kept") };
        // 连上一级目录都不在的（像拔掉的盘）：说不准，不算目录没了
        let unplugged = base.join("unplugged").join("wt");
        let unplugged = Item { repo: path.into(), ..item("u", unplugged.to_str().unwrap(), "kept") };
        let items = [item("k", path, "kept"), item("g", path, "gone"), item("l", path, "local"), item("d", path, ""), missing, unplugged];
        let list: Vec<&Item> = items.iter().collect();
        let got = local_facts(path, &list);
        let remotes: Vec<Remote> = got.iter().map(|l| l.remote.clone()).collect();
        assert_eq!(remotes, [Remote::Present, Remote::Gone, Remote::NoUpstream, Remote::Unknown, Remote::Present, Remote::Present]);
        let gone: Vec<bool> = got.iter().map(|l| l.gone).collect();
        assert_eq!(gone, [false, false, false, false, true, false]);
        // 2026-11-01T00:00:00Z：分支的、游离头（在它自己的目录里查 HEAD）的、目录没了的都一样
        assert!(got.iter().all(|l| l.last == Some(1_793_491_200)), "{:?}", got.iter().map(|l| l.last).collect::<Vec<_>>());
        // 不是 Git 仓库的目录：最后提交时间不明
        let other = base.to_str().unwrap();
        assert_eq!(local_facts(other, &[&item("x", other, "main")])[0].last, None);
    }

    #[test]
    fn a_check_scans_through_orca_asks_without_tools_and_writes_a_report_with_the_raw_facts() {
        let base = crate::config::temp_path();
        let _dir = crate::config::TempDir(base.clone());
        let mut orca = Fake {
            reply: r#"{"candidates":[{"worktreeId":"p::C:/src/a","blockers":["ignored-files"],"git":{"clean":true,"upstreamAhead":0,"merge":{"headInDefaultBranch":true,"aheadOfDefault":0}}}],"errors":[{"repoName":"other","message":"boom"}]}"#.into(),
            asked: Vec::new(),
        };
        // a：本机看不到（上一级目录也不在），Orca 读到了它干净；b：目录没了（上一级还在），Orca 也读不到
        let mut a = item("p::C:/src/a", r"C:\no-such-dir\a", "feat/a|x");
        a.talk = RowState::Asleep;
        a.hidden = true;
        a.last_activity = 1_000;
        let b = base.join("b");
        std::fs::create_dir_all(&base).unwrap();
        let survey = Survey { items: vec![a, item("p::C:/src/b", b.to_str().unwrap(), "feat/b")], dir: base.clone(), now: 1_796_094_245_000, en: false };
        let seen = std::cell::RefCell::new(Vec::new());
        let path = run(&mut orca, &survey, &|system, text| {
            seen.borrow_mut().push((system.to_string(), text.to_string()));
            Ok("两个都能删。\n\n## 可以删除（2）\n- **demo · a**".into())
        })
        .expect("写成了");
        assert_eq!(orca.asked, [format!("{} {{\"worktreeIds\":[\"p::C:/src/a\",\"p::C:/src/b\"]}}", orca::CLEANUP_SCAN)]);
        let (system, text) = seen.borrow()[0].clone();
        assert!(system.contains("可以删除, 处理后可删, 建议保留, 无法判断") && system.contains("Simplified Chinese"), "{system}");
        assert!(text.contains("1. demo · p::C:/src/a | path C:/no-such-dir/a | branch feat/a|x | conversation: asleep (terminals stopped)"), "{text}");
        assert!(text.contains("hidden in Deckline | working tree: clean | merged into base: yes | unpushed commits: 0"), "{text}");
        assert!(text.contains("| remote branch: unknown | Orca blockers: ignored-files\n"), "{text}");
        // 目录不在的：说文件已经没了；Orca 没给的、Git 读不到的都是不明
        assert!(text.contains("2. demo · p::C:/src/b") && text.contains("| working tree: folder missing or no longer a Git checkout"), "{text}");
        assert!(text.contains("| merged into base: unknown | unpushed commits: unknown | last commit: unknown | remote branch: unknown\n"), "{text}");
        assert!(path.starts_with(base.join("reports")) && path.file_name().unwrap().to_str().unwrap().starts_with("cleanup-2026"), "{path:?}");
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.starts_with("# Deckline 清理建议报告\n\n生成于 2026-") && body.contains("共 2 个附加工作树 · 只读检查"), "{body}");
        assert!(body.contains("Orca 的清理扫描有没查成的（other: boom），没读到的 Git 状态写作不明。\n\n两个都能删。"), "{body}");
        assert!(body.contains("## 可以删除（2）\n- **demo · a**\n\n## 附：原始事实"), "{body}");
        assert!(body.contains("| feat/a\\|x | 休眠 · ") && body.contains(" · 已隐藏 | 干净 | 是 | 0 | 不明 | 不明 | ignored-files |"), "{body}");
        assert!(body.contains("| feat/b | 空闲 | 目录已不在 | 不明 | 不明 | 不明 | 不明 | 不明 |"), "{body}");
    }

    #[test]
    fn without_claude_code_or_worktrees_no_report_is_written() {
        let base = crate::config::temp_path();
        let _dir = crate::config::TempDir(base.clone());
        let mut orca = Fake { reply: "{}".into(), asked: Vec::new() };
        let survey = Survey { items: vec![item("a", r"C:\no-such-dir\a", "b")], dir: base.clone(), now: 0, en: true };
        assert_eq!(run(&mut orca, &survey, &|_, _| Err(AskFail::NoClaude)), Err(Unwritten::NoClaude));
        assert!(run(&mut orca, &Survey { items: Vec::new(), ..survey.clone() }, &|_, _| Ok(String::new())).is_err());
        assert!(!base.join("reports").exists());
        // 英文的说明和分组
        assert!(system(true).contains("Safe to remove, Remove after one step, Keep, Cannot tell") && system(true).ends_with("Write it in English."));
    }
}
