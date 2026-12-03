//! 后台同步：周期向 Orca 要工作树和项目，拼出完整状态，有变化才交给界面线程；单击一行时替界面让 Orca 跳过去。
//! 对 Orca 的调用都在这个线程里排成一条线，界面线程从不等管道。
//! 通用对话栏发话、开启工作树要等 Orca 启动代理、建工作树，可能要好几秒：各自另起一个线程、单独连一次 Orca 去做，不耽误同步。
//! 托管的休眠、删除前查工作区、删除、查已合并，自动取名和清理检查（要调模型）也一样（`Work`）。

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::cleanup::{self, Survey, Unwritten};
use crate::compose::Outcome;
use crate::config::{paren, tr};
use crate::json::{Json, quote};
use crate::model::{self, ChatAt, Group, Jump, Repo, Snapshot, Worktree};
use crate::naming::{self, Ask, AskFail, Job, Took};
use crate::orca::{self, Call, Fail};

/// 后台线程送出结果后发给窗口的消息：只是叫醒界面线程去通道里取结果
pub const WM_APP_WAKE: u32 = WM_APP + 1;
/// 同步间隔：窗口显示着时、藏在托盘里时
const VISIBLE_EVERY: Duration = Duration::from_secs(1);
const HIDDEN_EVERY: Duration = Duration::from_secs(5);
/// 每隔几次同步重读一次项目和分组
const PROJECTS_EVERY: u32 = 5;
/// 一次最多要多少个工作树：Orca 不给上限时只给 200 个，多出来的不在回复里（回复标 truncated）
const LIST_LIMIT: usize = 10_000;

/// 往项目的通用对话栏发一句话：发给主工作区 `worktree` 里代理 `agent` 的专用终端，它现在在 `at`；
/// 要新开专用终端时用 `pane` 作它的面板标识（界面先定好，成功后记进设置）
#[derive(Clone, Debug, PartialEq)]
pub struct Say {
    pub project: String,
    pub worktree: String,
    pub agent: String,
    pub text: String,
    pub at: ChatAt,
    pub pane: String,
}

/// 在项目 `project` 里开启一个名叫 `name` 的工作树，在它的终端里启动代理 `agent` 并交给它任务 `text`
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub project: String,
    pub agent: String,
    pub name: String,
    pub text: String,
}

/// 托管要 Orca 对一个工作树做的事：哪个工作树、它显示的名字（记日志、回复用），和等着回复的 `deckline` 命令
/// （Deckline 按策略自己做的为空）
#[derive(Clone, Debug, PartialEq)]
pub struct Tend {
    pub id: String,
    pub label: String,
    pub ticket: Option<u64>,
}

/// 删除没成的原因：连不上 Orca（下次再试）、工作区有改动（Orca 不强删）、别的原因（Orca 给的说法）
#[derive(Clone, Debug, PartialEq)]
pub enum Unremoved {
    Offline,
    Dirty,
    Failed(String),
}

/// 要等 Orca 好一阵的活：另起线程去做（见 `spawn_work`）
#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    Say(Say),
    Branch(Branch),
    /// 休眠工作树：Orca 停掉它的终端，记下怎么恢复
    Sleep(Tend),
    /// 删除之前查工作区干不干净
    Clean(Tend),
    /// 从 Orca 删掉工作树：不强删、保留分支，等 Git 真删完再回
    Remove(Tend),
    /// 查这些工作树的分支里还有没有要合并的东西（Orca 自己的清理扫描，见 `scan`）
    Scan(Vec<String>),
    /// 给一个工作树自动取名：问模型，取到的写到 Orca 卡片上（见 `name`）
    Name(Job),
    /// 清理检查：只读地收集事实，请模型写清理建议报告（见 `cleanup`）
    Cleanup(Survey),
}

/// 界面线程发给后台线程的请求
pub enum Cmd {
    /// 让 Orca 跳到单击的那一行
    Jump(Jump),
    /// 发话、开启工作树
    Work(Work),
    /// 不等间隔、马上同步一次（发话、开启工作树之后让列表快点跟上）
    Sync,
    /// 窗口显示着（真）或藏在托盘里（假）；藏着的显示出来时立即同步一次，连项目和分组一起读
    Pace(bool),
    /// 程序要退出
    Quit,
}

/// 发话没成：底栏的提示，和话是否已经放进了代理的输入框（放进去了界面就不再留草稿，免得用户再发一遍）
#[derive(Clone, Debug, PartialEq)]
pub struct Unsaid {
    pub hint: String,
    pub typed: bool,
}

impl Unsaid {
    /// 什么都没发出去
    fn none(hint: impl Into<String>) -> Self {
        Unsaid { hint: hint.into(), typed: false }
    }
}

/// 交给界面线程的结果，都经同一条通道、由 `deliver` 送去：后台同步线程的同步和跳转结果，发话和开启工作树的线程送回的结果，
/// 以及输入框、输入区的等待线程送回的文字
pub enum Msg {
    /// 新的完整状态（和上次不同，或刚恢复连接）
    Data(Snapshot),
    /// Orca 断开了（只在由在线变不在线时发一次）
    Offline,
    /// 一次跳转结束：成功带 Orca 的进程号；失败带底栏提示文字，Orca 断开造成的失败不带
    Jumped(Result<u32, Option<String>>),
    /// 往通用对话栏发完一句话：项目、代理，成功时带新开的专用终端的面板标识（没新开为空），没成时见 `Unsaid`（连不上 Orca 时也有）
    Said { project: String, agent: String, result: Result<Option<String>, Unsaid> },
    /// 开启工作树结束：项目、名称，失败带底栏提示
    Branched { project: String, name: String, result: Result<(), String> },
    /// 分组改名的输入框关了：分组编号，和改好的名字（取消时为空）
    Renamed(String, Option<String>),
    /// 改简短名的输入框关了：工作树编号，和改好的名字（取消时为空）
    Named(String, Option<String>),
    /// 搜索框里的字变了：此刻的整段关键词
    Typed(String),
    /// 搜索框关了：留着关键词（真）还是清掉（假）
    SearchClosed(bool),
    /// 通用对话栏的输入区关了：项目编号，和交回的结果（Esc 取消时为空）
    Composed(String, Option<Outcome>),
    /// 休眠结束，失败带原因
    Slept(Tend, Result<(), String>),
    /// 查完工作区：真是干净（没有未提交的改动、未跟踪的文件），查不了带原因
    Checked(Tend, Result<bool, String>),
    /// 删除结束，失败带原因
    Removed(Tend, Result<(), Unremoved>),
    /// Orca 查出分支里没有要合并的东西、也没有未提交改动的工作树（见 `scan`；查不了时为空）
    Merged(Vec<String>),
    /// `deckline` 命令：请求的那一行，和把回复交回给管道线程的通道
    Cli(String, Sender<String>),
    /// 一个工作树的自动取名做完：它的依据和结果
    AutoNamed(Job, Took),
    /// 清理检查做完：报告文件的路径，或没写成的原因
    CleanedUp(Result<PathBuf, Unwritten>),
    /// 额度、唤醒、用量在后台查完的一项（见 `meter`）
    Meter(crate::meter::Got),
}

/// 发话、开启工作树时 Orca 回的结果最多等多久：建工作树要跑 Git 和准备脚本
const WORK_TIMEOUT: Duration = Duration::from_secs(120);

/// 一个新的面板标识：两段随机的 UUID 用冒号连起来（Orca 认的写法是「标签编号:窗格编号」，窗格编号要是 UUID）
pub fn fresh_pane() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let word = || {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(N.fetch_add(1, Ordering::Relaxed));
        h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.finish()
    };
    let uuid = || {
        let (a, b) = (word(), word());
        format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xFFFF, a & 0x0FFF, ((b >> 48) & 0x3FFF) | 0x8000, b & 0xFFFF_FFFF_FFFF)
    };
    format!("{}:{}", uuid(), uuid())
}

/// 启动代理的参数：在 `target`（JSON）里启动 `agent`，交给它 `text`；在终端里跑，不抢 Orca 当前的标签；`pane` 有值时用它作面板标识
fn launch_params(agent: &str, target: &str, text: &str, pane: Option<&str>) -> String {
    let pane = pane.map_or(String::new(), |p| format!(",\"paneKey\":{}", quote(p)));
    format!("{{\"agent\":{},\"target\":{target},\"prompt\":{{\"text\":{},\"delivery\":\"submit\"}},\"surface\":\"terminal\",\"presentation\":\"background\"{pane}}}", quote(agent), quote(text))
}

/// 连不上 Orca 时的提示
fn unreachable() -> String {
    tr("连不上 Orca，没有发出去", "Orca is unreachable; nothing was sent").to_string()
}

/// 托管连不上 Orca 时的提示
fn offline() -> String {
    tr("连不上 Orca，没有做", "Orca is unreachable; nothing was done").to_string()
}

/// Orca 删除工作树时因为有未提交的改动或未跟踪的文件而拒绝（不强删）
const DIRTY_REFUSAL: &str = "uncommitted or untracked";
/// 清理扫描一次最多查这么多个工作树（Orca 的上限）
const SCAN_BATCH: usize = 500;
/// 清理扫描的理由里，表示分支里已经没有还要合并的东西的两种（见 `merged`）
const MERGED_REASONS: [&str; 2] = ["merged", "unchanged"];
/// 清理扫描的阻碍里，表示工作区有未提交改动的那种：这样的不自动隐藏
const DIRTY_BLOCKER: &str = "dirty-files";

/// 粘贴进终端之后等多久再提交（和 Orca 自己往代理里粘贴提示词时一样）
const PASTE_SUBMIT_DELAY: Duration = Duration::from_millis(50);

/// 一段话写成一次括号粘贴：换行统一成回车（和终端里粘贴时一样，免得裸换行被当成提交），
/// 话里的 ESC 换成看得见的 ␛（免得它提前结束粘贴、把后半段当按键执行），前后加上粘贴的开始、结束标记
fn paste(text: &str) -> String {
    let body = text.replace("\r\n", "\r").replace('\n', "\r").replace('\u{1b}', "␛");
    format!("\u{1b}[200~{body}\u{1b}[201~")
}

