//! 列表的排法：把 Deckline 的编排（`deck`）和 Orca 的卡片拼成一块块（顶层的项目卡片、分组连同组内的项目卡片），
//! 算出每块在列表内容里的上沿和高度、过渡动画每一步的位置、拖动时插入处让出的空隙和插入线，以及鼠标在哪里松手算放到哪。
//! 只算纵向：块的高度与宽度无关，横向位置由绘制按层级算。不碰窗口，不画。

use std::collections::HashMap;

use crate::deck::{Deck, Item, Key, Target};
use crate::model::Card;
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

impl GroupView {
    /// 组内待确认的行数
    pub fn confirm(&self) -> usize {
        self.cards.iter().map(|c| c.confirm).sum()
    }

    /// 组内完成未看的行数
    pub fn unseen(&self) -> usize {
        self.cards.iter().map(|c| c.unseen).sum()
    }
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

/// 一张卡片的高：项目头（含下边线），展开时再加通用对话栏（筛选时可能没有）和各行；最后一行的下边线就是卡片的下边线
pub fn card_h(c: &Card) -> f32 {
    CARD_FOLDED_H + if c.folded { 0.0 } else { bar_h(c) + c.rows.len() as f32 * ROW_H }
}

/// 卡片里通用对话栏占的高：筛掉了的是 0
pub fn bar_h(c: &Card) -> f32 {
    if c.bar.is_some() { BAR_H } else { 0.0 }
}

/// 卡片折叠时的高：只有项目头（它的下边线就是卡片的下边线）
pub const CARD_FOLDED_H: f32 = HEAD_H;

/// 比折叠时高出这么多才算展开着：过渡动画停在终点时的浮点误差不算
pub const OPEN_SLACK: f32 = 0.5;

/// 分组折叠时的高：只有分组头
pub const GROUP_FOLDED_H: f32 = HEAD_H;

/// 排出每一块的位置，按画的先后：顶层的块一块紧接一块（块之间只有细线，没有间距）；分组后面紧跟它的各张卡片。
/// 组内卡片总按展开的分组排（折叠的分组只露出分组头，卡片被它裁掉；展开、折叠的动画就是把裁的高度慢慢放开、收起），
/// 折叠的卡片同样只有项目头的高，它的行被卡片裁掉。`gap` 处多让出一段空隙
pub fn place(blocks: &[Block], gap: Option<&Gap>) -> Vec<Placed> {
    let mut out = Vec::new();
    let mut y = 0.0;
    for (i, b) in blocks.iter().enumerate() {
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
                let mut m = y + HEAD_H;
                for (k, c) in g.cards.iter().enumerate() {
                    if opens(k) {
                        m += INSERT_GAP;
                    }
                    out.push(Placed { key: Key::Project(c.id.clone()), group: Some(g.id.clone()), span: Span { y: m, h: card_h(c) } });
                    m += card_h(c);
                }
                if opens(g.cards.len()) {
                    m += INSERT_GAP;
                }
                let h = if g.folded { GROUP_FOLDED_H } else { m - y };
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

/// 插入线在哪：纵坐标（空隙的正中，内容坐标）和它在不在分组里（在的话横向按组内卡片）。`placed` 是让出了这个空隙的排法
pub fn line_at(placed: &[Placed], gap: &Gap) -> Option<(f32, bool)> {
    match gap {
        Gap::Root(i) => {
            let tops: Vec<&Placed> = placed.iter().filter(|p| p.group.is_none()).collect();
            let y = match tops.get(*i) {
                Some(next) => next.span.y - INSERT_GAP / 2.0,
                None => tops.last()?.span.bottom(),
            };
            Some((y, false))
        }
        Gap::Member(group, k) => {
            let members: Vec<&Placed> = placed.iter().filter(|p| p.group.as_deref() == Some(group)).collect();
            let y = match members.get(*k) {
                Some(next) => next.span.y - INSERT_GAP / 2.0,
                None => members.last()?.span.bottom() + INSERT_GAP / 2.0,
            };
            Some((y, true))
        }
    }
}

/// 拖着 `dragged` 时，鼠标在内容坐标 `y` 处松手会放到哪；放不了（在被拖的那一块自己身上）时为空。`placed` 是不让空隙、不带动画的排法
/// （各块、组内各卡片紧挨着）。拖分组：只在顶层换位置，落在一块的上半算放在它前面，下半算后面。拖项目：
/// 顶层项目卡片的上、下 26% 算放在它前、后，中间算和它聚合成新分组；分组头的上 26% 算放在这个分组前面（两个分组紧挨着时，
/// 放到它们之间的顶层只有这里），分组头的其余地方（和折叠的分组）算放进这个分组的末尾，托盘里落在组内卡片的上半、下半算放在它前、后；
/// 最后一块下面算放在顶层最后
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
            Block::Group(_) if y < span.y + HEAD_H * MERGE_EDGE => root(false),
            Block::Group(g) => in_group(g, placed, dragged, y, span),
        };
    }
    Some(Target::Root { anchor: last.key.clone(), after: true })
}

