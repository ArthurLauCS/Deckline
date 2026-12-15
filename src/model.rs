//! Orca 数据在 Deckline 里的样子：把 Orca 的回复解码成自己的结构，拼成一份排好序的完整状态，再变成界面上的卡片和行。
//! 全部判定都在这里（代理要用户做什么、一行显示哪个代理、行的状态、单击去哪、怎么排）。
//! 只做数据，不碰 Win32，不做输入输出，可以脱离窗口测试。

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use crate::config::{Chat, tr};
use crate::editors::Win;
use crate::json::Json;
use crate::theme::PROJECT_HUES;

/// Orca 的一次完整状态，项目和工作树都已排好序；另记下 Orca 里归档了的工作树（不显示，但还在 Orca 里），
/// 和 Orca 是不是只给了一部分工作树（超过它一次给的上限）：这时列表里没有的工作树不一定不在了
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub projects: Vec<Project>,
    pub archived: Vec<String>,
    pub partial: bool,
}

/// 一个项目（Orca 侧边栏里的一个仓库或文件夹）
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    /// Orca 的项目编号；Deckline 的编排按它记
    pub id: String,
    pub name: String,
    /// 文件夹项目：不是 Git 仓库，只有主工作区一行
    pub folder: bool,
    pub rows: Vec<Worktree>,
}

/// 一个工作树
#[derive(Debug, Clone, PartialEq)]
pub struct Worktree {
    pub id: String,
    /// 目录名（路径的最后一段）
    pub dir: String,
    /// 完整的目录路径（`deckline` 命令按当前目录认工作树时用）
    pub path: String,
    pub branch: String,
    /// 是不是项目的主工作区
    pub main: bool,
    /// 未激活：Orca 里没有打开它的终端
    pub inactive: bool,
    /// 最近活动时间（毫秒）
    pub last_activity: i64,
    pub agents: Vec<Agent>,
}

/// 代理的类型：Claude、AGY（Antigravity），其余归为其他
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AgentKind {
    Claude,
    Agy,
    Other,
}

/// 代理报告的状态：执行中、等用户（审批或回答）、一轮结束
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AgentState {
    Working,
    Waiting,
    Done,
}

/// 一个代理会话
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub kind: AgentKind,
    pub state: AgentState,
    /// 进程还在：有存活的终端，或聊天会话的宿主还持有它
    pub live: bool,
    /// 聊天模式的会话（不在终端里）
    pub chat: bool,
    /// 这个会话在 Orca 里未读
    pub unread: bool,
    /// 最近一次提问
    pub prompt: String,
    /// 代理最后一条回复
    pub reply: String,
    /// 当前状态的起始时间（毫秒）
    pub since: i64,
    /// 存活终端的句柄，可直接让 Orca 切过去
    pub handle: Option<String>,
    /// Orca 的面板标识
    pub pane: String,
    /// 认这个会话用的编号：Orca 每次启动代理时新发的会话编号；Orca 没报时用面板标识
    /// （面板会被后来的代理接着用，只是退而求其次）。自动取名靠它认出新开的会话
    pub session: String,
}

/// 解码中间结果：一个项目在 Orca 列表里的属性
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    pub id: String,
    pub name: String,
    pub folder: bool,
    /// 所属分组的编号；不在分组里为空
    pub group: Option<String>,
    /// 手动顺序的排名，小的在前
    pub rank: f64,
}

/// 解码中间结果：一个项目分组在列表里的位置
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// 上级分组的编号；顶层分组为空
    pub parent: Option<String>,
    /// 分组在顶层的排名，小的在前；没有时排在最前
    pub rank: f64,
    /// 排名相同时的次序
    pub tab: f64,
}

/// 字段的文字值；不是文字（含缺失、null）时为空串
fn text(j: &Json) -> String {
    j.str().unwrap_or("").to_string()
}

/// 路径的最后一段（目录名）；路径可能用 / 或 \ 分隔，末尾可能带分隔符
fn dir_name(path: &str) -> String {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_string()
}

/// 读一个代理会话，只取界面用得到的字段；缺失的字段取空值
fn agent(a: &Json) -> Agent {
    let address = a.get("address").str().unwrap_or("");
    // Orca 的空启动记录也可能是 done + unread。只排除明确没列入活动的 Claude 空壳，
    // 有提问、回复、工具或待确认的记录仍按原来的未读标记判断。
    let empty_start = a.get("agentType").str() == Some("claude") && a.get("state").str() == Some("done")
        && matches!(a.get("activity").get("listed"), Json::Bool(false))
        && ["prompt", "lastAssistantMessage", "toolName"].iter().all(|k| a.get(k).str().unwrap_or("").trim().is_empty());
    Agent {
        kind: match a.get("agentType").str() {
            Some("claude") => AgentKind::Claude,
            Some("antigravity") => AgentKind::Agy,
            _ => AgentKind::Other,
        },
        // Orca 的状态只有 working、blocked、waiting、done 四种；认不出的值按一轮结束处理，不会被当成运行中或待确认
        state: match a.get("state").str() {
            Some("working") => AgentState::Working,
            Some("waiting" | "blocked") => AgentState::Waiting,
            _ => AgentState::Done,
        },
        live: a.get("hasLivePty").bool() || a.get("structuredHostOwned").bool(),
        chat: a.get("paneKey").str().unwrap_or("").starts_with("structured-agent-session-"),
        unread: !empty_start && a.get("activity").get("unread").bool(),
        prompt: text(a.get("prompt")),
        reply: text(a.get("lastAssistantMessage")),
        since: a.get("stateStartedAt").num().unwrap_or(0.0) as i64,
        // 只有存活的终端代理带 term_ 开头的地址，它就是终端句柄；聊天会话的地址不是
        handle: address.starts_with("term_").then(|| address.to_string()),
        pane: text(a.get("paneKey")),
        session: a.get("orcaSessionId").str().filter(|s| !s.is_empty()).map_or_else(|| text(a.get("paneKey")), String::from),
    }
}

/// 把 Orca 返回的工作树和代理会话读成自己的结构，只取界面用得到的字段
pub fn decode_ps(ps: &Json) -> Vec<(String, f64, Worktree)> {
    let mut rows = Vec::new();
    for w in ps.get("worktrees").arr() {
        if w.get("isArchived").bool() {
            continue;
        }
        // Orca 侧边栏手动排序用的值：有 manualOrder 用它，否则用 sortOrder
        let order = w.get("manualOrder").num().or(w.get("sortOrder").num()).unwrap_or(0.0);
        // Orca 给的是完整引用名（refs/heads/分支名），只留分支名
        let branch = w.get("branch").str().unwrap_or("");
        let row = Worktree {
            id: text(w.get("worktreeId")),
            dir: dir_name(w.get("path").str().unwrap_or("")),
            path: w.get("path").str().unwrap_or("").to_string(),
            branch: branch.strip_prefix("refs/heads/").unwrap_or(branch).to_string(),
            main: w.get("isMainWorktree").bool(),
            inactive: w.get("status").str() == Some("inactive") && w.get("liveTerminalCount").u64() == 0,
            last_activity: w.get("lastActivityAt").num().unwrap_or(0.0) as i64,
            agents: w.get("agents").arr().iter().map(agent).collect(),
        };
        rows.push((text(w.get("repoId")), order, row));
    }
    rows
}

/// Orca 回复里归档了的工作树的编号：列表里不显示，但工作树还在 Orca 里
pub fn decode_archived(ps: &Json) -> Vec<String> {
    ps.get("worktrees").arr().iter().filter(|w| w.get("isArchived").bool()).map(|w| text(w.get("worktreeId"))).filter(|id| !id.is_empty()).collect()
}

/// 把 Orca 返回的项目读成自己的结构
pub fn decode_repos(list: &Json) -> Vec<Repo> {
    let mut repos = Vec::new();
    for (i, r) in list.get("repos").arr().iter().enumerate() {
        // 隐藏的项目不显示，但它在列表里占的位次照算，排名才和 Orca 一致
        if !matches!(r.get("hiddenAt"), Json::Null) {
            continue;
        }
        repos.push(Repo {
            id: text(r.get("id")),
            name: text(r.get("displayName")),
            folder: r.get("kind").str() == Some("folder"),
            group: r.get("projectGroupId").str().map(String::from),
            // 和 Orca 一样：有组内顺序用它，否则用在列表里的位次 × 1000
            rank: r.get("projectGroupOrder").num().filter(|n| n.is_finite()).unwrap_or(i as f64 * 1000.0),
        });
    }
    repos
}

/// 读出 Orca 各项目分组在列表里的位置和上级分组，只用来排平铺顺序
pub fn decode_groups(list: &Json) -> Vec<Group> {
    let read = |g: &Json| Group {
        id: text(g.get("id")),
        name: text(g.get("name")),
        parent: g.get("parentGroupId").str().map(String::from),
        rank: g.get("rootProjectOrder").num().filter(|n| n.is_finite()).unwrap_or(f64::NEG_INFINITY),
        tab: g.get("tabOrder").num().unwrap_or(0.0),
    };
    list.get("groups").arr().iter().map(read).collect()
}

/// 按排名排项目，小的在前；排序是稳定的，排名相同的保持原先后
fn by_rank(list: &mut [&Repo]) {
    list.sort_by(|a, b| a.rank.total_cmp(&b.rank));
}

/// 编号为 `id` 的分组在不在分组列表里
fn known(groups: &[Group], id: &str) -> bool {
    groups.iter().any(|g| g.id == id)
}

/// 分组 `g` 的上级分组编号；上级不在分组列表里时算顶层，为空
fn parent_of<'a>(g: &'a Group, groups: &[Group]) -> Option<&'a str> {
    g.parent.as_deref().filter(|p| known(groups, p))
}

/// 上级是 `parent` 的分组（`parent` 为空时是顶层分组），同一层按次序、名称、编号排，和 Orca 侧边栏一致
fn subgroups<'a>(groups: &'a [Group], parent: Option<&str>) -> Vec<&'a Group> {
    let mut list: Vec<&Group> = groups.iter().filter(|g| parent_of(g, groups) == parent).collect();
    list.sort_by(|a, b| a.tab.total_cmp(&b.tab).then_with(|| a.name.cmp(&b.name)).then_with(|| a.id.cmp(&b.id)));
    list
}

/// 把分组 `g` 平铺进 `out`：先是它自己的项目（按排名），后面接它的各个子分组，逐层如此
fn flatten<'a>(g: &Group, repos: &'a [Repo], groups: &[Group], out: &mut Vec<&'a Repo>) {
    let mut own: Vec<&Repo> = repos.iter().filter(|r| r.group.as_deref() == Some(g.id.as_str())).collect();
    by_rank(&mut own);
    out.extend(own);
    for child in subgroups(groups, Some(&g.id)) {
        flatten(child, repos, groups, out);
    }
}

/// 一个项目和它的行：主工作区在前，其余按手动顺序（数大的在前），同序按目录名、编号；文件夹项目只留主工作区
fn project(r: &Repo, worktrees: &[(String, f64, Worktree)]) -> Project {
    let mut rows: Vec<(f64, &Worktree)> = Vec::new();
    for (p, order, w) in worktrees {
        if *p == r.id && (w.main || !r.folder) {
            rows.push((*order, w));
        }
    }
    rows.sort_by(|a, b| {
        let main_first = b.1.main.cmp(&a.1.main);
        let higher_first = b.0.total_cmp(&a.0);
        main_first.then(higher_first).then_with(|| a.1.dir.cmp(&b.1.dir)).then_with(|| a.1.id.cmp(&b.1.id))
    });
    let rows = rows.into_iter().map(|(_, w)| w.clone()).collect();
    Project { id: r.id.clone(), name: r.name.clone(), folder: r.folder, rows }
}

/// 把项目和工作树拼成一份排好序的完整状态：项目按 Orca 的手动顺序平铺（分组展开成它自己的项目，后面接它的各个子分组，逐层如此），
/// 每个项目里主工作区在前、其余按 Orca 的手动顺序
pub fn assemble(repos: &[Repo], groups: &[Group], worktrees: &[(String, f64, Worktree)]) -> Snapshot {
    // 顶层条目是顶层分组和不在任何分组里的项目，各带一个排名。照 Orca 侧边栏：先放分组（按同一层的先后），
    // 再放项目（按排名），然后整体按排名稳定排序；排名相同时保持这个先后，所以分组在前
    let mut tops: Vec<(f64, Vec<&Repo>)> = Vec::new();
    for g in subgroups(groups, None) {
        let mut members = Vec::new();
        flatten(g, repos, groups, &mut members);
        tops.push((g.rank, members));
    }
    // 分组编号在分组列表里找不到的项目，也当作不在分组里
    let mut loose: Vec<&Repo> = repos.iter().filter(|r| !r.group.as_deref().is_some_and(|id| known(groups, id))).collect();
    by_rank(&mut loose);
    tops.extend(loose.into_iter().map(|r| (r.rank, vec![r])));
    tops.sort_by(|a, b| a.0.total_cmp(&b.0));

    // 平铺：分组本身不显示，只留展开后的项目
    let projects = tops.iter().flat_map(|(_, members)| members.iter().map(|r| project(r, worktrees))).collect();
    Snapshot { projects, ..Default::default() }
}

