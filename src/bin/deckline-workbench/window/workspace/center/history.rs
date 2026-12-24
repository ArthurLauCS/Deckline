//! 技能的更新历史。放在 git 仓库里的读真实提交；其余几处没有历史，由工作台自己记一份，
//! 连同「哪个 AI、哪条会话、因为哪句话」一起写下。只读技能目录，记录放在工作台自己的目录里。
use super::*;
use crate::language::tr;
use std::{io::Write,os::windows::process::CommandExt,process::{Command,Stdio},sync::Mutex,time::Duration};

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Store { Git, Ours }

#[derive(Clone,Debug)]
pub(super) struct Revision {
    pub store:Store,
    pub hash:String,
    pub at:i64,
    pub why:String,
    /// 提交说明的其余部分；工作台自己的记录里是 AI 和会话名。
    pub detail:String,
    pub plus:usize,
    pub minus:usize,
}

impl Revision {
    /// 自动同步一类的提交没写原因。
    pub(super) fn silent(&self)->bool { self.why.is_empty() || self.why.to_lowercase().starts_with("auto sync") || self.why.starts_with("自动同步") }
}

#[derive(Clone,Default,Debug)]
pub(super) struct Log {
    /// 所在的 git 仓库。没有就只有工作台自己的记录。
    pub repo:Option<PathBuf>,
    /// 改了还没提交的文件数。
    pub dirty:usize,
    pub items:Vec<Revision>,
}

fn store()->Option<PathBuf> {
    #[cfg(test)]
    { Some(std::env::temp_dir().join(format!("deckline-skill-log-{}",std::process::id()))) }
    #[cfg(not(test))]
    { std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).map(|p|p.join("Deckline/Workbench/SkillHistory")) }
}

fn command(args:&[&str])->Command {
    let mut cmd=Command::new("git");
    cmd.args(["-c","core.quotePath=false","-c","core.autocrlf=false","-c","core.safecrlf=false","-c","core.longpaths=true"]).args(args).creation_flags(0x08000000)
        .env("GIT_TERMINAL_PROMPT","0").env_remove("GIT_DIR").env_remove("GIT_INDEX_FILE").env_remove("GIT_WORK_TREE").stdin(Stdio::null()).stderr(Stdio::null());
    cmd
}

fn text(cmd:&mut Command)->Option<String> {
    let out=cmd.output().ok()?;
    out.status.success().then(||String::from_utf8_lossy(&out.stdout).into_owned())
}

/// 每一处技能目录在记录里是单独一条分支。
fn branch(root:&Path)->String {
    use std::hash::{DefaultHasher,Hash,Hasher};
    let mut h=DefaultHasher::new();
    inventory::id(root).hash(&mut h);
    format!("refs/heads/{:016x}",h.finish())
}

/// 由工作台记历史的几处。项目里的技能跟着项目自己的 git 走。
fn roots()->Vec<PathBuf> {
    let home=std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let mut all=[".claude/skills",".codex/skills",".agents/skills",".gemini/config/skills",".gemini/config/plugins"].map(|p|home.join(p)).to_vec();
    all.extend(crate::profile::skill_folder());
    all.retain(|p|p.is_absolute() && p.is_dir());
    all
}

const FORMAT:&str="--format=%x1e%H%x1f%at%x1f%s%x1f%b%x1f";

fn parse(raw:&str,store:Store)->Vec<Revision> {
    raw.split('\x1e').filter_map(|item|{
        let mut parts=item.splitn(5,'\x1f');
        let (hash,at,why,detail,stat)=(parts.next()?,parts.next()?,parts.next()?,parts.next()?,parts.next()?);
        let (plus,minus)=stat.lines().filter_map(|l|{ let mut n=l.split('\t'); Some((n.next()?.parse::<usize>().ok()?,n.next()?.parse::<usize>().ok()?)) }).fold((0,0),|(a,b),(x,y)|(a+x,b+y));
        Some(Revision { store,hash:hash.into(),at:at.parse().ok()?,why:why.trim().into(),detail:detail.trim().into(),plus,minus })
    }).collect()
}

/// 读一个技能文件夹的历史，新的在前。
pub(super) fn log(folder:&Path)->Log {
    let mut log=Log::default();
    let here=folder.display().to_string();
    let tracked=text(command(&["-C",&here,"ls-files","--","."]).stdout(Stdio::piped())).is_some_and(|s|!s.trim().is_empty());
    if tracked && let Some(top)=text(&mut command(&["-C",&here,"rev-parse","--show-toplevel"])) {
        log.repo=Some(PathBuf::from(top.trim()));
        log.dirty=text(&mut command(&["-C",&here,"--no-optional-locks","status","--porcelain","--untracked-files=all","--","."])).map_or(0,|s|s.lines().count());
        log.items=text(&mut command(&["-C",&here,"log","-n","200","--no-merges","--numstat",FORMAT,"--","."])).map(|s|parse(&s,Store::Git)).unwrap_or_default();
    }
    if let Some((store,root))=store().zip(roots().into_iter().find(|r|inventory::id(folder).starts_with(&(inventory::id(r)+"\\")))) {
        log.items.extend(ours(&store,&root,folder));
        log.items.sort_by_key(|r|std::cmp::Reverse(r.at));
    }
    log
}

