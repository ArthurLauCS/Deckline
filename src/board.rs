//! 列表的排法：把 Deckline 的编排（`deck`）和 Orca 的卡片拼成一块块（顶层的项目块、分组连同组内的项目块），
//! 算出每块在列表内容里的上沿和高度、过渡动画每一步的位置、拖动时插入处让出的空隙和插入线、鼠标在哪里松手算放到哪，
//! 以及顶部项目态势条上的芯片。只算纵向：块的高度与宽度无关，横向位置由绘制按层级算。不碰窗口，不画。
//! 顶层的块之间隔一道槽沟，分组托盘里的项目块之间隔一道窄些的缝；项目块、分组块四周各有一圈细边框。

use std::collections::HashMap;

use crate::deck::{Deck, Item, Key, Target};
use crate::model::{Card, Row, RowState};
use crate::theme::*;

/// 界面上的一个分组：编排里的名字、颜色、折叠，和组内此刻显示着的项目卡片
#[derive(Debug, Clone, PartialEq)]
pub struct GroupView {
    pub id: String,
    pub name: String,
    pub color: u8,
    pub folded: bool,
    pub cards: Vec<Card>,
}

/// 列表里的一块
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Card(Card),
    Group(GroupView),
}

impl Block {
    /// 这一块的身份
    pub fn key(&self) -> Key {
        match self {
            Block::Card(c) => Key::Project(c.id.clone()),
            Block::Group(g) => Key::Group(g.id.clone()),
        }
    }
}

/// 按编排把卡片排成一块块：编排里 Orca 此刻没报的项目不显示，一个项目都不显示的分组也不显示；
/// 编排里还没有的卡片排在最后。卡片的折叠照编排
pub fn arrange(cards: &[Card], deck: &Deck) -> Vec<Block> {
    let find = |id: &str| cards.iter().find(|c| c.id == id).map(|c| Card { folded: deck.folded.iter().any(|f| f == id), ..c.clone() });
    let mut out = Vec::new();
    for it in &deck.items {
        match it {
            Item::Project(id) => out.extend(find(id).map(Block::Card)),
            Item::Group(g) => {
                let cards: Vec<Card> = g.members.iter().filter_map(|m| find(m)).collect();
                if !cards.is_empty() {
                    out.push(Block::Group(GroupView { id: g.id.clone(), name: g.name.clone(), color: g.color, folded: g.folded, cards }));
                }
            }
        }
    }
    out.extend(cards.iter().filter(|c| !deck.has(&c.id)).cloned().map(Block::Card));
    out
}

/// `IDE` 页签：折叠着的项目和分组临时展开（编排不变），露出里面开着编辑器的工作树
pub fn unfold(blocks: &mut [Block]) {
    for b in blocks {
        match b {
            Block::Card(c) => c.folded = false,
            Block::Group(g) => {
                g.folded = false;
                g.cards.iter_mut().for_each(|c| c.folded = false);
            }
        }
    }
}

/// 纵向的一段：上沿和高（DIP，列表内容坐标）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub y: f32,
    pub h: f32,
}

impl Span {
    /// 下沿
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// 排好的一块
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub key: Key,
    /// 组内的项目卡片：所在分组的编号；顶层的块为空
    pub group: Option<String>,
    pub span: Span,
}

/// 拖动时插入处让出的空隙：顶层第几块之前（等于块数时在最后），或某个分组里第几张卡片之前（等于卡片数时在组末）
#[derive(Debug, Clone, PartialEq)]
pub enum Gap {
    Root(usize),
    Member(String, usize),
}

/// 一个项目块的高：上边框、项目头（含下边线），展开时再加展开着的通用对话栏（见 `Card::shown_bar`）和各行；
/// 最后一行的下边线就是项目块的下边框，折叠时项目头的下边线就是
pub fn card_h(c: &Card) -> f32 {
    CARD_FOLDED_H + if c.folded { 0.0 } else { bar_h(c) + c.rows.iter().map(row_h).sum::<f32>() }
}

/// 项目块里通用对话栏占的高：收进项目头了、筛掉了的是 0
pub fn bar_h(c: &Card) -> f32 {
    if c.shown_bar().is_some() { BAR_H } else { 0.0 }
}