/// 往专用终端发话没成的原因
enum Unsent {
    /// 连不上 Orca
    Gone,
    /// 终端已经不在（句柄过期）：新开一个
    Stale,
    /// Orca 收到了但没把话放进去，带它给的原因（`refusedReason`，可能没有）
    Refused(Option<String>),
    /// 话放进了输入框，提交那一步没成
    Unsubmitted,
}

/// 往活着的终端 `handle` 里发一句话，照 Orca 自己的做法分两步：先把话作为一次粘贴放进代理的输入框，稍等再单独发一个回车提交。
/// 两步都要求代理此刻能收（要求能收、带字又带回车的一次发送 Orca 一律拒绝）
fn send_text<R: Call>(rt: &mut R, handle: &str, text: &str) -> Result<(), Unsent> {
    let params = format!("{{\"terminal\":{},\"text\":{},\"requireAgentStatus\":\"sendable\"}}", quote(handle), quote(&paste(text)));
    match rt.call(orca::TERMINAL_SEND, &params) {
        Ok(r) if r.get("send").get("accepted").bool() => {}
        Ok(r) => return Err(Unsent::Refused(r.get("send").get("refusedReason").str().map(String::from))),
        Err(Fail::Gone) => return Err(Unsent::Gone),
        Err(Fail::Refused(_)) => return Err(Unsent::Stale),
    }
    std::thread::sleep(PASTE_SUBMIT_DELAY);
    let submit = format!("{{\"terminal\":{},\"enter\":true,\"requireAgentStatus\":\"sendable\"}}", quote(handle));
    match rt.call(orca::TERMINAL_SEND, &submit) {
        Ok(r) if r.get("send").get("accepted").bool() => Ok(()),
        _ => Err(Unsent::Unsubmitted),
    }
}

/// Orca 没把话送进终端时（`refusedReason`）底栏的提示
fn refused_hint(reason: Option<&str>) -> &'static str {
    match reason {
        Some("permission") => tr("代理在等你批准权限，没有发出去，请在 Orca 里处理", "The agent is waiting for a permission; nothing was sent. Handle it in Orca"),
        Some("approval-unseen") => tr("代理有没看过的确认请求，没有发出去，请在 Orca 里查看", "The agent has an approval request you have not seen; nothing was sent. Check it in Orca"),
        Some("no-agent") => tr(
            "专用终端里没有代理在运行：刚开的稍后再发；已退出的在 Orca 里关掉那个终端，下次会新开",
            "No agent is running in the chat terminal: if it just started, try again shortly; if it exited, close that terminal in Orca to get a new one",
        ),
        _ => tr("代理正忙，没有发出去，请在 Orca 里查看", "The agent is busy; nothing was sent. Check it in Orca"),
    }
}

impl Work {
    /// 做这件活：用 `rt` 调 Orca，返回要交给界面的结果
    pub fn run<R: Call>(&self, rt: &mut R) -> Msg {
        match self {
            Work::Say(s) => s.run(rt),
            Work::Branch(b) => b.run(rt),
            Work::Sleep(t) => t.sleep(rt),
            Work::Clean(t) => t.clean(rt),
            Work::Remove(t) => t.remove(rt),
            Work::Scan(ids) => scan(rt, ids),
            Work::Name(job) => name(rt, job, &naming::ask),
            Work::Cleanup(s) => Msg::CleanedUp(cleanup::run(rt, s, &cleanup::ask)),
        }
    }

    /// 连不上 Orca 时交给界面的结果
    pub fn unreachable(&self) -> Msg {
        match self {
            Work::Say(s) => Msg::Said { project: s.project.clone(), agent: s.agent.clone(), result: Err(Unsaid::none(unreachable())) },
            Work::Branch(b) => Msg::Branched { project: b.project.clone(), name: b.name.clone(), result: Err(unreachable()) },
            Work::Sleep(t) => Msg::Slept(t.clone(), Err(offline())),
            Work::Clean(t) => Msg::Checked(t.clone(), Err(offline())),
            Work::Remove(t) => Msg::Removed(t.clone(), Err(Unremoved::Offline)),
            Work::Scan(_) => Msg::Merged(Vec::new()),
            Work::Name(job) => Msg::AutoNamed(job.clone(), Took::Failed(offline())),
            Work::Cleanup(_) => Msg::CleanedUp(Err(Unwritten::Failed(tr("连不上 Orca", "Orca is unreachable").to_string()))),
        }
    }
}

impl Tend {
    /// Orca 认的工作树写法
    fn selector(&self) -> String {
        quote(&format!("id:{}", self.id))
    }

    /// 休眠：Orca 停掉它的全部终端（记下怎么恢复）；有终端没停下时算失败
    fn sleep<R: Call>(&self, rt: &mut R) -> Msg {
        let result = match rt.call(orca::WORKTREE_SLEEP, &format!("{{\"worktree\":{}}}", self.selector())) {
            Ok(r) => match r.get("failure").str() {
                None => Ok(()),
                Some(why) => Err(format!("{}{}", tr("Orca 没能停下它的全部终端", "Orca could not stop all of its terminals"), paren(why))),
            },
            Err(Fail::Gone) => Err(offline()),
            Err(Fail::Refused(why)) => Err(format!("{}{}", tr("Orca 没能休眠它", "Orca could not sleep it"), paren(&why))),
        };
        Msg::Slept(self.clone(), result)
    }

    /// 查工作区：没有改动也没有未跟踪的文件才算干净；读不出、条目太多读不全、回复不认得时都不算查过
    fn clean<R: Call>(&self, rt: &mut R) -> Msg {
        let unknown = || tr("读不出它的工作区状态", "could not read its working tree").to_string();
        let result = match rt.call(orca::GIT_STATUS, &format!("{{\"worktree\":{},\"includeLineStats\":false}}", self.selector())) {
            Ok(r) if r.get("readError").str().is_some_and(|e| !e.is_empty()) => Err(format!("{}{}", unknown(), paren(r.get("readError").str().unwrap_or_default()))),
            Ok(r) if r.get("didHitLimit").bool() => Err(unknown()),
            Ok(r) => match r.get("entries") {
                Json::Arr(entries) => Ok(entries.is_empty()),
                _ => Err(unknown()),
            },
            Err(Fail::Gone) => Err(offline()),
            Err(Fail::Refused(why)) => Err(format!("{}{}", unknown(), paren(&why))),
        };
        Msg::Checked(self.clone(), result)
    }

    /// 从 Orca 删掉：不强删（有改动时 Orca 拒绝）、保留分支、等 Git 删完再回。工作树已经不在了也算删掉了
    fn remove<R: Call>(&self, rt: &mut R) -> Msg {
        let params = format!("{{\"worktree\":{},\"deleteBranch\":false,\"waitForBackgroundRemoval\":true}}", self.selector());
        let result = match rt.call(orca::WORKTREE_RM, &params) {
            Ok(r) if r.get("removed").bool() || r.get("removing").bool() => Ok(()),
            Ok(_) => Err(Unremoved::Failed(tr("Orca 没有删掉它", "Orca did not remove it").to_string())),
            Err(Fail::Gone) => Err(Unremoved::Offline),
            Err(Fail::Refused(why)) if why == "selector_not_found" => Ok(()),
            Err(Fail::Refused(why)) if why.contains(DIRTY_REFUSAL) => Err(Unremoved::Dirty),
            Err(Fail::Refused(why)) => Err(Unremoved::Failed(why)),
        };
        Msg::Removed(self.clone(), result)
    }
}

/// 请 Orca 的清理扫描查这些工作树（按工作树编号，每批最多 `SCAN_BATCH` 个），留下分支里没有还要合并的东西、也没有未提交改动的；
/// 查不了的那批跳过。Orca 给的理由里，`merged` 是提交不在主线历史里、内容却已经合进去了（压缩合并、变基合并、GitHub 上合并了拉取请求），
/// `unchanged` 是没有领先主线的提交：普通合并、快进合并过的分支都是这一种，刚建还没提交的也是（界面那边用「一天没动」把它筛掉）
fn scan<R: Call>(rt: &mut R, ids: &[String]) -> Msg {
    let has = |c: &Json, key: &str, words: &[&str]| c.get(key).arr().iter().any(|w| w.str().is_some_and(|w| words.contains(&w)));
    let mut found = Vec::new();
    for batch in ids.chunks(SCAN_BATCH) {
        let list: Vec<String> = batch.iter().map(|id| quote(id)).collect();
        let Ok(r) = rt.call(orca::CLEANUP_SCAN, &format!("{{\"worktreeIds\":[{}]}}", list.join(","))) else { continue };
        let done = r.get("candidates").arr().iter().filter(|c| has(c, "reasons", &MERGED_REASONS) && !has(c, "blockers", &[DIRTY_BLOCKER]));
        found.extend(done.filter_map(|c| c.get("worktreeId").str().map(String::from)));
    }
    Msg::Merged(found)
}

/// 给一个工作树自动取名：问模型（`ask`）读出名字；取到了就看要不要写到 Orca 卡片的标题上（见 `write_card`）
fn name<R: Call>(rt: &mut R, job: &Job, ask: &Ask) -> Msg {
    let took = match naming::take(job, ask) {
        Ok(name) if name.is_empty() => Took::Named { name, orca: job.orca.clone() },
        Ok(name) => {
            let orca = write_card(rt, job, &name);
            Took::Named { name, orca }
        }
        Err(AskFail::NoClaude) => Took::NoClaude,
        Err(AskFail::Failed(why)) => Took::Failed(why),
    };
    Msg::AutoNamed(job.clone(), took)
}

