//! 目录是工作区的身份。分支和项目名只用于显示，改名不会另开一套对话。
use std::{collections::{HashSet},path::{Path,PathBuf},process::Command,os::windows::process::CommandExt};

pub fn key(dir:&Path) -> String {
    dir.to_string_lossy().trim_start_matches(r"\\?\").replace('/',"\\").trim_end_matches('\\').to_lowercase()
}

pub fn name(dir:&Path) -> String {
    let dir=real(dir);
    dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned()
}

// 通用对话是项目主仓库下的虚拟槽位：身份路径末尾带一个 Windows 文件名不允许的段，
// 不会与真实目录重名，也不在磁盘上创建。实际运行和读写都用 real() 还原出的主仓库根目录。
const GENERAL:&str="<general>";

pub fn general(root:&Path) -> PathBuf { real(root).join(GENERAL) }
pub fn is_general(dir:&Path) -> bool { dir.file_name().is_some_and(|n|n==GENERAL) }
pub fn real(dir:&Path) -> &Path {
    if is_general(dir) && let Some(root)=dir.parent() { root } else { dir }
}

/// 后台接回时核对工作区身份确实落在这个实际目录上。
/// 两者都是 key() 规范化后的文字。旧记录没有 space 时只看实际目录，且实际目录不能是虚拟路径。
pub fn same_root(space:Option<&str>,dir:&str) -> bool {
    !is_general(Path::new(dir)) && space.is_none_or(|s|key(real(Path::new(s)))==dir)
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Tree {
    pub dir:PathBuf,
    pub branch:String,
    pub main:bool,
    pub primary:Option<PathBuf>,
}

impl Tree {
    pub fn general_of(root:&Path) -> Self {
        Self { dir:general(root),branch:String::new(),main:false,primary:Some(real(root).to_owned()) }
    }
    pub fn general(&self) -> bool { is_general(&self.dir) }
    pub fn folder(dir:PathBuf) -> Self {
        let primary=linked_primary(&dir);
        Self { dir,branch:String::new(),main:primary.is_none(),primary }
    }
    pub fn label(&self) -> String {
        if self.general() { return crate::language::tr("通用对话","General").into() }
        if self.main && !self.branch.is_empty() { crate::language::tr("主工作树","Main worktree").into() } else { name(&self.dir) }
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Project {
    pub prunable:usize,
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
pub fn linked_primary(dir:&Path)->Option<PathBuf> {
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
    if !real(&dir).is_dir() || list.iter().flat_map(|p|&p.trees).any(|t|key(&t.dir)==key(&dir)) { return }
    let tree=if is_general(&dir) { Tree::general_of(real(&dir)) } else { Tree::folder(dir) };
    insert(list,tree);
}

pub fn insert(list:&mut Vec<Project>,tree:Tree) {
    let root=tree.primary.as_deref().unwrap_or(&tree.dir);
    if let Some(project)=list.iter_mut().find(|p|key(p.root())==key(root)) {
        if project.trees.iter().any(|t|key(&t.dir)==key(&tree.dir)) { return }
        // 通用对话固定在最前，主工作树紧随其后。
        if tree.general() { project.trees.insert(0,tree); }
        else if tree.main { project.trees.insert(usize::from(project.trees.first().is_some_and(Tree::general)),tree); }
        else { project.trees.push(tree); }
    } else {
        let mut trees=Vec::new();
        if !tree.general() && root.join(".git").is_dir() { trees.push(Tree::general_of(root)); }
        let title=name(root);
        trees.push(tree);
        list.push(Project { prunable:0,title,trees });
    }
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

fn decode(data:&[u8]) -> (Vec<Tree>,usize) {
    let mut prunable=0;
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
            if field==b"bare" { skip=true; }
            if field==b"prunable" || field.starts_with(b"prunable ") { prunable+=1; skip=true; }
        }
        if skip { continue }
        let Ok(dir)=std::str::from_utf8(path) else { continue };
        if !Path::new(dir).is_absolute() { continue }
        rows.push(Tree { dir:PathBuf::from(dir.replace('/',"\\")),branch:if branch.is_empty() { head } else { branch },main:rows.is_empty(),primary:None });
    }
    (rows,prunable)
}

fn worktrees(root:&Path) -> (Vec<Tree>,usize) {
    let Ok(output)=Command::new("git").args(["--no-optional-locks","-C"]).arg(root)
        .args(["worktree","list","--porcelain","-z"]).creation_flags(0x08000000).output() else { return Default::default() };
    if !output.status.success() { return Default::default() }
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
    if !root.is_absolute() || !root.is_dir() { return vec![] }
    if root.join(".git").is_dir() || linked_primary(root).is_some() { return vec![root.into()] }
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
    scan_with(roots,open,worktrees)
}

fn scan_with(roots:&[PathBuf],mut open:Vec<PathBuf>,query:impl Fn(&Path)->(Vec<Tree>,usize)+Sync) -> Vec<Project> {
    let roots=roots.iter().map(|p|canonical(p)).collect::<Vec<_>>();
    let mut sources=roots.iter().flat_map(|p|sources(p)).map(|p|canonical(&p)).collect::<Vec<_>>();
    sources.sort_by_key(|p|key(p));
    let mut seen=HashSet::new();
    let mut projects=Vec::new();
    sources.retain(|dir|under_roots(dir,&roots) && seen.insert(key(dir)));
    // 显式添加的关联目录放到最后，避免它排在主仓库前面导致重复分组。
    sources.retain(|dir|{
        if linked_primary(dir).is_none() { return true }
        open.push(dir.clone());
        false
    });
    seen.clear();
    let query=&query;
    let mut queried=Vec::new();
    for chunk in sources.chunks(4) {
        std::thread::scope(|scope|{
            let workers=chunk.iter().map(|dir|scope.spawn(move ||{
                use windows::Win32::System::Threading::{SetThreadPriority,GetCurrentThread,THREAD_MODE_BACKGROUND_BEGIN};
                unsafe { let _=SetThreadPriority(GetCurrentThread(),THREAD_MODE_BACKGROUND_BEGIN); }
                query(dir)
            })).collect::<Vec<_>>();
            for worker in workers { queried.push(worker.join().unwrap_or_default()); }
        });
    }
    for (dir,(rows,prunable)) in sources.into_iter().zip(queried) {
        if !seen.insert(key(&dir)) { continue }
        let mut rows=rows.into_iter();
        let mut main=rows.next().filter(|t|key(&canonical(&t.dir))==key(&dir)).unwrap_or_else(||Tree::folder(dir.clone()));
        main.dir=dir.clone();
        let mut trees=vec![main];
        for mut row in rows {
            row.dir=canonical(&row.dir);
            if row.dir.is_dir() && seen.insert(key(&row.dir)) {
                row.primary=Some(dir.clone());
                row.main=false;
                trees.push(row);
            }
        }
        trees.insert(0,Tree::general_of(&dir));
        projects.push(Project { title:name(&dir),trees,prunable });
    }
    // 手动打开只添加当前目录，不扩展它所在的仓库。
    for dir in open {
        if !seen.contains(&key(&dir)) { add_open(&mut projects,dir); }
    }
    for tree in projects.iter_mut().flat_map(|p|&mut p.trees) {
        if tree.branch.is_empty() && !tree.general() && let Some(branch)=head(&tree.dir) { tree.branch=branch; }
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
    assert_eq!(scan(&[],vec![linked.clone()])[0].trees,[Tree::folder(linked.clone())]);
    assert!(scan(&[linked.clone()],vec![]).is_empty());
    let metadata=child.join(".git/worktrees/linked");
    std::fs::create_dir_all(&metadata).unwrap();
    std::fs::write(metadata.join("commondir"),"../..\n").unwrap();
    std::fs::write(linked.join(".git"),format!("gitdir: {}\n",metadata.display())).unwrap();
    assert_eq!(scan(std::slice::from_ref(&linked),vec![])[0].trees[1].dir,linked);
    let manual=scan(&[],vec![linked.clone()]);
    assert_eq!(manual.len(),1);
    assert_eq!(manual[0].root(),child);
    // 手动打开关联工作树时，项目仍带一条指向主仓库根目录的通用对话。
    assert_eq!(manual[0].trees.len(),2);
    assert!(manual[0].trees[0].general() && real(&manual[0].trees[0].dir)==child);
    assert_eq!(manual[0].trees[1].dir,linked);
    assert_eq!(scan(&[],vec![linked,child]).len(),1);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn general_identity_reattaches_only_on_its_own_real_root() {
        let dir=key(Path::new("C:/Project"));
        assert!(same_root(Some(&key(&general(Path::new("C:/Project")))),&dir));
        assert!(same_root(Some(&dir),&dir) && same_root(None,&dir));
        assert!(!same_root(Some(&key(&general(Path::new("C:/Other")))),&dir),"身份落在别的目录");
        assert!(!same_root(Some(&key(&general(Path::new("C:/Project")))),&key(&general(Path::new("C:/Project")))),"虚拟路径不能当实际目录");
        assert!(!same_root(None,&key(&general(Path::new("C:/Project")))));
    }
    #[test]
    fn scanned_repo_keeps_sibling_trees_and_counts_only_stale_entries() {
        let tmp=crate::config::TempDir(crate::config::temp_path());
        let repo=tmp.0.join("Group/Repo");
        let peer=tmp.0.join("Repo/topic");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&peer).unwrap();
        let data=format!("worktree {}\0branch refs/heads/main\0\0worktree {}\0branch refs/heads/topic\0\0worktree D:/missing\0prunable\0\0worktree D:/old\0prunable removed\0\0",repo.display(),peer.display());
        let list=scan_with(&[repo.clone()],vec![peer.clone()],|_|decode(data.as_bytes()));
        assert_eq!(list.len(),1);
        assert_eq!(list[0].prunable,2);
        assert_eq!(list[0].trees.len(),3);
        assert!(list[0].trees[0].general() && list[0].trees[1].main);
        let t=&list[0].trees[2];
        assert_eq!(t.dir,peer);
        assert_eq!(t.primary.as_ref(),Some(&repo));
        assert!(!t.main && t.branch=="topic");
    }

    #[test]
    fn local_paths_and_branches_do_not_define_the_same_identity() {
        let (rows,prunable)=decode("worktree C:/项目 A\0HEAD 123456789\0branch refs/heads/main\0\0worktree D:/独立/工作 树\0HEAD abcdef123\0detached\0\0worktree D:/gone\0prunable gone\0\0".as_bytes());
        assert_eq!(prunable,1);
        assert_eq!(rows.len(),2);
        assert!(rows[0].main && !rows[1].main);
        assert_eq!(rows[0].branch,"main");
        assert_eq!(rows[1].branch,"abcdef1");
        assert_eq!(key(&rows[0].dir),key(Path::new(r"\\?\c:\项目 a\")));
        assert_ne!(key(&rows[0].dir),key(Path::new("C:/other/项目 A")));
    }

    #[test]
    fn general_slot_is_a_virtual_identity_on_the_main_root() {
        let tmp=crate::config::TempDir(crate::config::temp_path());
        let repo=tmp.0.join("Repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let data=format!("worktree {}\0branch refs/heads/main\0\0",repo.display());
        let list=scan_with(std::slice::from_ref(&repo),vec![],|_|decode(data.as_bytes()));
        let [general,main]=list[0].trees.as_slice() else { panic!("{:?}",list[0].trees) };
        // 身份与主工作树不同，实际目录相同，磁盘上不新建目录，也没有分支。
        assert!(general.general() && !general.main && main.main && !main.general());
        assert_ne!(key(&general.dir),key(&main.dir));
        assert_eq!(real(&general.dir),main.dir.as_path());
        assert_eq!(real(&main.dir),main.dir.as_path());
        assert!(!general.dir.exists() && general.branch.is_empty());
        assert_eq!(list[0].root(),repo.as_path());
        assert_eq!(name(&general.dir),"Repo");
        for (en,label) in [(false,"通用对话"),(true,"General")] {
            crate::language::set(en);
            assert_eq!(general.label(),label);
        }
        crate::language::set(false);
        assert_eq!(list[0].prunable,0);
        // 重复插入同一身份或主工作树不会改变顺序，通用对话始终在最前。
        let mut again=list.clone();
        insert(&mut again,general.clone());
        insert(&mut again,main.clone());
        assert_eq!(again,list);
        let mut rebuilt=vec![];
        insert(&mut rebuilt,Tree { dir:repo.join("x"),branch:"x".into(),main:false,primary:Some(repo.clone()) });
        insert(&mut rebuilt,main.clone());
        assert!(rebuilt[0].trees[0].general() && rebuilt[0].trees[1].main);
        // 普通目录不补通用对话。
        let plain=tmp.0.join("Plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(scan(&[],vec![plain.clone()])[0].trees,[Tree::folder(plain)]);
    }
}