/// 一个工作树行的高（含下边线）：活跃的完整三行，空闲、休眠的压成一行
pub fn row_h(r: &Row) -> f32 {
    if r.compact() { COMPACT_H } else { ROW_H }
}

/// 项目块折叠时的高：上边框和项目头（项目头的下边线就是项目块的下边框）
pub const CARD_FOLDED_H: f32 = HAIRLINE + HEAD_H;

/// 比折叠时高出这么多才算展开着：过渡动画停在终点时的浮点误差不算
pub const OPEN_SLACK: f32 = 0.5;

/// 分组折叠时的高：上边框和分组头（分组头的下边线就是分组块的下边框）
pub const GROUP_FOLDED_H: f32 = HAIRLINE + GROUP_HEAD_H;

/// 分组托盘里第一个项目块的上沿：分组块的上沿 `y` 往下让出上边框、分组头和托盘的上内边距
pub fn tray_top(y: f32) -> f32 {
    y + HAIRLINE + GROUP_HEAD_H + TRAY_PAD_T
}

/// 排出每一块的位置，按画的先后：列表上内边距之下，顶层的块之间隔一道槽沟；分组后面紧跟它的各个项目块（托盘里隔一道窄缝）。
/// 组内项目块总按展开的分组排（折叠的分组只露出分组头，项目块被它裁掉；展开、折叠的动画就是把裁的高度慢慢放开、收起），
/// 折叠的项目块同样只有项目头的高，它的行被项目块裁掉。`gap` 处多让出一段空隙
pub fn place(blocks: &[Block], gap: Option<&Gap>) -> Vec<Placed> {
    let mut out = Vec::new();
    let mut y = LIST_PAD;
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            y += BLOCK_GAP;
        }
        if gap == Some(&Gap::Root(i)) {
            y += INSERT_GAP;
        }
        match b {
            Block::Card(c) => {
                out.push(Placed { key: b.key(), group: None, span: Span { y, h: card_h(c) } });
                y += card_h(c);
            }
            Block::Group(g) => {
                let at = out.len();
                out.push(Placed { key: b.key(), group: None, span: Span { y, h: 0.0 } });
                let opens = |k: usize| gap == Some(&Gap::Member(g.id.clone(), k));
                let mut m = tray_top(y);
                for (k, c) in g.cards.iter().enumerate() {
                    if opens(k) {
                        m += INSERT_GAP;
                    }
                    out.push(Placed { key: Key::Project(c.id.clone()), group: Some(g.id.clone()), span: Span { y: m, h: card_h(c) } });
                    m += card_h(c) + MEMBER_GAP;
                }
                if opens(g.cards.len()) {
                    m += INSERT_GAP;
                }
                let h = if g.folded { GROUP_FOLDED_H } else { m + TRAY_PAD_B + HAIRLINE - y };
                out[at].span.h = h;
                y += h;
            }
        }
    }
    out
}

/// 列表内容的总高：最后一块的下沿再加下边距；没有块时为 0
pub fn content_height(placed: &[Placed]) -> f32 {
    placed.iter().rfind(|p| p.group.is_none()).map_or(0.0, |p| p.span.bottom() + LIST_PAD_BOTTOM)
}

/// 过渡动画的缓动：开头快、越近终点越慢（接近原型的 cubic-bezier(0.22, 1, 0.36, 1)）；`t` 是走过的时间占全程的比例
pub fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(5)
}

/// 每一块的位置，按身份查
pub fn spans(placed: &[Placed]) -> HashMap<Key, Span> {
    placed.iter().map(|p| (p.key.clone(), p.span)).collect()
}

/// 这一帧各块画在哪：拖动的落点 `target` 处让出空隙，过渡动画 `motion`（开始时的位置和走到的进度）走到的位置。
/// 返回让出的空隙和各块的位置；绘制和过渡动画的起点都按它算
pub fn layout(blocks: &[Block], target: Option<&Target>, motion: Option<(&HashMap<Key, Span>, f32)>) -> (Option<Gap>, Vec<Placed>) {
    let gap = target.and_then(|t| gap_of(blocks, t));
    let mut placed = place(blocks, gap.as_ref());
    if let Some((from, k)) = motion {
        tween(&mut placed, from, k);
    }
    (gap, placed)
}