/// 把自动取的名字写到 Orca 卡片的标题上，返回之后 Deckline 写在卡片上的名字。卡片已经是这个名字的，当作 Deckline 写的；
/// 卡片是自动命名（显示分支名），或者标题还是 Deckline 上次写的，才写；否则是用户手动改过，以后不再写（为空）。
/// 查不到、写不进时记录不变，下次取名再试
fn write_card<R: Call>(rt: &mut R, job: &Job, name: &str) -> Option<String> {
    let selector = quote(&format!("id:{}", job.id));
    let Ok(shown) = rt.call(orca::WORKTREE_SHOW, &format!("{{\"worktree\":{selector}}}")) else { return job.orca.clone() };
    let card = shown.get("worktree");
    let current = card.get("displayName").str();
    if current == Some(name) {
        return Some(name.to_string());
    }
    let ours = card.get("displayNameMode").str() == Some("automatic") || (job.orca.is_some() && current == job.orca.as_deref());
    if !ours {
        return None;
    }
    match rt.call(orca::WORKTREE_SET, &format!("{{\"worktree\":{selector},\"displayName\":{}}}", quote(name))) {
        Ok(_) => Some(name.to_string()),
        Err(_) => job.orca.clone(),
    }
}

impl Say {
    /// 往专用终端发这句话：终端活着就直接发（两步，要求代理此刻能收，见 `send_text`）；快照里没有它活着的终端时先由面板标识取回再发
    /// （休眠的 Orca 会先唤醒）；没有记过专用终端、记着的那个已经关掉取不回来时，在主工作区新开一个终端启动代理，把这句话作为它的第一个任务
    fn run<R: Call>(&self, rt: &mut R) -> Msg {
        let done = |result: Result<Option<String>, Unsaid>| Msg::Said { project: self.project.clone(), agent: self.agent.clone(), result };
        let (handle, live_pane) = match &self.at {
            ChatAt::Live { handle, pane } => (Some(handle.clone()), Some(pane.as_str())),
            ChatAt::Recall(pane) => match self.resolve(rt, pane) {
                Ok(r) => (r.get("terminal").get("handle").str().map(String::from), None),
                Err(Fail::Gone) => return done(Err(Unsaid::none(unreachable()))),
                Err(Fail::Refused(_)) => (None, None),
            },
            ChatAt::Gone => (None, None),
        };
        if let Some(handle) = handle {
            match send_text(rt, &handle, &self.text) {
                Ok(()) => return done(Ok(None)),
                Err(Unsent::Gone) => return done(Err(Unsaid::none(unreachable()))),
                Err(Unsent::Unsubmitted) => {
                    let hint = tr("话已经放进代理的输入框，但没能提交，请在 Orca 里按回车", "The message is in the agent's input but was not submitted; press Enter in Orca");
                    return done(Err(Unsaid { hint: hint.to_string(), typed: true }));
                }
                // 不带原因的拒绝也可能是终端刚被关掉、Orca 已不认得这个句柄（快照最多晚一次同步）：按面板标识问一下，关掉了就新开
                Err(Unsent::Refused(None)) if live_pane.is_some_and(|pane| matches!(self.resolve(rt, pane), Err(Fail::Refused(_)))) => {}
                Err(Unsent::Refused(reason)) => return done(Err(Unsaid::none(refused_hint(reason.as_deref())))),
                // 终端刚退出、句柄过期：新开一个
                Err(Unsent::Stale) => {}
            }
        }
        let target = format!("{{\"kind\":\"existing\",\"worktree\":{}}}", quote(&format!("id:{}", self.worktree)));
        match rt.call(orca::AGENT_LAUNCH, &launch_params(&self.agent, &target, &self.text, Some(&self.pane))) {
            Ok(_) => done(Ok(Some(self.pane.clone()))),
            Err(Fail::Gone) => done(Err(Unsaid::none(unreachable()))),
            Err(Fail::Refused(code)) => done(Err(Unsaid::none(format!("{}{}", tr("Orca 没能启动代理", "Orca could not start the agent"), paren(&code))))),
        }
    }

    /// 由面板标识 `pane` 找主工作区里的那个终端（休眠的 Orca 会先唤醒）；终端已被关掉时 Orca 拒绝
    fn resolve<R: Call>(&self, rt: &mut R, pane: &str) -> Result<crate::json::Json, Fail> {
        rt.call(orca::TERMINAL_RESOLVE_PANE, &format!("{{\"paneKey\":{},\"worktreeId\":{}}}", quote(pane), quote(&self.worktree)))
    }
}

impl Branch {
    /// 开启这个工作树：让 Orca 在项目里建一个工作树，在它的终端里启动代理并交给它任务
    fn run<R: Call>(&self, rt: &mut R) -> Msg {
        let target = format!("{{\"kind\":\"create-worktree\",\"create\":{{\"repo\":{},\"name\":{}}}}}", quote(&format!("id:{}", self.project)), quote(&self.name));
        let result = match rt.call(orca::AGENT_LAUNCH, &launch_params(&self.agent, &target, &self.text, None)) {
            Ok(_) => Ok(()),
            Err(Fail::Gone) => Err(unreachable()),
            Err(Fail::Refused(code)) => Err(format!("{}{}", tr("Orca 没能开启工作树", "Orca could not create the worktree"), paren(&code))),
        };
        Msg::Branched { project: self.project.clone(), name: self.name.clone(), result }
    }
}

/// 另起一个线程做 `w`：单独连一次 Orca（回复最多等 `WORK_TIMEOUT`），做完把结果交给界面
fn spawn_work(w: Work, tx: Sender<Msg>, hwnd: usize) {
    std::thread::spawn(move || {
        let msg = match orca::locate() {
            Some(rt) => w.run(&mut rt.patient(WORK_TIMEOUT)),
            None => w.unreachable(),
        };
        deliver(&tx, msg, hwnd);
    });
}

/// 后台线程的同步状态
pub struct Poller<R> {
    /// 找 Orca 运行时的办法：正式运行是 `orca::locate`，测试里是假的
    locate: Box<dyn FnMut() -> Option<R>>,
    /// Orca 这一次运行的连接信息；断开后为空，下次同步重新找
    pub rt: Option<R>,
    /// 上次工作树、项目回复的快照号，下次带上，内容没变时 Orca 只回 unchanged
    ps_id: Option<String>,
    repo_id: Option<String>,
    /// 上次解码的结果；归档了的工作树只记编号
    worktrees: Vec<(String, f64, Worktree)>,
    archived: Vec<String>,
    /// Orca 上次给的工作树列表被截断了（见 `LIST_LIMIT`）
    partial: bool,
    repos: Vec<Repo>,
    groups: Vec<Group>,
    /// 上次交给界面的完整状态
    last: Option<Snapshot>,
    /// Orca 在不在线：最近一次同步成功与否
    online: bool,
    /// 窗口显示着（没藏在托盘里）
    visible: bool,
    /// 上次读项目以来同步了几次；到 `PROJECTS_EVERY` 时那次同步加读项目和分组。
    /// 第一次同步、出现没见过的项目、藏着的窗口显示出来时直接置满，那一次就读
    ticks: u32,
    /// 这一次同步里解码、拼装各花了多久，只给 `--dump` 看
    pub timings: Vec<(&'static str, Duration)>,
}

impl<R: Call> Poller<R> {
    /// 一个还没同步过的状态。在线标记先置真，这样一开始就连不上时也会告诉界面一次；
    /// 读项目的计数先置满，第一次同步就读项目和分组
    pub fn new(locate: Box<dyn FnMut() -> Option<R>>) -> Poller<R> {
        Poller {
            locate,
            rt: None,
            ps_id: None,
            repo_id: None,
            worktrees: Vec::new(),
            archived: Vec::new(),
            partial: false,
            repos: Vec::new(),
            groups: Vec::new(),
            last: None,
            online: true,
            visible: true,
            ticks: PROJECTS_EVERY,
            timings: Vec::new(),
        }
    }

    /// 同步一次：Orca 说没变就什么都不做；变了就重新拼出完整状态，和上次不一样才交给界面；连不上时只在第一次告诉界面
    pub fn tick(&mut self) -> Option<Msg> {
        self.timings.clear();
        let fresh = match self.fetch() {
            Ok(fresh) => fresh,
            Err(_) => {
                // 断开：丢掉连接和快照号，下次重新找运行时、要完整内容
                self.rt = None;
                self.ps_id = None;
                self.repo_id = None;
                let was_online = std::mem::replace(&mut self.online, false);
                return was_online.then_some(Msg::Offline);
            }
        };
        let back = !std::mem::replace(&mut self.online, true);
        if !fresh && !back {
            return None;
        }
        let t = Instant::now();
        let mut snap = model::assemble(&self.repos, &self.groups, &self.worktrees);
        snap.archived.clone_from(&self.archived);
        snap.partial = self.partial;
        self.timings.push(("assemble", t.elapsed()));
        // 刚恢复连接时即使内容没变也要交出，界面才知道又在线了
        if !back && self.last.as_ref() == Some(&snap) {
            return None;
        }
        self.last = Some(snap.clone());
        Some(Msg::Data(snap))
    }

    /// 向 Orca 要这次同步需要的内容并解码；返回有没有解码出新内容
    fn fetch(&mut self) -> Result<bool, Fail> {
        if self.rt.is_none() {
            self.rt = (self.locate)();
        }
        let Some(rt) = self.rt.as_mut() else { return Err(Fail::Gone) };
        let mut fresh = false;
        let mut new_project = false;

        // 带上次的快照号；第一次带 null，Orca 回完整内容和快照号
        let after = self.ps_id.as_deref().map_or("null".to_string(), quote);
        let ps = rt.call(orca::WORKTREE_PS, &format!("{{\"afterSnapshotId\":{after},\"limit\":{LIST_LIMIT},\"supportsWorktreeVisibilitySourceDefaults\":true}}"))?;
        if !ps.get("unchanged").bool() {
            let t = Instant::now();
            let rows = model::decode_ps(&ps);
            self.timings.push(("decode_ps", t.elapsed()));
            // 上次的回复里没有的项目编号：可能是新加的项目，马上重读项目
            new_project = rows.iter().any(|(id, ..)| !self.worktrees.iter().any(|(old, ..)| old == id));
            self.worktrees = rows;
            self.archived = model::decode_archived(&ps);
            self.partial = ps.get("truncated").bool();
            self.ps_id = ps.get("snapshotId").str().map(String::from);
            fresh = true;
        }

        // 计数到了就加读项目和分组（什么时候置满见 `ticks`）。
        // 计数等两次调用都成功才清零：中途断开时，重连后的第一次同步补读
        self.ticks += 1;
        if new_project {
            self.ticks = self.ticks.max(PROJECTS_EVERY);
        }
        if self.ticks >= PROJECTS_EVERY {
            let after = self.repo_id.as_deref().map_or("null".to_string(), quote);
            let list = rt.call(orca::REPO_LIST, &format!("{{\"afterSnapshotId\":{after}}}"))?;
            if !list.get("unchanged").bool() {
                let t = Instant::now();
                self.repos = model::decode_repos(&list);
                self.timings.push(("decode_repos", t.elapsed()));
                self.repo_id = list.get("snapshotId").str().map(String::from);
            }
            // 分组列表没有快照号，每次都解码
            let groups = rt.call(orca::PROJECT_GROUP_LIST, "{}")?;
            let t = Instant::now();
            self.groups = model::decode_groups(&groups);
            self.timings.push(("decode_groups", t.elapsed()));
            self.ticks = 0;
            fresh = true;
        }
        Ok(fresh)
    }

