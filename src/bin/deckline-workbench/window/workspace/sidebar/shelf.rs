//! 只持久化工作台自己的项目编排。项目身份是主工作树目录，不依赖显示名或扫描顺序。
use super::*;

/// 「不常用」分组以中文名保存，只在显示时翻译，切换语言不会另建一组。
pub(super) const TUCKED:&str="不常用";
/// 第一次打开、还没存过设置时照这个选语言：Windows 显示中文或者装了中文键盘的人用中文，其余用英文。
fn knows_chinese()->bool {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    let mut keyboards=[HKL::default();32];
    let n=unsafe { GetKeyboardLayoutList(Some(&mut keyboards)) }.clamp(0,32) as usize;
    // 语言编号的低 10 位是哪种语言，4 是中文，简体繁体都算。
    keyboards[..n].iter().map(|k|k.0 as usize as u16).chain([unsafe { GetUserDefaultUILanguage() }]).any(|id|id & 0x3ff==4)
}

pub(super) fn group_label(name:&str)->&str { if name==TUCKED { crate::language::tr(TUCKED,"Infrequent") } else { name } }
use crate::deck::{Deck,Item,Key,Target as DropTo};
use std::{fs,io};

#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Row { Project(usize), Group(usize) }

#[derive(Clone,Copy,Default,Debug,PartialEq,Eq)]
pub(in crate::window::workspace) enum Reminders { #[default] All, Important, Mute }

#[derive(Default)]
pub(super) struct Shelf {
    pub deck:Deck,
    pub reserved:std::collections::BTreeMap<String,String>,
    pub roots:Vec<PathBuf>,
    pub worktree_root:Option<PathBuf>,
    pub english:bool,
    pub editor:Editor,
    pub extensions:std::collections::BTreeMap<String,Program>,
    pub pins:Vec<String>,
    pub skills:skills::Marks,
    pub aliases:std::collections::BTreeMap<String,String>,
    pub colors:std::collections::BTreeMap<String,usize>,
    pub icons:std::collections::BTreeMap<String,String>,
    /// 用户从侧边栏移除的项目。
    pub hidden:std::collections::BTreeSet<String>,
    pub fixed:usize,
    pub layouts:[splitter::Layout;3],
    pub dock:screens::Dock,
    pub reminders:Reminders,
    /// 自动归档期限（天）。0 为关闭。
    pub archive_days:u8,
    pub silent:bool,
    pub still:bool,
    pub redirect:bool,
    pub permission:Option<Permission>,
    pub questions:[Option<i32>;2],
    pub rows:Vec<Row>,
    pub ids:Vec<String>,
    pub by_id:HashMap<String,usize>,
    file:Option<PathBuf>,
    saved:Option<String>,
    /// 还没有存过设置，是第一次打开。
    pub(super) first:bool,
}

pub(in crate::window) fn extension(value:&str)->Option<String> {
    let value=value.trim();
    let ext=value.strip_prefix('.').unwrap_or(value);
    (!ext.is_empty() && ext.chars().all(|c|c.is_alphanumeric() || matches!(c,'_'|'-'|'+'))).then(||format!(".{}",ext.to_lowercase()))
}

impl Shelf {

    pub fn load() -> Self {
        Self::load_from(settings_path())
    }

    pub(super) fn load_from(file:Option<PathBuf>)->Self {
        let mut shelf=Self { file,..Default::default() };
        if let Some(file)=&shelf.file {
            match fs::read_to_string(file) {
                Ok(text)=>{ shelf.read(&text); shelf.saved=Some(text); }
                Err(e) if e.kind()==io::ErrorKind::NotFound=>{ shelf.first=true; shelf.english=!cfg!(test) && !knows_chinese(); }
                Err(_)=>shelf.file=None,
            }
        }
        // 运行中的旧窗口仍可保存分栏和会话设置。下次启动只接收项目编排，沿用原来的文件锁。
        if let Some(file)=&shelf.file {
            let preset=file.with_extension("preset");
            if let Ok(text)=fs::read_to_string(&preset) && shelf.apply_preset(&text) && shelf.save().is_ok() {
                let _=fs::remove_file(preset);
            }
        }
        if shelf.saved.as_ref().is_some_and(|text|!text.lines().any(|s|s=="roots|2")) { let _=shelf.save(); }
        shelf
    }