/// 一个代理现在需要用户做什么。按声明顺序从弱到强排，比较大小就是处理的先后
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Need {
    Nothing,
    Running,
    Unseen,
    Confirm,
}

/// 一行的状态
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RowState {
    /// 待确认：代理在等用户审批或回答
    Confirm,
    /// 完成未看：代理一轮结束，会话在 Orca 里未读
    Unseen,
    /// 运行中
    Running,
    /// 空闲
    Idle,
    /// 休眠：工作树未激活，只留下已经不在的代理会话
    Asleep,
}

impl RowState {
    /// 活跃的状态：待确认、完成未看、运行中。活跃的工作树行显示完整三行，通用对话栏展开成独立一行
    pub fn live(self) -> bool {
        matches!(self, RowState::Confirm | RowState::Unseen | RowState::Running)
    }

    /// 处理的先后（小的先）：待确认、完成未看、运行中，其余（空闲、休眠）最后
    pub fn rank(state: Option<RowState>) -> u8 {
        match state {
            Some(RowState::Confirm) => 0,
            Some(RowState::Unseen) => 1,
            Some(RowState::Running) => 2,
            _ => 3,
        }
    }
}

/// 单击一行去哪
#[derive(Debug, Clone, PartialEq)]
pub enum Jump {
    /// 代理有存活终端：直接切到那个终端
    Focus { handle: String, worktree: String },
    /// 打开工作树；`pane` 有值时再停到该面板
    Open { worktree: String, pane: Option<String> },
}

/// 界面上的一行：一个工作树，文字都已算好
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// 工作树编号
    pub id: String,
    pub state: RowState,
    /// 主工作区
    pub main: bool,
    pub title: String,
    /// 主标题是简短名（手动改的或自动取的，都不弱化）
    pub named: bool,
    /// 主标题是 Deckline 自动取的简短名（详情抽屉里标「自动」）
    pub auto: bool,
    /// 工作树名
    pub dir: String,
    /// 完整的目录路径（认编辑器窗口开的是哪个工作树用）
    pub path: String,
    /// 分支名；文件夹项目、游离头没有
    pub branch: Option<String>,
    pub summary: String,
    pub summary_weak: bool,
    /// 代理标：类型和是否弱化，行跟随的那个代理在最前
    pub marks: Vec<(AgentKind, bool)>,
    /// 相对时间
    pub ago: String,
    /// 用户或托管把它隐藏了（「显示隐藏」打开时才在列表里，整行变淡）
    pub hidden: bool,
    pub jump: Jump,
    /// 这个工作树里的每个代理会话（详情抽屉里逐个直达），行跟随的那个在最前
    pub terminals: Vec<Term>,
    /// 开着这个工作树的编辑器窗口，最前面（最近用过）的在最前（见 `attach_editors`）
    pub editors: Vec<Win>,
}

/// 详情抽屉里的一个代理会话
#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    pub kind: AgentKind,
    pub state: RowState,
    /// 聊天模式的会话（不在终端里）
    pub chat: bool,
    /// 最近一次提问的首句；没有提问时是最后一条回复的首行，都没有时是弱化的「暂无对话」
    pub text: String,
    pub text_weak: bool,
    pub ago: String,
    pub jump: Jump,
}

/// 项目的通用对话栏：Deckline 在主工作区里替各代理开的专用终端合起来的样子
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// 跟随的那个专用终端代理的状态；还没有专用终端时是空闲
    pub state: RowState,
    /// 跟随的那个代理（最需要处理的，同级取最近的）；还没有专用终端时为空
    pub agent: Option<AgentKind>,
    /// 它最后一条回复的首行；没有时是弱化的提示
    pub summary: String,
    pub summary_weak: bool,
    pub ago: String,
    /// 单击对话栏去哪；还没有专用终端时为空（单击就打开输入区）
    pub jump: Option<Jump>,
    /// 正在运行或待确认、这时不能发轻量聊天的代理
    pub busy: Vec<AgentKind>,
}

/// 界面上的一个项目块：一个项目、其中待确认、完成未看和运行中的个数，以及它的通用对话栏和各行
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// Orca 的项目编号
    pub id: String,
    pub name: String,
    /// 文件夹项目：通用对话栏只能轻量聊天，不能开启工作树
    pub folder: bool,
    /// 主工作区的编号（专用终端开在这里）；Orca 没报主工作区时为空
    pub main_wt: Option<String>,
    /// 项目名前的身份色标用第几种颜色（见 `hues`）
    pub hue: usize,
    /// 折叠着：只显示项目头（由 Deckline 的编排定，这里拼卡片时一律展开）
    pub folded: bool,
    /// 待确认的行数（通用对话栏待确认时也算一个）
    pub confirm: usize,
    /// 完成未看的行数（通用对话栏完成未看时也算一个）
    pub unseen: usize,
    /// 运行中的行数（通用对话栏运行中时也算一个）
    pub running: usize,
    /// 开着的编辑器窗口数（藏起来的行不算），由 `hide_rows` 数
    pub editors: usize,
    /// 通用对话栏；项目没有主工作区时、或筛选或搜索时它不匹配就为空
    pub bar: Option<Bar>,
    pub rows: Vec<Row>,
}

impl Card {
    /// 项目里最需要处理的状态：有待确认是待确认，否则有完成未看是完成未看，否则有运行中是运行中；全空闲为空。
    /// 按筛选之前的计数，筛选不改变它
    pub fn top_state(&self) -> Option<RowState> {
        [(RowState::Confirm, self.confirm), (RowState::Unseen, self.unseen), (RowState::Running, self.running)].into_iter().find(|&(_, n)| n > 0).map(|(s, _)| s)
    }

    /// 最需要处理的那种状态有几个；全空闲是 0
    pub fn top_count(&self) -> usize {
        match self.top_state() {
            Some(RowState::Confirm) => self.confirm,
            Some(RowState::Unseen) => self.unseen,
            Some(RowState::Running) => self.running,
            _ => 0,
        }
    }


    /// 在项目头下面展开成独立一行的通用对话栏：文件夹项目一直展开，Git 项目只在运行中、待确认、完成未看时展开
    /// （空闲、休眠时收进项目头的「+ 快聊」）；没有对话栏（或筛掉了）为空
    pub fn shown_bar(&self) -> Option<&Bar> {
        self.bar.as_ref().filter(|b| self.folder || b.state.live())
    }

    /// 项目头上有「+ 快聊」：有主工作区的 Git 项目，通用对话栏没有展开时
    pub fn head_chat(&self) -> bool {
        !self.folder && self.main_wt.is_some() && self.shown_bar().is_none()
    }
}

impl Row {
    /// 压成一行：空闲、休眠的工作树行
    pub fn compact(&self) -> bool {
        !self.state.live()
    }
}

#[cfg(test)]
impl Row {
    /// 测试用：工作树 `id` 的一行空闲行，没有代理，单击只打开工作树
    pub fn sample(id: &str) -> Row {
        Row {
            id: id.into(),
            state: RowState::Idle,
            main: false,
            title: String::new(),
            named: false,
            auto: false,
            dir: String::new(),
            path: String::new(),
            branch: None,
            summary: String::new(),
            summary_weak: true,
            marks: vec![],
            ago: String::new(),
            hidden: false,
            jump: Jump::Open { worktree: id.into(), pane: None },
            terminals: vec![],
            editors: vec![],
        }
    }
}

#[cfg(test)]
impl Card {
    /// 测试用：项目 `id` 的卡片，没有通用对话栏（筛掉了），各行是 `rows`
    pub fn sample(id: &str, name: &str, rows: Vec<Row>) -> Card {
        Card { id: id.into(), name: name.into(), folder: false, main_wt: None, hue: 0, folded: false, confirm: 0, unseen: 0, running: 0, editors: 0, bar: None, rows }
    }
}

/// Orca 的代理名（发给 Orca、记进设置用）
pub fn agent_id(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Agy => "antigravity",
        AgentKind::Claude | AgentKind::Other => "claude",
    }
}

/// 主标题最多取提问首句的几个字
const TITLE_MAX: usize = 18;

/// 这个代理现在需要用户做什么；进程已经不在的代理不算运行中或待确认
fn agent_need(a: &Agent) -> Need {
    match a.state {
        AgentState::Waiting if a.live => Need::Confirm,
        AgentState::Done if a.unread => Need::Unseen,
        AgentState::Working if a.live => Need::Running,
        _ => Need::Nothing,
    }
}

/// 工作树里有代理在跑、在等确认或完成了还没看：托管不休眠、不删除、不自动隐藏它
pub fn busy(w: &Worktree) -> bool {
    w.agents.iter().any(|a| agent_need(a) != Need::Nothing)
}

/// 一行显示哪个代理：最需要处理的那个，同级取最近的；没有代理时为空
fn primary(agents: &[Agent]) -> Option<&Agent> {
    agents.iter().max_by_key(|a| (agent_need(a), a.since))
}

/// 一行的状态：先看最需要处理的代理；都不需要处理时，未激活、留有会话又没有任何代理还活着的算休眠，其余算空闲
pub fn row_state(w: &Worktree) -> RowState {
    let Some(first) = primary(&w.agents) else { return RowState::Idle };
    match agent_need(first) {
        Need::Confirm => RowState::Confirm,
        Need::Unseen => RowState::Unseen,
        Need::Running => RowState::Running,
        Need::Nothing if w.inactive && !w.agents.iter().any(|a| a.live) => RowState::Asleep,
        Need::Nothing => RowState::Idle,
    }
}

/// 取一段话的第一句，超过字数就截断。句末是换行、中文的。！？，或后面跟着空白（或到结尾）的 . ! ?
fn first_sentence(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut chars = text.trim().chars().peekable();
    while let Some(c) = chars.next() {
        let ends = match c {
            '\n' | '\r' | '。' | '！' | '？' => true,
            '.' | '!' | '?' => chars.peek().is_none_or(|n| n.is_whitespace()),
            _ => false,
        };
        if ends || count == max {
            break;
        }
        out.push(c);
        count += 1;
    }
    out.trim_end().to_string()
}

/// 主标题和它是不是简短名：有简短名 `name`（名字和是不是自动取的）就用它；没有时用最近一次提问的首句，没有提问就用目录名
fn title(w: &Worktree, name: Option<(&str, bool)>) -> (String, bool) {
    if let Some((name, _)) = name {
        return (name.to_string(), true);
    }
    let prompt = primary(&w.agents).map_or("", |a| a.prompt.as_str());
    let sentence = first_sentence(prompt, TITLE_MAX);
    (if sentence.is_empty() { w.dir.clone() } else { sentence }, false)
}

/// 行首的一个标记（引用号、标题号、列表号）后面的文字；行首不是标记时为空
fn after_marker(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix('>') {
        return Some(rest);
    }
    // 标题号、列表号、编号都是行首的一个词，后面跟空格
    let (word, rest) = line.split_at(line.find(' ').unwrap_or(line.len()));
    let heading = (1..=6).contains(&word.len()) && word.chars().all(|c| c == '#');
    let numbered = word.strip_suffix(['.', ')']).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    (heading || numbered || matches!(word, "-" | "*" | "+")).then_some(rest)
}

/// 一行里的一个单位：反引号外面的一个字，或一对反引号之间的整段内容（原样显示，里面没有标记）
#[derive(Clone, Copy, PartialEq)]
enum Piece<'a> {
    Char(char),
    Code(&'a str),
}

/// 把一行切成单位：反引号从前往后两个一对，一对反引号本身不显示，它们之间的内容整段成为一个单位；
/// 落单的反引号和其余文字一样，一字一个单位
fn split_code(line: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut rest = line;
    while let Some((before, open)) = rest.split_once('`')
        && let Some((code, after)) = open.split_once('`')
    {
        pieces.extend(before.chars().map(Piece::Char));
        pieces.push(Piece::Code(code));
        rest = after;
    }
    pieces.extend(rest.chars().map(Piece::Char));
    pieces
}