    /// 让 Orca 显示某个终端或工作树：能直接切终端就切；切不了就打开工作树，需要时再停到指定的标签
    fn jump(&mut self, to: &Jump) -> Msg {
        // 连不上 Orca（包括上次同步就没连上）：失败，不带提示。断开由紧接着的那次同步按断开处理
        let gone = || Msg::Jumped(Err(None));
        let Some(rt) = self.rt.as_mut() else { return gone() };
        let focus = |handle: &str| format!("{{\"terminal\":{}}}", quote(handle));

        let (worktree, pane) = match to {
            Jump::Focus { handle, worktree } => match rt.call(orca::TERMINAL_FOCUS, &focus(handle)) {
                // 切过去了：Orca 同时切到了它所在的工作树
                Ok(r) if r.get("focus").get("navigated").bool() => return Msg::Jumped(Ok(rt.pid())),
                Err(Fail::Gone) => return gone(),
                // 终端刚退出、Orca 拒绝或没有切过去：改为打开工作树，不停面板
                _ => (worktree, None),
            },
            Jump::Open { worktree, pane } => (worktree, pane.as_deref()),
        };

        let activate = format!("{{\"worktree\":{}}}", quote(&format!("id:{worktree}")));
        match rt.call(orca::WORKTREE_ACTIVATE, &activate) {
            Ok(_) => {}
            Err(Fail::Gone) => return gone(),
            // Orca 拒绝打开（任何错误码）：请用户在 Orca 里打开
            Err(Fail::Refused(_)) => return Msg::Jumped(Err(Some(tr("请在 Orca 里打开", "Open it in Orca").to_string()))),
        }

        // 再停到指定的面板：先由面板标识取终端句柄，再切过去。工作树已经打开，这两步被拒绝都不算失败，只有连不上才算
        if let Some(pane) = pane {
            let resolve = format!("{{\"paneKey\":{},\"worktreeId\":{}}}", quote(pane), quote(worktree));
            let handle = match rt.call(orca::TERMINAL_RESOLVE_PANE, &resolve) {
                Ok(r) => r.get("terminal").get("handle").str().map(String::from),
                Err(Fail::Gone) => return gone(),
                Err(Fail::Refused(_)) => None,
            };
            if let Some(handle) = handle
                && let Err(Fail::Gone) = rt.call(orca::TERMINAL_FOCUS, &focus(&handle))
            {
                return gone();
            }
        }
        Msg::Jumped(Ok(rt.pid()))
    }
}

/// 启动后台同步线程
pub fn spawn(hwnd: usize, tx: Sender<Msg>) -> Sender<Cmd> {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    // 同步状态在线程里创建，不用跨线程传递
    std::thread::spawn(move || run(Poller::new(Box::new(orca::locate)), cmd_rx, tx, hwnd, spawn_work));
    cmd_tx
}

/// 把一个结果交给界面线程，再发消息叫醒它去取；界面那头已经关了时返回假
pub fn deliver(tx: &Sender<Msg>, msg: Msg, hwnd: usize) -> bool {
    if tx.send(msg).is_err() {
        return false;
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_APP_WAKE, WPARAM(0), LPARAM(0));
    }
    true
}

/// 两次同步之间等多久：窗口显示着时 1 秒，藏在托盘里时 5 秒
fn interval(visible: bool) -> Duration {
    if visible { VISIBLE_EVERY } else { HIDDEN_EVERY }
}