    fn apply_preset(&mut self,text:&str)->bool {
        if self.deck.groups().next().is_some() || !self.pins.is_empty() { return false }
        let mut next=Self::default();
        next.read(text);
        // 不丢掉新增加的项目，也不把预设中的权限、窗口位置等带进来。
        if next.deck.groups().next().is_none() { return false }
        for item in &self.deck.items {
            if let Item::Project(id)=item { next.deck.adopt(&[id]); }
        }
        self.deck.items=next.deck.items;
        self.pins=next.pins;
        next.aliases.append(&mut self.aliases);
        self.aliases=next.aliases;
        next.colors.append(&mut self.colors);
        self.colors=next.colors;
        self.icons=next.icons;
        true
    }

    /// 没改过名单时用默认名单，清空后就是没有团队专用技能。
    pub(super) fn team_skills(&self)->Vec<String> {
        self.reserved.get("team_skills").map_or(crate::profile::TEAM_SKILLS,|s|s).split(',').filter_map(crate::profile::skill_name).collect()
    }

    fn read(&mut self,text:&str) {
        let mut group=None;
        for (tag,value) in text.lines().filter_map(|s|s.split_once('|')) {
            // reading_font 是「纯等宽 / 阅读双字体」开关，写入时随保留项保存，读回也必须认。
            if matches!(tag,"theme"|"density"|"clock_tz2"|"font_size"|"reading_font"|"heat_single"|"heat_dual"|"monitor_all"|"team_flow"|"team_last"|"team_skills"|"face"|"open_as"|"new_project"|"mates_of_chat"|"mates_of_cli"|"columns"|"main_side"|"review"|"settings_place") { self.reserved.insert(tag.into(),value.into()); }
            else if tag=="worktree-root" {
                if Path::new(value).is_absolute() && !value.contains('|') { self.worktree_root=Some(value.into()); }
            }
            else if tag=="root" {
                let path=PathBuf::from(value);
                if path.is_absolute() && !self.roots.iter().any(|p|key(p)==key(&path)) { self.roots.push(path); }
            }
            else if tag=="editor" { self.editor=Editor::parse(value).unwrap_or_default(); }
            else if tag=="open-ext" {
                if let Some((ext,path))=value.split_once('|') && let Some(ext)=extension(ext) && let Some(program)=Program::read(path) {
                    self.extensions.insert(ext,program);
                }
            }
            else if tag=="language" { self.english=value=="en"; }
            else if tag=="pin" { self.pins.push(value.to_owned()); }
            else if tag=="hidden" { self.hidden.insert(value.to_owned()); }
            else if tag=="skill-star" { self.skills.stars.insert(value.to_owned()); }
            else if tag=="skill-recent" { self.skills.recent.push(value.to_owned()); }
            else if tag=="skill-file" && let Some((dir,path))=value.split_once('|') {
                self.skills.manual.insert((dir.into(),path.into()));
            }
            else if tag=="dock" { if let Some(d)=screens::Dock::read(value) { self.dock=d; } }
            else if tag=="quiet" && value=="1" { self.reminders=Reminders::Mute; }
            else if tag=="important" && value=="1" && self.reminders!=Reminders::Mute { self.reminders=Reminders::Important; }
            else if tag=="silent" { self.silent=value=="1"; }
            else if tag=="auto-archive" { self.archive_days=value.parse::<u8>().ok().filter(|d|restore::catalog::PERIODS.contains(d)).unwrap_or(0); }
            else if tag=="still" { self.still=value=="1"; }
            else if tag=="redirect" { self.redirect=value=="1"; }
            else if tag=="questions" && let Some((side,width))=value.split_once('|')
                && let Ok(side @ 0..=1)=side.parse::<usize>() && let Ok(width)=width.parse::<i32>()
                && (160..=640).contains(&width.unsigned_abs()) { self.questions[side]=Some(width); }
            else if tag=="new-access" {
                self.permission=match value { "full"=>Some(Permission::Full),"review"=>Some(Permission::Review),"read"=>Some(Permission::Read),_=>None };
            }
            else if tag=="layout" {
                if let Some((i,layout))=splitter::Layout::decode(value) { self.layouts[i]=layout; }
            }
            else if tag=="icon" && let Some((id,icon))=value.split_once('|') && !icon.is_empty() {
                self.icons.insert(id.into(),icon.into());
            }
            else if tag=="color" {
                if let Some((id,value))=value.split_once('|') && let Ok(n)=value.parse::<usize>() && n<view::COLORS.len() {
                    self.colors.insert(id.to_owned(),n);
                }
            } else if tag=="alias" {
                if let Some((id,title))=value.split_once('|') && !title.is_empty() {
                    self.aliases.insert(id.to_owned(),title.to_owned());
                }
            }
            else { self.deck.read(tag,value,&mut group); }
        }
        self.deck.finish_reading();
        // 首次升级沿用用户已经整理过的项目，之后完全以手动目录列表为准。
        if !text.lines().any(|line|line.starts_with("roots|") || line.starts_with("root|")) {
            for item in &self.deck.items {
                let ids=match item { Item::Project(id)=>std::slice::from_ref(id),Item::Group(g)=>g.members.as_slice() };
                self.roots.extend(ids.iter().map(PathBuf::from).filter(|p|p.is_absolute()));
            }
        }
        if !text.lines().any(|s|s=="roots|2") { projects::migrate(&mut self.roots); }
        let mut seen=std::collections::HashSet::new();
        self.pins.retain(|id|self.deck.has(id) && self.deck.group_of(id).is_none() && seen.insert(id.clone()));
    }