/// 工作台自己的记录。第一次存底不算更新，有 git 历史时不列出来。
fn ours(store:&Path,root:&Path,folder:&Path)->Vec<Revision> {
    let Ok(rel)=folder.strip_prefix(root) else { return vec![] };
    let (git,rel)=(format!("--git-dir={}",store.display()),rel.display().to_string().replace('\\',"/"));
    text(&mut command(&[&git,"log","-n","200","--numstat",FORMAT,&branch(root),"--",&rel])).map(|s|parse(&s,Store::Ours)).unwrap_or_default()
}

/// 一次更新改了什么，在更新记录下面展开看。
pub(super) fn patch(folder:&Path,rev:&Revision)->Option<String> {
    let here=folder.display().to_string();
    let show=["show","--format=","--no-color","--no-ext-diff","--find-renames","--unified=3","--default-prefix",&rev.hash,"--"];
    let raw=match rev.store {
        Store::Git=>text(command(&["-C",&here]).args(show).arg("."))?,
        Store::Ours=>{
            let root=roots().into_iter().find(|r|folder.starts_with(r))?;
            text(command(&[&format!("--git-dir={}",store()?.display())]).args(show).arg(folder.strip_prefix(root).ok()?.display().to_string().replace('\\',"/")))?
        }
    };
    (!raw.trim().is_empty() && raw.len()<8*1024*1024).then_some(raw)
}

