use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new()->Self {
        let path=std::env::temp_dir().join(format!("deckline-skills-{}-{}",std::process::id(),next_key()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn add(&self,relative:&str,text:&str)->PathBuf {
        let p=self.0.join(relative);
        fs::create_dir_all(&p).unwrap();
        let file=p.join("SKILL.md");
        fs::write(&file,text).unwrap();
        file
    }
}
impl Drop for Folder {
    fn drop(&mut self) { let _=fs::remove_dir_all(&self.0); }
}

#[test]
fn skill_load_stays_with_the_draft_after_switching_and_only_successful_saved_picks_enter_recent() {
    use crate::window::workspace::tests::TestWindow;
    use std::time::Duration;
    let (frame,[pane,_])=build().unwrap();
    let _window=TestWindow(frame);
    sidebar::install(frame).unwrap();
    let root=Folder::new();
    let skill=root.add("outside/iris","测试用技能");
    let failed=root.add("outside/broken","");
    let temporary=root.add("outside/private","临时技能");
    pane.inspect(|a|{
        a.draft.replace("原有草稿");
        a.attach_skill(a.hwnd,vec![skill.clone()],true).unwrap();
        assert!(a.create_slot());
        a.draft.replace("新会话草稿");
        let start=Instant::now();
        while sidebar::skill_marks().recent.is_empty() {
            a.poll_files();
            assert!(start.elapsed()<Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(a.draft.text(),"新会话草稿");
        assert!(a.files.empty() && !a.chat.busy && !a.slot(0).busy);
        assert!(a.slot(0).files.prepare(&a.slot(0).draft).unwrap().0.text.ends_with("测试用技能"));
        for (path,temp) in [(failed,false),(temporary,true)] {
            a.chat.temporary=temp;
            a.attach_skill(a.hwnd,vec![path],true).unwrap();
            let start=Instant::now();
            loop {
                if let Some(error)=a.files.collect_ready() { assert_eq!(error.is_empty(),temp); break }
                assert!(start.elapsed()<Duration::from_secs(4));
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let marks=sidebar::skill_marks();
        assert_eq!(marks.recent,[key(&skill)]);
        assert_eq!(marks.manual.len(),1);
    });
}

#[test]
fn manual_history_is_scoped_to_the_chosen_worktree_and_starred_files_survive_eviction() {
    let root=Folder::new();
    let dir=root.0.join("project");
    let path=root.add("outside/custom","未发出的文字");
    let id=key(&path);
    let mut l=List::default();
    l.marks.manual.insert((key(&dir),path.display().to_string()));
    l.marks.used(id.clone());
    l.marks.add_manual(&root.0.join("other"),&mut l.items);
    assert!(l.items.is_empty());
    l.marks.add_manual(&dir,&mut l.items);
    l.marks.add_manual(&dir,&mut l.items);
    l.tab=Tab::Recent;
    l.filter("custom");
    assert_eq!(l.found,[0]);
    assert_eq!(l.items[0].path,path);
    l.marks.stars.insert(id.clone());
    for i in 0..25 { l.marks.used(i.to_string()); }
    assert_eq!(l.marks.recent.len(),20);
    assert_eq!(l.marks.manual.len(),1);
    l.marks.stars.remove(&id);
    l.marks.prune();
    assert!(l.marks.manual.is_empty());
}

#[test]
fn cancelled_scan_and_empty_navigation_are_safe() {
    let root=Folder::new();
    root.add("skills/a","技能");
    assert!(scan(&root.0,None,||true).is_empty());
    let mut list=List::default();
    list.navigate(-1,3);
    list.navigate(8,3);
    assert_eq!((list.selected,list.top),(0,0));
    list.found=(0..10).collect();
    list.navigate(9,3);
    assert_eq!((list.selected,list.top),(9,7));
    list.navigate(-8,3);
    assert_eq!((list.selected,list.top),(1,1));
}

#[test]
fn synced_copies_collapse_but_distinct_versions_and_project_stay() {
    let root=Folder::new();
    for (group,text) in [("one","相同"),("two","相同"),("three","有差异")] {
        root.add(&format!("home/.agents/skills/synced/{group}/iris"),text);
    }
    root.add("project/.claude/skills/iris","相同");
    root.add("project/.claude/skills/.trash/iris","已移除");
    let entries=scan(&root.0.join("project"),Some(&root.0.join("home")),||false);
    assert_eq!(entries.len(),3);
    assert!(entries[0].project);
    assert_ne!(entries[1].source,entries[2].source);
}

#[test]
fn gemini_config_and_plugin_read_declared_names() {
    let root=Folder::new();
    root.add("home/.gemini/config/skills/a","---\nname: first\n---\n");
    root.add("home/.gemini/config/plugins/demo/skills/b","---\nname: second\n---\n");
    let items=scan(&root.0.join("project"),Some(&root.0.join("home")),||false);
    assert_eq!(items.iter().map(|e|e.name.as_str()).collect::<Vec<_>>(),["first","second"]);
}

#[test]
fn search_matches_chinese_metadata_and_preserves_same_named_project_and_user_skills() {
    let root=Folder::new();
    root.add("home/.codex/skills/check","---\ndescription: >-\n  check the\n  repo\nmetadata:\n  summary-zh: 检查改动\n---");
    root.add("project/.claude/skills/check","---\ndescription: >-\n  只检查\n  当前项目\n---\n正文不搜");
    let items=scan(&root.0.join("project"),Some(&root.0.join("home")),||false);
    let mut l=List {items,..Default::default()};
    l.filter("CHECK 检查");
    assert_eq!(l.found.len(),2);
    assert!(l.items[l.found[0]].project);
    l.filter("本机 改动");
    assert_eq!(l.found.len(),1);
    let id=l.items[l.found[0]].id.clone();
    l.marks.stars.insert(id.clone());
    l.marks.used(id.clone());
    l.tab=Tab::Recent;
    l.filter("");
    assert_eq!(l.items[l.found[0]].id,id);
    l.tab=Tab::Starred;
    l.filter("项目");
    assert!(l.found.is_empty());
    l.tab=Tab::Project;
    l.filter("当前");
    assert_eq!(l.found.len(),1);
    l.filter("正文不搜");
    assert!(l.found.is_empty());
}