    #[cfg(test)]
    pub(super) fn read_for_test(&mut self,text:&str) { self.read(text) }
    #[cfg(test)]
    pub(super) fn text_for_test(&self)->String { self.text() }

    fn text(&self) -> String {
        let mut s=self.deck.to_text();
        s+=&self.dock.line();
        for (key,value) in &self.reserved { s+=&format!("{key}|{value}\n"); }
        s+="roots|2\n";
        if let Some(root)=&self.worktree_root { s+=&format!("worktree-root|{}\n",root.display()); }
        s+=&format!("editor|{}\n",self.editor.key());
        for (ext,program) in &self.extensions { s+=&format!("open-ext|{ext}|{}\n",program.stored()); }
        for root in &self.roots { s+=&format!("root|{}\n",root.display()); }
        s+=if self.english { "language|en\n" } else { "language|zh\n" };
        if self.reminders==Reminders::Mute { s+="quiet|1\n"; }
        if self.silent { s+="silent|1\n"; }
        if self.archive_days>0 { s+=&format!("auto-archive|{}\n",self.archive_days); }
        if self.reminders==Reminders::Important { s+="important|1\n"; }
        if self.still { s+="still|1\n"; }
        if self.redirect { s+="redirect|1\n"; }
        for (side,width) in self.questions.iter().enumerate() {
            if let Some(width)=width { s+=&format!("questions|{side}|{width}\n"); }
        }
        match self.permission {
            Some(Permission::Full)=>s+="new-access|full\n",
            Some(Permission::Review)=>s+="new-access|review\n",
            Some(Permission::Read)=>s+="new-access|read\n",
            _=>{}
        }
        for (i,layout) in self.layouts.iter().enumerate() { s+=&layout.encode(i); }
        for id in &self.pins { s+=&format!("pin|{id}\n"); }
        for id in &self.hidden { s+=&format!("hidden|{id}\n"); }
        for id in &self.skills.stars { s+=&format!("skill-star|{id}\n"); }
        for id in &self.skills.recent { s+=&format!("skill-recent|{id}\n"); }
        for (dir,path) in &self.skills.manual { s+=&format!("skill-file|{dir}|{path}\n"); }
        for (id,title) in &self.aliases { s+=&format!("alias|{id}|{title}\n"); }
        for (id,n) in &self.colors { s+=&format!("color|{id}|{n}\n"); }
        for (id,icon) in &self.icons { s+=&format!("icon|{id}|{icon}\n"); }
        s
    }