/// 过渡动画走到 `k`（0 是开始时的位置 `from`，1 是排好的位置）时每一块在哪、有多高；动画开始时还没有的块直接在排好的位置
pub fn tween(placed: &mut [Placed], from: &HashMap<Key, Span>, k: f32) {
    for p in placed {
        if let Some(f) = from.get(&p.key) {
            p.span = Span { y: f.y + (p.span.y - f.y) * k, h: f.h + (p.span.h - f.h) * k };
        }
    }
}

/// 落点 `target` 让出的空隙在哪；聚合、放进折叠着的分组时不让
pub fn gap_of(blocks: &[Block], target: &Target) -> Option<Gap> {
    match target {
        Target::Root { anchor, after } => blocks.iter().position(|b| b.key() == *anchor).map(|i| Gap::Root(i + *after as usize)),
        Target::Into { group, anchor } => {
            let g = blocks.iter().find_map(|b| match b {
                Block::Group(g) if g.id == *group && !g.folded => Some(g),
                _ => None,
            })?;
            match anchor {
                Some((id, after)) => g.cards.iter().position(|c| c.id == *id).map(|k| Gap::Member(group.clone(), k + *after as usize)),
                None => Some(Gap::Member(group.clone(), g.cards.len())),
            }
        }
        Target::Merge(_) => None,
    }
}

/// 插入线在哪：纵坐标（空隙的正中，内容坐标）和它在不在分组里（在的话横向按组内项目块）。`placed` 是让出了这个空隙的排法
pub fn line_at(placed: &[Placed], gap: &Gap) -> Option<(f32, bool)> {
    match gap {
        Gap::Root(i) => {
            let tops: Vec<&Placed> = placed.iter().filter(|p| p.group.is_none()).collect();
            let y = match tops.get(*i) {
                // 上一块的下沿（第一块之上是列表顶）和这一块上沿的正中
                Some(next) => (i.checked_sub(1).and_then(|k| tops.get(k)).map_or(0.0, |prev| prev.span.bottom()) + next.span.y) / 2.0,
                None => tops.last()?.span.bottom() + BLOCK_GAP / 2.0,
            };
            Some((y, false))
        }
        Gap::Member(group, k) => {
            let members: Vec<&Placed> = placed.iter().filter(|p| p.group.as_deref() == Some(group)).collect();
            let y = match members.get(*k) {
                Some(next) => {
                    let above = match k.checked_sub(1).and_then(|j| members.get(j)) {
                        Some(prev) => prev.span.bottom(),
                        None => tray_top(placed.iter().find(|p| p.key == Key::Group(group.clone()))?.span.y) - TRAY_PAD_T,
                    };
                    (above + next.span.y) / 2.0
                }
                None => members.last()?.span.bottom() + (MEMBER_GAP + INSERT_GAP) / 2.0,
            };
            Some((y, true))
        }
    }
}

/// 拖着 `dragged` 时，鼠标在内容坐标 `y` 处松手会放到哪；放不了（在被拖的那一块自己身上）时为空。`placed` 是不让空隙、不带动画的排法。
/// 落在两块之间的槽沟里（和第一块上面的内边距里）算放在下面那一块前面，最后一块下面算放在顶层最后。拖分组：只在顶层换位置，
/// 落在一块的上半算放在它前面，下半算后面。拖项目：顶层项目块的上、下 26% 算放在它前、后，中间算和它聚合成新分组；
/// 分组头的上 26% 也算放在这个分组前面，分组头的其余地方（和折叠的分组）算放进这个分组的末尾；托盘里落在组内项目块的上半、下半算放在它前、后，
/// 落在两张之间的缝里（和托盘的上内边距里）算放在下面那张前面，托盘的下内边距里算放在组末
pub fn target_at(blocks: &[Block], placed: &[Placed], dragged: &Key, y: f32) -> Option<Target> {
    let tops: Vec<&Placed> = placed.iter().filter(|p| p.group.is_none()).collect();
    let last = tops.last()?;
    for (top, block) in tops.iter().zip(blocks) {
        let span = top.span;
        if y < span.y {
            return Some(Target::Root { anchor: top.key.clone(), after: false });
        }
        if y >= span.bottom() {
            continue;
        }
        if top.key == *dragged {
            return None;
        }
        let rel = (y - span.y) / span.h;
        let root = |after: bool| Some(Target::Root { anchor: top.key.clone(), after });
        if let Key::Group(_) = dragged {
            return root(rel >= 0.5);
        }
        return match block {
            Block::Card(_) if rel < MERGE_EDGE => root(false),
            Block::Card(_) if rel > 1.0 - MERGE_EDGE => root(true),
            Block::Card(c) => Some(Target::Merge(c.id.clone())),
            Block::Group(_) if y < span.y + GROUP_FOLDED_H * MERGE_EDGE => root(false),
            Block::Group(g) => in_group(g, placed, dragged, y, span),
        };
    }
    Some(Target::Root { anchor: last.key.clone(), after: true })
}

