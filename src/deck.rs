//! Deckline 自己的项目编排：顶层项目和分组的先后，每个分组的名字、颜色、折叠和组内项目的先后，以及折叠着的项目卡片。
//! 和 Orca 的项目分组各管各的：只记在本地设置里，从不写 Orca。项目按 Orca 的项目编号记；
//! Orca 暂时没报的项目留在原位，只是不显示，回来时还在老地方；Orca 里新出现的项目排到顶层末尾。
//! 设置文件里的写法（每行一个键和值，竖线隔开，按先后排）：`project|项目编号` 是顶层的一个项目；
//! `group|分组编号|颜色|折叠|名字` 是顶层的一个分组（颜色 0–3，折叠 1 或 0，名字放最后，里面可以有竖线），
//! 紧跟着的 `member|项目编号` 是它的组内项目；`fold|项目编号` 是折叠着的项目卡片。键名和值的写法发布后不再改。
//! 这里只做数据和这几行的读写，不碰窗口。

use crate::config::tr;
use crate::theme::GROUP_COLORS;

/// 列表里一块的身份：一个项目（Orca 项目编号）或一个分组（分组编号）
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Project(String),
    Group(String),
}

/// 一个分组
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// 色条颜色的编号，小于 `GROUP_COLORS`
    pub color: u8,
    pub folded: bool,
    /// 组内项目，按先后
    pub members: Vec<String>,
}

/// 顶层的一个条目
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Project(String),
    Group(Group),
}

impl Item {
    /// 这个条目的身份
    pub fn key(&self) -> Key {
        match self {
            Item::Project(id) => Key::Project(id.clone()),
            Item::Group(g) => Key::Group(g.id.clone()),
        }
    }
}

/// 整份编排
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deck {
    /// 顶层条目，按先后
    pub items: Vec<Item>,
    /// 折叠着的项目卡片
    pub folded: Vec<String>,
}

/// 拖动一个项目松手时放到哪
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// 顶层：放在条目 `anchor` 的前面（`after` 为假）或后面
    Root { anchor: Key, after: bool },
    /// 放进分组 `group`：在组内项目 `anchor` 的前面或后面；`anchor` 为空时放到组末
    Into { group: String, anchor: Option<(String, bool)> },
    /// 和顶层项目（编号）聚合成一个新分组
    Merge(String),
}

impl Deck {
    /// 项目 `id` 在不在编排里（顶层或任何分组里）
    pub fn has(&self, id: &str) -> bool {
        self.items.iter().any(|it| match it {
            Item::Project(p) => p == id,
            Item::Group(g) => g.members.iter().any(|m| m == id),
        })
    }

    /// 项目 `id` 所在分组的编号；在顶层或不在编排里时为空
    pub fn group_of(&self, id: &str) -> Option<&str> {
        self.items.iter().find_map(|it| match it {
            Item::Group(g) if g.members.iter().any(|m| m == id) => Some(g.id.as_str()),
            _ => None,
        })
    }

    /// 顶层条目 `key` 排在第几
    fn index_of(&self, key: &Key) -> Option<usize> {
        self.items.iter().position(|it| it.key() == *key)
    }

    /// 分组 `id`，可以改
    fn group_mut(&mut self, id: &str) -> Option<&mut Group> {
        self.items.iter_mut().find_map(|it| match it {
            Item::Group(g) if g.id == id => Some(g),
            _ => None,
        })
    }

    /// Orca 报来的项目（`present`，按 Orca 的顺序）里编排中还没有的，依次排到顶层末尾；有新加的返回真
    pub fn adopt(&mut self, present: &[&str]) -> bool {
        let mut added = false;
        for id in present {
            if !self.has(id) {
                self.items.push(Item::Project(id.to_string()));
                added = true;
            }
        }
        added
    }

    /// 把项目 `id` 从它所在的地方拿掉（空了的分组先留着）
    fn take(&mut self, id: &str) {
        self.items.retain(|it| !matches!(it, Item::Project(p) if p == id));
        for it in &mut self.items {
            if let Item::Group(g) = it {
                g.members.retain(|m| m != id);
            }
        }
    }

    /// 去掉一个项目都没有了的分组
    fn prune(&mut self) {
        self.items.retain(|it| !matches!(it, Item::Group(g) if g.members.is_empty()));
    }