/// 一条会话刚做完一轮，技能要是变了，原因大概就是这一句。
#[derive(Clone,Debug)]
struct Turn { agent:&'static str,title:String,prompt:String }
static TURNS:Mutex<Vec<Turn>>=Mutex::new(Vec::new());
static BUSY:Mutex<bool>=Mutex::new(false);

/// 一轮结束时调用。在后台比一遍技能目录，有变化才记。
pub(in crate::window) fn turn_ended(agent:&'static str,title:&str,prompt:&str) {
    if cfg!(test) { return }
    {
        let mut turns=TURNS.lock().unwrap_or_else(|e|e.into_inner());
        turns.push(Turn { agent,title:title.chars().take(60).collect(),prompt:prompt.chars().take(600).collect() });
        let extra=turns.len().saturating_sub(8);
        turns.drain(..extra);
    }
    watch(Duration::from_secs(2));
}

/// 打开工作台后先存一份底，之后的变化才有得比。
pub(in crate::window) fn start() { if !cfg!(test) { watch(Duration::from_secs(20)); } }

fn watch(delay:Duration) {
    {
        let mut busy=BUSY.lock().unwrap_or_else(|e|e.into_inner());
        if std::mem::replace(&mut *busy,true) { return }
    }
    std::thread::spawn(move ||{
        std::thread::sleep(delay);
        *BUSY.lock().unwrap_or_else(|e|e.into_inner())=false;
        let turns=std::mem::take(&mut *TURNS.lock().unwrap_or_else(|e|e.into_inner()));
        if let Some(store)=store() { snapshot(&store,&roots(),&turns); }
    });
}

/// 整处存一份，和上一份一样就不记。
fn snapshot(store:&Path,roots:&[PathBuf],turns:&[Turn])->usize {
    static LOCK:Mutex<()>=Mutex::new(());
    let _one=LOCK.lock().unwrap_or_else(|e|e.into_inner());
    if !store.join("HEAD").exists() {
        if std::fs::create_dir_all(store).is_err() || text(&mut command(&["init","-q","--bare",&store.display().to_string()])).is_none() { return 0 }
        // 密钥一类的文件不进记录，依赖目录和压缩包也不记。
        let _=std::fs::write(store.join("info/exclude"),".env*\n*.pem\n*.key\nnode_modules/\n.trash/\n__pycache__/\n*.zip\n*.exe\n");
    }
    let message=reason(turns);
    roots.iter().filter(|root|record(store,root,&message).is_some_and(|new|new)).count()
}

fn record(store:&Path,root:&Path,message:&str)->Option<bool> {
    let name=branch(root);
    let git=|args:&[&str]|{
        let mut cmd=command(&[&format!("--git-dir={}",store.display()),&format!("--work-tree={}",root.display())]);
        cmd.args(args).current_dir(root).env("GIT_INDEX_FILE",store.join(format!("index-{}",name.rsplit('/').next().unwrap_or("x"))));
        for who in ["AUTHOR","COMMITTER"] { cmd.env(format!("GIT_{who}_NAME"),"Deckline").env(format!("GIT_{who}_EMAIL"),"deckline@localhost"); }
        cmd
    };
    // 指到别处的链接不记，正本那一处会记。
    let links=std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e|super::share::is_link(&e.path())).filter_map(|e|Some(format!(":(exclude,literal){}",e.file_name().to_str()?))).collect::<Vec<_>>();
    text(git(&["add","-A","--","."]).args(links))?;
    let tree=text(&mut git(&["write-tree"]))?.trim().to_owned();
    let last=text(&mut git(&["rev-parse","-q","--verify",&name])).map(|s|s.trim().to_owned());
    if let Some(last)=&last && text(&mut git(&["rev-parse",&format!("{last}^{{tree}}")]))?.trim()==tree { return Some(false) }
    let mut cmd=git(&["commit-tree",&tree]);
    if let Some(last)=&last { cmd.args(["-p",last]); }
    let mut child=cmd.args(["-F","-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    child.stdin.take()?.write_all(if last.is_none() { BASE } else { message }.as_bytes()).ok()?;
    let out=child.wait_with_output().ok()?;
    let new=String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || new.is_empty() { return None }
    text(&mut git(&["update-ref",&name,&new]))?;
    Some(true)
}

const BASE:&str="开始记录";
pub(super) fn first(rev:&Revision)->bool { rev.store==Store::Ours && rev.why==BASE }

/// 记录的第一行写原因，后面写是谁。同时有几条会话在跑时都列出来。
fn reason(turns:&[Turn])->String {
    let line=|s:&str|s.lines().map(str::trim).find(|l|!l.is_empty()).unwrap_or("").chars().take(120).collect::<String>();
    match turns {
        []=>tr("不是在工作台里改的","Changed outside the workbench").into(),
        [t]=>format!("{}\n\n{} · {}",line(&t.prompt),t.agent,t.title),
        many=>format!("{}\n\n{}",tr("这几条会话之一改的","Changed by one of these chats"),many.iter().map(|t|format!("{} · {}：{}",t.agent,t.title,line(&t.prompt))).collect::<Vec<_>>().join("\n")),
    }
}

#[test]
fn skill_changes_are_recorded_with_the_message_that_caused_them() {
    let base=std::env::temp_dir().join(format!("deckline-skill-watch-{}",std::process::id()));
    let (store,root)=(base.join("store"),base.join("skills"));
    let folder=root.join("清单");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(root.join("other")).unwrap();
    std::fs::write(folder.join("SKILL.md"),"一\n").unwrap();
    std::fs::write(folder.join(".env"),"KEY=1\n").unwrap();
    std::fs::write(root.join("other/SKILL.md"),"x\n").unwrap();
    let roots=[root.clone()];
    let turn=|prompt:&str|Turn { agent:"Claude",title:"整理技能".into(),prompt:prompt.into() };
    assert_eq!(snapshot(&store,&roots,&[turn("第一次不算原因")]),1);
    assert_eq!(snapshot(&store,&roots,&[turn("没有变化就不记")]),0);
    std::fs::write(folder.join("SKILL.md"),"一\n二\n").unwrap();
    assert_eq!(snapshot(&store,&roots,&[turn("\n把检查步骤写清楚\n第二行")]),1);
    std::fs::write(root.join("other/SKILL.md"),"y\n").unwrap();
    assert_eq!(snapshot(&store,&roots,&[turn("甲"),turn("乙")]),1);
    std::fs::write(folder.join("SKILL.md"),"二\n").unwrap();
    assert_eq!(snapshot(&store,&roots,&[]),1);
    let log=ours(&store,&root,&folder);
    assert_eq!(log.iter().map(|r|(r.why.as_str(),r.plus,r.minus)).collect::<Vec<_>>(),[("不是在工作台里改的",0,1),("把检查步骤写清楚",1,0),("开始记录",1,0)],"别的技能变了不算它的更新");
    assert_eq!(log[1].detail,"Claude · 整理技能");
    assert!(first(&log[2]) && !log[1].silent());
    let other=ours(&store,&root,&root.join("other"));
    assert!(other[0].detail.contains("甲") && other[0].detail.contains("乙"));
    let files=text(&mut command(&[&format!("--git-dir={}",store.display()),"ls-tree","-r","--name-only",&branch(&root)])).unwrap();
    assert!(!files.contains(".env"),"{files}");
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn git_history_lists_reasons_and_flags_silent_syncs() {
    let raw="\x1ea1\x1f100\x1fdemo: 说明原因\x1f正文第一行\n第二行\n\x1f\n3\t1\tSKILL.md\n-\t-\tlogo.png\n\x1eb2\x1f50\x1fauto sync DESKTOP 2026\x1f\x1f\n0\t2\ta.md\n";
    let all=parse(raw,Store::Git);
    assert_eq!(all.iter().map(|r|(r.hash.as_str(),r.at,r.plus,r.minus,r.silent())).collect::<Vec<_>>(),[("a1",100,3,1,false),("b2",50,0,2,true)]);
    assert_eq!(all[0].detail,"正文第一行\n第二行");
}
