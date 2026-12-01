//! Orca 数据在 Deckline 里的样子：把 Orca 的回复解码成自己的结构，拼成一份排好序的完整状态，再变成界面上的卡片和行。
//! 全部判定都在这里（代理要用户做什么、一行显示哪个代理、行的状态、单击去哪、怎么排）。
//! 只做数据，不碰 Win32，不做输入输出，可以脱离窗口测试。

use crate::config::tr;
use crate::json::Json;

/// Orca 的一次完整状态，项目和工作树都已排好序
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub projects: Vec<Project>,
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
        // 未读以 activity.unread 为准，activity.listed 为假时也算
        unread: a.get("activity").get("unread").bool(),
        prompt: text(a.get("prompt")),
        reply: text(a.get("lastAssistantMessage")),
        since: a.get("stateStartedAt").num().unwrap_or(0.0) as i64,
        // 只有存活的终端代理带 term_ 开头的地址，它就是终端句柄；聊天会话的地址不是
        handle: address.starts_with("term_").then(|| address.to_string()),
        pane: text(a.get("paneKey")),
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
    Snapshot { projects }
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
    pub state: RowState,
    /// 主工作区
    pub main: bool,
    pub title: String,
    /// 工作树名
    pub dir: String,
    /// 分支名；文件夹项目、游离头没有
    pub branch: Option<String>,
    pub summary: String,
    pub summary_weak: bool,
    /// 代理标：类型和是否弱化，行跟随的那个代理在最前
    pub marks: Vec<(AgentKind, bool)>,
    /// 相对时间
    pub ago: String,
    pub jump: Jump,
}

/// 界面上的一张卡片：一个项目、其中待确认和完成未看的行数，以及它的各行
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// Orca 的项目编号
    pub id: String,
    pub name: String,
    /// 折叠着：只显示项目头（由 Deckline 的编排定，这里拼卡片时一律展开）
    pub folded: bool,
    /// 待确认的行数
    pub confirm: usize,
    /// 完成未看的行数
    pub unseen: usize,
    pub rows: Vec<Row>,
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

/// 一行显示哪个代理：最需要处理的那个，同级取最近的；没有代理时为空
fn primary(agents: &[Agent]) -> Option<&Agent> {
    agents.iter().max_by_key(|a| (agent_need(a), a.since))
}