/// 与 `pieces[at]` 这个开括号配对的闭括号在哪：中间同种的括号要成对；到行尾都配不上时为空
fn closing(pieces: &[Piece], at: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    for (i, &piece) in pieces.iter().enumerate().skip(at) {
        if piece == Piece::Char(open) {
            depth += 1;
        } else if piece == Piece::Char(close) {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// 链接 [文字](地址) 只留文字：闭方括号后面紧跟开圆括号才是链接，文字里的方括号、地址里的圆括号都按成对配；
/// 不是链接的方括号、配不成对的括号原样留着。代码段是一整个单位，里面的括号不算
fn drop_links(pieces: &mut Vec<Piece>) {
    let mut i = 0;
    while i < pieces.len() {
        if pieces[i] == Piece::Char('[')
            && let Some(close) = closing(pieces, i, '[', ']')
            && pieces.get(close + 1) == Some(&Piece::Char('('))
            && let Some(end) = closing(pieces, close + 1, '(', ')')
        {
            // 去掉「](地址)」和「[」，留下的文字里可能还有链接，从文字开头接着找
            pieces.drain(close..=end);
            pieces.remove(i);
        } else {
            i += 1;
        }
    }
}

/// 去掉成对的 `mark`（从前往后两个一对）；落单的那个留着，代码段里的不算
fn drop_pairs(pieces: &mut Vec<Piece>, mark: &str) {
    let len = mark.chars().count();
    let starts_at = |i: usize| mark.chars().enumerate().all(|(k, c)| pieces.get(i + k) == Some(&Piece::Char(c)));
    let mut found = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        if starts_at(i) {
            found.push(i);
            i += len;
        } else {
            i += 1;
        }
    }
    found.truncate(found.len() / 2 * 2);
    // 从后往前去，前面的位置不受影响
    for at in found.into_iter().rev() {
        pieces.drain(at..at + len);
    }
}

/// 一行回复里要显示的文字。哪些是 Markdown 标记只在这里和它的辅助函数里认：行首的引用号、标题号、列表号去掉；
/// 一对反引号不显示，之间的内容原样保留；反引号外面链接只留文字，成对的 `**`、`~~` 去掉；
/// 不是链接的方括号、配不成对的标记原样留着。分隔线（三个及以上的 `-`、`*`、`_`）和代码块围栏（行首的三个反引号或 `~~~`）
/// 只有标记、没有文字，返回空串
fn plain(line: &str) -> String {
    let mut rest = line.trim();
    // 行首的标记可以叠着出现（引用里的列表），一层层去
    while let Some(after) = after_marker(rest) {
        rest = after.trim_start();
    }
    let marks: Vec<char> = rest.chars().filter(|c| !c.is_whitespace()).collect();
    let rule = marks.len() >= 3 && marks.iter().all(|c| matches!(c, '-' | '*' | '_'));
    if rule || rest.starts_with("```") || rest.starts_with("~~~") {
        return String::new();
    }
    // 先切出代码段，其余标记都只在它外面找；链接先去，地址里的字符就不会和外面的 `**`、`~~` 配对
    let mut pieces = split_code(rest);
    drop_links(&mut pieces);
    drop_pairs(&mut pieces, "**");
    drop_pairs(&mut pieces, "~~");
    let mut text = String::new();
    for piece in pieces {
        match piece {
            Piece::Char(c) => text.push(c),
            Piece::Code(code) => text += code,
        }
    }
    text.trim().to_string()
}

/// 一段回复里第一个有文字的行（不带 Markdown 标记）；没有时为空
fn first_line(reply: &str) -> Option<String> {
    reply.lines().map(plain).find(|l| !l.is_empty())
}

/// 对话摘要：代理最后一条回复里第一个有文字的行（不带 Markdown 标记），没有可显示的内容时是弱化的「暂无对话」
fn summary(w: &Worktree) -> (String, bool) {
    match first_line(primary(&w.agents).map_or("", |a| a.reply.as_str())) {
        Some(line) => (line, false),
        None => (tr("暂无对话", "No conversation yet").to_string(), true),
    }
}

/// 多久以前，写成短的相对时间；没有时间（0）时为空串
pub fn ago(now: i64, since: i64) -> String {
    if since <= 0 {
        return String::new();
    }
    // 时间在未来时差是负数，和不满一分钟一样当作刚刚
    let minutes = (now - since).max(0) / 60_000;
    match minutes {
        0 => tr("刚刚", "now").to_string(),
        1..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

/// 去工作树 `worktree` 里的代理 `a` 那里：它有存活的终端就直接切过去；否则打开工作树，休眠的终端代理还要停到它的标签
fn jump_to(worktree: &str, a: Option<&Agent>) -> Jump {
    let worktree = worktree.to_string();
    match a {
        // 存活的终端：切过去，Orca 会同时切到它的工作树
        Some(Agent { handle: Some(handle), .. }) => Jump::Focus { handle: handle.clone(), worktree },
        // 终端代理的终端已经不在（工作树休眠了）：打开工作树后停到它留下的面板
        Some(a) if !a.chat && !a.pane.is_empty() => Jump::Open { worktree, pane: Some(a.pane.clone()) },
        // 没有代理会话、聊天会话：只打开工作树，不启动代理
        _ => Jump::Open { worktree, pane: None },
    }
}

/// 单击这一行去哪：去行跟随的那个代理那里（见 `jump_to`）
fn jump_of(w: &Worktree) -> Jump {
    jump_to(&w.id, primary(&w.agents))
}

/// 一个代理会话自己的状态：先看它要用户做什么；都不需要时，工作树未激活、它也不在了的算休眠，其余算空闲
fn term_state(a: &Agent, inactive: bool) -> RowState {
    match agent_need(a) {
        Need::Confirm => RowState::Confirm,
        Need::Unseen => RowState::Unseen,
        Need::Running => RowState::Running,
        Need::Nothing if inactive && !a.live => RowState::Asleep,
        Need::Nothing => RowState::Idle,
    }
}

/// 详情抽屉里的提问首句最多几个字（抽屉比行宽，比主标题多取一些）
const TERM_TEXT_MAX: usize = 60;

/// 工作树 `w` 里的一个代理会话变成详情抽屉里的一项
fn build_term(w: &Worktree, a: &Agent, now: i64) -> Term {
    let asked = first_sentence(&a.prompt, TERM_TEXT_MAX);
    let (text, text_weak) = if !asked.is_empty() {
        (asked, false)
    } else {
        first_line(&a.reply).map_or_else(|| (tr("暂无对话", "No conversation yet").to_string(), true), |line| (line, false))
    };
    Term { kind: a.kind, state: term_state(a, w.inactive), chat: a.chat, text, text_weak, ago: ago(now, a.since), jump: jump_to(&w.id, Some(a)) }
}

/// 一个工作树变成一行；`folder` 为真时不显示分支，`name` 是它的简短名和是不是自动取的
fn build_row(w: &Worktree, folder: bool, now: i64, name: Option<(&str, bool)>) -> Row {
    let first = primary(&w.agents);
    let (summary, summary_weak) = summary(w);
    let (title, named) = title(w, name);
    // 行跟随的代理在最前，其余的弱化；详情抽屉里其余的按最近活跃排
    let mut others: Vec<&Agent> = w.agents.iter().filter(|a| !first.is_some_and(|f| std::ptr::eq(f, *a))).collect();
    others.sort_by_key(|a| std::cmp::Reverse(a.since));
    let marks = first.iter().map(|a| (a.kind, false)).chain(others.iter().map(|a| (a.kind, true))).collect();
    let terminals = first.into_iter().chain(others).map(|a| build_term(w, a, now)).collect();
    Row {
        id: w.id.clone(),
        state: row_state(w),
        main: w.main,
        title,
        named,
        auto: name.is_some_and(|(_, auto)| auto),
        dir: w.dir.clone(),
        path: w.path.clone(),
        branch: (!folder && !w.branch.is_empty()).then(|| w.branch.clone()),
        summary,
        summary_weak,
        marks,
        ago: ago(now, first.map_or(w.last_activity, |a| a.since)),
        hidden: false,
        jump: jump_of(w),
        terminals,
        editors: Vec::new(),
    }
}

/// 通用对话栏：`agents` 是主工作区 `main_wt` 里各专用终端的代理会话，`inactive` 是主工作区未激活
fn build_bar(agents: &[Agent], main_wt: &str, inactive: bool, now: i64) -> Bar {
    let first = primary(agents);
    // 最后一条回复的首行；还没有回复时是提问的首句
    let said = first.and_then(|a| first_line(&a.reply).or_else(|| Some(first_sentence(&a.prompt, TERM_TEXT_MAX)).filter(|s| !s.is_empty())));
    let (summary, summary_weak) = said.map_or_else(|| (tr("还没有对话", "No conversation yet").to_string(), true), |s| (s, false));
    Bar {
        state: first.map_or(RowState::Idle, |a| term_state(a, inactive)),
        agent: first.map(|a| a.kind),
        summary,
        summary_weak,
        ago: first.map_or(String::new(), |a| ago(now, a.since)),
        jump: first.map(|a| jump_to(main_wt, Some(a))),
        busy: agents.iter().filter(|a| matches!(agent_need(a), Need::Running | Need::Confirm)).map(|a| a.kind).collect(),
    }
}

/// 把完整状态变成要显示的项目块和行，并数出每个项目里待确认、完成未看、运行中的个数（各行加上通用对话栏）。`names` 给出工作树（按编号）的简短名和它是不是自动取的，
/// `chats` 是通用对话栏的专用终端：主工作区里属于它们的代理会话归通用对话栏，不算在主工作区那一行里
pub fn build_cards<'n>(snap: &Snapshot, now: i64, names: &dyn Fn(&str) -> Option<(&'n str, bool)>, chats: &[Chat]) -> Vec<Card> {
    let ids: Vec<&str> = snap.projects.iter().map(|p| p.id.as_str()).collect();
    let hue_of = hues(&ids);
    let card = |(p, hue): (&Project, usize)| {
        let panes: Vec<&str> = chats.iter().filter(|c| c.project == p.id).map(|c| c.pane.as_str()).collect();
        // 主工作区里开在专用终端上的代理归通用对话栏，不算进那一行
        let is_chat = |w: &Worktree, a: &Agent| w.main && panes.contains(&a.pane.as_str());
        let main = p.rows.iter().find(|w| w.main);
        let mine: Vec<Agent> = main.map_or_else(Vec::new, |w| w.agents.iter().filter(|a| is_chat(w, a)).cloned().collect());
        let rows: Vec<Row> = p
            .rows
            .iter()
            .map(|w| {
                let name = names(&w.id);
                if w.agents.iter().any(|a| is_chat(w, a)) {
                    let rest = w.agents.iter().filter(|a| !is_chat(w, a)).cloned().collect();
                    build_row(&Worktree { agents: rest, ..w.clone() }, p.folder, now, name)
                } else {
                    build_row(w, p.folder, now, name)
                }
            })
            .collect();
        // 通用对话栏开在主工作区上：没有主工作区的项目没有它
        let bar = main.map(|w| build_bar(&mine, &w.id, w.inactive, now));
        Card {
            id: p.id.clone(),
            name: p.name.clone(),
            folder: p.folder,
            main_wt: main.map(|w| w.id.clone()),
            hue,
            folded: false,
            confirm: tally(&rows, bar.as_ref(), RowState::Confirm),
            unseen: tally(&rows, bar.as_ref(), RowState::Unseen),
            running: tally(&rows, bar.as_ref(), RowState::Running),
            editors: 0,
            bar,
            rows,
        }
    };
    snap.projects.iter().zip(hue_of).map(card).collect()
}

/// 各项目身份色标的颜色编号，和 `ids`（项目编号）一一对应：每个项目按编号的散列落到 `PROJECT_HUES` 种颜色里的一种，
/// 落到同一种的按散列的先后往后挪到还没人用的那种，同时在列表里的项目颜色就各不相同（项目比颜色多时才有重的）。
/// 只看是哪些项目、不看它们的先后：重排项目颜色不变
pub fn hues(ids: &[&str]) -> Vec<usize> {
    // FNV-1a：不随 Rust 版本变，同一个项目每次启动都是同一种颜色
    let hash = |id: &str| id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let mut order: Vec<(u64, usize)> = ids.iter().enumerate().map(|(i, id)| (hash(id), i)).collect();
    order.sort_unstable();
    let mut taken = [false; PROJECT_HUES];
    let mut out = vec![0; ids.len()];
    for (h, i) in order {
        // 颜色都用过一轮了：重新一轮
        if taken.iter().all(|t| *t) {
            taken = [false; PROJECT_HUES];
        }
        let want = (h % PROJECT_HUES as u64) as usize;
        let hue = (0..PROJECT_HUES).map(|k| (want + k) % PROJECT_HUES).find(|&k| !taken[k]).unwrap_or(want);
        taken[hue] = true;
        out[i] = hue;
    }
    out
}

/// 一个项目块里状态为 `state` 的有几个：各行，加上对话栏
fn tally(rows: &[Row], bar: Option<&Bar>, state: RowState) -> usize {
    rows.iter().filter(|r| r.state == state).count() + usize::from(bar.is_some_and(|b| b.state == state))
}

/// 按隐藏的工作树 `hidden` 标出各行；`show` 为假（底栏「显示隐藏」没开）时把它们拿掉，但待确认的照样留着（要用户处理的不藏），
/// 再重数项目头的待确认、完成未看、运行中和编辑器窗口数（窗口已由 `attach_editors` 挂好）。返回标成隐藏的有几行（`hidden` 里已经不在 Orca 里的不算）
pub fn hide_rows(cards: &mut [Card], hidden: &BTreeSet<String>, show: bool) -> usize {
    let mut n = 0;
    for c in cards {
        for r in &mut c.rows {
            r.hidden = hidden.contains(&r.id);
            n += usize::from(r.hidden);
        }
        if !show {
            c.rows.retain(|r| !r.hidden || r.state == RowState::Confirm);
        }
        (c.confirm, c.unseen, c.running) = (tally(&c.rows, c.bar.as_ref(), RowState::Confirm), tally(&c.rows, c.bar.as_ref(), RowState::Unseen), tally(&c.rows, c.bar.as_ref(), RowState::Running));
        c.editors = c.rows.iter().map(|r| r.editors.len()).sum();
    }
    n
}

/// 路径的比较用写法：斜杠统一成反斜杠、去掉末尾的、不分大小写
fn path_key(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// 把编辑器窗口 `wins`（按 z 序从前到后）挂到各卡片里它开着的工作树行上：窗口的目录就是工作树目录或在它里面，有几个都对得上时取最里层的；
/// 每行的窗口照 z 序，最前面的在最前。返回不属于任何一行的窗口（查不到目录的也算），按文件夹名排，顺序不随切换窗口变
pub fn attach_editors(cards: &mut [Card], wins: &[Win]) -> Vec<Win> {
    let mut others = Vec::new();
    for w in wins {
        let at = w.path.as_ref().map(|p| path_key(&p.to_string_lossy()));
        let inside = |r: &&mut Row| {
            let root = path_key(&r.path);
            at.as_ref().is_some_and(|at| !root.is_empty() && (*at == root || at.starts_with(&format!("{root}\\"))))
        };
        match cards.iter_mut().flat_map(|c| c.rows.iter_mut()).filter(inside).max_by_key(|r| r.path.len()) {
            Some(r) => r.editors.push(w.clone()),
            None => others.push(w.clone()),
        }
    }
    others.sort_by_cached_key(|w| (w.name.to_lowercase(), w.hwnd));
    others
}

/// 「关掉空闲窗」要关的编辑器窗口：筛出来的 `shown` 里空闲、休眠的工作树开着的；待确认、完成未看、运行中的不动。
/// 通用对话栏的专用终端开在主工作区里，对话栏不闲着时主工作区的也不动（`IDE` 页签筛掉了对话栏，按筛选之前的 `cards` 看）
pub fn idle_editors(cards: &[Card], shown: &[Card]) -> Vec<isize> {
    let mut out = Vec::new();
    for c in shown {
        let bar_live = cards.iter().find(|all| all.id == c.id).and_then(|all| all.bar.as_ref()).is_some_and(|b| b.state.live());
        let quiet = |r: &&Row| !r.state.live() && !(bar_live && c.main_wt.as_deref() == Some(r.id.as_str()));
        out.extend(c.rows.iter().filter(quiet).flat_map(|r| r.editors.iter().map(|w| w.hwnd)));
    }
    out
}

/// Orca 各工作树的目录名 → 目录，认编辑器窗口标题里的文件夹名用；两个工作树同名时这个名字不认（交给编辑器自己记的路径）
pub fn worktree_dirs(snap: &Snapshot) -> HashMap<String, PathBuf> {
    let mut out: HashMap<String, Option<PathBuf>> = HashMap::new();
    for w in snap.projects.iter().flat_map(|p| &p.rows).filter(|w| !w.dir.is_empty()) {
        out.entry(w.dir.clone()).and_modify(|p| *p = None).or_insert_with(|| Some(PathBuf::from(&w.path)));
    }
    out.into_iter().filter_map(|(dir, p)| Some((dir, p?))).collect()
}

/// 往通用对话栏的专用终端发话时，那个终端现在在哪
#[derive(Debug, Clone, PartialEq)]
pub enum ChatAt {
    /// 终端活着：直接发给它的句柄 `handle`；`pane` 是它的面板标识，Orca 不带原因地拒绝时用来查它是不是刚被关掉
    Live { handle: String, pane: String },
    /// 记着专用终端，但快照里它没有活着的终端：代理休眠了，或刚开出来、Orca 还没列出它。
    /// 先由面板标识取回终端再发（休眠的 Orca 会先唤醒）；取不回来（终端已被关掉）再新开
    Recall(String),
    /// 没有记过专用终端：新开一个
    Gone,
}

/// 项目 `project` 里面板标识为 `pane` 的专用终端现在在哪（见 `ChatAt`）；没有记过专用终端时 `pane` 为空
pub fn chat_at(snap: &Snapshot, project: &str, pane: Option<&str>) -> ChatAt {
    let Some(pane) = pane else { return ChatAt::Gone };
    let found = snap.projects.iter().filter(|p| p.id == project).flat_map(|p| &p.rows).filter(|w| w.main).flat_map(|w| &w.agents).find(|a| a.pane == pane);
    match found {
        Some(Agent { handle: Some(handle), .. }) => ChatAt::Live { handle: handle.clone(), pane: pane.to_string() },
        _ => ChatAt::Recall(pane.to_string()),
    }
}

/// 筛选栏选中的页签：全部、只看某种状态，或「IDE」（只看开着编辑器的工作树）
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Scope {
    #[default]
    All,
    State(RowState),
    Ide,
}

/// 列表的筛选：选中的页签，和搜索的关键词（为空时不搜）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    pub scope: Scope,
    pub query: String,
}

impl Filter {
    /// 在筛选或搜索
    pub fn active(&self) -> bool {
        self.scope != Scope::All || !self.query.trim().is_empty()
    }
}

/// 按筛选留下要显示的：一行要状态对得上（`IDE` 页签时要开着编辑器），并且关键词出现在项目名、工作树名、分支名、主标题或对话摘要里（不分大小写）；
/// 通用对话栏按它自己的状态和摘要（及项目名）同样判断，`IDE` 页签时不显示。一行都不剩、对话栏也不匹配的卡片不显示。没在筛选时原样借出，不复制
pub fn filter_cards<'a>(cards: &'a [Card], f: &Filter) -> Cow<'a, [Card]> {
    if !f.active() {
        return Cow::Borrowed(cards);
    }
    let q = f.query.trim().to_lowercase();
    let has = |s: &str| s.to_lowercase().contains(&q);
    let state_ok = |s: RowState| !matches!(f.scope, Scope::State(want) if want != s);
    let ide = f.scope == Scope::Ide;
    cards
        .iter()
        .filter_map(|c| {
            let in_name = has(&c.name);
            let row_ok = |r: &&Row| state_ok(r.state) && (!ide || !r.editors.is_empty()) && (in_name || has(&r.dir) || r.branch.as_deref().is_some_and(has) || has(&r.title) || has(&r.summary));
            let rows: Vec<Row> = c.rows.iter().filter(row_ok).cloned().collect();
            let bar = c.bar.clone().filter(|b| !ide && state_ok(b.state) && (in_name || has(&b.summary)));
            (!rows.is_empty() || bar.is_some()).then(|| Card { rows, bar, ..c.clone() })
        })
        .collect::<Vec<_>>()
        .into()
}