/// 拖着项目落在分组 `g`（占 `span`）里：放进它的哪里（见 `target_at`）
fn in_group(g: &GroupView, placed: &[Placed], dragged: &Key, y: f32, span: Span) -> Option<Target> {
    let into = |anchor: Option<(String, bool)>| Some(Target::Into { group: g.id.clone(), anchor });
    if g.folded || y < span.y + GROUP_FOLDED_H {
        return into(None);
    }
    let members: Vec<&Placed> = placed.iter().filter(|p| p.group.as_deref() == Some(g.id.as_str())).collect();
    for m in &members {
        let Key::Project(id) = &m.key else { continue };
        if y < m.span.y {
            return into(Some((id.clone(), false)));
        }
        if y < m.span.bottom() {
            if m.key == *dragged {
                return None;
            }
            return into(Some((id.clone(), y >= m.span.y + m.span.h / 2.0)));
        }
    }
    match members.last().map(|m| &m.key) {
        Some(Key::Project(id)) => into(Some((id.clone(), true))),
        _ => into(None),
    }
}

/// 顶部项目态势条上的一个芯片：项目编号、名字、项目里最需要处理的状态（全空闲为空）和它的个数，是不是来自分组
#[derive(Debug, Clone, PartialEq)]
pub struct RadarChip {
    pub id: String,
    pub name: String,
    pub state: Option<RowState>,
    pub count: usize,
    pub grouped: bool,
}