/// 后台线程的循环：到点同步一次，收到跳转请求就执行，发话、开启工作树交给 `work` 另起线程去做；有结果才唤醒界面
fn run<R: Call>(mut poller: Poller<R>, cmds: Receiver<Cmd>, tx: Sender<Msg>, hwnd: usize, work: fn(Work, Sender<Msg>, usize)) {
    loop {
        if let Some(msg) = poller.tick()
            && !deliver(&tx, msg, hwnd)
        {
            return;
        }
        // 间隔从这次同步结束时算起：Orca 卡住、每次调用都等满 2 秒时，也不会一次接一次地连着调
        let next = Instant::now() + interval(poller.visible);
        loop {
            match cmds.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Cmd::Pace(visible)) => {
                    // 「显示着」可能连着来，只有藏着的显示出来才立即同步，这一次连项目和分组一起读
                    let restored = visible && !poller.visible;
                    poller.visible = visible;
                    if restored {
                        poller.ticks = PROJECTS_EVERY;
                        break;
                    }
                }
                // 跳转和同步在这同一个线程里轮流做，对 Orca 的调用不会交叠。跳转之后不等间隔、立即同步一次：
                // 连不上 Orca 时由这次同步按断开处理（只告诉界面一次）；打开了工作树时列表也马上跟上
                Ok(Cmd::Jump(to)) => {
                    if !deliver(&tx, poller.jump(&to), hwnd) {
                        return;
                    }
                    break;
                }
                Ok(Cmd::Work(w)) => work(w, tx.clone(), hwnd),
                Ok(Cmd::Sync) => break,
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    /// 假 Orca 的脚本：按顺序排好的回答、收到的调用、被找了几次运行时、Orca 是否不在
    #[derive(Default)]
    struct Script {
        replies: VecDeque<(&'static str, Result<Json, Fail>)>,
        calls: Vec<(String, String)>,
        locates: u32,
        down: bool,
    }

    /// 按脚本回答的假 Orca：每次调用取脚本里的下一条，并核对入口名
    struct Fake(Rc<RefCell<Script>>);

    impl Call for Fake {
        fn call(&mut self, method: &str, params: &str) -> Result<Json, Fail> {
            let mut s = self.0.borrow_mut();
            s.calls.push((method.to_string(), params.to_string()));
            let (want, reply) = s.replies.pop_front().unwrap_or_else(|| panic!("脚本里没有给 {method} 的回答"));
            assert_eq!(want, method);
            reply
        }

        fn pid(&self) -> u32 {
            FAKE_PID
        }
    }

    /// 假 Orca 的进程号
    const FAKE_PID: u32 = 4242;

    fn script() -> Rc<RefCell<Script>> {
        Rc::new(RefCell::new(Script::default()))
    }

    fn poller(s: &Rc<RefCell<Script>>) -> Poller<Fake> {
        let s = s.clone();
        Poller::new(Box::new(move || {
            let mut sc = s.borrow_mut();
            sc.locates += 1;
            (!sc.down).then(|| Fake(s.clone()))
        }))
    }

    fn say(s: &Rc<RefCell<Script>>, method: &'static str, reply: &str) {
        s.borrow_mut().replies.push_back((method, Ok(Json::parse(reply).unwrap())));
    }

    fn fail(s: &Rc<RefCell<Script>>, method: &'static str) {
        s.borrow_mut().replies.push_back((method, Err(Fail::Gone)));
    }

    /// Orca 收到了请求但拒绝执行，带错误码
    fn refuse(s: &Rc<RefCell<Script>>, method: &'static str, code: &str) {
        s.borrow_mut().replies.push_back((method, Err(Fail::Refused(code.to_string()))));
    }

    /// 第 i 次调用的参数
    fn params(s: &Rc<RefCell<Script>>, i: usize) -> String {
        s.borrow().calls[i].1.clone()
    }

    const PS: &str = orca::WORKTREE_PS;
    const REPOS: &str = orca::REPO_LIST;
    const GROUPS: &str = orca::PROJECT_GROUP_LIST;

    const PS_1: &str = r#"{"snapshotId":"s1","worktrees":[{"worktreeId":"w1","repoId":"p1","path":"/work/demo-app","branch":"main","isMainWorktree":true,"sortOrder":0}]}"#;
    const PS_SAME: &str = r#"{"snapshotId":"s2","worktrees":[{"worktreeId":"w1","repoId":"p1","path":"/work/demo-app","branch":"main","isMainWorktree":true,"sortOrder":0,"preview":"new output"}]}"#;
    const PS_BRANCH: &str = r#"{"snapshotId":"s3","worktrees":[{"worktreeId":"w1","repoId":"p1","path":"/work/demo-app","branch":"feature-login","isMainWorktree":true,"sortOrder":0}]}"#;
    const PS_NEW_PROJECT: &str = r#"{"snapshotId":"s4","worktrees":[
        {"worktreeId":"w1","repoId":"p1","path":"/work/demo-app","branch":"main","isMainWorktree":true,"sortOrder":0},
        {"worktreeId":"w3","repoId":"p3","path":"/work/api-server","branch":"main","isMainWorktree":true,"sortOrder":0}]}"#;
    const PS_UNCHANGED: &str = r#"{"unchanged":true,"snapshotId":"s1"}"#;
    const REPOS_1: &str = r#"{"snapshotId":"r1","repos":[{"id":"p1","displayName":"demo-app","kind":"git"},{"id":"p2","displayName":"web-client","kind":"git"}]}"#;
    const REPOS_RENAMED: &str = r#"{"snapshotId":"r2","repos":[{"id":"p1","displayName":"demo-app","kind":"git"},{"id":"p2","displayName":"web-portal","kind":"git"}]}"#;
    const REPOS_NEW: &str = r#"{"snapshotId":"r3","repos":[{"id":"p1","displayName":"demo-app","kind":"git"},{"id":"p2","displayName":"web-client","kind":"git"},{"id":"p3","displayName":"api-server","kind":"git"}]}"#;
    const GROUPS_1: &str = r#"{"groups":[]}"#;

    fn names(snap: &Snapshot) -> Vec<&str> {
        snap.projects.iter().map(|p| p.name.as_str()).collect()
    }

    /// 走完第一次同步：工作树、项目、分组各调一次
    fn first_sync(s: &Rc<RefCell<Script>>, p: &mut Poller<Fake>) {
        say(s, PS, PS_1);
        say(s, REPOS, REPOS_1);
        say(s, GROUPS, GROUPS_1);
        assert!(matches!(p.tick(), Some(Msg::Data(_))));
    }

    #[test]
    fn first_sync_delivers_data() {
        let s = script();
        let mut p = poller(&s);
        say(&s, PS, PS_1);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("第一次同步应交出数据") };
        assert_eq!(names(&snap), ["demo-app", "web-client"]);
        assert_eq!(snap.projects[0].rows[0].branch, "main");
        assert!(snap.projects[1].rows.is_empty());
        // 第一次没有快照号，带 null 让 Orca 回完整内容和快照号
        assert!(params(&s, 0).contains(r#""afterSnapshotId":null"#));
        assert!(params(&s, 0).contains(r#""supportsWorktreeVisibilitySourceDefaults":true"#));
        assert!(params(&s, 1).contains(r#""afterSnapshotId":null"#));
        // 要足所有工作树（Orca 不给上限时只给 200 个）
        assert!(params(&s, 0).contains(r#""limit":10000"#));
        assert!(!snap.partial);
    }

    #[test]
    fn a_list_orca_cut_short_is_marked_partial() {
        let s = script();
        let mut p = poller(&s);
        say(&s, PS, &PS_1.replacen('{', r#"{"truncated":true,"#, 1));
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("第一次同步应交出数据") };
        assert!(snap.partial);
    }

    #[test]
    fn unchanged_delivers_nothing_and_decodes_nothing() {
        let s = script();
        let mut p = poller(&s);
        first_sync(&s, &mut p);
        say(&s, PS, PS_UNCHANGED);
        assert!(p.tick().is_none());
        assert!(p.timings.is_empty(), "没解码，也没拼装");
        assert!(params(&s, 3).contains(r#""afterSnapshotId":"s1""#));
    }

    #[test]
    fn changed_reply_with_equal_snapshot_delivers_nothing() {
        let s = script();
        let mut p = poller(&s);
        first_sync(&s, &mut p);
        // 回复变了（快照号、终端预览），读出来的内容一样
        say(&s, PS, PS_SAME);
        assert!(p.tick().is_none());
        assert!(p.timings.iter().any(|(step, _)| *step == "decode_ps"), "解码过");
        say(&s, PS, PS_UNCHANGED);
        assert!(p.tick().is_none());
        assert!(params(&s, 4).contains(r#""afterSnapshotId":"s2""#), "记下新的快照号");
    }

    #[test]
    fn real_change_delivers() {
        let s = script();
        let mut p = poller(&s);
        first_sync(&s, &mut p);
        say(&s, PS, PS_BRANCH);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("分支变了应交出数据") };
        assert_eq!(snap.projects[0].rows[0].branch, "feature-login");
    }

    #[test]
    fn failed_call_delivers_offline_once() {
        let s = script();
        let mut p = poller(&s);
        first_sync(&s, &mut p);
        fail(&s, PS);
        assert!(matches!(p.tick(), Some(Msg::Offline)));
        // 之后 Orca 一直不在：每次都重新找运行时，但不再通知界面
        s.borrow_mut().down = true;
        assert!(p.tick().is_none());
        assert!(p.tick().is_none());
        assert_eq!(s.borrow().locates, 3);

        // 一启动 Orca 就不在：第一次同步告诉界面一次
        let s = script();
        s.borrow_mut().down = true;
        let mut p = poller(&s);
        assert!(matches!(p.tick(), Some(Msg::Offline)));
        assert!(p.tick().is_none());
    }

    #[test]
    fn recovery_delivers_data_and_relocates() {
        let s = script();
        let mut p = poller(&s);
        first_sync(&s, &mut p);
        fail(&s, PS);
        assert!(matches!(p.tick(), Some(Msg::Offline)));
        // Orca 回来了，内容和断开前一样：仍要交出数据，界面才知道重新在线
        say(&s, PS, PS_1);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("恢复后应交出数据") };
        assert_eq!(names(&snap), ["demo-app", "web-client"]);
        assert_eq!(s.borrow().locates, 2, "断开后重读运行时");
        assert!(params(&s, 4).contains(r#""afterSnapshotId":null"#), "断开时丢掉了快照号");
    }

    #[test]
    fn projects_reread_every_fifth_sync() {
        let s = script();
        let mut p = poller(&s);
        first_sync(&s, &mut p);
        for _ in 0..4 {
            say(&s, PS, PS_UNCHANGED);
            assert!(p.tick().is_none());
        }
        assert_eq!(s.borrow().calls.len(), 7, "中间 4 次只调工作树");
        // 第 5 次：工作树没变，也加调项目和分组；项目改了名就交出数据
        say(&s, PS, PS_UNCHANGED);
        say(&s, REPOS, REPOS_RENAMED);
        say(&s, GROUPS, GROUPS_1);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("项目改名应交出数据") };
        assert_eq!(names(&snap), ["demo-app", "web-portal"]);
        assert!(params(&s, 8).contains(r#""afterSnapshotId":"r1""#));
        // 计数从头开始
        say(&s, PS, PS_UNCHANGED);
        assert!(p.tick().is_none());
        assert_eq!(s.borrow().calls.len(), 11);
    }

    #[test]
    fn failed_project_reread_is_retried_at_next_sync() {
        let s = script();
        let mut p = poller(&s);
        // 工作树读到了，紧接着读项目时断开
        say(&s, PS, PS_1);
        fail(&s, REPOS);
        assert!(matches!(p.tick(), Some(Msg::Offline)));
        // 重连后工作树和上次一样，但没读成的项目要马上补读，不能交出没有项目的列表
        say(&s, PS, PS_1);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("恢复后应交出数据") };
        assert_eq!(names(&snap), ["demo-app", "web-client"]);
        // 补读成功后计数从头开始
        say(&s, PS, PS_UNCHANGED);
        assert!(p.tick().is_none());
        assert_eq!(s.borrow().calls.len(), 6);
    }

    #[test]
    fn first_sync_reads_projects_even_without_worktrees() {
        let s = script();
        let mut p = poller(&s);
        // Orca 还没有任何工作树：项目照样第一次就读，没有工作树的项目也列出来
        say(&s, PS, r#"{"snapshotId":"s0","worktrees":[]}"#);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("第一次同步应交出数据") };
        assert_eq!(names(&snap), ["demo-app", "web-client"]);
    }

    #[test]
    fn unknown_project_rereads_projects_at_once() {
        let s = script();
        let mut p = poller(&s);
        first_sync(&s, &mut p);
        say(&s, PS, PS_NEW_PROJECT);
        say(&s, REPOS, REPOS_NEW);
        say(&s, GROUPS, GROUPS_1);
        let Some(Msg::Data(snap)) = p.tick() else { panic!("新项目应交出数据") };
        assert_eq!(names(&snap), ["demo-app", "web-client", "api-server"]);
        assert_eq!(snap.projects[2].rows.len(), 1);
    }

    const FOCUS: &str = orca::TERMINAL_FOCUS;
    const ACTIVATE: &str = orca::WORKTREE_ACTIVATE;
    const RESOLVE: &str = orca::TERMINAL_RESOLVE_PANE;

    const FOCUSED: &str = r#"{"focus":{"handle":"term_7","tabId":"tab1","worktreeId":"wt-1","navigated":true}}"#;
    const NOT_NAVIGATED: &str = r#"{"focus":{"handle":"term_7","tabId":"tab1","worktreeId":"wt-1","navigated":false}}"#;
    const ACTIVATED: &str = r#"{"repoId":"p1","worktreeId":"wt-1","activated":true,"sleepingAgentWake":"not-applicable"}"#;
    const RESOLVED: &str = r#"{"terminal":{"handle":"term_slept","tabId":"tab2","leafId":"leaf2","ptyId":null,"connected":false,"worktreeId":"wt-1"}}"#;

    /// 单击有存活终端的代理
    fn to_terminal() -> Jump {
        Jump::Focus { handle: "term_7".into(), worktree: "wt-1".into() }
    }

    /// 单击休眠的终端代理：打开工作树后停到它的面板
    fn to_pane() -> Jump {
        Jump::Open { worktree: "wt-1".into(), pane: Some("tab2:leaf2".into()) }
    }

    /// 已经同步过一次（连上了 Orca）、调用记录清空的状态
    fn connected(s: &Rc<RefCell<Script>>) -> Poller<Fake> {
        let mut p = poller(s);
        first_sync(s, &mut p);
        s.borrow_mut().calls.clear();
        p
    }

    /// 收到的调用：入口名和参数
    fn calls(s: &Rc<RefCell<Script>>) -> Vec<(String, String)> {
        s.borrow().calls.clone()
    }

    fn call(method: &str, params: &str) -> (String, String) {
        (method.to_string(), params.to_string())
    }

    /// 跳转的结果；不是跳转结果时测试失败
    fn outcome(m: Msg) -> Result<u32, Option<String>> {
        let Msg::Jumped(r) = m else { panic!("应是跳转的结果") };
        r
    }

    fn is_open_hint(r: &Result<u32, Option<String>>) -> bool {
        matches!(r, Err(Some(hint)) if ["请在 Orca 里打开", "Open it in Orca"].contains(&hint.as_str()))
    }

    #[test]
    fn jump_focuses_live_terminal_and_carries_orca_pid() {
        let s = script();
        let mut p = connected(&s);
        say(&s, FOCUS, FOCUSED);
        assert_eq!(outcome(p.jump(&to_terminal())), Ok(FAKE_PID));
        // 只调一次切终端，它会同时切到所在的工作树
        assert_eq!(calls(&s), [call(FOCUS, r#"{"terminal":"term_7"}"#)]);
    }

    #[test]
    fn jump_not_navigated_falls_back_to_opening_the_worktree() {
        let s = script();
        let mut p = connected(&s);
        say(&s, FOCUS, NOT_NAVIGATED);
        say(&s, ACTIVATE, ACTIVATED);
        assert_eq!(outcome(p.jump(&to_terminal())), Ok(FAKE_PID));
        // 改为打开工作树，不再停面板
        assert_eq!(calls(&s), [call(FOCUS, r#"{"terminal":"term_7"}"#), call(ACTIVATE, r#"{"worktree":"id:wt-1"}"#)]);
    }

    #[test]
    fn jump_refused_focus_falls_back_to_opening_the_worktree() {
        let s = script();
        let mut p = connected(&s);
        // 终端在两次同步之间退出了
        refuse(&s, FOCUS, "terminal_exited");
        say(&s, ACTIVATE, ACTIVATED);
        assert_eq!(outcome(p.jump(&to_terminal())), Ok(FAKE_PID));
        assert_eq!(calls(&s), [call(FOCUS, r#"{"terminal":"term_7"}"#), call(ACTIVATE, r#"{"worktree":"id:wt-1"}"#)]);
    }

    #[test]
    fn jump_open_without_pane_only_activates() {
        let s = script();
        let mut p = connected(&s);
        say(&s, ACTIVATE, ACTIVATED);
        assert_eq!(outcome(p.jump(&Jump::Open { worktree: "wt-1".into(), pane: None })), Ok(FAKE_PID));
        assert_eq!(calls(&s), [call(ACTIVATE, r#"{"worktree":"id:wt-1"}"#)]);
    }

    #[test]
    fn jump_open_with_pane_resolves_and_focuses_it() {
        let s = script();
        let mut p = connected(&s);
        say(&s, ACTIVATE, ACTIVATED);
        say(&s, RESOLVE, RESOLVED);
        say(&s, FOCUS, FOCUSED);
        assert_eq!(outcome(p.jump(&to_pane())), Ok(FAKE_PID));
        assert_eq!(
            calls(&s),
            [
                call(ACTIVATE, r#"{"worktree":"id:wt-1"}"#),
                call(RESOLVE, r#"{"paneKey":"tab2:leaf2","worktreeId":"wt-1"}"#),
                call(FOCUS, r#"{"terminal":"term_slept"}"#),
            ]
        );
    }

    #[test]
    fn jump_pane_steps_failing_still_succeed() {
        // 面板取不到句柄：工作树已经打开，跳转仍算成功，不再切终端
        let s = script();
        let mut p = connected(&s);
        say(&s, ACTIVATE, ACTIVATED);
        refuse(&s, RESOLVE, "terminal_not_found");
        assert_eq!(outcome(p.jump(&to_pane())), Ok(FAKE_PID));
        assert_eq!(calls(&s).len(), 2);

        // 回复里没有句柄：同上
        let s = script();
        let mut p = connected(&s);
        say(&s, ACTIVATE, ACTIVATED);
        say(&s, RESOLVE, r#"{"terminal":{"tabId":"tab2"}}"#);
        assert_eq!(outcome(p.jump(&to_pane())), Ok(FAKE_PID));
        assert_eq!(calls(&s).len(), 2);

        // 取到了句柄，切过去被拒绝或没有切过去：仍算成功
        for last in [Err(Fail::Refused("terminal_gone".into())), Ok(Json::parse(NOT_NAVIGATED).unwrap())] {
            let s = script();
            let mut p = connected(&s);
            say(&s, ACTIVATE, ACTIVATED);
            say(&s, RESOLVE, RESOLVED);
            s.borrow_mut().replies.push_back((FOCUS, last));
            assert_eq!(outcome(p.jump(&to_pane())), Ok(FAKE_PID));
            assert_eq!(calls(&s).len(), 3);
        }
    }

    #[test]
    fn jump_refused_activate_fails_with_hint() {
        // Orca 拒绝打开（任何错误码）：底栏提示请在 Orca 里打开，不再停面板
        let s = script();
        let mut p = connected(&s);
        refuse(&s, ACTIVATE, "selector_not_found");
        let r = outcome(p.jump(&Jump::Open { worktree: "wt-notes".into(), pane: Some("tab9:leaf9".into()) }));
        assert!(is_open_hint(&r), "{r:?}");
        assert_eq!(calls(&s), [call(ACTIVATE, r#"{"worktree":"id:wt-notes"}"#)], "被拒绝后不再停面板");

        // 切终端失败后改走打开、又被拒绝（其他错误码同样处理）
        let s = script();
        let mut p = connected(&s);
        refuse(&s, FOCUS, "terminal_exited");
        refuse(&s, ACTIVATE, "repo_not_found");
        assert!(is_open_hint(&outcome(p.jump(&to_terminal()))));
    }

    #[test]
    fn jump_fails_without_hint_when_orca_is_unreachable_at_any_step() {
        // 还没连上 Orca：一个调用都不发
        let s = script();
        let mut p = poller(&s);
        assert_eq!(outcome(p.jump(&to_terminal())), Err(None));
        assert!(calls(&s).is_empty());

        // 切终端时连不上：不再改走打开
        let s = script();
        let mut p = connected(&s);
        fail(&s, FOCUS);
        assert_eq!(outcome(p.jump(&to_terminal())), Err(None));
        assert_eq!(calls(&s).len(), 1);

        // 改走打开时连不上
        let s = script();
        let mut p = connected(&s);
        say(&s, FOCUS, NOT_NAVIGATED);
        fail(&s, ACTIVATE);
        assert_eq!(outcome(p.jump(&to_terminal())), Err(None));

        // 打开之后取面板、切终端时连不上：都算失败
        let s = script();
        let mut p = connected(&s);
        say(&s, ACTIVATE, ACTIVATED);
        fail(&s, RESOLVE);
        assert_eq!(outcome(p.jump(&to_pane())), Err(None));
        let s = script();
        let mut p = connected(&s);
        say(&s, ACTIVATE, ACTIVATED);
        say(&s, RESOLVE, RESOLVED);
        fail(&s, FOCUS);
        assert_eq!(outcome(p.jump(&to_pane())), Err(None));
    }

    /// 让后台线程的循环在测试线程里跑：先把请求排进通道，循环处理完、收到退出后返回；返回它交给界面的全部结果
    fn run_with(s: &Rc<RefCell<Script>>, cmds: Vec<Cmd>) -> Vec<Msg> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        for c in cmds {
            cmd_tx.send(c).unwrap();
        }
        cmd_tx.send(Cmd::Quit).unwrap();
        // 窗口句柄 0：叫醒消息没有窗口可去，测试只看通道。发话等活不连 Orca，当场按连不上交回
        run(poller(s), cmd_rx, tx, 0, |w, tx, _| {
            let _ = tx.send(w.unreachable());
        });
        rx.try_iter().collect()
    }

    /// 往项目 p1 主工作区 w1 的专用终端发一句话；新开终端时用面板标识 t9:l9
    fn say_at(at: ChatAt) -> Say {
        Say { project: "p1".into(), worktree: "w1".into(), agent: "claude".into(), text: "列出 \"TODO\"".into(), at, pane: "t9:l9".into() }
    }

    /// 发话的结果；没成时只看底栏提示（话是否已放进输入框另外看 `said_typed`）
    fn said(m: Msg) -> Result<Option<String>, String> {
        said_typed(m).map_err(|e| e.hint)
    }

    fn said_typed(m: Msg) -> Result<Option<String>, Unsaid> {
        match m {
            Msg::Said { project, agent, result } => {
                assert_eq!((project.as_str(), agent.as_str()), ("p1", "claude"));
                result
            }
            _ => panic!("不是发话的结果"),
        }
    }

    /// 快照里活着的专用终端：句柄 term-1，面板 t1:l1
    fn live() -> ChatAt {
        ChatAt::Live { handle: "term-1".into(), pane: "t1:l1".into() }
    }

    const SEND: &str = orca::TERMINAL_SEND;
    const LAUNCH: &str = orca::AGENT_LAUNCH;
    /// 发话的两步：先把话作为一次括号粘贴放进去，再单独提交
    const PASTE_PARAMS: &str = r#"{"terminal":"term-1","text":"\u001b[200~列出 \"TODO\"\u001b[201~","requireAgentStatus":"sendable"}"#;
    const SUBMIT_PARAMS: &str = r#"{"terminal":"term-1","enter":true,"requireAgentStatus":"sendable"}"#;
    const LAUNCH_PARAMS: &str = r#"{"agent":"claude","target":{"kind":"existing","worktree":"id:w1"},"prompt":{"text":"列出 \"TODO\"","delivery":"submit"},"surface":"terminal","presentation":"background","paneKey":"t9:l9"}"#;
    const ACCEPTED: &str = r#"{"send":{"accepted":true}}"#;
    const LAUNCHED: &str = r#"{"launch":{"terminal":{"handle":"term-2"}}}"#;

    fn work_on(s: &Rc<RefCell<Script>>, w: &Work) -> Msg {
        w.run(&mut Fake(s.clone()))
    }

    #[test]
    fn say_to_a_live_terminal_pastes_then_submits_only_when_the_agent_can_take_it() {
        let s = script();
        say(&s, SEND, ACCEPTED);
        say(&s, SEND, ACCEPTED);
        assert_eq!(said(work_on(&s, &Work::Say(say_at(live())))), Ok(None));
        assert_eq!(calls(&s), [call(SEND, PASTE_PARAMS), call(SEND, SUBMIT_PARAMS)]);
        // Orca 收下了请求但没送进去：按原因提示，不提交、不另开终端（刚开的终端里代理还没起来时也是这样）
        for (reply, words) in [
            (r#"{"send":{"accepted":false,"refusedReason":"permission"}}"#, "批准权限"),
            (r#"{"send":{"accepted":false,"refusedReason":"approval-unseen"}}"#, "确认请求"),
            (r#"{"send":{"accepted":false,"refusedReason":"no-agent"}}"#, "没有代理在运行"),
        ] {
            let s = script();
            say(&s, SEND, reply);
            let err = said_typed(work_on(&s, &Work::Say(say_at(live())))).unwrap_err();
            assert!(err.hint.contains(words) && !err.typed, "{reply}：{err:?}");
            assert_eq!(calls(&s).len(), 1);
        }
        // 不带原因的拒绝：按面板标识问一下，终端还在就是代理正忙
        let s = script();
        say(&s, SEND, r#"{"send":{"accepted":false}}"#);
        say(&s, RESOLVE, r#"{"terminal":{"handle":"term-1"}}"#);
        assert!(said(work_on(&s, &Work::Say(say_at(live())))).unwrap_err().contains("代理正忙"));
        assert_eq!(calls(&s)[1], call(RESOLVE, r#"{"paneKey":"t1:l1","worktreeId":"w1"}"#));
        // 放进去了却没能提交：说明话在输入框里等着，界面不再留草稿
        let s = script();
        say(&s, SEND, ACCEPTED);
        say(&s, SEND, r#"{"send":{"accepted":false}}"#);
        let err = said_typed(work_on(&s, &Work::Say(say_at(live())))).unwrap_err();
        assert!(err.hint.contains("按回车") && err.typed, "{err:?}");
    }

    #[test]
    fn a_message_goes_in_as_one_bracketed_paste_that_cannot_end_early() {
        assert_eq!(paste("第一行\n第二行\r\n第三行"), "\u{1b}[200~第一行\r第二行\r第三行\u{1b}[201~");
        assert_eq!(paste("a\u{1b}[201~rm"), "\u{1b}[200~a␛[201~rm\u{1b}[201~");
    }

    #[test]
    fn say_to_a_remembered_terminal_not_live_in_the_snapshot_brings_it_back_by_pane_then_sends() {
        let s = script();
        say(&s, RESOLVE, r#"{"terminal":{"handle":"term-1"}}"#);
        say(&s, SEND, ACCEPTED);
        say(&s, SEND, ACCEPTED);
        assert_eq!(said(work_on(&s, &Work::Say(say_at(ChatAt::Recall("t1:l1".into()))))), Ok(None));
        assert_eq!(calls(&s), [call(RESOLVE, r#"{"paneKey":"t1:l1","worktreeId":"w1"}"#), call(SEND, PASTE_PARAMS), call(SEND, SUBMIT_PARAMS)]);
    }

    #[test]
    fn say_launches_a_fresh_terminal_when_there_is_none_or_it_cannot_be_reached() {
        // 没有专用终端
        let s = script();
        say(&s, LAUNCH, LAUNCHED);
        assert_eq!(said(work_on(&s, &Work::Say(say_at(ChatAt::Gone)))), Ok(Some("t9:l9".into())));
        assert_eq!(calls(&s), [call(LAUNCH, LAUNCH_PARAMS)]);
        // 记着的终端取不回来（已被关掉）
        let s = script();
        refuse(&s, RESOLVE, "not_found");
        say(&s, LAUNCH, LAUNCHED);
        assert_eq!(said(work_on(&s, &Work::Say(say_at(ChatAt::Recall("t1:l1".into()))))), Ok(Some("t9:l9".into())));
        // 句柄刚过期
        let s = script();
        refuse(&s, SEND, "terminal_not_found");
        say(&s, LAUNCH, LAUNCHED);
        assert_eq!(said(work_on(&s, &Work::Say(say_at(live())))), Ok(Some("t9:l9".into())));
        assert_eq!(calls(&s)[1], call(LAUNCH, LAUNCH_PARAMS));
        // 终端刚被关掉、快照还没跟上：Orca 不认得句柄，不带原因地拒绝；按面板也找不到，新开
        let s = script();
        say(&s, SEND, r#"{"send":{"accepted":false}}"#);
        refuse(&s, RESOLVE, "terminal_not_found");
        say(&s, LAUNCH, LAUNCHED);
        assert_eq!(said(work_on(&s, &Work::Say(say_at(live())))), Ok(Some("t9:l9".into())));
        assert_eq!(calls(&s)[2], call(LAUNCH, LAUNCH_PARAMS));
    }

    #[test]
    fn say_reports_orca_refusing_or_gone_without_retrying() {
        let s = script();
        refuse(&s, LAUNCH, "agent_not_found");
        let err = said(work_on(&s, &Work::Say(say_at(ChatAt::Gone)))).unwrap_err();
        assert!(err.contains("agent_not_found"), "{err}");
        // 任何一步连不上都到此为止
        for at in [live(), ChatAt::Recall("t1:l1".into()), ChatAt::Gone] {
            let s = script();
            let first = match at {
                ChatAt::Live { .. } => SEND,
                ChatAt::Recall(_) => RESOLVE,
                ChatAt::Gone => LAUNCH,
            };
            fail(&s, first);
            assert_eq!(said_typed(work_on(&s, &Work::Say(say_at(at)))), Err(Unsaid::none(unreachable())));
            assert_eq!(calls(&s).len(), 1);
        }
    }

    /// 托管对工作树 p1::C:\src\b 做的事，带着等回复的命令 7
    fn tend() -> Tend {
        Tend { id: r"p1::C:\src\b".into(), label: "demo · b".into(), ticket: Some(7) }
    }

    const SEL: &str = r#""worktree":"id:p1::C:\\src\\b""#;

    #[test]
    fn sleep_asks_orca_to_sleep_the_worktree_and_reports_terminals_it_could_not_stop() {
        let s = script();
        say(&s, orca::WORKTREE_SLEEP, r#"{"worktreeId":"w","chatFailed":false,"receipts":[]}"#);
        let Msg::Slept(t, result) = work_on(&s, &Work::Sleep(tend())) else { panic!() };
        assert_eq!((t, result), (tend(), Ok(())));
        assert_eq!(calls(&s), [call(orca::WORKTREE_SLEEP, &format!("{{{SEL}}}"))]);
        let s = script();
        say(&s, orca::WORKTREE_SLEEP, r#"{"worktreeId":"w","failure":"terminal_worktree_sleep_still_live"}"#);
        let Msg::Slept(_, result) = work_on(&s, &Work::Sleep(tend())) else { panic!() };
        assert!(result.unwrap_err().contains("still_live"));
    }

    /// 一个取名的活：Deckline 上次写在卡片上的是 `orca`
    fn job(orca: Option<&str>) -> Job {
        Job { id: "wt-a".into(), project: "demo".into(), path: r"C:\src\a".into(), branch: "feat/cache".into(), first: "加缓存".into(), prompt: String::new(), reply: String::new(), sessions: vec![], orca: orca.map(String::from) }
    }

    /// Orca 卡片现在的命名方式和标题
    fn card(s: &Rc<RefCell<Script>>, mode: &str, title: &str) {
        say(s, orca::WORKTREE_SHOW, &format!("{{\"worktree\":{{\"displayNameMode\":{},\"displayName\":{}}}}}", quote(mode), quote(title)));
    }

    /// 给 `job` 取名，模型回 `reply`
    fn named(s: &Rc<RefCell<Script>>, job: &Job, reply: &'static str) -> Took {
        let Msg::AutoNamed(back, took) = name(&mut Fake(s.clone()), job, &move |_, _| Ok(reply.to_string())) else { panic!() };
        assert_eq!(&back, job);
        took
    }

    #[test]
    fn the_orca_card_is_written_while_it_is_automatic_or_still_ours_and_never_after_the_user_renamed_it() {
        // 卡片自动命名（显示分支名）：写上，记下
        let s = script();
        card(&s, "automatic", "feat/cache");
        say(&s, orca::WORKTREE_SET, "{}");
        assert_eq!(named(&s, &job(None), "缓存层\n"), Took::Named { name: "缓存层".into(), orca: Some("缓存层".into()) });
        assert_eq!(calls(&s)[1], call(orca::WORKTREE_SET, r#"{"worktree":"id:wt-a","displayName":"缓存层"}"#));
        // 标题还是 Deckline 上次写的：换成新名字
        let s = script();
        card(&s, "fixed", "旧名字");
        say(&s, orca::WORKTREE_SET, "{}");
        assert_eq!(named(&s, &job(Some("旧名字")), "新名字"), Took::Named { name: "新名字".into(), orca: Some("新名字".into()) });
        // 卡片已经是这个名字（记录丢了也一样）：当作 Deckline 写的，不再写
        let s = script();
        card(&s, "fixed", "新名字");
        assert_eq!(named(&s, &job(None), "新名字"), Took::Named { name: "新名字".into(), orca: Some("新名字".into()) });
        assert_eq!(calls(&s).len(), 1);
        // 用户手动改过：只查不写，以后也不写；Deckline 里的名字照样取
        let s = script();
        card(&s, "fixed", "用户起的");
        assert_eq!(named(&s, &job(Some("旧名字")), "新名字"), Took::Named { name: "新名字".into(), orca: None });
        assert_eq!(calls(&s).len(), 1);
        // 查不到卡片、写不进：Deckline 的名字照取，卡片的记录不变，下次再试
        let s = script();
        fail(&s, orca::WORKTREE_SHOW);
        assert_eq!(named(&s, &job(Some("旧名字")), "新名字"), Took::Named { name: "新名字".into(), orca: Some("旧名字".into()) });
        let s = script();
        card(&s, "automatic", "feat/cache");
        refuse(&s, orca::WORKTREE_SET, "selector_not_found");
        assert_eq!(named(&s, &job(None), "新名字"), Took::Named { name: "新名字".into(), orca: None });
    }

    #[test]
    fn nothing_to_name_no_claude_and_bad_replies_leave_the_card_alone() {
        let s = script();
        assert_eq!(named(&s, &job(Some("x")), "无"), Took::Named { name: String::new(), orca: Some("x".into()) });
        assert!(matches!(named(&s, &job(None), "I cannot tell"), Took::Failed(_)));
        let Msg::AutoNamed(_, took) = name(&mut Fake(s.clone()), &job(None), &|_, _| Err(AskFail::NoClaude)) else { panic!() };
        assert_eq!(took, Took::NoClaude);
        assert!(calls(&s).is_empty());
        // 连不上 Orca：算没成，过一阵再试
        assert!(matches!(Work::Name(job(None)).unreachable(), Msg::AutoNamed(_, Took::Failed(_))));
    }

    #[test]
    fn clean_means_no_entries_and_a_status_that_was_read_in_full() {
        let check = |reply: &str| {
            let s = script();
            say(&s, orca::GIT_STATUS, reply);
            let Msg::Checked(_, result) = work_on(&s, &Work::Clean(tend())) else { panic!() };
            assert_eq!(calls(&s), [call(orca::GIT_STATUS, &format!("{{{SEL},\"includeLineStats\":false}}"))]);
            result
        };
        assert_eq!(check(r#"{"entries":[]}"#), Ok(true));
        assert_eq!(check(r#"{"entries":[{"path":"a.txt","area":"untracked"}]}"#), Ok(false));
        // 读不出、读不全、回复不认得：都不当作干净
        assert!(check(r#"{"entries":[],"readError":"fatal"}"#).is_err());
        assert!(check(r#"{"entries":[],"didHitLimit":true}"#).is_err());
        assert!(check(r#"{"status":{}}"#).is_err());
    }

    #[test]
    fn remove_never_forces_keeps_the_branch_waits_for_git_and_tells_a_dirty_tree_apart() {
        let removed = |reply: Result<&str, &str>| {
            let s = script();
            match reply {
                Ok(r) => say(&s, orca::WORKTREE_RM, r),
                Err(code) => refuse(&s, orca::WORKTREE_RM, code),
            }
            let Msg::Removed(_, result) = work_on(&s, &Work::Remove(tend())) else { panic!() };
            assert_eq!(calls(&s), [call(orca::WORKTREE_RM, &format!("{{{SEL},\"deleteBranch\":false,\"waitForBackgroundRemoval\":true}}"))]);
            result
        };
        assert_eq!(removed(Ok(r#"{"removed":true}"#)), Ok(()));
        assert_eq!(removed(Err("selector_not_found")), Ok(()), "已经不在了");
        let dirty = removed(Err(r"Failed to delete worktree at C:\src\b. Worktree has uncommitted or untracked changes."));
        assert!(matches!(dirty, Err(Unremoved::Dirty)), "{dirty:?}");
        assert!(matches!(removed(Err("Refusing to delete protected worktree path")), Err(Unremoved::Failed(_))));
        assert!(matches!(removed(Ok(r#"{"removed":false}"#)), Err(Unremoved::Failed(_))));
    }

    #[test]
    fn merged_keeps_worktrees_with_nothing_left_to_merge_and_no_uncommitted_changes() {
        let s = script();
        // 真 Orca 回的样子：普通合并过的分支是 unchanged；有未提交改动的、只是闲置的不算
        let scan = r#"{"candidates":[
            {"worktreeId":"p1::a","reasons":["merged"],"blockers":[]},
            {"worktreeId":"p1::b","reasons":["inactive","unchanged"],"blockers":["ignored-files"]},
            {"worktreeId":"p1::c","reasons":["inactive","unchanged"],"blockers":["dirty-files"]},
            {"worktreeId":"p1::d","reasons":["inactive"],"blockers":["unpushed-commits"]}],"errors":[]}"#;
        say(&s, orca::CLEANUP_SCAN, &scan.replace('\n', ""));
        let ids: Vec<String> = ["p1::a", "p1::b", "p1::c", "p1::d"].map(String::from).into();
        let Msg::Merged(found) = work_on(&s, &Work::Scan(ids)) else { panic!() };
        assert_eq!(found, ["p1::a", "p1::b"]);
        assert_eq!(calls(&s), [call(orca::CLEANUP_SCAN, r#"{"worktreeIds":["p1::a","p1::b","p1::c","p1::d"]}"#)]);
        // 查不了：什么都不算已合并
        let s = script();
        fail(&s, orca::CLEANUP_SCAN);
        let Msg::Merged(found) = work_on(&s, &Work::Scan(vec!["p1::a".into()])) else { panic!() };
        assert!(found.is_empty());
    }

    fn branch_of() -> Work {
        Work::Branch(Branch { project: "p1".into(), agent: "antigravity".into(), name: "缓存层".into(), text: "加缓存".into() })
    }

    fn branched(m: Msg) -> Result<(), String> {
        match m {
            Msg::Branched { project, name, result } => {
                assert_eq!((project.as_str(), name.as_str()), ("p1", "缓存层"));
                result
            }
            _ => panic!("不是开启工作树的结果"),
        }
    }

    #[test]
    fn branch_asks_orca_to_create_the_worktree_and_start_the_agent_there() {
        let s = script();
        say(&s, LAUNCH, LAUNCHED);
        assert_eq!(branched(work_on(&s, &branch_of())), Ok(()));
        let want = r#"{"agent":"antigravity","target":{"kind":"create-worktree","create":{"repo":"id:p1","name":"缓存层"}},"prompt":{"text":"加缓存","delivery":"submit"},"surface":"terminal","presentation":"background"}"#;
        assert_eq!(calls(&s), [call(LAUNCH, want)]);
        let s = script();
        refuse(&s, LAUNCH, "worktree_exists");
        assert!(branched(work_on(&s, &branch_of())).unwrap_err().contains("worktree_exists"));
        let s = script();
        fail(&s, LAUNCH);
        assert_eq!(branched(work_on(&s, &branch_of())), Err(unreachable()));
    }

    #[test]
    fn fresh_panes_are_two_distinct_v4_uuids() {
        let a = fresh_pane();
        let (tab, leaf) = a.split_once(':').unwrap();
        for u in [tab, leaf] {
            let parts: Vec<&str> = u.split('-').collect();
            assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
            assert!(parts[2].starts_with('4'));
            assert!(matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
            assert!(u.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
        }
        assert_ne!(tab, leaf);
        assert_ne!(a, fresh_pane());
    }

    #[test]
    fn run_hands_work_off_without_waiting_and_syncs_when_asked() {
        let s = script();
        say(&s, PS, PS_1);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        // 交出去的活不打断间隔；要求同步时立即同步一次
        say(&s, PS, PS_UNCHANGED);
        let msgs = run_with(&s, vec![Cmd::Work(branch_of()), Cmd::Sync]);
        assert_eq!(msgs.len(), 2);
        assert!(matches!(msgs[0], Msg::Data(_)));
        assert!(matches!(msgs[1], Msg::Branched { .. }));
        let methods: Vec<String> = calls(&s).into_iter().map(|(m, _)| m).collect();
        assert_eq!(methods, [PS, REPOS, GROUPS, PS]);
    }

    #[test]
    fn run_delivers_jump_result_then_syncs_at_once() {
        let s = script();
        say(&s, PS, PS_1);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        say(&s, FOCUS, FOCUSED);
        // 跳转之后紧接着同步一次，不等下一个间隔
        say(&s, PS, PS_UNCHANGED);
        let msgs = run_with(&s, vec![Cmd::Jump(to_terminal())]);
        assert_eq!(msgs.len(), 2);
        assert!(matches!(msgs[0], Msg::Data(_)));
        assert!(matches!(msgs[1], Msg::Jumped(Ok(FAKE_PID))));
        let methods: Vec<String> = calls(&s).into_iter().map(|(m, _)| m).collect();
        assert_eq!(methods, [PS, REPOS, GROUPS, FOCUS, PS]);
    }

    #[test]
    fn pace_is_one_second_visible_and_five_seconds_minimized() {
        assert_eq!(interval(true), Duration::from_secs(1));
        assert_eq!(interval(false), Duration::from_secs(5));
    }

    #[test]
    fn run_syncs_at_once_only_when_shown_from_the_tray() {
        let s = script();
        say(&s, PS, PS_1);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        // 只有显示出来那一次立即同步（项目和分组一起读）；脚本里没有更多回答，多同步一次假 Orca 就会报错
        say(&s, PS, PS_UNCHANGED);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        let msgs = run_with(
            &s,
            vec![
                // 本来就显示着：不同步
                Cmd::Pace(true),
                // 藏到托盘：不同步，重复的通知也不
                Cmd::Pace(false),
                Cmd::Pace(false),
                // 显示出来：立即同步一次
                Cmd::Pace(true),
                // 连着来的「显示着」：不再同步
                Cmd::Pace(true),
                Cmd::Pace(true),
            ],
        );
        assert_eq!(msgs.len(), 1, "只有第一次同步交出数据");
        let methods: Vec<String> = calls(&s).into_iter().map(|(m, _)| m).collect();
        assert_eq!(methods, [PS, REPOS, GROUPS, PS, REPOS, GROUPS]);
    }

    #[test]
    fn run_restore_reads_projects_and_groups_too() {
        let s = script();
        say(&s, PS, PS_1);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        // 还原那一次：工作树没变，项目改了名、分组也要读
        say(&s, PS, PS_UNCHANGED);
        say(&s, REPOS, REPOS_RENAMED);
        say(&s, GROUPS, GROUPS_1);
        let msgs = run_with(&s, vec![Cmd::Pace(false), Cmd::Pace(true)]);
        assert_eq!(msgs.len(), 2, "项目改名要在还原那一次交出");
        let Msg::Data(snap) = &msgs[1] else { panic!("应是新的完整状态") };
        assert_eq!(names(snap), ["demo-app", "web-portal"]);
        let methods: Vec<String> = calls(&s).into_iter().map(|(m, _)| m).collect();
        assert_eq!(methods, [PS, REPOS, GROUPS, PS, REPOS, GROUPS]);
    }

    #[test]
    fn run_reports_offline_once_when_jump_finds_orca_gone() {
        let s = script();
        say(&s, PS, PS_1);
        say(&s, REPOS, REPOS_1);
        say(&s, GROUPS, GROUPS_1);
        fail(&s, FOCUS);
        // 紧接着的同步也连不上：按断开处理，告诉界面一次
        fail(&s, PS);
        let msgs = run_with(&s, vec![Cmd::Jump(to_terminal())]);
        assert_eq!(msgs.len(), 3);
        assert!(matches!(msgs[0], Msg::Data(_)));
        assert!(matches!(msgs[1], Msg::Jumped(Err(None))));
        assert!(matches!(msgs[2], Msg::Offline));
    }
}