/// 按筛选留下列表底部块里的编辑器窗口：状态页签下一个不留；「全部」「IDE」页签下搜索时留文件夹名或分支名里有关键词的（不分大小写），不搜时原样借出
pub fn filter_wins<'a>(wins: &'a [Win], f: &Filter) -> Cow<'a, [Win]> {
    if matches!(f.scope, Scope::State(_)) {
        return Cow::Borrowed(&[]);
    }
    let q = f.query.trim().to_lowercase();
    if q.is_empty() {
        return Cow::Borrowed(wins);
    }
    wins.iter().filter(|w| w.name.to_lowercase().contains(&q) || w.branch.to_lowercase().contains(&q)).cloned().collect::<Vec<_>>().into()
}

/// 筛选栏上的计数：全部的工作树行数，待确认、完成未看、运行中的数目（这三个连通用对话栏一起数），以及开着编辑器的工作树行数
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counts {
    pub all: usize,
    pub confirm: usize,
    pub unseen: usize,
    pub running: usize,
    pub ide: usize,
}

/// 数出筛选栏上的计数（见 `Counts`）
pub fn counts(cards: &[Card]) -> Counts {
    let rows = || cards.iter().flat_map(|c| &c.rows);
    let states = cards.iter().flat_map(|c| c.rows.iter().map(|r| r.state).chain(c.bar.as_ref().map(|b| b.state)));
    let mut n = Counts { all: rows().count(), ide: rows().filter(|r| !r.editors.is_empty()).count(), ..Default::default() };
    for s in states {
        match s {
            RowState::Confirm => n.confirm += 1,
            RowState::Unseen => n.unseen += 1,
            RowState::Running => n.running += 1,
            RowState::Idle | RowState::Asleep => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Json {
        Json::parse(s).unwrap()
    }

    fn repo(id: &str, group: Option<&str>, rank: f64) -> Repo {
        Repo { id: id.into(), name: id.into(), folder: false, group: group.map(String::from), rank }
    }

    fn group(id: &str, rank: f64, tab: f64) -> Group {
        Group { id: id.into(), name: id.into(), parent: None, rank, tab }
    }

    /// 挂在 `parent` 下面的子分组
    fn child(id: &str, parent: &str, tab: f64) -> Group {
        Group { parent: Some(parent.into()), ..group(id, f64::NEG_INFINITY, tab) }
    }

    fn row(dir: &str, main: bool) -> Worktree {
        Worktree { id: format!("id-{dir}"), dir: dir.into(), path: format!(r"C:\src\{dir}"), branch: String::new(), main, inactive: false, last_activity: 0, agents: Vec::new() }
    }

    fn names(s: &Snapshot) -> Vec<&str> {
        s.projects.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn decode_ps_reads_fields_and_drops_archived() {
        let ps = parse(
            r#"{"snapshotId":"s1","worktrees":[
            {"worktreeId":"wt-main","repoId":"p-demo","path":"C:\\work\\demo-app","branch":"refs/heads/main","isMainWorktree":true,
             "isArchived":false,"status":"active","liveTerminalCount":1,"sortOrder":5,"lastActivityAt":1700000000000,
             "agents":[{"agentType":"claude","state":"working","hasLivePty":true,"address":"term_1","paneKey":"tab1:leaf1","orcaSessionId":"s-1",
                        "prompt":"Add login page","lastAssistantMessage":"Step one done","stateStartedAt":1700000001000,
                        "activity":{"listed":true,"unread":false}}]},
            {"worktreeId":"wt-old","repoId":"p-demo","path":"C:/work/old-spike","isArchived":true,"sortOrder":9},
            {"worktreeId":"wt-bare"}
        ]}"#,
        );
        let rows = decode_ps(&ps);
        assert_eq!(rows.len(), 2, "归档的工作树丢弃");
        let (project, order, w) = &rows[0];
        assert_eq!((project.as_str(), *order), ("p-demo", 5.0));
        // Orca 给完整引用名，只留分支名
        assert_eq!((w.id.as_str(), w.dir.as_str(), w.branch.as_str()), ("wt-main", "demo-app", "main"));
        assert!(w.main && !w.inactive);
        assert_eq!(w.last_activity, 1700000000000);
        let a = &w.agents[0];
        assert_eq!((a.kind, a.state), (AgentKind::Claude, AgentState::Working));
        assert!(a.live && !a.chat && !a.unread);
        assert_eq!((a.prompt.as_str(), a.reply.as_str(), a.since), ("Add login page", "Step one done", 1700000001000));
        assert_eq!((a.handle.as_deref(), a.pane.as_str(), a.session.as_str()), (Some("term_1"), "tab1:leaf1", "s-1"));
        // 字段全缺：取空值，不出错
        let (project, order, w) = &rows[1];
        assert_eq!((project.as_str(), *order), ("", 0.0));
        assert_eq!(w, &Worktree { id: "wt-bare".into(), dir: String::new(), path: String::new(), branch: String::new(), main: false, inactive: false, last_activity: 0, agents: Vec::new() });
    }

    #[test]
    fn decode_ps_agent_kinds_of_session() {
        let ps = parse(
            r#"{"worktrees":[
            {"worktreeId":"wt-sleep","repoId":"p-demo","path":"/work/feature-login/","status":"inactive","liveTerminalCount":0,
             "sortOrder":3,"manualOrder":7,
             "agents":[
               {"agentType":"claude","state":"waiting","paneKey":"tab2:leaf2","prompt":"Fix the form","stateStartedAt":5},
               {"agentType":"antigravity","state":"done","structuredHostOwned":true,"address":"orca_session_id:abc",
                "paneKey":"structured-agent-session-abc:leaf3","activity":{"listed":true,"unread":false}},
               {"agentType":"codex","state":"blocked","hasLivePty":true,"address":"term_9","paneKey":"tab4:leaf4",
                "lastAssistantMessage":null,"activity":{"listed":false,"unread":true}},
               {"agentType":null,"state":"done","activity":{"listed":true,"unread":true}}
             ]}
        ]}"#,
        );
        let rows = decode_ps(&ps);
        let (_, order, w) = &rows[0];
        assert_eq!(*order, 7.0, "有 manualOrder 时用它，不用 sortOrder");
        assert_eq!(w.dir, "feature-login");
        assert!(w.inactive, "status 为 inactive 且没有存活终端");
        // 未激活工作树里留下的会话：没有存活终端，也没有句柄
        let left = &w.agents[0];
        assert_eq!((left.state, left.live, left.handle.as_deref()), (AgentState::Waiting, false, None));
        // Orca 没报会话编号：用面板标识认会话
        assert_eq!(left.session, "tab2:leaf2");
        // 聊天会话：宿主持有算存活，地址不是终端句柄
        let chat = &w.agents[1];
        assert_eq!((chat.kind, chat.chat, chat.live, chat.handle.as_deref()), (AgentKind::Agy, true, true, None));
        // 未读：activity.listed 为假时也认 unread；blocked 归为等用户
        let blocked = &w.agents[2];
        assert_eq!((blocked.kind, blocked.state, blocked.unread), (AgentKind::Other, AgentState::Waiting, true));
        assert_eq!((blocked.reply.as_str(), blocked.handle.as_deref()), ("", Some("term_9")));
        let unknown = &w.agents[3];
        assert_eq!((unknown.kind, unknown.state, unknown.unread), (AgentKind::Other, AgentState::Done, true));
    }

    #[test]
    fn decode_repos_drops_hidden_and_ranks_by_full_list() {
        let list = parse(
            r#"{"snapshotId":"r1","repos":[
            {"id":"p-demo","displayName":"demo-app","kind":"git","projectGroupId":"g-work","projectGroupOrder":2500,"repoIcon":{"type":"letters"}},
            {"id":"p-hidden","displayName":"old-tool","kind":"git","hiddenAt":1700000000000},
            {"id":"p-notes","displayName":"notes","kind":"folder","projectGroupId":null},
            {"id":"p-bare"}
        ]}"#,
        );
        let repos = decode_repos(&list);
        assert_eq!(
            repos,
            vec![
                Repo { id: "p-demo".into(), name: "demo-app".into(), folder: false, group: Some("g-work".into()), rank: 2500.0 },
                // 没有组内顺序时按在完整列表里的位次 × 1000（隐藏的项目也占位次）
                Repo { id: "p-notes".into(), name: "notes".into(), folder: true, group: None, rank: 2000.0 },
                Repo { id: "p-bare".into(), name: String::new(), folder: false, group: None, rank: 3000.0 },
            ]
        );
    }

    #[test]
    fn decode_groups_reads_positions_and_parent() {
        let list = parse(
            r#"{"groups":[
            {"id":"g-work","name":"Work","parentGroupId":null,"rootProjectOrder":1500,"tabOrder":1},
            {"id":"g-misc","tabOrder":0},
            {"id":"g-tools","name":"Tools","parentGroupId":"g-work","tabOrder":2},
            {}
        ]}"#,
        );
        let groups = decode_groups(&list);
        assert_eq!(groups[0], Group { id: "g-work".into(), name: "Work".into(), parent: None, rank: 1500.0, tab: 1.0 });
        assert_eq!(groups[1], Group { id: "g-misc".into(), name: String::new(), parent: None, rank: f64::NEG_INFINITY, tab: 0.0 });
        assert_eq!(groups[2], Group { id: "g-tools".into(), name: "Tools".into(), parent: Some("g-work".into()), rank: f64::NEG_INFINITY, tab: 2.0 });
        assert_eq!(groups[3], Group { id: String::new(), name: String::new(), parent: None, rank: f64::NEG_INFINITY, tab: 0.0 });
    }

    #[test]
    fn assemble_flattens_groups_in_manual_order() {
        let groups = [group("g-a", 1500.0, 0.0), group("g-b", f64::NEG_INFINITY, 1.0)];
        let repos = [
            repo("api-server", Some("g-a"), 2.0),
            repo("web-client", Some("g-a"), 1.0),
            repo("demo-app", None, 1000.0),
            repo("notes", None, 3000.0),
            // 分组不存在时当作不在分组里
            repo("orphan", Some("g-gone"), 0.0),
            repo("tools", Some("g-b"), 0.0),
            // 和分组排名相同：分组在前
            repo("sandbox", None, 1500.0),
        ];
        let snap = assemble(&repos, &groups, &[]);
        assert_eq!(names(&snap), ["tools", "orphan", "demo-app", "web-client", "api-server", "sandbox", "notes"]);
    }

    #[test]
    fn assemble_groups_with_equal_rank_follow_tab_order() {
        let groups = [group("g-late", 100.0, 2.0), group("g-early", 100.0, 1.0)];
        let repos = [repo("late-app", Some("g-late"), 0.0), repo("early-app", Some("g-early"), 0.0)];
        assert_eq!(names(&assemble(&repos, &groups, &[])), ["early-app", "late-app"]);
    }

    #[test]
    fn assemble_expands_child_groups_after_own_projects_level_by_level() {
        let groups = [
            group("g-work", 1000.0, 0.0),
            // 子分组之间按次序排，和顶层分组一样；它们自己的排名不参与顶层排序
            child("g-late", "g-work", 2.0),
            Group { rank: -5.0, ..child("g-early", "g-work", 1.0) },
            child("g-deep", "g-early", 0.0),
            // 上级分组不在列表里：算顶层分组
            Group { parent: Some("g-gone".into()), ..group("g-lost", 2500.0, 0.0) },
        ];
        let repos = [
            repo("demo-app", None, 0.0),
            repo("web-client", Some("g-work"), 2.0),
            repo("api-server", Some("g-work"), 1.0),
            repo("mobile-app", Some("g-late"), 0.0),
            repo("docs-site", Some("g-early"), 0.0),
            repo("cli-tool", Some("g-deep"), 0.0),
            repo("sandbox", Some("g-lost"), 0.0),
            repo("notes", None, 3000.0),
        ];
        let snap = assemble(&repos, &groups, &[]);
        // 分组先是它自己的项目，后面接各个子分组，逐层如此
        assert_eq!(names(&snap), ["demo-app", "api-server", "web-client", "docs-site", "cli-tool", "mobile-app", "sandbox", "notes"]);
    }

    #[test]
    fn assemble_child_groups_with_equal_tab_order_follow_name() {
        let groups = [group("g-work", 0.0, 0.0), Group { name: "Beta".into(), ..child("g-1", "g-work", 0.0) }, Group { name: "Alpha".into(), ..child("g-2", "g-work", 0.0) }];
        let repos = [repo("beta-app", Some("g-1"), 0.0), repo("alpha-app", Some("g-2"), 0.0)];
        assert_eq!(names(&assemble(&repos, &groups, &[])), ["alpha-app", "beta-app"]);
    }

    #[test]
    fn assemble_puts_main_first_then_manual_order() {
        let repos = [repo("demo-app", None, 0.0)];
        let p = |order: f64, w: Worktree| ("demo-app".to_string(), order, w);
        let rows = [
            p(10.0, row("feature-a", false)),
            p(30.0, row("feature-b", false)),
            p(0.0, row("demo-app", true)),
            p(20.0, row("feature-c", false)),
            p(5.0, row("fix-z", false)),
            p(5.0, row("fix-y", false)),
        ];
        let snap = assemble(&repos, &[], &rows);
        let dirs: Vec<&str> = snap.projects[0].rows.iter().map(|w| w.dir.as_str()).collect();
        // 手动顺序数大的在前，同序按目录名
        assert_eq!(dirs, ["demo-app", "feature-b", "feature-c", "feature-a", "fix-y", "fix-z"]);
    }

    #[test]
    fn assemble_folder_project_has_single_main_row() {
        let mut notes = repo("notes", None, 0.0);
        notes.folder = true;
        let rows = [("notes".to_string(), 0.0, row("notes", true)), ("notes".to_string(), 9.0, row("scratch", false))];
        let snap = assemble(&[notes], &[], &rows);
        assert!(snap.projects[0].folder);
        assert_eq!(snap.projects[0].rows, vec![row("notes", true)]);
    }

    #[test]
    fn assemble_lists_project_without_worktrees_and_drops_unknown_rows() {
        let repos = [repo("demo-app", None, 0.0), repo("empty-app", None, 1000.0)];
        // 属于隐藏项目或不存在项目的行不显示
        let rows = [("demo-app".to_string(), 0.0, row("demo-app", true)), ("p-hidden".to_string(), 0.0, row("old-tool", true))];
        let snap = assemble(&repos, &[], &rows);
        assert_eq!(names(&snap), ["demo-app", "empty-app"]);
        assert_eq!(snap.projects[0].rows.len(), 1);
        assert!(snap.projects[1].rows.is_empty());
    }

    /// 测试用代理：类型 Claude，状态、存活、未读、起始时间可调，提问和回复为空
    fn ag(state: AgentState, live: bool, unread: bool, since: i64) -> Agent {
        Agent { kind: AgentKind::Claude, state, live, chat: false, unread, prompt: String::new(), reply: String::new(), since, handle: None, pane: String::new(), session: String::new() }
    }

    fn wt(agents: Vec<Agent>) -> Worktree {
        Worktree { agents, ..row("feature-login", false) }
    }

    #[test]
    fn claude_start_and_wake_are_not_finished_replies() {
        for field in ["prompt","lastAssistantMessage","toolName"] {
            let j=parse(&format!(r#"{{"agentType":"claude","state":"done","{field}":"真实活动","activity":{{"listed":false,"unread":true}}}}"#));
            assert_eq!(agent_need(&agent(&j)),Need::Unseen);
        }
        for live in [false,true] {
            let snapshot=parse(&format!(r#"{{"worktrees":[{{"status":"inactive","agents":[{{
                "agentType":"claude","state":"done","hasLivePty":{live},"prompt":null,"lastAssistantMessage":null,
                "activity":{{"listed":false,"unread":true}} }}]}}]}}"#));
            let work=&decode_ps(&snapshot)[0].2;
            assert_eq!(row_state(work),if live { RowState::Idle } else { RowState::Asleep });
        }
    }

    #[test]
    fn agent_need_follows_state_live_and_unread() {
        use AgentState::*;
        // 待确认：等用户且进程在；进程不在是旧状态，不算
        assert_eq!(agent_need(&ag(Waiting, true, false, 0)), Need::Confirm);
        assert_eq!(agent_need(&ag(Waiting, true, true, 0)), Need::Confirm);
        assert_eq!(agent_need(&ag(Waiting, false, false, 0)), Need::Nothing);
        assert_eq!(agent_need(&ag(Waiting, false, true, 0)), Need::Nothing);
        // 完成未看：一轮结束且未读，进程在不在都算
        assert_eq!(agent_need(&ag(Done, true, true, 0)), Need::Unseen);
        assert_eq!(agent_need(&ag(Done, false, true, 0)), Need::Unseen);
        assert_eq!(agent_need(&ag(Done, true, false, 0)), Need::Nothing);
        assert_eq!(agent_need(&ag(Done, false, false, 0)), Need::Nothing);
        // 运行中：执行中且进程在；未读不影响
        assert_eq!(agent_need(&ag(Working, true, false, 0)), Need::Running);
        assert_eq!(agent_need(&ag(Working, true, true, 0)), Need::Running);
        assert_eq!(agent_need(&ag(Working, false, false, 0)), Need::Nothing);
        assert_eq!(agent_need(&ag(Working, false, true, 0)), Need::Nothing);
    }

    #[test]
    fn primary_picks_most_urgent_then_most_recent() {
        use AgentState::*;
        let confirm = ag(Waiting, true, false, 10);
        let unseen = ag(Done, false, true, 20);
        let running = ag(Working, true, false, 30);
        let rest = ag(Done, false, false, 40);
        // 优先级：待确认 > 完成未看 > 运行中 > 其余，与先后顺序、时间无关
        let all = [rest.clone(), running.clone(), unseen.clone(), confirm.clone()];
        assert_eq!(primary(&all), Some(&confirm));
        assert_eq!(primary(&all[..3]), Some(&unseen));
        assert_eq!(primary(&all[..2]), Some(&running));
        assert_eq!(primary(&all[..1]), Some(&rest));
        // 同级取起始时间最近的，与排列顺序无关
        let (old, new) = (ag(Waiting, true, false, 5), ag(Waiting, true, false, 9));
        assert_eq!(primary(&[old.clone(), new.clone()]), Some(&new));
        assert_eq!(primary(&[new.clone(), old.clone()]), Some(&new));
        // 没有代理
        assert_eq!(primary(&[]), None);
    }

    #[test]
    fn row_state_rules() {
        use AgentState::*;
        let mut w = wt(vec![ag(Waiting, true, false, 1)]);
        assert_eq!(row_state(&w), RowState::Confirm);
        w.agents = vec![ag(Working, true, false, 1)];
        assert_eq!(row_state(&w), RowState::Running);
        // 没有会话：空闲，未激活也一样
        w.agents.clear();
        assert_eq!(row_state(&w), RowState::Idle);
        w.inactive = true;
        assert_eq!(row_state(&w), RowState::Idle);
        // 休眠：未激活、留有会话、代理都已不在、没有要处理的
        w.agents = vec![ag(Waiting, false, false, 1)];
        assert_eq!(row_state(&w), RowState::Asleep);
        w.agents = vec![ag(Done, false, false, 1)];
        assert_eq!(row_state(&w), RowState::Asleep);
        // 已激活又没有要处理的：空闲
        w.inactive = false;
        assert_eq!(row_state(&w), RowState::Idle);
        // 完成未看在休眠时仍亮着
        w.inactive = true;
        w.agents = vec![ag(Done, false, true, 1)];
        assert_eq!(row_state(&w), RowState::Unseen);
        // 两个代理：跟最需要处理的那个
        w.agents = vec![ag(Done, false, false, 9), ag(Done, false, true, 1)];
        assert_eq!(row_state(&w), RowState::Unseen);
    }

    #[test]
    fn row_state_is_asleep_only_when_no_agent_is_alive() {
        use AgentState::*;
        // 工作树没有打开终端，里面的聊天会话还活着
        let mut w = Worktree { inactive: true, ..wt(vec![]) };
        w.agents = vec![ag(Working, true, false, 1)];
        assert_eq!(row_state(&w), RowState::Running);
        w.agents = vec![ag(Done, true, false, 1)];
        assert_eq!(row_state(&w), RowState::Idle);
        // 一个还活着、一个已经不在：只要有代理活着就不算休眠
        w.agents = vec![ag(Done, false, false, 9), ag(Done, true, false, 1)];
        assert_eq!(row_state(&w), RowState::Idle);
        // 待确认、完成未看仍优先
        w.agents = vec![ag(Waiting, true, false, 1)];
        assert_eq!(row_state(&w), RowState::Confirm);
        w.agents = vec![ag(Done, true, true, 1)];
        assert_eq!(row_state(&w), RowState::Unseen);
        // 没有任何代理还活着才是休眠
        w.agents = vec![ag(Done, false, false, 1), ag(Waiting, false, false, 2)];
        assert_eq!(row_state(&w), RowState::Asleep);
    }

    #[test]
    fn first_sentence_ends_at_punctuation_and_line_break() {
        assert_eq!(first_sentence("修复登录页的样式。再检查一下接口", 18), "修复登录页的样式");
        assert_eq!(first_sentence("这个按钮为什么点不动？看看日志", 18), "这个按钮为什么点不动");
        assert_eq!(first_sentence("太好了！继续", 18), "太好了");
        assert_eq!(first_sentence("Fix the login form. Then add tests", 40), "Fix the login form");
        assert_eq!(first_sentence("Why does it fail? Check logs", 40), "Why does it fail");
        assert_eq!(first_sentence("Stop now! Please", 40), "Stop now");
        assert_eq!(first_sentence("第一行\n第二行", 18), "第一行");
        assert_eq!(first_sentence("line one\r\nline two", 40), "line one");
        // 句号在末尾、或后面是空白才算句末；文件名、版本号里的点不算
        assert_eq!(first_sentence("Open main.rs and v1.7 notes", 40), "Open main.rs and v1.7 notes");
        assert_eq!(first_sentence("Done.", 40), "Done");
        // 开头的空白和空行不算
        assert_eq!(first_sentence("\n  \n  先看这个。后面的", 18), "先看这个");
        // 没有提问
        assert_eq!(first_sentence("", 18), "");
        assert_eq!(first_sentence("  \n ", 18), "");
        assert_eq!(first_sentence("。只有标点", 18), "");
    }

    #[test]
    fn first_sentence_cuts_by_characters_not_bytes() {
        // 20 个汉字（60 字节）取前 18 个
        let long = "一二三四五六七八九十一二三四五六七八九十";
        assert_eq!(first_sentence(long, 18), "一二三四五六七八九十一二三四五六七八");
        assert_eq!(first_sentence(long, 18).chars().count(), 18);
        // 刚好 18 个：不截断
        assert_eq!(first_sentence("一二三四五六七八九十一二三四五六七八", 18), "一二三四五六七八九十一二三四五六七八");
        // 带表情符号等多字节字符也按字符数
        assert_eq!(first_sentence("😀😀😀😀😀", 3), "😀😀😀");
        // 截断后尾部的空格不留
        assert_eq!(first_sentence("abc def ghi", 4), "abc");
    }

    #[test]
    fn title_uses_primary_prompt_or_dir_name() {
        use AgentState::*;
        let mut older = ag(Done, false, false, 1);
        older.prompt = "旧的提问。".into();
        let mut newer = ag(Waiting, true, false, 2);
        newer.prompt = "新的提问内容。第二句".into();
        // 跟 primary 的提问
        assert_eq!(title(&wt(vec![older.clone(), newer]), None).0, "新的提问内容");
        assert_eq!(title(&wt(vec![older]), None).0, "旧的提问");
        // 没有会话或提问为空：用目录名
        assert_eq!(title(&wt(vec![]), None).0, "feature-login");
        assert_eq!(title(&wt(vec![ag(Done, false, false, 1)]), None).0, "feature-login");
        // 提问太长：截到 18 个字
        let mut long = ag(Working, true, false, 1);
        long.prompt = "请把设置页面里所有的下拉框都换成新的样式并且保持一致".into();
        assert_eq!(title(&wt(vec![long]), None).0.chars().count(), 18);
    }

    #[test]
    fn summary_is_first_line_of_primary_reply() {
        use AgentState::*;
        let mut a = ag(Working, true, false, 1);
        a.reply = "已改好两处\n还剩一处没处理".into();
        assert_eq!(summary(&wt(vec![a.clone()])), ("已改好两处".to_string(), false));
        // 开头的空行跳过，行首尾的空白去掉
        a.reply = "\n\n   Step one done  \nstep two".into();
        assert_eq!(summary(&wt(vec![a.clone()])), ("Step one done".to_string(), false));
        // 跟 primary，不跟别的代理
        let mut other = ag(Done, false, false, 9);
        other.reply = "别的代理的回复".into();
        assert_eq!(summary(&wt(vec![other, a])).0, "Step one done");
        // 没有回复、回复全空白、没有会话：弱化的「暂无对话」（语言是全局状态，别的用例可能正在切换，所以不比具体语言）
        for agents in [vec![ag(Done, false, false, 1)], vec![], vec![Agent { reply: " \n ".into(), ..ag(Done, false, false, 1) }]] {
            let (text, weak) = summary(&wt(agents));
            assert!(weak);
            assert!(["暂无对话", "No conversation yet"].contains(&text.as_str()), "{text}");
        }
    }

    /// 行跟随的代理最后一条回复是 `reply` 时，摘要显示的文字
    fn shown(reply: &str) -> String {
        summary(&wt(vec![Agent { reply: reply.into(), ..ag(AgentState::Done, false, false, 1) }])).0
    }

    #[test]
    fn summary_hides_markdown_marks() {
        use AgentState::Done;
        // 行首的标题号、引用号、列表号不显示
        assert_eq!(shown("## 改动说明"), "改动说明");
        assert_eq!(shown("> 引用的一句"), "引用的一句");
        assert_eq!(shown("- 第一项"), "第一项");
        assert_eq!(shown("* 第一项"), "第一项");
        assert_eq!(shown("1. 第一步"), "第一步");
        assert_eq!(shown("> - 引用里的列表"), "引用里的列表");
        // 成对的 ** ~~ 反引号不显示；不成对的原样留着
        assert_eq!(shown("**已完成** 两处改动"), "已完成 两处改动");
        assert_eq!(shown("~~旧方案~~ 改用新的"), "旧方案 改用新的");
        assert_eq!(shown("改了 `main.rs` 和 `view.rs`"), "改了 main.rs 和 view.rs");
        assert_eq!(shown("只有一个 ` 反引号"), "只有一个 ` 反引号");
        // 链接只留文字
        assert_eq!(shown("见 [说明文档](https://example.com/doc) 了解"), "见 说明文档 了解");
        // 不是标记的符号不动
        assert_eq!(shown("#tag 和 2.5 版本"), "#tag 和 2.5 版本");
        // 只有标记的行跳过，取后面第一个有内容的行
        assert_eq!(shown("---\n已改好"), "已改好");
        assert_eq!(shown("***\n\n已改好"), "已改好");
        assert_eq!(shown("```rust\nlet x = 1;\n```"), "let x = 1;");
        assert_eq!(shown("```\n```\n- \n正文"), "正文");
        // 没有可显示的内容：和没有回复一样
        for reply in ["---", "```\n```", "- \n> \n##"] {
            let (text, weak) = summary(&wt(vec![Agent { reply: reply.into(), ..ag(Done, false, false, 1) }]));
            assert!(weak, "{reply:?}");
            assert!(["暂无对话", "No conversation yet"].contains(&text.as_str()), "{text}");
        }
    }

    #[test]
    fn summary_links_keep_only_their_text_and_other_brackets_stay() {
        // 方括号后面不紧跟地址就不是链接，原样留着；后面的链接照样只留文字
        assert_eq!(shown("[注意] 见 [文档](https://example.com) 了解"), "[注意] 见 文档 了解");
        // 任务框不处理，原样留着
        assert_eq!(shown("- [x] 完成 [链接](u)"), "[x] 完成 链接");
        // 地址里成对的圆括号属于地址
        assert_eq!(shown("见 [Rust](https://example.com/wiki/Rust_(language)) 了解"), "见 Rust 了解");
        // 链接文字里成对的方括号属于文字
        assert_eq!(shown("见 [数组 [i] 的说明](https://example.com) 了解"), "见 数组 [i] 的说明 了解");
        // 配不成对的方括号、圆括号原样留着
        assert_eq!(shown("[注意 见 [文档](https://example.com)"), "[注意 见 文档");
        assert_eq!(shown("见 [文档](https://example.com 没有收尾"), "见 [文档](https://example.com 没有收尾");
        // 地址里的 ** 随地址一起去掉，不和外面的配对
        assert_eq!(shown("见 [文档](https://example.com/a**b) 和 **粗体**"), "见 文档 和 粗体");
    }

    #[test]
    fn summary_keeps_what_is_inside_backticks_as_is() {
        // 反引号里的 ** ~~ 不是标记
        assert_eq!(shown("已把 `src/**/*.rs` 和 `tests/**/*.rs` 加入检查"), "已把 src/**/*.rs 和 tests/**/*.rs 加入检查");
        assert_eq!(shown("写成 `~~x~~` 就行"), "写成 ~~x~~ 就行");
        // 反引号里的 ** 不和外面的配对，外面成对的照样去掉
        assert_eq!(shown("`a**b` 和 **粗体**"), "a**b 和 粗体");
        // 反引号里像链接的文字不是链接
        assert_eq!(shown("调用 `arr[i](x)` 即可"), "调用 arr[i](x) 即可");
        // 反引号外面的粗体、链接可以把反引号包在里面
        assert_eq!(shown("**改了 `main.rs`** 和 [`view.rs`](https://example.com/view.rs)"), "改了 main.rs 和 view.rs");
    }

    #[test]
    fn ago_formats_short_relative_time() {
        let now = 10_000_000_000;
        let min = 60_000;
        let zh_or_en = |s: String| ["刚刚", "now"].contains(&s.as_str());
        assert!(zh_or_en(ago(now, now)));
        assert!(zh_or_en(ago(now, now - 59_999)));
        assert_eq!(ago(now, now - min), "1m");
        assert_eq!(ago(now, now - 59 * min - 59_999), "59m");
        assert_eq!(ago(now, now - 60 * min), "1h");
        assert_eq!(ago(now, now - 23 * 60 * min - 59 * min), "23h");
        assert_eq!(ago(now, now - 24 * 60 * min), "1d");
        assert_eq!(ago(now, now - 40 * 24 * 60 * min), "40d");
        // 时间在未来（两台时钟有差）：当作刚刚
        assert!(zh_or_en(ago(now, now + 5 * min)));
        // 没有时间
        assert_eq!(ago(now, 0), "");
    }

    /// 一个有两个代理的工作树，用来测卡片
    fn busy() -> Worktree {
        let mut claude = ag(AgentState::Working, true, false, 1_000);
        claude.prompt = "整理一下日志模块。顺便补测试".into();
        claude.reply = "正在读代码\n第二行".into();
        let agy = Agent { kind: AgentKind::Agy, since: 5_000, ..ag(AgentState::Waiting, true, false, 5_000) };
        Worktree { id: "wt-busy".into(), dir: "demo-app_log".into(), branch: "feat/log".into(), last_activity: 99_000, agents: vec![claude, agy], ..row("x", false) }
    }

    fn proj(name: &str, folder: bool, rows: Vec<Worktree>) -> Project {
        Project { id: format!("p-{name}"), name: name.into(), folder, rows }
    }

    /// 没有简短名、没有专用终端时拼出的卡片
    fn plain_cards(snap: &Snapshot, now: i64) -> Vec<Card> {
        build_cards(snap, now, &|_| None, &[])
    }

    #[test]
    fn a_short_name_manual_or_automatic_replaces_the_title_and_is_not_weakened() {
        let names = |id: &str| match id {
            "wt-busy" => Some(("日志重构", false)),
            "id-auto" => Some(("自动的名字", true)),
            _ => None,
        };
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![busy(), row("other", false), row("auto", false)])], ..Default::default() };
        let cards = build_cards(&snap, 0, &names, &[]);
        let r = &cards[0].rows;
        assert_eq!((r[0].title.as_str(), r[0].named, r[0].auto), ("日志重构", true, false));
        // 没取名的照旧用提问首句或目录名，弱化
        assert_eq!((r[1].title.as_str(), r[1].named, r[1].auto), ("other", false, false));
        // 自动取的和手动的一样不弱化，只多一个「自动」的记号
        assert_eq!((r[2].title.as_str(), r[2].named, r[2].auto), ("自动的名字", true, true));
    }

    #[test]
    fn every_agent_of_a_worktree_is_listed_for_the_detail_drawer_primary_first_then_most_recent() {
        let mut idle = term(AgentState::Done, Some("term_old"), "t1:l1", 100);
        idle.prompt = "第一个任务。别的".into();
        let mut quiet = term(AgentState::Done, None, "t3:l3", 300);
        quiet.reply = "## 做完了\n细节".into();
        let waiting = Agent { kind: AgentKind::Agy, ..term(AgentState::Waiting, Some("term_w"), "t2:l2", 200) };
        let w = Worktree { inactive: true, agents: vec![idle, waiting, quiet], ..row("feat", false) };
        let r = &plain_cards(&Snapshot { projects: vec![proj("demo-app", false, vec![w])], ..Default::default() }, 0)[0].rows[0];
        // 等确认的 AGY 在最前；其余按最近；工作树未激活、终端也不在的算休眠
        let states: Vec<(AgentKind, RowState)> = r.terminals.iter().map(|t| (t.kind, t.state)).collect();
        assert_eq!(states, [(AgentKind::Agy, RowState::Confirm), (AgentKind::Claude, RowState::Asleep), (AgentKind::Claude, RowState::Idle)]);
        // 文字：提问首句；没有提问时用回复首行；都没有时弱化
        assert!(r.terminals[0].text_weak);
        assert_eq!((r.terminals[1].text.as_str(), r.terminals[1].text_weak), ("做完了", false));
        assert_eq!(r.terminals[2].text, "第一个任务");
        assert_eq!(r.terminals[0].jump, Jump::Focus { handle: "term_w".into(), worktree: r.id.clone() });
        assert_eq!(r.terminals[1].jump, Jump::Open { worktree: r.id.clone(), pane: Some("t3:l3".into()) });
    }

    /// 一个主工作区：一个正在干活的 Claude（用户自己开的），和 Deckline 开的两个专用终端（Claude 待确认、AGY 一轮结束）
    fn main_with_chats() -> (Snapshot, Vec<Chat>) {
        let mut own = term(AgentState::Working, Some("term_own"), "own:l0", 50);
        own.reply = "自己的会话".into();
        let mut asked = term(AgentState::Waiting, Some("term_c"), "chat-c:l1", 300);
        asked.reply = "要我继续吗？\n细节".into();
        let mut agy = Agent { kind: AgentKind::Agy, ..term(AgentState::Done, None, "chat-a:l2", 200) };
        agy.prompt = "看看构建为什么慢。".into();
        let main = Worktree { id: "wt-main".into(), agents: vec![own, asked, agy], ..row("demo-app", true) };
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![main, row("feat", false)])], ..Default::default() };
        let chat = |agent: &str, pane: &str| Chat { project: "p-demo-app".into(), agent: agent.into(), pane: pane.into() };
        (snap, vec![chat("claude", "chat-c:l1"), chat("antigravity", "chat-a:l2"), Chat { project: "p-other".into(), ..chat("claude", "own:l0") }])
    }

    #[test]
    fn the_chat_terminals_belong_to_the_general_bar_and_not_to_the_main_row() {
        let (snap, chats) = main_with_chats();
        let c = &build_cards(&snap, 300 + 60_000, &|_| None, &chats)[0];
        // 主工作区那一行只剩用户自己开的会话
        assert_eq!(c.rows[0].marks, vec![(AgentKind::Claude, false)]);
        assert_eq!((c.rows[0].state, c.rows[0].summary.as_str()), (RowState::Running, "自己的会话"));
        // 对话栏跟最需要处理的专用终端：待确认的 Claude；它在跑、在等时不能发轻量聊天
        let bar = c.bar.as_ref().unwrap();
        assert_eq!((bar.state, bar.agent, bar.summary.as_str(), bar.summary_weak, bar.ago.as_str()), (RowState::Confirm, Some(AgentKind::Claude), "要我继续吗？", false, "1m"));
        assert_eq!(bar.jump, Some(Jump::Focus { handle: "term_c".into(), worktree: "wt-main".into() }));
        assert_eq!(bar.busy, vec![AgentKind::Claude]);
        assert_eq!((c.main_wt.as_deref(), c.folder), (Some("wt-main"), false));
        // 项目头的待确认数算上对话栏：主工作区那一行在跑，只有对话栏待确认
        assert_eq!((c.confirm, c.unseen), (1, 0));
    }

    #[test]
    fn hidden_rows_leave_the_list_unless_shown_but_a_row_waiting_for_the_user_stays() {
        let waiting = Worktree { agents: vec![term(AgentState::Waiting, Some("t"), "p:l", 1)], ..row("waiting", false) };
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![row("demo-app", true), row("old", false), waiting])], ..Default::default() };
        let hidden: BTreeSet<String> = ["id-old".to_string(), "id-waiting".to_string(), "id-gone".to_string()].into();
        let mut cards = plain_cards(&snap, 0);
        assert_eq!(hide_rows(&mut cards, &hidden, false), 2, "已经不在 Orca 里的不算");
        let ids: Vec<(&str, bool)> = cards[0].rows.iter().map(|r| (r.id.as_str(), r.hidden)).collect();
        assert_eq!(ids, [("id-demo-app", false), ("id-waiting", true)]);
        assert_eq!(cards[0].confirm, 1);
        let mut cards = plain_cards(&snap, 0);
        hide_rows(&mut cards, &hidden, true);
        assert_eq!(cards[0].rows.iter().filter(|r| r.hidden).count(), 2);
    }

    #[test]
    fn a_project_without_a_main_worktree_has_no_general_bar() {
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![row("feat", false)])], ..Default::default() };
        let c = &plain_cards(&snap, 0)[0];
        assert_eq!((c.bar.as_ref(), c.main_wt.as_deref(), c.rows.len()), (None, None, 1));
    }

    #[test]
    fn a_bar_without_chat_terminals_is_idle_with_a_weak_hint_and_nowhere_to_jump() {
        let (snap, _) = main_with_chats();
        let bar = plain_cards(&snap, 0)[0].bar.clone().unwrap();
        assert_eq!((bar.state, bar.agent, bar.summary_weak, bar.jump, bar.busy), (RowState::Idle, None, true, None, vec![]));
        // 对话栏还没有回复时用提问首句
        let (snap, chats) = main_with_chats();
        let only_agy: Vec<Chat> = chats.into_iter().filter(|c| c.agent == "antigravity").collect();
        let bar = build_cards(&snap, 0, &|_| None, &only_agy)[0].bar.clone().unwrap();
        assert_eq!((bar.agent, bar.summary.as_str(), bar.summary_weak), (Some(AgentKind::Agy), "看看构建为什么慢", false));
    }

    #[test]
    fn where_a_chat_terminal_is_when_sending_to_it() {
        let (snap, _) = main_with_chats();
        assert_eq!(chat_at(&snap, "p-demo-app", Some("chat-c:l1")), ChatAt::Live { handle: "term_c".into(), pane: "chat-c:l1".into() });
        assert_eq!(chat_at(&snap, "p-demo-app", Some("chat-a:l2")), ChatAt::Recall("chat-a:l2".into()));
        // 记着、快照里却没有（刚开出来 Orca 还没列出，或已被关掉）：按面板标识取回，取不回来再新开
        assert_eq!(chat_at(&snap, "p-demo-app", Some("closed:l9")), ChatAt::Recall("closed:l9".into()));
        // 没记过：新开
        assert_eq!(chat_at(&snap, "p-demo-app", None), ChatAt::Gone);
    }

    #[test]
    fn filtering_keeps_rows_of_the_wanted_state_and_cards_that_still_have_something() {
        let (snap, chats) = main_with_chats();
        let mut snap = snap;
        let waiting = Worktree { id: "wt-w".into(), agents: vec![ag(AgentState::Waiting, true, false, 1)], ..row("login-fix", false) };
        snap.projects.push(proj("web-client", false, vec![row("web-client", true), waiting]));
        let cards = build_cards(&snap, 0, &|_| None, &chats);
        // 不在筛选：原样
        assert!(matches!(filter_cards(&cards, &Filter::default()), Cow::Borrowed(shown) if shown == cards.as_slice()));
        // 只看待确认：第一张只剩对话栏（专用终端在等），第二张只剩那一行
        let f = Filter { scope: Scope::State(RowState::Confirm), ..Default::default() };
        let shown = filter_cards(&cards, &f);
        assert_eq!(shown.len(), 2);
        assert!(shown[0].rows.is_empty() && shown[0].bar.is_some());
        assert_eq!(shown[1].rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["wt-w"]);
        assert!(shown[1].bar.is_none());
        // 头栏的计数照旧是整个项目的
        assert_eq!(shown[1].confirm, 1);
        // 只看完成未看：哪张都不剩
        assert!(filter_cards(&cards, &Filter { scope: Scope::State(RowState::Unseen), ..Default::default() }).is_empty());
    }

    #[test]
    fn searching_matches_project_names_worktree_names_branches_titles_and_summaries_ignoring_case() {
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![busy(), row("scratch", false)]), proj("Web-Client", false, vec![row("web-client", true)])], ..Default::default() };
        let names = |id: &str| (id == "id-scratch").then_some(("缓存实验", false));
        let cards = build_cards(&snap, 0, &names, &[]);
        let ids = |q: &str| -> Vec<String> {
            filter_cards(&cards, &Filter { query: q.into(), ..Default::default() }).iter().flat_map(|c| c.rows.iter().map(|r| r.dir.clone())).collect()
        };
        assert_eq!(ids("FEAT/LOG"), ["demo-app_log"], "分支名");
        assert_eq!(ids("_log"), ["demo-app_log"], "工作树名");
        assert_eq!(ids("缓存"), ["scratch"], "简短名");
        // 项目名对上：整个项目都显示，连对话栏
        let shown = filter_cards(&cards, &Filter { query: "web-".into(), ..Default::default() });
        assert_eq!((shown.len(), shown[0].name.as_str(), shown[0].bar.is_some()), (1, "Web-Client", true));
        assert!(ids("没有这个").is_empty());
        // 只有空白不算在搜
        assert!(!Filter { query: "  ".into(), ..Default::default() }.active());
    }

    #[test]
    fn the_filter_bar_counts_rows_and_the_three_states_include_general_bars() {
        let (snap, chats) = main_with_chats();
        let cards = build_cards(&snap, 0, &|_| None, &chats);
        // 两行（主工作区在跑、feat 空闲）；对话栏在等确认
        assert_eq!(counts(&cards), Counts { all: 2, confirm: 1, unseen: 0, running: 1, ide: 0 });
    }

    /// 测试用：句柄 `hwnd`（为 1 的是最前面的）、打开目录 `path` 的 VS Code 窗口
    fn win(hwnd: isize, path: Option<&str>, name: &str) -> Win {
        Win { hwnd, editor: crate::editors::Editor::Code, name: name.into(), path: path.map(PathBuf::from), branch: String::new(), active: hwnd == 1 }
    }

    #[test]
    fn editor_windows_go_to_the_innermost_worktree_they_open_and_the_rest_stay_outside_sorted_by_name() {
        let at = |id: &str, path: &str| Row { path: path.into(), ..Row::sample(id) };
        let mut cards = vec![Card::sample("p", "repo", vec![at("main", r"C:\src\repo"), at("feat", r"C:\src\repo\.worktrees\feat"), at("x", "")])];
        let wins = [
            // 开的是子目录，斜杠和大小写也不同：归最里层的 feat，不归包着它的主工作区
            win(1, Some("c:/src/repo/.worktrees/feat/sub"), "sub"),
            win(2, Some(r"C:\src\repo"), "repo"),
            // 名字开头一样但不在主工作区里面
            win(3, Some(r"C:\src\repo2"), "repo2"),
            // 远程窗口查不到目录
            win(4, None, "remote"),
            // 同一工作树的第二个窗口：照 z 序排在后面
            win(5, Some(r"C:\SRC\REPO\"), "repo"),
            win(6, Some("c:/other/alpha"), "alpha"),
        ];
        let others = attach_editors(&mut cards, &wins);
        let hwnds = |r: &Row| r.editors.iter().map(|w| w.hwnd).collect::<Vec<_>>();
        assert_eq!(hwnds(&cards[0].rows[0]), [2, 5]);
        assert_eq!(hwnds(&cards[0].rows[1]), [1]);
        assert!(cards[0].rows[2].editors.is_empty(), "没有路径的行不认窗口");
        // 项目头的窗口数：藏起来的行不算，筛选不改变它
        let hidden_id = cards[0].rows[1].id.clone();
        hide_rows(&mut cards, &BTreeSet::from([hidden_id]), false);
        assert_eq!(cards[0].editors, 2, "藏起来的行的窗口不算");
        // 只看运行中时剩下的那行没开编辑器，项目头照样是整个项目的窗口数
        cards[0].rows[1].state = RowState::Running;
        let running = filter_cards(&cards, &Filter { scope: Scope::State(RowState::Running), ..Default::default() });
        assert_eq!((running[0].rows.len(), running[0].editors), (1, 2));
        assert_eq!(others.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["alpha", "remote", "repo2"]);
    }

    #[test]
    fn the_bottom_block_hides_under_a_state_tab_and_a_search_keeps_windows_whose_folder_or_branch_matches() {
        let wins = [Win { branch: "feat/Login".into(), ..win(1, None, "notes") }, win(2, None, "Alpha"), win(3, None, "beta")];
        let names = |f: Filter| filter_wins(&wins, &f).iter().map(|w| w.name.clone()).collect::<Vec<_>>();
        let q = |s: &str| s.to_string();
        assert_eq!(names(Filter::default()), ["notes", "Alpha", "beta"]);
        assert!(names(Filter { scope: Scope::State(RowState::Confirm), ..Default::default() }).is_empty());
        assert!(names(Filter { scope: Scope::State(RowState::Running), query: q("alpha") }).is_empty());
        // 文件夹名、分支名都认，不分大小写
        assert_eq!(names(Filter { query: q(" ALPHA "), ..Default::default() }), ["Alpha"]);
        assert_eq!(names(Filter { query: q("login"), ..Default::default() }), ["notes"]);
        // IDE 页签照常显示，搜索时同样筛
        assert_eq!(names(Filter { scope: Scope::Ide, ..Default::default() }).len(), 3);
        assert_eq!(names(Filter { scope: Scope::Ide, query: q("bet") }), ["beta"]);
    }

    #[test]
    fn worktree_folder_names_point_at_their_folders_and_a_name_two_worktrees_share_is_left_out() {
        let snap = Snapshot { projects: vec![proj("a", false, vec![row("a", true), row("shared", false)]), proj("b", false, vec![Worktree { path: r"D:\b\shared".into(), ..row("shared", false) }])], ..Default::default() };
        let dirs = worktree_dirs(&snap);
        assert_eq!(dirs.get("a"), Some(&PathBuf::from(r"C:\src\a")));
        assert!(!dirs.contains_key("shared"));
    }

    #[test]
    fn the_ide_tab_keeps_rows_with_an_editor_drops_the_general_bars_and_idle_ones_are_the_quiet_rows_with_editors() {
        let (snap, chats) = main_with_chats();
        let mut cards = build_cards(&snap, 0, &|_| None, &chats);
        // 两行都开着编辑器：主工作区在跑，feat 空闲
        for (r, h) in cards[0].rows.iter_mut().zip([7, 8]) {
            r.editors = vec![win(h, None, "x")];
        }
        assert_eq!(counts(&cards).ide, 2);
        let f = Filter { scope: Scope::Ide, ..Default::default() };
        assert!(f.active());
        let shown = filter_cards(&cards, &f);
        assert_eq!(shown[0].rows.len(), 2);
        assert!(shown[0].bar.is_none(), "IDE 页签不显示通用对话栏");
        // 关掉空闲窗只关空闲的那行：在跑的不动
        let running = cards[0].rows.iter().find(|r| r.state == RowState::Running).map(|r| r.editors[0].hwnd);
        assert_eq!(idle_editors(&cards, &shown), [8], "在跑的 {running:?} 不动");
        // 主工作区自己空闲，但专用终端开在它里面、对话栏在等确认：它的窗口也不动
        cards[0].rows[0].state = RowState::Idle;
        assert_eq!(idle_editors(&cards, &filter_cards(&cards, &f)), [8], "对话栏不闲着时主工作区的窗口不动");
        cards[0].rows[1].editors.clear();
        cards[0].rows[0].editors.clear();
        assert!(filter_cards(&cards, &f).is_empty());
    }

    #[test]
    fn build_cards_two_agents_follow_primary_and_weaken_the_other() {
        let now = 5_000 + 7 * 60_000;
        let cards = plain_cards(&Snapshot { projects: vec![proj("demo-app", false, vec![busy()])], ..Default::default() }, now);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].name, "demo-app");
        let r = &cards[0].rows[0];
        // primary 是等待确认的 AGY：状态、时间都跟它；没有它的提问，标题退到目录名
        assert_eq!(r.state, RowState::Confirm);
        assert_eq!(r.title, "demo-app_log");
        assert_eq!(r.ago, "7m");
        assert_eq!((r.dir.as_str(), r.branch.as_deref()), ("demo-app_log", Some("feat/log")));
        // 代理标：primary 在前、正常；另一个在后、弱化
        assert_eq!(r.marks, vec![(AgentKind::Agy, false), (AgentKind::Claude, true)]);
        // 摘要跟 primary：它没有回复
        assert!(r.summary_weak);
        assert!(!r.main);
        // 单击也跟 primary：它没有终端句柄也没有面板，只打开工作树
        assert_eq!(r.jump, Jump::Open { worktree: "wt-busy".into(), pane: None });
    }

    #[test]
    fn build_cards_row_without_session_uses_last_activity_and_dir() {
        let now = 3 * 3_600_000 + 100;
        let w = Worktree { last_activity: 100, ..row("scratch", true) };
        let cards = plain_cards(&Snapshot { projects: vec![proj("demo-app", false, vec![w])], ..Default::default() }, now);
        let r = &cards[0].rows[0];
        assert_eq!((r.state, r.ago.as_str(), r.title.as_str()), (RowState::Idle, "3h", "scratch"));
        assert!(r.marks.is_empty());
        assert!(r.main);
        // 分支为空（游离头）时只有工作树名，没有分支
        assert_eq!((r.dir.as_str(), r.branch.as_deref()), ("scratch", None));
    }

    #[test]
    fn build_cards_folder_project_shows_no_branch() {
        let w = Worktree { branch: "main".into(), ..row("notes", true) };
        let cards = plain_cards(&Snapshot { projects: vec![proj("notes", true, vec![w])], ..Default::default() }, 0);
        assert_eq!(cards[0].rows.len(), 1);
        assert!(cards[0].rows[0].main);
        assert_eq!((cards[0].rows[0].dir.as_str(), cards[0].rows[0].branch.as_deref()), ("notes", None));
    }

    #[test]
    fn build_cards_counts_confirm_unread_and_running_rows_of_each_project() {
        let waiting = |dir: &str| Worktree { agents: vec![ag(AgentState::Waiting, true, false, 1)], ..row(dir, false) };
        let unread = |dir: &str| Worktree { agents: vec![ag(AgentState::Done, true, true, 1)], ..row(dir, false) };
        let working = |dir: &str| Worktree { agents: vec![ag(AgentState::Working, true, false, 1)], ..row(dir, false) };
        let busy = proj("demo-app", false, vec![waiting("a"), unread("b"), working("c"), waiting("d"), row("e", true)]);
        let quiet = proj("empty-app", false, vec![row("f", true)]);
        let cards = plain_cards(&Snapshot { projects: vec![busy, quiet], ..Default::default() }, 0);
        let states: Vec<RowState> = cards[0].rows.iter().map(|r| r.state).collect();
        assert_eq!(states, [RowState::Confirm, RowState::Unseen, RowState::Running, RowState::Confirm, RowState::Idle]);
        assert_eq!((cards[0].confirm, cards[0].unseen, cards[0].running), (2, 1, 1));
        assert_eq!((cards[1].confirm, cards[1].unseen, cards[1].running), (0, 0, 0));
    }

    #[test]
    fn build_cards_keeps_project_without_rows_and_order() {
        let snap = Snapshot { projects: vec![proj("empty-app", false, vec![]), proj("demo-app", false, vec![row("demo-app", true), row("feat", false)])], ..Default::default() };
        let cards = plain_cards(&snap, 0);
        assert_eq!(cards.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["empty-app", "demo-app"]);
        assert!(cards[0].rows.is_empty());
        assert_eq!(cards[1].rows.iter().map(|r| r.main).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn build_cards_time_changes_only_the_ago_text() {
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![busy()])], ..Default::default() };
        let a = plain_cards(&snap, 5_000 + 7 * 60_000);
        let b = plain_cards(&snap, 5_000 + 7 * 60_000 + 10_000);
        let c = plain_cards(&snap, 5_000 + 8 * 60_000);
        // 同一分钟里算出的卡片完全相等（每分钟刷新才不会白重画），跨分钟只有时间文字不同
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(c[0].rows[0].ago, "8m");
        let mut c2 = c.clone();
        c2[0].rows[0].ago = "7m".into();
        for t in &mut c2[0].rows[0].terminals {
            t.ago = "7m".into();
        }
        assert_eq!(a, c2);
    }

    /// 测试用的终端代理：`handle` 有值表示终端还活着；`pane` 是它的面板标识
    fn term(state: AgentState, handle: Option<&str>, pane: &str, since: i64) -> Agent {
        Agent { handle: handle.map(String::from), pane: pane.into(), ..ag(state, handle.is_some(), false, since) }
    }

    /// 测试用的聊天会话：不在终端里，地址不是终端句柄
    fn chat(live: bool) -> Agent {
        Agent { chat: true, pane: "structured-agent-session-s1:leaf3".into(), ..ag(AgentState::Done, live, false, 1) }
    }

    fn open(pane: Option<&str>) -> Jump {
        Jump::Open { worktree: "id-feature-login".into(), pane: pane.map(String::from) }
    }

    #[test]
    fn jump_of_live_terminal_focuses_it() {
        let w = wt(vec![term(AgentState::Working, Some("term_7"), "tab1:leaf1", 1)]);
        assert_eq!(jump_of(&w), Jump::Focus { handle: "term_7".into(), worktree: "id-feature-login".into() });
    }

    #[test]
    fn jump_of_without_session_only_opens_the_worktree() {
        let mut w = wt(vec![]);
        assert_eq!(jump_of(&w), open(None));
        w.inactive = true;
        assert_eq!(jump_of(&w), open(None));
    }

    #[test]
    fn jump_of_sleeping_terminal_agent_opens_then_stops_on_its_pane() {
        // 工作树休眠后终端不在了：没有句柄，只留下面板标识
        let w = Worktree { inactive: true, ..wt(vec![term(AgentState::Done, None, "tab2:leaf2", 1)]) };
        assert_eq!(jump_of(&w), open(Some("tab2:leaf2")));
    }

    #[test]
    fn jump_of_chat_session_only_opens_the_worktree() {
        assert_eq!(jump_of(&wt(vec![chat(true)])), open(None));
        let asleep = Worktree { inactive: true, ..wt(vec![chat(false)]) };
        assert_eq!(jump_of(&asleep), open(None));
    }

    #[test]
    fn jump_of_two_agents_follows_the_primary_one() {
        // 等确认的那个优先于运行中的那个，各有存活终端：切到等确认的
        let waiting = term(AgentState::Waiting, Some("term_a"), "tab1:leaf1", 1);
        let running = term(AgentState::Working, Some("term_b"), "tab2:leaf2", 9);
        assert_eq!(jump_of(&wt(vec![running.clone(), waiting])), Jump::Focus { handle: "term_a".into(), worktree: "id-feature-login".into() });
        // 完成未看的休眠代理优先于有存活终端但不需要处理的那个：打开工作树停到它，不切到另一个的终端
        let unseen = Agent { unread: true, ..term(AgentState::Done, None, "tab3:leaf3", 1) };
        let idle = term(AgentState::Done, Some("term_c"), "tab4:leaf4", 9);
        assert_eq!(jump_of(&wt(vec![idle, unseen])), open(Some("tab3:leaf3")));
    }

    #[test]
    fn jump_of_folder_project_row() {
        // 文件夹项目的行和同状态的普通行一样跳转：代理有存活终端时切到终端，否则打开工作树
        let bare = Worktree { id: "wt-notes".into(), ..row("notes", true) };
        let live = Worktree { agents: vec![term(AgentState::Working, Some("term_n"), "tab1:leaf1", 1)], ..bare.clone() };
        let jumps = |folder: bool| {
            let cards = plain_cards(&Snapshot { projects: vec![proj("notes", folder, vec![live.clone(), bare.clone()])], ..Default::default() }, 0);
            cards[0].rows.iter().map(|r| r.jump.clone()).collect::<Vec<_>>()
        };
        assert_eq!(jumps(true), jumps(false));
        assert_eq!(jumps(true), [Jump::Focus { handle: "term_n".into(), worktree: "wt-notes".into() }, Jump::Open { worktree: "wt-notes".into(), pane: None }]);
    }

    #[test]
    fn projects_get_swatch_colors_by_id_that_differ_while_there_are_enough_and_do_not_change_when_reordered() {
        let ids = ["p-a", "p-b", "p-c", "p-d", "p-e", "p-f", "p-g"];
        let got = hues(&ids);
        let distinct: BTreeSet<usize> = got.iter().copied().collect();
        assert_eq!(distinct.len(), PROJECT_HUES, "七个项目七种色标：{got:?}");
        // 只看是哪些项目，不看先后
        let reversed: Vec<&str> = ids.iter().rev().copied().collect();
        let back: Vec<usize> = hues(&reversed).into_iter().rev().collect();
        assert_eq!(back, got);
        // 比颜色多一个：七种都用上，只有一种重了
        let more = hues(&["p-a", "p-b", "p-c", "p-d", "p-e", "p-f", "p-g", "p-h"]);
        assert_eq!(more.iter().copied().collect::<BTreeSet<usize>>().len(), PROJECT_HUES);
        // 卡片带着它的颜色
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![]), proj("web-client", false, vec![])], ..Default::default() };
        let cards = plain_cards(&snap, 0);
        assert_eq!(cards.iter().map(|c| c.hue).collect::<Vec<_>>(), hues(&[cards[0].id.as_str(), cards[1].id.as_str()]));
        assert_ne!(cards[0].hue, cards[1].hue);
    }
}