/// 拖着项目落在分组 `g`（占 `span`）里：放进它的哪里（见 `target_at`）
fn in_group(g: &GroupView, placed: &[Placed], dragged: &Key, y: f32, span: Span) -> Option<Target> {
    let into = |anchor: Option<(String, bool)>| Some(Target::Into { group: g.id.clone(), anchor });
    if g.folded || y < span.y + HEAD_H {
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
    fn blocks_stack_edge_to_edge_and_group_members_sit_under_the_group_head() {
        let blocks = [Block::Card(card("a", 2)), group("g1", vec![card("b", 1), card("c", 0)]), Block::Card(card("d", 0))];
        let placed = place(&blocks, None);
        let at = |k: &str| placed.iter().find(|p| p.key == key(k)).map(|p| p.span).unwrap();
        let a = Span { y: 0.0, h: HEAD_H + 2.0 * ROW_H };
        assert_eq!(at("a"), a);
        let g = at("g1");
        assert_eq!(g.y, a.bottom());
        let b = at("b");
        assert_eq!(b, Span { y: g.y + HEAD_H, h: card_h(&card("b", 1)) });
        let c = at("c");
        assert_eq!(c.y, b.bottom());
        assert_eq!(g.h, c.bottom() - g.y);
        assert_eq!(at("d").y, g.bottom());
        assert_eq!(content_height(&placed), at("d").bottom() + LIST_PAD_BOTTOM);
        assert_eq!(content_height(&[]), 0.0);
        // 组内卡片记着分组，顶层的没有
        assert_eq!(placed.iter().map(|p| p.group.as_deref()).collect::<Vec<_>>(), [None, None, Some("g1"), Some("g1"), None]);
    }

    #[test]
    fn folded_cards_and_groups_keep_only_their_heads() {
        let mut a = card("a", 3);
        a.folded = true;
        assert_eq!(card_h(&a), HEAD_H);
        let blocks = [Block::Group(GroupView { id: "g1".into(), name: String::new(), color: 0, folded: true, cards: vec![card("b", 2)] }), Block::Card(card("c", 0))];
        let placed = place(&blocks, None);
        assert_eq!(placed[0].span.h, GROUP_FOLDED_H);
        // 折叠的分组里，卡片照展开时的位置排，由分组裁掉
        assert_eq!(placed[1].span.y, placed[0].span.y + HEAD_H);
        assert_eq!(placed[2].span.y, placed[0].span.bottom());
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
        // 第一块之前、最后一块之后
        let first = place(&blocks, Some(&Gap::Root(0)));
        assert_eq!(line_at(&first, &Gap::Root(0)), Some((INSERT_GAP / 2.0, false)));
        assert_eq!(line_at(&plain, &Gap::Root(3)), Some((plain[4].span.bottom(), false)));
        // 组内第 1 张之前：c 和后面的都下移，分组变高
        let inside = place(&blocks, Some(&Gap::Member("g1".into(), 1)));
        assert_eq!((y(&inside, "b"), y(&inside, "c"), y(&inside, "d")), (y(&plain, "b"), y(&plain, "c") + INSERT_GAP, y(&plain, "d") + INSERT_GAP));
        let b_bottom = inside[2].span.bottom();
        assert_eq!(line_at(&inside, &Gap::Member("g1".into(), 1)), Some(((b_bottom + y(&inside, "c")) / 2.0, true)));
        // 组末
        let end = place(&blocks, Some(&Gap::Member("g1".into(), 2)));
        assert_eq!(line_at(&end, &Gap::Member("g1".into(), 2)), Some((end[3].span.bottom() + INSERT_GAP / 2.0, true)));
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
        // 各块紧挨着：第一块的最上面，最后一块下面
        assert_eq!(at(1.0), root("a", false));
        assert_eq!(at(d.bottom() + 5.0), root("d", true));
        // 顶层卡片：上 26% 前、下 26% 后、中间聚合
        assert_eq!(at(a.y + a.h * 0.2), root("a", false));
        assert_eq!(at(a.y + a.h * 0.8), root("a", true));
        assert_eq!(at(a.y + a.h * 0.5), Some(Target::Merge("a".into())));
        // 分组头的上沿一小段（紧接在上一块下面）：放在分组前面；其余地方放进组末；托盘里按组内卡片的上下半
        assert_eq!(at(a.bottom() + 1.0), root("g1", false));
        assert_eq!(at(g.y + HEAD_H * MERGE_EDGE + 1.0), into("g1", None));
        assert_eq!(at(g.y + HEAD_H - 2.0), into("g1", None));
        assert_eq!(at(b.y + 2.0), into("g1", Some(("b", false))));
        assert_eq!(at(b.y + b.h * 0.7), into("g1", Some(("b", true))));
        assert_eq!(at(b.bottom() + 2.0), into("g1", Some(("c", false))));
        assert_eq!(at(c.bottom() - 2.0), into("g1", Some(("c", true))));
        assert_eq!(c.bottom(), g.bottom());
        // 落在被拖的卡片自己身上：放不了
        assert_eq!(target_at(&blocks, &placed, &key("a"), a.y + 10.0), None);
        assert_eq!(target_at(&blocks, &placed, &key("c"), c.y + 10.0), None);
    }

    #[test]
    fn a_project_can_be_dropped_on_the_top_level_between_two_groups_that_touch() {
        let blocks = [group("g1", vec![card("b", 1)]), group("g2", vec![card("c", 1)]), Block::Card(card("d", 1))];
        let placed = place(&blocks, None);
        let span = |k: &str| placed.iter().find(|p| p.key == key(k)).map(|p| p.span).unwrap();
        let (g1, g2) = (span("g1"), span("g2"));
        assert_eq!(g1.bottom(), g2.y, "两个分组紧挨着");
        // 组内的项目和顶层的项目，拖到第二个分组头的上沿：放在两个分组之间
        for dragged in ["b", "d"] {
            let at = |y: f32| target_at(&blocks, &placed, &key(dragged), y);
            assert_eq!(at(g2.y + 2.0), root("g2", false), "拖 {dragged}");
            assert_eq!(gap_of(&blocks, &at(g2.y + 2.0).unwrap()), Some(Gap::Root(1)));
            // 再往下一点是放进第二个分组
            assert_eq!(at(g2.y + HEAD_H / 2.0), into("g2", None), "拖 {dragged}");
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
        assert_eq!(fresh[0].span.y, 0.0);
        // 缓动：两端不变，先快后慢
        assert_eq!((ease(0.0), ease(1.0), ease(2.0)), (0.0, 1.0, 1.0));
        assert!(ease(0.2) > 0.6 && ease(0.5) > 0.95);
    }
}