    /// 新分组的编号：`g` 加一个比现有分组都大的数
    fn fresh_id(&self) -> String {
        let n = self.groups().filter_map(|g| g.id.strip_prefix('g')?.parse::<u32>().ok()).max().unwrap_or(0);
        format!("g{}", n + 1)
    }

    /// 新分组的名字：`base` 加一个序号（分组数加一起，和已有分组重名就往上加）
    fn fresh_name(&self, base: &str) -> String {
        let mut n = self.groups().count() + 1;
        while self.groups().any(|g| g.name == format!("{base} {n}")) {
            n += 1;
        }
        format!("{base} {n}")
    }

    /// 新分组的颜色：现有分组没用到的第一种；都用到了就按分组数轮
    fn fresh_color(&self) -> u8 {
        (0..GROUP_COLORS).find(|c| !self.groups().any(|g| g.color == *c)).unwrap_or((self.groups().count() % GROUP_COLORS as usize) as u8)
    }

    /// 全部分组
    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.items.iter().filter_map(|it| if let Item::Group(g) = it { Some(g) } else { None })
    }

    /// 把项目 `id` 放到 `to`；拖出后空了的分组随之去掉。放进分组时那个分组展开。
    /// 和自己聚合、放在自己前后、目标已不在：什么都不变。编排变了返回真
    pub fn move_project(&mut self, id: &str, to: &Target) -> bool {
        if !self.has(id) {
            return false;
        }
        // 放到组内项目上的「聚合」就是放进它的分组
        let to = match to {
            Target::Merge(dst) => match self.group_of(dst) {
                Some(g) => Target::Into { group: g.to_string(), anchor: None },
                None => to.clone(),
            },
            _ => to.clone(),
        };
        let itself = match &to {
            Target::Root { anchor: Key::Project(a), .. } | Target::Merge(a) | Target::Into { anchor: Some((a, _)), .. } => a == id,
            _ => false,
        };
        if itself {
            return false;
        }
        let before = self.clone();
        self.take(id);
        let placed = match to {
            Target::Root { anchor, after } => self.index_of(&anchor).map(|i| self.items.insert(i + after as usize, Item::Project(id.to_string()))).is_some(),
            Target::Into { group, anchor } => match self.group_mut(&group) {
                Some(g) => {
                    let at = anchor.and_then(|(a, after)| g.members.iter().position(|m| *m == a).map(|i| i + after as usize)).unwrap_or(g.members.len());
                    g.members.insert(at, id.to_string());
                    g.folded = false;
                    true
                }
                None => false,
            },
            Target::Merge(dst) => match self.index_of(&Key::Project(dst.clone())) {
                Some(i) => {
                    let group = Group { id: self.fresh_id(), name: self.fresh_name(tr("聚合分组", "Group")), color: self.fresh_color(), folded: false, members: vec![dst, id.to_string()] };
                    self.items[i] = Item::Group(group);
                    true
                }
                None => false,
            },
        };
        if !placed {
            *self = before;
            return false;
        }
        self.prune();
        *self != before
    }

    /// 把分组 `id` 挪到顶层条目 `anchor` 的前面或后面；编排变了返回真
    pub fn move_group(&mut self, id: &str, anchor: &Key, after: bool) -> bool {
        let Some(from) = self.index_of(&Key::Group(id.to_string())) else { return false };
        if *anchor == Key::Group(id.to_string()) {
            return false;
        }
        let before = self.clone();
        let item = self.items.remove(from);
        let Some(i) = self.index_of(anchor) else {
            *self = before;
            return false;
        };
        self.items.insert(i + after as usize, item);
        *self != before
    }

    /// 把拖着的 `key` 放到 `to`：项目可以放到任何落点，分组只能在顶层换位置。编排变了返回真
    pub fn put(&mut self, key: &Key, to: &Target) -> bool {
        match (key, to) {
            (Key::Project(id), _) => self.move_project(id, to),
            (Key::Group(id), Target::Root { anchor, after }) => self.move_group(id, anchor, *after),
            (Key::Group(_), _) => false,
        }
    }

    /// 解散分组 `id`：组内项目按原先后回到顶层，就放在分组原来的位置；有这个分组返回真
    pub fn split(&mut self, id: &str) -> bool {
        let Some(i) = self.index_of(&Key::Group(id.to_string())) else { return false };
        let Item::Group(g) = self.items.remove(i) else { return false };
        for (k, m) in g.members.into_iter().enumerate() {
            self.items.insert(i + k, Item::Project(m));
        }
        true
    }

    /// 把项目 `id` 移出它的分组，放在那个分组后面；分组空了就去掉。项目在分组里返回真
    pub fn ungroup(&mut self, id: &str) -> bool {
        let Some(group) = self.group_of(id).map(String::from) else { return false };
        self.take(id);
        let i = self.index_of(&Key::Group(group)).unwrap_or(self.items.len());
        self.items.insert((i + 1).min(self.items.len()), Item::Project(id.to_string()));
        self.prune();
        true
    }

    /// 顶栏的「新建分组」：顶层第一个显示着（`shown`）的项目原地变成只有它的一个新分组；返回新分组的编号，
    /// 所有显示着的项目都已在分组里时为空
    pub fn new_group(&mut self, shown: &dyn Fn(&str) -> bool) -> Option<String> {
        let i = self.items.iter().position(|it| matches!(it, Item::Project(p) if shown(p)))?;
        let Item::Project(first) = self.items[i].clone() else { return None };
        let id = self.fresh_id();
        let group = Group { id: id.clone(), name: self.fresh_name(tr("新建分组", "New group")), color: self.fresh_color(), folded: false, members: vec![first] };
        self.items[i] = Item::Group(group);
        Some(id)
    }

    /// 这一块折叠着没有
    #[cfg(test)]
    pub fn is_folded(&self, key: &Key) -> bool {
        match key {
            Key::Project(id) => self.folded.contains(id),
            Key::Group(id) => self.groups().any(|g| g.id == *id && g.folded),
        }
    }

    /// 折叠或展开这一块（项目卡片或分组）；分组不在时什么都不变。变了返回真
    pub fn toggle(&mut self, key: &Key) -> bool {
        match key {
            Key::Project(id) => {
                if let Some(i) = self.folded.iter().position(|f| f == id) {
                    self.folded.remove(i);
                } else {
                    self.folded.push(id.clone());
                }
                true
            }
            Key::Group(id) => self.group_mut(id).map(|g| g.folded = !g.folded).is_some(),
        }
    }

    /// 给分组 `id` 改名：去掉首尾空白和换行，空名字不改；名字真的变了返回真
    pub fn rename(&mut self, id: &str, name: &str) -> bool {
        let name: String = name.chars().filter(|c| *c != '\r' && *c != '\n').collect::<String>().trim().to_string();
        match self.group_mut(id) {
            Some(g) if !name.is_empty() && g.name != name => {
                g.name = name;
                true
            }
            _ => false,
        }
    }

    /// 读设置文件里属于编排的一行（键 `key`、值 `value`）；不是编排的键返回假。`current` 记着最近一个分组行，
    /// 后面的组内项目行归它；顶层项目行之后的组内项目行不归任何分组，跳过。重复的项目、分组编号只认第一次
    pub fn read(&mut self, key: &str, value: &str, current: &mut Option<usize>) -> bool {
        match key {
            "project" => {
                *current = None;
                if !value.is_empty() && !self.has(value) {
                    self.items.push(Item::Project(value.to_string()));
                }
            }
            "group" => {
                *current = None;
                let mut parts = value.splitn(4, '|');
                let (Some(id), Some(color), Some(folded), Some(name)) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return true };
                if id.is_empty() || self.groups().any(|g| g.id == id) {
                    return true;
                }
                let color = color.parse::<u8>().ok().filter(|c| *c < GROUP_COLORS).unwrap_or(0);
                self.items.push(Item::Group(Group { id: id.into(), name: name.into(), color, folded: folded == "1", members: Vec::new() }));
                *current = Some(self.items.len() - 1);
            }
            "member" => {
                if !value.is_empty() && !self.has(value)
                    && let Some(Item::Group(g)) = current.and_then(|i| self.items.get_mut(i))
                {
                    g.members.push(value.to_string());
                }
            }
            "fold" => {
                if !value.is_empty() && !self.folded.iter().any(|f| f == value) {
                    self.folded.push(value.to_string());
                }
            }
            _ => return false,
        }
        true
    }

    /// 读完以后：去掉没有组内项目的分组
    pub fn finish_reading(&mut self) {
        self.prune();
    }

    /// 写成设置文件里的那几行；用 `read` 一行行读回来（再 `finish_reading`）与原来相等
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for it in &self.items {
            match it {
                Item::Project(id) => s += &format!("project|{id}\n"),
                Item::Group(g) => {
                    s += &format!("group|{}|{}|{}|{}\n", g.id, g.color, g.folded as u8, g.name);
                    for m in &g.members {
                        s += &format!("member|{m}\n");
                    }
                }
            }
        }
        for id in &self.folded {
            s += &format!("fold|{id}\n");
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: &str) -> Item {
        Item::Project(id.into())
    }

    fn g(id: &str, members: &[&str]) -> Item {
        Item::Group(Group { id: id.into(), name: format!("name-{id}"), color: 0, folded: false, members: members.iter().map(|m| m.to_string()).collect() })
    }

    fn deck(items: Vec<Item>) -> Deck {
        Deck { items, folded: Vec::new() }
    }

    /// 编排的样子：顶层项目写编号，分组写成「编号[组内项目,…]」
    fn shape(d: &Deck) -> Vec<String> {
        d.items
            .iter()
            .map(|it| match it {
                Item::Project(id) => id.clone(),
                Item::Group(g) => format!("{}[{}]", g.id, g.members.join(",")),
            })
            .collect()
    }

    fn root(anchor: &str, after: bool) -> Target {
        let anchor = if anchor.starts_with('g') { Key::Group(anchor.into()) } else { Key::Project(anchor.into()) };
        Target::Root { anchor, after }
    }

    #[test]
    fn new_projects_from_orca_go_to_the_end_of_the_top_level_and_known_ones_stay_put() {
        let mut d = deck(vec![p("b"), g("g1", &["a"])]);
        assert!(d.adopt(&["a", "c", "b", "d"]));
        assert_eq!(shape(&d), ["b", "g1[a]", "c", "d"]);
        assert!(!d.adopt(&["d", "c"]), "都已在编排里");
        // 一开始什么都没有：照 Orca 的顺序平铺
        let mut empty = Deck::default();
        empty.adopt(&["x", "y"]);
        assert_eq!(shape(&empty), ["x", "y"]);
    }

    #[test]
    fn a_project_moves_before_or_after_a_top_level_item() {
        let mut d = deck(vec![p("a"), p("b"), g("g1", &["c", "d"]), p("e")]);
        assert!(d.move_project("a", &root("e", true)));
        assert_eq!(shape(&d), ["b", "g1[c,d]", "e", "a"]);
        assert!(d.move_project("a", &root("g1", false)));
        assert_eq!(shape(&d), ["b", "a", "g1[c,d]", "e"]);
        // 从分组里拖到顶层
        assert!(d.move_project("c", &root("b", false)));
        assert_eq!(shape(&d), ["c", "b", "a", "g1[d]", "e"]);
        // 放在自己前后、放在原处：不变
        assert!(!d.move_project("b", &root("b", true)));
        assert!(!d.move_project("b", &root("a", false)));
        assert_eq!(shape(&d), ["c", "b", "a", "g1[d]", "e"]);
    }

    #[test]
    fn dropping_a_project_onto_another_top_level_project_makes_a_new_group_in_its_place() {
        let mut d = deck(vec![p("a"), p("b"), p("c")]);
        assert!(d.move_project("c", &Target::Merge("a".into())));
        assert_eq!(shape(&d), ["g1[a,c]", "b"]);
        let Item::Group(first) = &d.items[0] else { panic!() };
        assert_eq!((first.name.as_str(), first.color, first.folded), (format!("{} 1", tr("聚合分组", "Group")).as_str(), 0, false));
        // 第二个分组：编号、名字往上加，颜色取没用过的
        assert!(d.move_project("b", &Target::Merge("c".into())), "放到组内项目上就是放进它的分组");
        assert_eq!(shape(&d), ["g1[a,c,b]"]);
        let mut d = deck(vec![g("g1", &["a"]), p("b"), p("c")]);
        assert!(d.move_project("c", &Target::Merge("b".into())));
        let Item::Group(second) = &d.items[1] else { panic!() };
        assert_eq!((second.id.as_str(), second.color), ("g2", 1));
        assert!(second.name.ends_with(" 2"));
        // 和自己聚合：不变
        assert!(!d.move_project("a", &Target::Merge("a".into())));
    }

    #[test]
    fn a_project_moves_into_a_group_at_a_place_or_at_its_end_and_the_group_unfolds() {
        let mut d = deck(vec![p("a"), g("g1", &["b", "c"]), p("d")]);
        if let Item::Group(g) = &mut d.items[1] {
            g.folded = true;
        }
        assert!(d.move_project("a", &Target::Into { group: "g1".into(), anchor: None }));
        assert_eq!(shape(&d), ["g1[b,c,a]", "d"]);
        assert!(!d.is_folded(&Key::Group("g1".into())), "放进去以后展开");
        assert!(d.move_project("d", &Target::Into { group: "g1".into(), anchor: Some(("b".into(), true)) }));
        assert_eq!(shape(&d), ["g1[b,d,c,a]"]);
        // 组内换位置
        assert!(d.move_project("a", &Target::Into { group: "g1".into(), anchor: Some(("b".into(), false)) }));
        assert_eq!(shape(&d), ["g1[a,b,d,c]"]);
        // 分组已经不在：不变
        assert!(!d.move_project("a", &Target::Into { group: "g9".into(), anchor: None }));
        assert_eq!(shape(&d), ["g1[a,b,d,c]"]);
    }

    #[test]
    fn a_group_emptied_by_a_drag_goes_away() {
        let mut d = deck(vec![g("g1", &["a"]), p("b")]);
        // 唯一的组内项目拖到分组前面：分组没了，项目在分组原来的位置
        assert!(d.move_project("a", &root("g1", false)));
        assert_eq!(shape(&d), ["a", "b"]);
        let mut d = deck(vec![g("g1", &["a"]), g("g2", &["b"])]);
        assert!(d.move_project("a", &Target::Into { group: "g2".into(), anchor: None }));
        assert_eq!(shape(&d), ["g2[b,a]"]);
        // 唯一的组内项目放回自己的分组：不变
        let mut d = deck(vec![g("g1", &["a"])]);
        assert!(!d.move_project("a", &Target::Into { group: "g1".into(), anchor: None }));
        assert_eq!(shape(&d), ["g1[a]"]);
    }

    #[test]
    fn groups_move_among_top_level_items() {
        let mut d = deck(vec![p("a"), g("g1", &["b"]), p("c"), g("g2", &["d"])]);
        assert!(d.move_group("g2", &Key::Project("a".into()), false));
        assert_eq!(shape(&d), ["g2[d]", "a", "g1[b]", "c"]);
        assert!(d.move_group("g2", &Key::Group("g1".into()), true));
        assert_eq!(shape(&d), ["a", "g1[b]", "g2[d]", "c"]);
        assert!(!d.move_group("g2", &Key::Group("g2".into()), true));
        assert!(!d.move_group("g2", &Key::Group("g1".into()), true), "已经在那里");
    }

    #[test]
    fn a_dragged_project_goes_anywhere_and_a_dragged_group_only_among_top_level_items() {
        let mut d = deck(vec![p("a"), g("g1", &["b"]), p("c")]);
        assert!(d.put(&Key::Project("a".into()), &Target::Into { group: "g1".into(), anchor: None }));
        assert_eq!(shape(&d), ["g1[b,a]", "c"]);
        assert!(d.put(&Key::Group("g1".into()), &root("c", true)));
        assert_eq!(shape(&d), ["c", "g1[b,a]"]);
        // 分组不能放进分组，也不能和项目聚合
        assert!(!d.put(&Key::Group("g1".into()), &Target::Merge("c".into())));
        assert!(!d.put(&Key::Group("g1".into()), &Target::Into { group: "g1".into(), anchor: None }));
        assert_eq!(shape(&d), ["c", "g1[b,a]"]);
    }

    #[test]
    fn split_puts_the_members_back_in_the_groups_place_and_ungroup_puts_one_after_the_group() {
        let mut d = deck(vec![p("a"), g("g1", &["b", "c", "d"]), p("e")]);
        assert!(d.ungroup("c"));
        assert_eq!(shape(&d), ["a", "g1[b,d]", "c", "e"]);
        assert!(d.split("g1"));
        assert_eq!(shape(&d), ["a", "b", "d", "c", "e"]);
        assert!(!d.split("g1") && !d.ungroup("a"));
        // 移出最后一个项目：分组随之去掉
        let mut d = deck(vec![g("g1", &["a"]), p("b")]);
        assert!(d.ungroup("a"));
        assert_eq!(shape(&d), ["a", "b"]);
    }

    #[test]
    fn new_group_takes_the_first_shown_top_level_project_in_its_place() {
        let mut d = deck(vec![g("g1", &["a"]), p("gone"), p("b"), p("c")]);
        let shown = |id: &str| id != "gone";
        let id = d.new_group(&shown);
        assert_eq!(id.as_deref(), Some("g2"));
        assert_eq!(shape(&d), ["g1[a]", "gone", "g2[b]", "c"]);
        let Item::Group(made) = &d.items[2] else { panic!() };
        assert_eq!(made.name, format!("{} 2", tr("新建分组", "New group")));
        d.new_group(&shown);
        assert_eq!(d.new_group(&shown), None, "显示着的项目都在分组里");
    }

    #[test]
    fn folding_toggles_cards_and_groups_and_rename_keeps_a_clean_non_empty_name() {
        let mut d = deck(vec![p("a"), g("g1", &["b"])]);
        for key in [Key::Project("a".into()), Key::Group("g1".into())] {
            assert!(d.toggle(&key) && d.is_folded(&key));
            assert!(d.toggle(&key) && !d.is_folded(&key));
        }
        assert!(!d.toggle(&Key::Group("g9".into())));
        assert!(d.rename("g1", "  游戏项目\r\n "));
        let Item::Group(group) = &d.items[1] else { panic!() };
        assert_eq!(group.name, "游戏项目");
        assert!(!d.rename("g1", "   "), "空名字不改");
        assert!(!d.rename("g1", "游戏项目"), "没变");
        assert!(!d.rename("g9", "x"));
    }

    /// 一行行读回来
    fn read_back(text: &str) -> Deck {
        let mut d = Deck::default();
        let mut current = None;
        for line in text.lines() {
            let (key, value) = line.split_once('|').unwrap();
            assert!(d.read(key, value, &mut current), "{line}");
        }
        d.finish_reading();
        d
    }

    #[test]
    fn the_arrangement_is_written_as_lines_and_read_back_the_same() {
        let mut d = deck(vec![p("a"), g("g1", &["b", "c"]), p("d"), g("g2", &["e"])]);
        if let Item::Group(g) = &mut d.items[3] {
            (g.name, g.color, g.folded) = ("工具 | 脚本".into(), 3, true);
        }
        d.folded = vec!["a".into(), "c".into()];
        let text = d.to_text();
        assert_eq!(
            text,
            "project|a\ngroup|g1|0|0|name-g1\nmember|b\nmember|c\nproject|d\ngroup|g2|3|1|工具 | 脚本\nmember|e\nfold|a\nfold|c\n"
        );
        assert_eq!(read_back(&text), d);
        assert_eq!(read_back(""), Deck::default());
    }

    #[test]
    fn bad_or_repeated_lines_are_skipped() {
        let d = read_back(
            "member|x\nproject|a\nproject|a\ngroup|g1|9|0|坏颜色\nmember|a\nmember|b\nproject|c\nmember|d\ngroup|g1|0|0|重复编号\nmember|e\ngroup|g2\ngroup|g3|0|0|空组\nproject|\nfold|c\nfold|c\n",
        );
        // 组外的组内项目行、重复的项目和分组编号、缺字段的分组行、空编号跳过；颜色越界取 0；没有组内项目的分组去掉
        assert_eq!(shape(&d), ["a", "g1[b]", "c"]);
        let Item::Group(group) = &d.items[1] else { panic!() };
        assert_eq!((group.color, group.name.as_str()), (0, "坏颜色"));
        assert_eq!(d.folded, ["c"]);
        let mut other = Deck::default();
        assert!(!other.read("theme", "dark", &mut None), "不是编排的键");
    }
}
