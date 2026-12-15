//! 目录是工作区的身份。分支和项目名只用于显示，改名不会另开一套对话。
use std::{collections::{HashSet},path::{Path,PathBuf},process::Command,os::windows::process::CommandExt};

pub fn key(dir:&Path) -> String {
    dir.to_string_lossy().trim_start_matches(r"\\?\").replace('/',"\\").trim_end_matches('\\').to_lowercase()
}

pub fn name(dir:&Path) -> String {
    dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned()
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Tree {
    pub dir:PathBuf,
    pub branch:String,
    pub main:bool,
    pub primary:Option<PathBuf>,
}

impl Tree {
    pub fn folder(dir:PathBuf) -> Self {
        let primary=linked_primary(&dir);
        Self { dir,branch:String::new(),main:primary.is_none(),primary }
    }
    pub fn label(&self) -> String {
        if self.main && !self.branch.is_empty() { crate::language::tr("主工作树","Main worktree").into() } else { name(&self.dir) }
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Project {
    pub title:String,
    pub trees:Vec<Tree>,
}

impl Project {
    pub fn root(&self)->&Path {
        let first=&self.trees[0];
        first.primary.as_deref().unwrap_or(&first.dir)
    }
}

// 只读取当前工作树指向的公共目录，不枚举它的兄弟工作树。
fn linked_primary(dir:&Path)->Option<PathBuf> {
    let pointer=dir.join(".git");
    if !pointer.is_file() { return None }
    let link=std::fs::read_to_string(pointer).ok()?;
    let gitdir=dir.join(link.trim().strip_prefix("gitdir: ")?);
    let common=std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let git=canonical(&gitdir.join(common.trim()));
    if git.file_name()? != ".git" || !git.is_dir() { return None }
    Some(git.parent()?.to_owned())
}

pub fn add_open(list:&mut Vec<Project>,dir:PathBuf) {
    if !dir.is_dir() || list.iter().flat_map(|p|&p.trees).any(|t|key(&t.dir)==key(&dir)) { return }
    let tree=Tree::folder(dir);
    insert(list,tree);
}

pub fn insert(list:&mut Vec<Project>,tree:Tree) {
    let root=tree.primary.as_deref().unwrap_or(&tree.dir);
    if let Some(project)=list.iter_mut().find(|p|key(p.root())==key(root)) {
        if tree.main { project.trees.insert(0,tree); } else { project.trees.push(tree); }
    } else { list.push(Project { title:name(root),trees:vec![tree] }); }
}

// 手动打开只读自身 HEAD，不枚举同仓库的其他工作树。
fn head(dir:&Path)->Option<String> {
    let git=dir.join(".git");
    let meta=if git.is_file() {
        dir.join(std::fs::read_to_string(git).ok()?.trim().strip_prefix("gitdir: ")?)
    } else { git };
    let text=std::fs::read_to_string(meta.join("HEAD")).ok()?;
    let value=text.trim();
    if let Some(branch)=value.strip_prefix("ref: refs/heads/") { return Some(branch.into()) }
    (value.len()>=7 && value.bytes().all(|c|c.is_ascii_hexdigit())).then(||value[..7].into())
}

fn decode(data:&[u8]) -> Vec<Tree> {
    let mut rows=Vec::new();
    let mut fields=data.split(|&b|b==0);
    while let Some(first)=fields.next() {
        let Some(path)=first.strip_prefix(b"worktree ") else { continue };
        let mut branch=String::new();
        let mut head=String::new();
        let mut skip=false;
        for field in fields.by_ref().take_while(|v|!v.is_empty()) {
            if let Some(id)=field.strip_prefix(b"HEAD ") { head=String::from_utf8_lossy(id).chars().take(7).collect(); }
            if let Some(s)=field.strip_prefix(b"branch refs/heads/") { branch=String::from_utf8_lossy(s).into_owned(); }
            if field==b"bare" || field.starts_with(b"prunable") { skip=true; }
        }
        if skip { continue }
        let Ok(dir)=std::str::from_utf8(path) else { continue };
        if !Path::new(dir).is_absolute() { continue }
        rows.push(Tree { dir:PathBuf::from(dir.replace('/',"\\")),branch:if branch.is_empty() { head } else { branch },main:rows.is_empty(),primary:None });
    }
    rows
}

fn worktrees(root:&Path) -> Vec<Tree> {
    let Ok(output)=Command::new("git").args(["--no-optional-locks","-C"]).arg(root)
        .args(["worktree","list","--porcelain","-z"]).creation_flags(0x08000000).output() else { return Vec::new() };
    if !output.status.success() { return Vec::new() }
    decode(&output.stdout)
}

pub fn repository(dir:&Path)->bool {
    dir.ancestors().any(|d|d.join(".git").exists())
}

fn children(root:&Path) -> Vec<PathBuf> {
    std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e|e.file_type().is_ok_and(|t|t.is_dir()) && !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e|e.path()).collect()
}

// 路径比较按目录组件进行，不能把 CodeBase2 算进 CodeBase。
pub fn under_roots(dir:&Path,roots:&[PathBuf])->bool {
    let dir=key(dir);
    roots.iter().any(|r|{
        let root=key(r);
        dir==root || dir.strip_prefix(&root).is_some_and(|tail|tail.starts_with('\\'))
    })
}

fn canonical(dir:&Path)->PathBuf {
    match dir.canonicalize() {
        Ok(p)=>{
            let s=p.to_string_lossy();
            if let Some(t)=s.strip_prefix(r"\\?\UNC\") { PathBuf::from(format!(r"\\{t}")) }
            else { PathBuf::from(s.trim_start_matches(r"\\?\")) }
        }
        Err(_)=>dir.into(),
    }
}

fn sources(root:&Path)->Vec<PathBuf> {
    if !root.is_absolute() || !root.is_dir() || root.join(".git").is_file() { return vec![] }
    if root.join(".git").is_dir() { return vec![root.into()] }
    let mut out=Vec::new();
    for child in children(root) {
        if child.join(".git").is_dir() { out.push(child); }
        else if !child.join(".git").exists() { out.extend(children(&child).into_iter().filter(|p|p.join(".git").is_dir())); }
    }
    out
}

pub fn migrate(roots:&mut Vec<PathBuf>) {
    let mut kept=Vec::new();
    let mut covered=HashSet::new();
    let mut inputs=roots.iter().map(|p|canonical(p)).collect::<Vec<_>>();
    inputs.sort_by_key(|p|p.components().count());
    for dir in inputs {
        if kept.iter().any(|p:&PathBuf|key(p)==key(&dir)) { continue }
        let repos=sources(&dir);
        // 父目录只向下找两层。深层独有的仓库和暂时离线的路径必须保留。
        if under_roots(&dir,&kept) && (dir.join(".git").is_file() || !repos.is_empty() && repos.iter().all(|p|covered.contains(&key(p)))) { continue }
        covered.extend(repos.iter().map(|p|key(p)));
        kept.push(dir);
    }
    *roots=kept;
}

pub fn scan(roots:&[PathBuf],open:Vec<PathBuf>) -> Vec<Project> {
    let roots=roots.iter().map(|p|canonical(p)).collect::<Vec<_>>();
    let mut sources=roots.iter().flat_map(|p|sources(p)).map(|p|canonical(&p)).collect::<Vec<_>>();
    sources.sort_by_key(|p|key(p));
    let mut seen=HashSet::new();
    let mut projects=Vec::new();
    for dir in sources {
        if !under_roots(&dir,&roots) || !seen.insert(key(&dir)) { continue }
        let mut rows=worktrees(&dir).into_iter();
        let mut main=rows.next().filter(|t|key(&canonical(&t.dir))==key(&dir)).unwrap_or_else(||Tree::folder(dir.clone()));
        main.dir=dir.clone();
        let mut trees=vec![main];
        for mut row in rows {
            row.dir=canonical(&row.dir);
            if row.dir.is_dir() && under_roots(&row.dir,&roots) && seen.insert(key(&row.dir)) { trees.push(row); }
        }
        projects.push(Project { title:name(&dir),trees });
    }
    // 手动打开只添加当前目录，不扩展它所在的仓库。
    for dir in open {
        if !seen.contains(&key(&dir)) { add_open(&mut projects,dir); }
    }
    for tree in projects.iter_mut().flat_map(|p|&mut p.trees) {
        if tree.branch.is_empty() && let Some(branch)=head(&tree.dir) { tree.branch=branch; }
    }
    projects
}

#[test]
fn scan_respects_depth_worktree_files_and_explicit_open() {
    let tmp=crate::config::TempDir(crate::config::temp_path());
    let base=tmp.0.join("CodeBase");
    let child=base.join("Repo");
    let group=base.join("Group");
    let deep=group.join("Tools/Nested");
    let linked=base.join("Linked");
    for d in [&child,&deep] { std::fs::create_dir_all(d.join(".git")).unwrap(); }
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(linked.join(".git"),"gitdir: missing").unwrap();
    let mut roots=vec![child.clone(),group.clone(),base.clone(),linked.clone()];
    migrate(&mut roots);
    assert_eq!(roots,[base.clone(),group]);
    assert!(!under_roots(&tmp.0.join("CodeBase2/Repo"),&roots));
    assert_eq!(scan(&roots,vec![]).len(),2);
    assert_eq!(scan(&[],vec![linked.clone()])[0].trees[0].dir,linked);
    assert!(scan(&[linked.clone()],vec![]).is_empty());
    let metadata=child.join(".git/worktrees/linked");
    std::fs::create_dir_all(&metadata).unwrap();
    std::fs::write(metadata.join("commondir"),"../..\n").unwrap();
    std::fs::write(linked.join(".git"),format!("gitdir: {}\n",metadata.display())).unwrap();
    let manual=scan(&[],vec![linked.clone()]);
    assert_eq!(manual.len(),1);
    assert_eq!(manual[0].root(),child);
    assert_eq!(manual[0].trees.len(),1);
    assert_eq!(manual[0].trees[0].dir,linked);
    assert_eq!(scan(&[],vec![linked,child]).len(),1);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_paths_and_branches_do_not_define_the_same_identity() {
        let rows=decode("worktree C:/项目 A\0HEAD 123456789\0branch refs/heads/main\0\0worktree D:/独立/工作 树\0HEAD abcdef123\0detached\0\0worktree D:/gone\0prunable gone\0\0".as_bytes());
        assert_eq!(rows.len(),2);
        assert!(rows[0].main && !rows[1].main);
        assert_eq!(rows[0].branch,"main");
        assert_eq!(rows[1].branch,"abcdef1");
        assert_eq!(key(&rows[0].dir),key(Path::new(r"\\?\c:\项目 a\")));
        assert_ne!(key(&rows[0].dir),key(Path::new("C:/other/项目 A")));
    }
}
