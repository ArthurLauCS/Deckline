//! 只枚举约定目录的直接子项。常规索引读文件头，同步副本额外比对内容。发送用的正文由附件模块在用户选择后读取。
use super::*;
use std::{fs,io::Read};
#[cfg(test)]
mod tests;

#[derive(Default,Clone)]
pub(in crate::window::workspace) struct Marks {
    pub stars:std::collections::BTreeSet<String>,
    pub recent:Vec<String>,
    pub manual:std::collections::BTreeSet<(String,String)>,
}

impl Marks {
    pub(super) fn used(&mut self,id:String) {
        self.recent.retain(|s|s!=&id);
        self.recent.insert(0,id);
        self.recent.truncate(20);
        self.prune();
    }

    pub(super) fn prune(&mut self) {
        self.manual.retain(|(_,path)|{
            let id=key(Path::new(path));
            self.stars.contains(&id) || self.recent.contains(&id)
        });
    }

    // 仅列出用户在本工作树手动选过的文件名。打开面板时不读取这些外部路径。
    pub(super) fn add_manual(&self,dir:&Path,items:&mut Vec<Entry>) {
        let scope=key(dir);
        for (project,file) in &self.manual {
            if project!=&scope { continue }
            let path=PathBuf::from(file);
            if !path.is_absolute() || !path.file_name().is_some_and(|n|n.eq_ignore_ascii_case("SKILL.md")) { continue }
            let id=key(&path);
            if items.iter().any(|e|e.id==id) { continue }
            let Some(parent)=path.parent() else { continue };
            let name=projects::name(parent);
            let summary=parent.display().to_string();
            let source=crate::language::tr("手动选择","Manual").to_owned();
            let search=format!("{name} {source} {summary}").to_lowercase();
            items.push(Entry { path,id,name,source,summary,project:false,shortcut:false,search });
        }
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub path:PathBuf,
    pub id:String,
    pub name:String,
    pub summary:String,
    pub source:String,
    pub project:bool,
    shortcut:bool,
    search:String,
}

fn description(header:&str)->String {
    let mut lines=header.trim_start_matches('\u{feff}').lines();
    if lines.next()!=Some("---") { return String::new() }
    let mut desc=String::new();
    let mut folded=false;
    for line in lines {
        if line=="---" { break }
        if line.trim().is_empty() { continue }
        if !crate::language::is_en() && let Some(zh)=line.trim().strip_prefix("summary-zh:").map(str::trim).filter(|s|!s.is_empty()) {
            desc=zh.into();
            break
        }
        if let Some(value)=line.strip_prefix("description:") {
            folded=matches!(value.trim(),">"|">-"|"|"|"|-");
            if !folded { desc=value.trim().into(); }
        } else if folded && line.starts_with(char::is_whitespace) {
            if !desc.is_empty() { desc.push(' '); }
            desc.push_str(line.trim());
        } else { folded=false; }
    }
    desc.trim_matches(['\'','"']).chars().take(320).collect()
}

fn ordinary(path:&Path,dir:bool)->bool {
    fs::metadata(path).is_ok_and(|m|if dir { m.is_dir() } else { m.is_file() })
}

fn folders(root:&Path)->impl Iterator<Item=PathBuf> {
    fs::read_dir(root).into_iter().flatten().flatten()
        .filter(|f|!f.file_name().to_string_lossy().starts_with('.'))
        .map(|f|f.path()).filter(|p|ordinary(p,true))
}

fn collect(root:&Path,source:&str,project:bool,items:&mut Vec<Entry>,cancel:&impl Fn()->bool) {
    read_entries(root,source,project,8192,cancel,|entry,_|items.push(entry));
}

fn read_entries(root:&Path,source:&str,project:bool,limit:u64,cancel:&impl Fn()->bool,mut add:impl FnMut(Entry,Vec<u8>)) {
    if !ordinary(root,true) { return }
    for folder in folders(root) {
        if cancel() { return }
        let path=folder.join("SKILL.md");
        if !ordinary(&path,false) { continue }
        let mut buf=Vec::new();
        let Ok(file)=fs::File::open(&path) else { continue };
        if file.take(limit).read_to_end(&mut buf).is_err() || buf.is_empty() { continue }
        let header=String::from_utf8_lossy(&buf[..buf.len().min(8192)]);
        let mut front=header.trim_start_matches('\u{feff}').lines();
        let name=(front.next()==Some("---")).then(||front.take_while(|l|*l!="---").find_map(|l|l.strip_prefix("name:"))).flatten()
            .map(|s|s.trim().trim_matches(['\'','"'])).filter(|s|!s.is_empty()).map(String::from).unwrap_or_else(||projects::name(&folder));
        let summary=description(&header);
        let id=key(&path);
        let shortcut=!project && source=="Agents" && header.contains("先读 ~/.claude/skills/");
        let source=if shortcut {
            crate::language::tr("本机 · Agents 入口","Local · Agents shortcut").to_owned()
        } else { format!("{} · {source}",if project { crate::language::tr("项目","Project") } else { crate::language::tr("本机","Local") }) };
        let search=format!("{name} {source} {summary}").to_lowercase();
        add(Entry {path,id,name,source,project,summary,search,shortcut},buf);
    }
}

// 同步目录可能包含多套相同的技能。只合并同名且全文相同的小文件，保留独立版本。
fn synced_entries(root:&Path,items:&mut Vec<Entry>,cancel:&impl Fn()->bool) {
    let mut groups=folders(root).collect::<Vec<_>>();
    groups.sort();
    let mut copies=std::collections::HashSet::new();
    let mut versions=std::collections::HashMap::<String,usize>::new();
    for group in groups {
        if cancel() { return }
        read_entries(&group,crate::language::tr("Agents 同步","Synced Agents"),false,65537,cancel,|mut e,bytes|{
            if bytes.len()<=65536 && !copies.insert((e.name.clone(),bytes)) { return }
            let version=versions.entry(e.name.clone()).or_default();
            *version+=1;
            if *version>1 { e.source=format!("{} {version}",crate::language::tr("本机 · 同步版","Local · Synced version")); }
            items.push(e);
        });
    }
}

pub(super) fn scan(dir:&Path,home:Option<&Path>,cancel:impl Fn()->bool)->Vec<Entry> {
    let mut items=Vec::new();
    for (base,project) in [(Some(dir),true),(home.filter(|p|p.is_absolute() && key(p)!=key(dir)),false)] {
        let Some(base)=base else { continue };
        if project { collect(&base.join("skills"),"skills",true,&mut items,&cancel); }
        for (folder,label) in [(".claude","Claude"),(".codex","Codex"),(".gemini","Gemini"),(".agents","Agents"),(".agent","Agent")] {
            if cancel() { return Vec::new() }
            let parent=base.join(folder);
            if !ordinary(&parent,true) { continue }
            if folder==".gemini" {
                let config=parent.join("config");
                collect(&config.join("skills"),"Gemini",project,&mut items,&cancel);
                for plugin in folders(&config.join("plugins")) {
                    if cancel() { return Vec::new() }
                    collect(&plugin.join("skills"),&format!("Gemini · {}",projects::name(&plugin)),project,&mut items,&cancel);
                }
            }
            let root=parent.join("skills");
            if !ordinary(&root,true) { continue }
            collect(&root,label,project,&mut items,&cancel);
            if !project && folder==".codex" { collect(&root.join(".system"),crate::language::tr("Codex 内置","Built-in Codex"),false,&mut items,&cancel); }
            let synced=root.join("synced");
            if !project && folder==".agents" && ordinary(&synced,true) {
                synced_entries(&synced,&mut items,&cancel);
            }
        }
    }
    items.sort_by(|a,b|b.project.cmp(&a.project).then(a.name.cmp(&b.name)).then(a.shortcut.cmp(&b.shortcut)).then(a.id.cmp(&b.id)));
    items
}

#[derive(Default,Clone,Copy,PartialEq)]
pub(super) enum Tab { #[default] All, Starred, Recent, Project }

#[derive(Default)]
pub(super) struct List {
    pub items:Vec<Entry>,
    pub marks:Marks,
    pub tab:Tab,
    pub found:Vec<usize>,
    pub selected:usize,
    pub hover:Option<usize>,
    pub wheel:crate::window::ListWheel,
    pub top:usize,
}

impl List {
    pub fn filter(&mut self,query:&str) {
        let query=query.to_lowercase();
        let words=query.split_whitespace().collect::<Vec<_>>();
        let mut ranked=Vec::new();
        for (i,item) in self.items.iter().enumerate() {
            if !words.iter().all(|s|item.search.contains(s)) { continue }
            let star=self.marks.stars.contains(&item.id);
            let recent=self.marks.recent.iter().position(|v|v==&item.id);
            match self.tab {
                Tab::Starred if !star=>continue,
                Tab::Recent if recent.is_none()=>continue,
                Tab::Project if !item.project=>continue,
                _=>{}
            }
            let priority=if self.tab==Tab::Recent || item.name.eq_ignore_ascii_case(query.trim()) { 0 }
                else if star { 1 } else if recent.is_some() { 2 } else { 3 };
            ranked.push((priority,recent.unwrap_or(usize::MAX),i));
        }
        ranked.sort_unstable();
        self.found=ranked.into_iter().map(|(_,_,i)|i).collect();
        self.selected=0;
        self.hover=None;
        self.wheel=Default::default();
        self.top=0;
    }

    pub fn navigate(&mut self,delta:isize,rows:usize) {
        self.selected=self.selected.saturating_add_signed(delta).min(self.found.len().saturating_sub(1));
        self.top=self.top.min(self.selected).max((self.selected+1).saturating_sub(rows));
    }
}