/// 项目态势条上的芯片：顶层的项目一个不落，分组里的项目只在有待确认、完成未看或运行中时出现（消除后自动隐去）；
/// 按紧急度排（待确认、完成未看、运行中、全空闲），同级的照列表里的先后。`blocks` 是没筛选过的排法：筛选不改变态势条
pub fn radar(blocks: &[Block]) -> Vec<RadarChip> {
    let chip = |c: &Card, grouped: bool| RadarChip { id: c.id.clone(), name: c.name.clone(), state: c.top_state(), count: c.top_count(), grouped };
    let mut out: Vec<RadarChip> = Vec::new();
    for b in blocks {
        match b {
            Block::Card(c) => out.push(chip(c, false)),
            Block::Group(g) => out.extend(g.cards.iter().filter(|c| c.top_state().is_some()).map(|c| chip(c, true))),
        }
    }
    out.sort_by_key(|c| RowState::rank(c.state));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deck::Group;
    use crate::model::Row;

    /// 项目 `id` 的卡片，有 `rows` 行空闲行，没有通用对话栏
    fn card(id: &str, rows: usize) -> Card {
        Card::sample(id, id, (0..rows).map(|k| Row::sample(&format!("{id}-{k}"))).collect())
    }

    fn group(id: &str, cards: Vec<Card>) -> Block {
        Block::Group(GroupView { id: id.into(), name: id.into(), color: 0, folded: false, cards })
    }

    fn key(id: &str) -> Key {
        if id.starts_with('g') { Key::Group(id.into()) } else { Key::Project(id.into()) }
    }

    fn root(anchor: &str, after: bool) -> Option<Target> {
        Some(Target::Root { anchor: key(anchor), after })
    }

    fn into(group: &str, anchor: Option<(&str, bool)>) -> Option<Target> {
        Some(Target::Into { group: group.into(), anchor: anchor.map(|(a, after)| (a.into(), after)) })
    }

    #[test]
    fn blocks_follow_the_arrangement_and_skip_what_orca_does_not_report() {
        let cards = [card("a", 1), card("b", 1), card("c", 1), card("new", 1)];
        let deck = Deck {
            items: vec![
                Item::Group(Group { id: "g1".into(), name: "工具".into(), color: 2, folded: true, members: vec!["c".into(), "gone".into(), "a".into()] }),
                Item::Project("gone".into()),
                Item::Group(Group { id: "g2".into(), name: "空".into(), color: 0, folded: false, members: vec!["gone".into()] }),
                Item::Project("b".into()),
            ],
            folded: vec!["a".into()],
        };
        let blocks = arrange(&cards, &deck);
        let mut folded_a = card("a", 1);
        folded_a.folded = true;
        assert_eq!(
            blocks,
            [
                Block::Group(GroupView { id: "g1".into(), name: "工具".into(), color: 2, folded: true, cards: vec![card("c", 1), folded_a] }),
                Block::Card(card("b", 1)),
                Block::Card(card("new", 1)),
            ]
        );
    }

    #[test]
    fn blocks_stack_with_gutters_between_them_and_group_members_sit_in_the_tray_under_the_group_head() {
        let blocks = [Block::Card(card("a", 2)), group("g1", vec![card("b", 1), card("c", 0)]), Block::Card(card("d", 0))];
        let placed = place(&blocks, None);
        let at = |k: &str| placed.iter().find(|p| p.key == key(k)).map(|p| p.span).unwrap();
        // 空闲行压成一行；项目块有上边框
        let a = Span { y: LIST_PAD, h: HAIRLINE + HEAD_H + 2.0 * COMPACT_H };
        assert_eq!(at("a"), a);
        let g = at("g1");
        assert_eq!(g.y, a.bottom() + BLOCK_GAP);
        let b = at("b");
        assert_eq!(b, Span { y: g.y + HAIRLINE + GROUP_HEAD_H + TRAY_PAD_T, h: card_h(&card("b", 1)) });
        let c = at("c");
        assert_eq!(c.y, b.bottom() + MEMBER_GAP);
        assert_eq!(g.bottom(), c.bottom() + MEMBER_GAP + TRAY_PAD_B + HAIRLINE);
        assert_eq!(at("d").y, g.bottom() + BLOCK_GAP);
        assert_eq!(content_height(&placed), at("d").bottom() + LIST_PAD_BOTTOM);
        assert_eq!(content_height(&[]), 0.0);
        // 组内项目块记着分组，顶层的没有
        assert_eq!(placed.iter().map(|p| p.group.as_deref()).collect::<Vec<_>>(), [None, None, Some("g1"), Some("g1"), None]);
    }

    #[test]
    fn active_rows_take_three_lines_idle_and_asleep_rows_one_and_the_dialog_bar_shows_only_when_live_or_in_a_folder_project() {
        let mut c = card("a", 4);
        for (r, s) in c.rows.iter_mut().zip([RowState::Confirm, RowState::Unseen, RowState::Running, RowState::Asleep]) {
            r.state = s;
        }
        assert_eq!(card_h(&c), HAIRLINE + HEAD_H + 3.0 * ROW_H + COMPACT_H);
        let bar = |state: RowState| crate::model::Bar { state, agent: None, summary: String::new(), summary_weak: true, ago: String::new(), jump: None, busy: vec![] };
        let base = card_h(&c);
        for (state, shown) in [(RowState::Idle, false), (RowState::Asleep, false), (RowState::Running, true), (RowState::Confirm, true), (RowState::Unseen, true)] {
            let git = Card { bar: Some(bar(state)), ..c.clone() };
            assert_eq!(card_h(&git), base + if shown { BAR_H } else { 0.0 }, "Git 项目，对话栏 {state:?}");
            let folder = Card { folder: true, ..git };
            assert_eq!(card_h(&folder), base + BAR_H, "文件夹项目，对话栏 {state:?}");
        }
    }

    #[test]
    fn folded_cards_and_groups_keep_only_their_heads() {
        let mut a = card("a", 3);
        a.folded = true;
        assert_eq!(card_h(&a), HAIRLINE + HEAD_H);
        let blocks = [Block::Group(GroupView { id: "g1".into(), name: String::new(), color: 0, folded: true, cards: vec![card("b", 2)] }), Block::Card(card("c", 0))];
        let placed = place(&blocks, None);
        assert_eq!(placed[0].span.h, GROUP_FOLDED_H);
        // 折叠的分组里，项目块照展开时的位置排，由分组裁掉
        assert_eq!(placed[1].span.y, tray_top(placed[0].span.y));
        assert_eq!(placed[2].span.y, placed[0].span.bottom() + BLOCK_GAP);
    }

    #[test]
    fn the_radar_lists_every_top_level_project_and_only_busy_grouped_ones_most_urgent_first_in_list_order_otherwise() {
        let with = |id: &str, confirm: usize, unseen: usize, running: usize| Card { confirm, unseen, running, ..card(id, 1) };
        let blocks = [
            Block::Card(with("idle", 0, 0, 0)),
            group("g1", vec![with("quiet", 0, 0, 0), with("busy", 0, 0, 2), with("asks", 1, 3, 1)]),
            Block::Card(with("done", 0, 2, 5)),
            Block::Card(with("run", 0, 0, 1)),
            Block::Card(with("ask", 2, 0, 0)),
        ];
        let chips = radar(&blocks);
        let shown: Vec<(&str, Option<RowState>, usize, bool)> = chips.iter().map(|c| (c.id.as_str(), c.state, c.count, c.grouped)).collect();
        assert_eq!(
            shown,
            [
                ("asks", Some(RowState::Confirm), 1, true),
                ("ask", Some(RowState::Confirm), 2, false),
                ("done", Some(RowState::Unseen), 2, false),
                ("busy", Some(RowState::Running), 2, true),
                ("run", Some(RowState::Running), 1, false),
                ("idle", None, 0, false),
            ]
        );
    }

    #[test]
    fn a_gap_pushes_what_follows_down_and_the_line_sits_in_its_middle() {
        let blocks = [Block::Card(card("a", 1)), group("g1", vec![card("b", 1), card("c", 1)]), Block::Card(card("d", 1))];
        let plain = place(&blocks, None);
        let y = |placed: &[Placed], k: &str| placed.iter().find(|p| p.key == key(k)).map(|p| p.span.y).unwrap();
        // 顶层第 2 块之前：d 下移，a 和分组不动
        let open = place(&blocks, Some(&Gap::Root(2)));
        assert_eq!((y(&open, "a"), y(&open, "g1"), y(&open, "d")), (y(&plain, "a"), y(&plain, "g1"), y(&plain, "d") + INSERT_GAP));
        let g_bottom = open[1].span.bottom();
        assert_eq!(line_at(&open, &Gap::Root(2)), Some(((g_bottom + y(&open, "d")) / 2.0, false)));
        // 第一块之前（列表顶和它之间的正中）、最后一块之后（下面半道槽沟）
        let first = place(&blocks, Some(&Gap::Root(0)));
        assert_eq!(line_at(&first, &Gap::Root(0)), Some(((LIST_PAD + INSERT_GAP) / 2.0, false)));
        assert_eq!(line_at(&plain, &Gap::Root(3)), Some((plain[4].span.bottom() + BLOCK_GAP / 2.0, false)));
        // 组内第 1 张之前：c 和后面的都下移，分组变高
        let inside = place(&blocks, Some(&Gap::Member("g1".into(), 1)));
        assert_eq!((y(&inside, "b"), y(&inside, "c"), y(&inside, "d")), (y(&plain, "b"), y(&plain, "c") + INSERT_GAP, y(&plain, "d") + INSERT_GAP));
        let b_bottom = inside[2].span.bottom();
        assert_eq!(line_at(&inside, &Gap::Member("g1".into(), 1)), Some(((b_bottom + y(&inside, "c")) / 2.0, true)));
        // 组内第一张之前：分组头和它之间的正中
        let head = place(&blocks, Some(&Gap::Member("g1".into(), 0)));
        assert_eq!(line_at(&head, &Gap::Member("g1".into(), 0)), Some(((head[1].span.y + GROUP_FOLDED_H + y(&head, "b")) / 2.0, true)));
        // 组末
        let end = place(&blocks, Some(&Gap::Member("g1".into(), 2)));
        assert_eq!(line_at(&end, &Gap::Member("g1".into(), 2)), Some((end[3].span.bottom() + (MEMBER_GAP + INSERT_GAP) / 2.0, true)));
    }

    #[test]
    fn the_gap_of_a_target_is_where_the_item_will_land() {
        let mut folded = GroupView { id: "g2".into(), name: String::new(), color: 0, folded: true, cards: vec![card("e", 1)] };
        let blocks = [Block::Card(card("a", 1)), group("g1", vec![card("b", 1), card("c", 1)]), Block::Group(folded.clone())];
        assert_eq!(gap_of(&blocks, &root("a", true).unwrap()), Some(Gap::Root(1)));
        assert_eq!(gap_of(&blocks, &root("g1", false).unwrap()), Some(Gap::Root(1)));
        assert_eq!(gap_of(&blocks, &into("g1", Some(("c", false))).unwrap()), Some(Gap::Member("g1".into(), 1)));
        assert_eq!(gap_of(&blocks, &into("g1", None).unwrap()), Some(Gap::Member("g1".into(), 2)));
        assert_eq!(gap_of(&blocks, &into("g2", None).unwrap()), None, "折叠的分组不让空隙");
        assert_eq!(gap_of(&blocks, &Target::Merge("a".into())), None);
        folded.folded = false;
        let blocks = [Block::Group(folded)];
        assert_eq!(gap_of(&blocks, &into("g2", Some(("e", true))).unwrap()), Some(Gap::Member("g2".into(), 1)));
    }

    #[test]
    fn dragging_a_project_targets_gaps_card_edges_card_middles_and_group_insides() {
        let blocks = [Block::Card(card("a", 2)), group("g1", vec![card("b", 2), card("c", 2)]), Block::Card(card("d", 2))];
        let placed = place(&blocks, None);
        let span = |k: &str| placed.iter().find(|p| p.key == key(k)).map(|p| p.span).unwrap();
        let at = |y: f32| target_at(&blocks, &placed, &key("x"), y);
        let (a, g, b, c, d) = (span("a"), span("g1"), span("b"), span("c"), span("d"));
        // 第一块之上（列表的内边距里）、最后一块下面
        assert_eq!(at(1.0), root("a", false));
        assert_eq!(at(d.bottom() + 5.0), root("d", true));
        // 顶层项目块：上 26% 前、下 26% 后、中间聚合
        assert_eq!(at(a.y + a.h * 0.2), root("a", false));
        assert_eq!(at(a.y + a.h * 0.8), root("a", true));
        assert_eq!(at(a.y + a.h * 0.5), Some(Target::Merge("a".into())));
        // 两块之间的槽沟里：放在后一块前面
        assert_eq!(at(a.bottom() + 1.0), root("g1", false));
        // 分组头的上沿一小段：放在分组前面；其余地方放进组末；托盘里按组内项目块的上下半，托盘的缝和下内边距里算放在前一张之后
        assert_eq!(at(g.y + 1.0), root("g1", false));
        assert_eq!(at(g.y + GROUP_FOLDED_H * MERGE_EDGE + 1.0), into("g1", None));
        assert_eq!(at(g.y + GROUP_FOLDED_H - 2.0), into("g1", None));
        assert_eq!(at(b.y + 2.0), into("g1", Some(("b", false))));
        assert_eq!(at(b.y + b.h * 0.7), into("g1", Some(("b", true))));
        assert_eq!(at(b.bottom() + 2.0), into("g1", Some(("c", false))));
        assert_eq!(at(c.bottom() - 2.0), into("g1", Some(("c", true))));
        assert_eq!(at(g.bottom() - 2.0), into("g1", Some(("c", true))));
        // 落在被拖的卡片自己身上：放不了
        assert_eq!(target_at(&blocks, &placed, &key("a"), a.y + 10.0), None);
        assert_eq!(target_at(&blocks, &placed, &key("c"), c.y + 10.0), None);
    }

    #[test]
    fn a_project_can_be_dropped_on_the_top_level_between_two_neighbouring_groups() {
        let blocks = [group("g1", vec![card("b", 1)]), group("g2", vec![card("c", 1)]), Block::Card(card("d", 1))];
        let placed = place(&blocks, None);
        let span = |k: &str| placed.iter().find(|p| p.key == key(k)).map(|p| p.span).unwrap();
        let (g1, g2) = (span("g1"), span("g2"));
        assert_eq!(g1.bottom() + BLOCK_GAP, g2.y, "两个分组之间隔一道槽沟");
        // 组内的项目和顶层的项目，拖到两个分组之间的槽沟、第二个分组头的上沿：放在两个分组之间
        for dragged in ["b", "d"] {
            let at = |y: f32| target_at(&blocks, &placed, &key(dragged), y);
            for y in [g1.bottom() + BLOCK_GAP / 2.0, g2.y + 2.0] {
                assert_eq!(at(y), root("g2", false), "拖 {dragged}");
                assert_eq!(gap_of(&blocks, &at(y).unwrap()), Some(Gap::Root(1)));
            }
            // 再往下一点是放进第二个分组
            assert_eq!(at(g2.y + GROUP_FOLDED_H / 2.0 + 2.0), into("g2", None), "拖 {dragged}");
        }
        // 第一个分组头的上沿：放在最前面
        assert_eq!(target_at(&blocks, &placed, &key("d"), g1.y + 2.0), root("g1", false));
    }

    #[test]
    fn dragging_a_group_only_reorders_the_top_level_and_a_folded_group_takes_projects_at_its_end() {
        let folded = GroupView { id: "g2".into(), name: String::new(), color: 0, folded: true, cards: vec![card("e", 1)] };
        let blocks = [Block::Card(card("a", 2)), group("g1", vec![card("b", 2)]), Block::Group(folded)];
        let placed = place(&blocks, None);
        let span = |k: &str| placed.iter().find(|p| p.key == key(k)).map(|p| p.span).unwrap();
        let (a, g2) = (span("a"), span("g2"));
        let group_at = |y: f32| target_at(&blocks, &placed, &key("g1"), y);
        assert_eq!(group_at(a.y + a.h * 0.4), root("a", false));
        assert_eq!(group_at(a.y + a.h * 0.6), root("a", true), "分组不和项目聚合");
        assert_eq!(group_at(span("b").y), None, "落在自己身上");
        assert_eq!(group_at(g2.y + g2.h * 0.6), root("g2", true));
        // 折叠的分组整个都算放进它的末尾
        assert_eq!(target_at(&blocks, &placed, &key("a"), g2.y + g2.h * 0.9), into("g2", None));
    }

    #[test]
    fn the_transition_moves_each_block_from_where_it_was_toward_where_it_belongs() {
        let before = place(&[Block::Card(card("a", 1)), Block::Card(card("b", 1))], None);
        let after = place(&[Block::Card(card("b", 1)), Block::Card(card("a", 1))], None);
        let from = spans(&before);
        for (k, want) in [(0.0, &before), (1.0, &after)] {
            let mut now = after.clone();
            tween(&mut now, &from, k);
            for p in &now {
                assert_eq!(Some(p.span), want.iter().find(|w| w.key == p.key).map(|w| w.span), "进度 {k}");
            }
        }
        let mut half = after.clone();
        tween(&mut half, &from, 0.5);
        let (a0, a1) = (from[&key("a")].y, after[1].span.y);
        assert_eq!(half[1].span.y, (a0 + a1) / 2.0);
        // 动画开始时还没有的块直接在排好的位置
        let mut fresh = place(&[Block::Card(card("new", 1))], None);
        tween(&mut fresh, &from, 0.3);
        assert_eq!(fresh[0].span.y, LIST_PAD);
        // 缓动：两端不变，先快后慢
        assert_eq!((ease(0.0), ease(1.0), ease(2.0)), (0.0, 1.0, 1.0));
        assert!(ease(0.2) > 0.6 && ease(0.5) > 0.95);
    }
}