    pub fn save(&mut self) -> io::Result<()> {
        let Some(file)=&self.file else { return Err(io::ErrorKind::NotFound.into()) };
        fs::create_dir_all(file.parent().unwrap())?;
        let guard=fs::OpenOptions::new().create(true).truncate(false).write(true).open(file.with_extension("lock"))?;
        guard.try_lock().map_err(io::Error::from)?;
        let current=match fs::read_to_string(file) {
            Ok(text)=>Some(text),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>None,
            Err(e)=>return Err(e),
        };
        if current!=self.saved { return Err(io::ErrorKind::AlreadyExists.into()) }
        let text=self.text();
        let tmp=file.with_extension(format!("{}.tmp",std::process::id()));
        fs::write(&tmp,&text).and_then(|_|fs::rename(&tmp,file)).inspect_err(|_| { let _=fs::remove_file(&tmp); })?;
        self.saved=Some(text);
        Ok(())
    }

    pub fn sync(&mut self,list:&[Project],scanned:bool) {
        self.ids=list.iter().map(|p|key(p.root())).collect();
        self.by_id=self.ids.iter().enumerate().map(|(i,id)|(id.clone(),i)).collect();
        // 首次扫描完成前只有启动目录，可能是子工作树，不能阻止按主目录匹配。
        if scanned { self.deck.adopt(&self.ids.iter().map(String::as_str).collect::<Vec<_>>()); }
    }

    pub fn arrange(&mut self,found:&[usize],searching:bool) {
        self.rows.clear();
        self.fixed=0;
        if searching || self.deck.items.is_empty() {
            self.rows.extend(found.iter().copied().map(Row::Project));
            return
        }
        let index=|id:&String|self.by_id.get(id).copied();
        self.rows.extend(self.pins.iter().filter_map(index).map(Row::Project));
        self.fixed=self.rows.len();
        for (n,item) in self.deck.items.iter().enumerate() {
            match item {
                Item::Project(id)=>if !self.pins.contains(id) && let Some(i)=index(id) { self.rows.push(Row::Project(i)); },
                Item::Group(g)=>{
                    let mut children=g.members.iter().filter_map(index).peekable();
                    if children.peek().is_none() { continue }
                    self.rows.push(Row::Group(n));
                    if !g.folded { self.rows.extend(children.map(Row::Project)); }
                }
            }
        }
        for (i,id) in self.ids.iter().enumerate() {
            if !self.deck.has(id) { self.rows.push(Row::Project(i)); }
        }
    }

    pub fn identity(&self,row:Row) -> Key {
        match row { Row::Project(i)=>Key::Project(self.ids[i].clone()), Row::Group(n)=>self.deck.items[n].key() }
    }

    pub fn group(&self,n:usize) -> &crate::deck::Group {
        let Item::Group(g)=&self.deck.items[n] else { unreachable!() };
        g
    }

    pub fn contains(&self,row:Row,i:usize) -> bool {
        match row { Row::Project(j)=>i==j, Row::Group(n)=>self.group(n).folded && self.group(n).members.contains(&self.ids[i]) }
    }

    pub fn pin(&mut self,id:&str) {
        if self.pins.iter().any(|p|p==id) { self.pins.retain(|p|p!=id); }
        else { self.deck.ungroup(id); self.pins.insert(0,id.into()); }
    }