/// 一行的状态：先看最需要处理的代理；都不需要处理时，未激活、留有会话又没有任何代理还活着的算休眠，其余算空闲
fn row_state(w: &Worktree) -> RowState {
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

/// 主标题：还没有简短名时，用最近一次提问的首句，没有提问就用目录名
fn title(w: &Worktree) -> String {
    let prompt = primary(&w.agents).map_or("", |a| a.prompt.as_str());
    let sentence = first_sentence(prompt, TITLE_MAX);
    if sentence.is_empty() { w.dir.clone() } else { sentence }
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

/// 对话摘要：代理最后一条回复里第一个有文字的行（不带 Markdown 标记），没有可显示的内容时是弱化的「暂无对话」
fn summary(w: &Worktree) -> (String, bool) {
    let reply = primary(&w.agents).map_or("", |a| a.reply.as_str());
    match reply.lines().map(plain).find(|l| !l.is_empty()) {
        Some(line) => (line, false),
        None => (tr("暂无对话", "No conversation yet").to_string(), true),
    }
}

/// 多久以前，写成短的相对时间；没有时间（0）时为空串
fn ago(now: i64, since: i64) -> String {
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

/// 单击这一行去哪：代理有存活的终端就直接切到它；否则打开工作树，休眠的终端代理还要停到它的标签
fn jump_of(w: &Worktree) -> Jump {
    let worktree = w.id.clone();
    match primary(&w.agents) {
        // 存活的终端：切过去，Orca 会同时切到它的工作树
        Some(Agent { handle: Some(handle), .. }) => Jump::Focus { handle: handle.clone(), worktree },
        // 终端代理的终端已经不在（工作树休眠了）：打开工作树后停到它留下的面板
        Some(a) if !a.chat && !a.pane.is_empty() => Jump::Open { worktree, pane: Some(a.pane.clone()) },
        // 没有代理会话、聊天会话：只打开工作树，不启动代理
        _ => Jump::Open { worktree, pane: None },
    }
}

/// 一个工作树变成一行；`folder` 为真时不显示分支
fn build_row(w: &Worktree, folder: bool, now: i64) -> Row {
    let first = primary(&w.agents);
    let (summary, summary_weak) = summary(w);
    // 行跟随的代理在最前，其余的弱化
    let others = w.agents.iter().filter(|a| !first.is_some_and(|f| std::ptr::eq(f, *a)));
    let marks = first.iter().map(|a| (a.kind, false)).chain(others.map(|a| (a.kind, true))).collect();
    Row {
        state: row_state(w),
        main: w.main,
        title: title(w),
        dir: w.dir.clone(),
        branch: (!folder && !w.branch.is_empty()).then(|| w.branch.clone()),
        summary,
        summary_weak,
        marks,
        ago: ago(now, first.map_or(w.last_activity, |a| a.since)),
        jump: jump_of(w),
    }
}

/// 把完整状态变成要显示的卡片和行，并数出每个项目里待确认、完成未看的行数
pub fn build_cards(snap: &Snapshot, now: i64) -> Vec<Card> {
    let card = |p: &Project| {
        let rows: Vec<Row> = p.rows.iter().map(|w| build_row(w, p.folder, now)).collect();
        let count = |state: RowState| rows.iter().filter(|r| r.state == state).count();
        Card { id: p.id.clone(), name: p.name.clone(), folded: false, confirm: count(RowState::Confirm), unseen: count(RowState::Unseen), rows }
    };
    snap.projects.iter().map(card).collect()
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
        Worktree { id: format!("id-{dir}"), dir: dir.into(), branch: String::new(), main, inactive: false, last_activity: 0, agents: Vec::new() }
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
             "agents":[{"agentType":"claude","state":"working","hasLivePty":true,"address":"term_1","paneKey":"tab1:leaf1",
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
        assert_eq!((a.handle.as_deref(), a.pane.as_str()), (Some("term_1"), "tab1:leaf1"));
        // 字段全缺：取空值，不出错
        let (project, order, w) = &rows[1];
        assert_eq!((project.as_str(), *order), ("", 0.0));
        assert_eq!(w, &Worktree { id: "wt-bare".into(), dir: String::new(), branch: String::new(), main: false, inactive: false, last_activity: 0, agents: Vec::new() });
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
        Agent { kind: AgentKind::Claude, state, live, chat: false, unread, prompt: String::new(), reply: String::new(), since, handle: None, pane: String::new() }
    }

    fn wt(agents: Vec<Agent>) -> Worktree {
        Worktree { agents, ..row("feature-login", false) }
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
        assert_eq!(title(&wt(vec![older.clone(), newer])), "新的提问内容");
        assert_eq!(title(&wt(vec![older])), "旧的提问");
        // 没有会话或提问为空：用目录名
        assert_eq!(title(&wt(vec![])), "feature-login");
        assert_eq!(title(&wt(vec![ag(Done, false, false, 1)])), "feature-login");
        // 提问太长：截到 18 个字
        let mut long = ag(Working, true, false, 1);
        long.prompt = "请把设置页面里所有的下拉框都换成新的样式并且保持一致".into();
        assert_eq!(title(&wt(vec![long])).chars().count(), 18);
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

    #[test]
    fn build_cards_two_agents_follow_primary_and_weaken_the_other() {
        let now = 5_000 + 7 * 60_000;
        let cards = build_cards(&Snapshot { projects: vec![proj("demo-app", false, vec![busy()])] }, now);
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
        let cards = build_cards(&Snapshot { projects: vec![proj("demo-app", false, vec![w])] }, now);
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
        let cards = build_cards(&Snapshot { projects: vec![proj("notes", true, vec![w])] }, 0);
        assert_eq!(cards[0].rows.len(), 1);
        assert!(cards[0].rows[0].main);
        assert_eq!((cards[0].rows[0].dir.as_str(), cards[0].rows[0].branch.as_deref()), ("notes", None));
    }

    #[test]
    fn build_cards_counts_confirm_and_unread_rows_of_each_project() {
        let waiting = |dir: &str| Worktree { agents: vec![ag(AgentState::Waiting, true, false, 1)], ..row(dir, false) };
        let unread = |dir: &str| Worktree { agents: vec![ag(AgentState::Done, true, true, 1)], ..row(dir, false) };
        let working = |dir: &str| Worktree { agents: vec![ag(AgentState::Working, true, false, 1)], ..row(dir, false) };
        let busy = proj("demo-app", false, vec![waiting("a"), unread("b"), working("c"), waiting("d"), row("e", true)]);
        let quiet = proj("empty-app", false, vec![row("f", true)]);
        let cards = build_cards(&Snapshot { projects: vec![busy, quiet] }, 0);
        let states: Vec<RowState> = cards[0].rows.iter().map(|r| r.state).collect();
        assert_eq!(states, [RowState::Confirm, RowState::Unseen, RowState::Running, RowState::Confirm, RowState::Idle]);
        assert_eq!((cards[0].confirm, cards[0].unseen), (2, 1));
        assert_eq!((cards[1].confirm, cards[1].unseen), (0, 0));
    }

    #[test]
    fn build_cards_keeps_project_without_rows_and_order() {
        let snap = Snapshot { projects: vec![proj("empty-app", false, vec![]), proj("demo-app", false, vec![row("demo-app", true), row("feat", false)])] };
        let cards = build_cards(&snap, 0);
        assert_eq!(cards.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["empty-app", "demo-app"]);
        assert!(cards[0].rows.is_empty());
        assert_eq!(cards[1].rows.iter().map(|r| r.main).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn build_cards_time_changes_only_the_ago_text() {
        let snap = Snapshot { projects: vec![proj("demo-app", false, vec![busy()])] };
        let a = build_cards(&snap, 5_000 + 7 * 60_000);
        let b = build_cards(&snap, 5_000 + 7 * 60_000 + 10_000);
        let c = build_cards(&snap, 5_000 + 8 * 60_000);
        // 同一分钟里算出的卡片完全相等（每分钟刷新才不会白重画），跨分钟只有时间文字不同
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(c[0].rows[0].ago, "8m");
        let mut c2 = c.clone();
        c2[0].rows[0].ago = "7m".into();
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
            let cards = build_cards(&Snapshot { projects: vec![proj("notes", folder, vec![live.clone(), bare.clone()])] }, 0);
            cards[0].rows.iter().map(|r| r.jump.clone()).collect::<Vec<_>>()
        };
        assert_eq!(jumps(true), jumps(false));
        assert_eq!(jumps(true), [Jump::Focus { handle: "term_n".into(), worktree: "wt-notes".into() }, Jump::Open { worktree: "wt-notes".into(), pane: None }]);
    }
}