    pub fn tuck(&mut self,id:&str) -> Option<String> {
        let existing=self.deck.groups().find(|g|g.name==TUCKED).map(|g|g.id.clone());
        self.pins.retain(|p|p!=id);
        let group=if let Some(g)=existing {
            if self.deck.group_of(id)!=Some(g.as_str()) { self.deck.move_project(id,&DropTo::Into { group:g.clone(),anchor:None }); }
            g
        } else {
            self.deck.ungroup(id);
            let g=self.deck.new_group(&|p|p==id)?;
            self.deck.rename(&g,TUCKED);
            if let Some(last)=self.deck.items.last().map(Item::key) { self.deck.move_group(&g,&last,true); }
            g
        };
        let key=Key::Group(group.clone());
        if !self.deck.is_folded(&key) { self.deck.toggle(&key); }
        Some(group)
    }

    pub fn place(&mut self,source:&Key,to:&DropTo) -> bool {
        let unpin=matches!((source,to),(Key::Project(id),DropTo::Root { anchor,.. })
            if self.pins.contains(id) && source!=anchor && self.deck.items.iter().any(|item|item.key()==*anchor));
        if !self.deck.put(source,to) && !unpin { return false }
        if let Key::Project(id)=source { self.pins.retain(|p|p!=id); }
        if let DropTo::Merge(dst)=to { self.pins.retain(|p|p!=dst); }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_and_rules_round_trip() {
        let mut shelf=Shelf::default();
        assert_eq!(shelf.editor,Editor::Code);
        let path=r"C:\Program Files\中文 Typora\Typora.exe";
        shelf.read(&format!("roots|2\neditor|cursor\nopen-ext| MD |{path}\nopen-ext|.rs|bad.exe\nopen-ext|.a|C:\\fake|app.exe\n"));
        let mut copy=Shelf::default();
        copy.read(&shelf.text());
        assert_eq!(copy.editor,Editor::Cursor);
        assert_eq!(copy.extensions.len(),1);
        assert_eq!(copy.extensions[".md"],Program::Exe(path.into()));
        assert_eq!(extension(".Md").as_deref(),Some(".md"));
        for invalid in ["",".","..rs","*.exe","a|b","md\nfoo"] { assert_eq!(extension(invalid),None); }
    }

    #[test]
    fn a_separate_worktree_folder_is_kept_only_when_absolute() {
        let mut s=Shelf::default();
        s.read("roots|2\nroot|D:\\Group\nworktree-root|relative\n");
        assert!(s.worktree_root.is_none() && !s.text().contains("worktree-root|"));
        s.worktree_root=Some(r"D:\工作 树".into());
        let mut copy=Shelf::default();
        copy.read(&s.text());
        assert_eq!(copy.roots,s.roots);
        assert_eq!(copy.worktree_root,s.worktree_root);
    }

    #[test]
    fn folders_and_language_survive_a_restart_and_removing_the_last_root() {
        let file=crate::config::temp_path();
        let mut shelf=Shelf::load_from(Some(file.clone()));
        assert!(shelf.roots.is_empty());
        shelf.roots=vec![PathBuf::from(r"C:\Repositories"),PathBuf::from(r"D:\团队 项目")];
        shelf.english=true;
        shelf.reserved.insert("theme".into(),"paper".into());
        shelf.reserved.insert("font_size".into(),"large".into());
        shelf.save().unwrap();
        let mut reopened=Shelf::load_from(Some(file.clone()));
        assert_eq!(reopened.reserved["theme"],"paper");
        assert_eq!(reopened.reserved["font_size"],"large");
        assert!(reopened.english && reopened.roots==shelf.roots);
        reopened.roots.clear();
        reopened.deck.adopt(&[r"c:\repositories"]);
        reopened.save().unwrap();
        assert!(Shelf::load_from(Some(file.clone())).roots.is_empty());
        fs::remove_file(file.with_extension("lock")).unwrap();
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn project_preset_preserves_live_settings_and_can_be_reorganized() {
        let path=crate::config::temp_path();
        let preset=path.with_extension("preset");
        fs::write(&path,"project|b\nproject|a\nproject|new\nquestions|1|220\nalias|b|旧名\n").unwrap();
        let layout="project|a\npin|a\ngroup|tools|1|1|工具\nmember|b\nicon|a|paw\nicon|tools|code\nalias|b|新名\nnew-access|full\n";
        fs::write(&preset,layout).unwrap();
        let mut s=Shelf::load_from(Some(path.clone()));
        assert!(!preset.exists());
        assert_eq!(s.pins,["a"]);
        assert!(s.deck.has("new") && s.permission.is_none());
        assert_eq!(s.questions[1],Some(220));
        assert_eq!(s.aliases["b"],"旧名");
        assert!(s.deck.is_folded(&Key::Group("tools".into())));
        s.deck.rename("tools","改名");
        s.pin("a");
        s.save().unwrap();
        let mut restored=Shelf::load_from(Some(path.clone()));
        assert!(!restored.apply_preset(layout));
        assert_eq!(restored.icons["a"],"paw");
        assert_eq!(restored.icons["tools"],"code");
        assert_eq!(restored.deck,s.deck);
        assert!(restored.pins.is_empty());
        fs::remove_file(path.with_extension("lock")).unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn reminders_read_old_flags_and_sound_is_independent() {
        for (old,mode) in [("",Reminders::All),("important|1",Reminders::Important),("quiet|1\nimportant|1",Reminders::Mute)] {
            let mut shelf=Shelf::default();
            shelf.read(old);
            assert_eq!(shelf.reminders,mode);
            assert!(!shelf.silent);
            shelf.silent=true;
            let mut copy=Shelf::default();
            copy.read(&shelf.text());
            assert_eq!(copy.reminders,mode);
            assert!(copy.silent);
        }
    }

    // 切到「纯等宽」后重启仍是纯等宽：保存的设置文件读回保留 reading_font。
    #[test]
    fn reading_font_choice_survives_a_restart() {
        let tmp=crate::config::TempDir(crate::config::temp_path());
        std::fs::create_dir_all(&tmp.0).unwrap();
        let file=tmp.0.join("settings.txt");
        for choice in ["mono","prose"] {
            let mut shelf=Shelf::default();
            shelf.reserved.insert("reading_font".into(),choice.into());
            std::fs::write(&file,shelf.text()).unwrap();
            let restored=Shelf::load_from(Some(file.clone()));
            assert_eq!(restored.reserved.get("reading_font").map(String::as_str),Some(choice));
        }
    }

    #[test]
    fn saved_permissions_and_independent_question_widths_round_trip() {
        for permission in [None,Some(Permission::Read),Some(Permission::Full),Some(Permission::Review)] {
            let shelf=Shelf { permission,questions:[Some(360),Some(-214)],..Default::default() };
            let mut restored=Shelf::default();
            restored.read(&shelf.text());
            assert_eq!(restored.permission,permission);
            assert_eq!(restored.questions,shelf.questions);
        }
        let mut shelf=Shelf::default();
        shelf.read("new-access|unknown\nquestions|0|-1\n");
        assert!(shelf.permission.is_none() && shelf.questions[0].is_none());
    }

    #[test]
    fn skill_preferences_preserve_order_and_do_not_interfere_with_projects() {
        let mut shelf=Shelf::default();
        shelf.read("project|a\npin|a\nskill-star|x\nskill-recent|y\nskill-recent|x\nskill-file|目录|文件\n");
        let mut restored=Shelf::default();
        restored.read(&shelf.text());
        assert_eq!(restored.skills.recent,["y","x"]);
        assert!(restored.skills.stars.contains("x"));
        assert!(restored.skills.manual.contains(&("目录".into(),"文件".into())));
        assert_eq!(restored.pins,["a"]);
        assert_eq!(shelf.deck,restored.deck);
    }

    #[test]
    fn pin_to_original_position_and_saved_order_survive_rescan() {
        let mut s=Shelf::default();
        s.read("project|a\nproject|b\nproject|c\n");
        s.pin("b");
        assert!(s.place(&Key::Project("b".into()),&DropTo::Root { anchor:Key::Project("c".into()),after:false }));
        assert!(s.pins.is_empty());
        s.pin("a");
        s.aliases.insert("a".into(),"开发工具".into());
        assert!(s.place(&Key::Project("c".into()),&DropTo::Merge("b".into())));
        let group=s.deck.groups().next().unwrap().id.clone();
        s.deck.rename(&group,"开发 | 测试");
        s.deck.toggle(&Key::Group(group));
        let mut restored=Shelf::default();
        restored.read(&s.text());
        assert_eq!(s.deck,restored.deck);
        assert_eq!(s.aliases,restored.aliases);
        let projects=["c","b","a"].map(|name|Project { prunable:0,title:name.into(),trees:vec![Tree::folder(name.into())] });
        restored.sync(&projects,true);
        restored.arrange(&[0,1,2],false);
        assert_eq!(restored.rows,[Row::Project(2),Row::Group(1)]);
    }

    #[test]
    fn tucked_projects_stay_searchable_without_moving_the_other_rows() {
        let mut s=Shelf::default();
        s.read("project|a\nproject|b\nproject|c\n");
        s.pin("a");
        s.colors.insert("a".into(),3);
        let g=s.tuck("a").unwrap();
        assert_eq!(s.tuck("c").as_deref(),Some(g.as_str()));
        assert!(s.pins.is_empty());
        assert_eq!(s.deck.items[0].key(),Key::Project("b".into()));
        let mut restored=Shelf::default();
        restored.read(&s.text());
        assert!(restored.deck.is_folded(&Key::Group(g)));
        assert_eq!(restored.colors,s.colors);
        let projects=["a","b","c"].map(|name|Project { prunable:0,title:name.into(),trees:vec![Tree::folder(name.into())] });
        restored.sync(&projects,true);
        restored.arrange(&[0,1,2],false);
        assert_eq!(restored.rows,[Row::Project(1),Row::Group(1)]);
        restored.arrange(&[2],true);
        assert_eq!(restored.rows,[Row::Project(2)]);
    }

    #[test]
    fn clock_icon_and_soft_color_survive_disk_reload() {
        let file=crate::config::temp_path();
        let mut shelf=Shelf::load_from(Some(file.clone()));
        shelf.reserved.insert("clock_tz2".into(),"Pacific Standard Time".into());
        shelf.icons.insert("work".into(),"layers".into());
        shelf.colors.insert("work".into(),3);
        shelf.save().unwrap();
        let mut restored=Shelf::load_from(Some(file.clone()));
        assert_eq!(restored.reserved["clock_tz2"],"Pacific Standard Time");
        assert_eq!(restored.icons["work"],"layers");
        assert_eq!(restored.colors["work"],3);
        restored.reserved.remove("clock_tz2");
        restored.save().unwrap();
        assert!(!Shelf::load_from(Some(file.clone())).reserved.contains_key("clock_tz2"));
        fs::remove_file(file.with_extension("lock")).unwrap();
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn permission_and_width_survive_disk_reload_and_can_be_reset() {
        let path=crate::config::temp_path();
        let mut first=Shelf::load_from(Some(path.clone()));
        first.permission=Some(Permission::Full);
        first.questions=[Some(-256),Some(338)];
        first.save().unwrap();
        let mut next=Shelf::load_from(Some(path.clone()));
        assert_eq!(next.permission,Some(Permission::Full));
        assert_eq!(next.questions,first.questions);
        next.permission=None;
        next.save().unwrap();
        assert_eq!(Shelf::load_from(Some(path.clone())).permission,None);
        fs::remove_file(path.with_extension("lock")).unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn second_window_does_not_overwrite_newer_layout() {
        let file=std::env::temp_dir().join(format!("deckline-layout-{}-{}.txt",std::process::id(),next_key()));
        let open=||Shelf { file:Some(file.clone()),..Default::default() };
        let mut a=open();
        let mut b=open();
        a.deck.adopt(&["a","b"]);
        a.save().unwrap();
        a.pin("a");
        a.save().unwrap();
        assert_eq!(b.save().unwrap_err().kind(),io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&file).unwrap(),a.text());
        fs::remove_file(file.with_extension("lock")).unwrap();
        fs::remove_file(file).unwrap();
    }
}
