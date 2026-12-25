pub(super) mod prompt;
use std::{env,path::{Path,PathBuf}};
use crate::language::tr;

/// Git 已经启动、却不知道成没成时写的话，先中文后英文。工作台靠它认出来，停下来等人核对。
pub const UNKNOWN:[&str;2]=["Deckline Git 已启动，结果未知。请先核对实际状态，不要直接重试。","Deckline Git started, but the result is unknown. Check the actual state before retrying."];

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
#[repr(u8)]
pub enum Decision { Approved=1, Denied, TimedOut, WindowFailed, Changed }

impl Decision {
    fn tag(self)->&'static str {
        match self { Self::Approved=>"allow",Self::Denied=>"deny",Self::TimedOut=>"timeout",Self::WindowFailed=>"error",Self::Changed=>"changed" }
    }
    pub fn reason(self)->&'static str { self.reasons()[usize::from(crate::language::is_en())] }
    /// 先中文后英文。以前的记录可能是另一种语言写的，认的时候两种都看。
    pub fn reasons(self)->[&'static str;2] {
        match self {
            Self::Approved=>["Deckline 已批准本次 Git 操作","Deckline approved this Git operation."],
            Self::Changed=>["Deckline 未执行此 Git 操作。仓库、分支或远端配置已变化，请重新核对目标","Deckline did not run Git. Repository, branch or remote configuration changed."],
            Self::Denied=>["Deckline 用户拒绝了本次 Git 操作，请勿重试","Deckline user denied this Git operation. Do not retry."],
            Self::TimedOut=>["Deckline Git 确认弹窗超时未点击，请告知用户，不要自动重试","Deckline Git confirmation timed out without a click. Tell the user. Do not retry automatically."],
            Self::WindowFailed=>["Deckline Git 确认弹窗创建失败，请告知用户手动执行","Deckline could not open the Git confirmation window. Ask the user to run the command manually."],
        }
    }
}

// 仅在等待一次确认或派单期间比较本地状态。配置只在内存中取指纹，不保留远端地址或凭证。
#[derive(Clone,Debug,PartialEq,Eq,Hash)]
pub struct Scope {
    cwd:PathBuf,
    git:Option<PathBuf>,
    branch:Option<String>,
    config:Option<u64>,
}

impl Scope {
    pub fn stamp(dir:&Path)->u64 {
        use std::hash::{Hash,Hasher,DefaultHasher};
        let mut h=DefaultHasher::new();
        Self::capture(dir).hash(&mut h);
        h.finish()
    }
    pub fn capture(dir:&Path)->Self {
        use std::hash::{Hash,Hasher,DefaultHasher};
        fn small(path:&Path)->Option<String> {
            use std::io::Read;
            let mut text=String::new();
            let file=std::fs::File::open(path).ok()?;
            if !file.metadata().ok()?.is_file() { return None }
            file.take(8193).read_to_string(&mut text).ok()?;
            (text.len()<=8192).then_some(text)
        }
        let cwd=normalized(dir);
        let git=cwd.ancestors().map(|p|p.join(".git")).find(|p|p.exists()).map(|p|{
            if p.is_file() && let Some(raw)=small(&p)
                && let Some(link)=raw.trim().strip_prefix("gitdir: ") {
                return normalized(&p.parent().unwrap().join(link))
            }
            p
        });
        let branch=git.as_ref().and_then(|p|small(&p.join("HEAD")));
        let config=git.as_ref().map(|p|{
            let common=small(&p.join("commondir")).map_or_else(||p.clone(),|s|p.join(s.trim()));
            let mut hash=DefaultHasher::new();
            for file in [common.join("config"),p.join("config.worktree")] {
                // 配置只比较文件版本。避免在窗口线程读取远端凭据或异常大的配置文件。
                std::fs::metadata(file).ok().map(|m|(m.len(),m.modified().ok(),m.created().ok())).hash(&mut hash);
            }
            hash.finish()
        });
        Self { cwd,git,branch,config }
    }
}

fn api_write(args:&[String])->bool {
    let mut iter=args.iter().map(String::as_str);
    let mut data=false;
    let mut method=None;
    while let Some(word)=iter.next() {
        if word=="graphql" { return true }
        if matches!(word,"-X"|"--method") { method=Some(iter.next().unwrap_or("")); }
        else if let Some(value)=word.strip_prefix("--method=").or_else(||word.strip_prefix("-X")) { method=Some(value); }
        else if word.starts_with("-f") || word.starts_with("-F") || word.starts_with("--field") ||
            word.starts_with("--raw-field") || word.starts_with("--input") { data=true; }
    }
    method.map_or(data,|m|!m.eq_ignore_ascii_case("get") && !m.eq_ignore_ascii_case("head"))
}

pub fn dangerous(tool:&str,args:&[String])->bool {
    let mut rest=args.iter().map(String::as_str);
    while let Some(word)=rest.next() {
        if matches!(word,"-C"|"-c"|"--git-dir"|"--work-tree"|"--namespace"|"--config-env"|"--repo"|"-R"|"--hostname"|"-H") {
            rest.next();
            continue
        }
        if word.starts_with('-') { continue }
        let opts=&args[args.len()-rest.len()..];
        let flag=|s:&str,letters:&[char]|s.starts_with('-') && !s.starts_with("--") && s.contains(letters);
        return match (tool,word) {
            ("git","reset"|"clean"|"restore"|"pull"|"cherry-pick"|"revert"|"switch"|"checkout")=>true,
            ("git","tag")=>rest.any(|s|s=="--delete" || s=="--force" || flag(s,&['d','f'])),
            ("gh","repo"|"release"|"branch"|"issue"|"secret"|"variable"|"run"|"workflow"|"cache"|"ruleset"|"project"|"label"|"gist"|"ssh-key"|"gpg-key"|"extension")=>
                rest.any(|s|matches!(s,"delete"|"remove"|"archive"|"unarchive"|"rename"|"edit"|"transfer"|"close"|"reopen"|"disable"|"cancel"|"set"|"lock"|"unlock"|"sync"|"create"|"upload"|"merge"|"rerun"|"run")),
            ("gh"|"glab","api")=>api_write(opts),
            ("git","fetch"|"am"|"apply"|"update-ref"|"filter-branch")=>true,
            ("git","worktree")=>rest.any(|s|matches!(s,"add"|"remove"|"move"|"prune"|"lock"|"unlock"|"repair")),
            ("git","remote")=>rest.any(|s|matches!(s,"add"|"remove"|"rm"|"set-url"|"rename"|"prune"|"update"|"set-head"|"set-branches")),
            ("git","lfs")=>rest.any(|s|matches!(s,"fetch"|"pull"|"push"|"migrate"|"prune"|"lock"|"unlock"|"track"|"untrack"|"install"|"uninstall"|"checkout")) ,
            ("git","config")=>opts.iter().any(|s|s.starts_with("remote.") && (s.ends_with(".url") || s.ends_with(".pushurl")))
                && !opts.iter().any(|s|s.starts_with("--get") || s=="get") && rest.len()>1,
            ("git","commit"|"push"|"merge"|"rebase")=>true,
            ("git","branch")=>{
                opts.iter().any(|s|matches!(s.as_str(),"--delete"|"--move"|"--force"|"--copy"|"--edit-description"|"--unset-upstream") || s.starts_with("--set-upstream") || flag(s,&['d','D','f','M','m','c','C','u']))
                    || !opts.iter().any(|s|matches!(s.as_str(),"--list"|"-l"|"-a"|"--all"|"-r"|"--remotes"|"--contains"|"--no-contains"|"--merged"|"--no-merged"|"--points-at"))
                        && opts.iter().any(|s|!s.starts_with('-'))
            }
            ("gh","pr")|("glab","mr")=>rest.find(|s|!s.starts_with('-')).is_some_and(|s|
                matches!(s,"create"|"new"|"merge"|"close"|"reopen"|"edit"|"update"|"delete"|"approve"|"review"|"comment"|"ready"|"note"|"rebase")),
            _=>false,
        }
    }
    false
}

// 不解析 AI 输出里的授权，也不缓存允许结果。每条命令都由新的本机对话框做决定。
fn normalized(dir:&Path)->PathBuf {
    let path=dir.canonicalize().or_else(|_|std::path::absolute(dir)).unwrap_or_else(|_|dir.into());
    let s=path.to_string_lossy();
    if let Some(t)=s.strip_prefix(r"\\?\UNC\") { PathBuf::from(format!(r"\\{t}")) }
    else { PathBuf::from(s.trim_start_matches(r"\\?\")) }
}

// 只解析实际命令的全局选项，提交说明中的 -C 和 cd 不能改变展示目录。
fn target(line:&str,dir:&Path)->PathBuf {
    let mut cwd=dir.to_owned();
    let mut words=Vec::new();
    let mut word=String::new();
    let mut quote=None;
    let mut chars=line.chars().chain(['\n']).peekable();
    while let Some(c)=chars.next() {
        if c=='\\' && quote==Some('"') && chars.peek()==Some(&'"') { word.push(chars.next().unwrap()); continue }
        if let Some(end)=quote {
            if c==end { quote=None } else { word.push(c); }
            continue
        }
        if matches!(c,'\''|'"') { quote=Some(c); continue }
        let separator=matches!(c,';'|'&'|'|'|'\n'|'('|')');
        if !separator && !c.is_whitespace() { word.push(c); continue }
        if !word.is_empty() { words.push(std::mem::take(&mut word)); }
        if !separator || words.is_empty() { continue }
        let mut tokens=words.drain(..).skip_while(|w|w.contains('=') || w=="command");
        let Some(first)=tokens.next() else { continue };
        let tool=first.rsplit(['\\','/']).next().unwrap_or("").to_ascii_lowercase();
        if matches!(tool.as_str(),"cd"|"set-location") {
            if let Some(path)=tokens.find(|s|!matches!(s.to_ascii_lowercase().as_str(),"/d"|"-path"|"-literalpath")) { cwd.push(path); }
        } else if matches!(tool.as_str(),"git"|"git.exe"|"git.cmd"|"git.bat") {
            let args=tokens.collect::<Vec<_>>();
            if !dangerous("git",&args) { continue }
            let mut rest=args.iter();
            while let Some(option)=rest.next() {
                match option.as_str() {
                    "-C"=>if let Some(path)=rest.next() { cwd.push(path); },
                    "-c"|"--git-dir"|"--work-tree"|"--namespace"|"--config-env"=>{ rest.next(); }
                    s if s.starts_with("-C")=>cwd.push(&s[2..]),
                    s if !s.starts_with('-')=>break,
                    _=>{}
                }
            }
            break
        }
    }
    normalized(&cwd)
}

fn details(agent:&str,title:&str,command:&str,dir:&Path,session_dir:&Path)->String {
    let cwd=normalized(session_dir);
    let repo=target(command,dir);
    let mut text=format!("{agent}    {title}\r\n{}  {}",tr("目标仓库","Target repository"),repo.display());
    let scope=Scope::capture(&repo);
    if let Some(head)=scope.branch.as_deref() {
        let branch=head.trim().trim_start_matches("ref: refs/heads/");
        if !branch.contains(char::is_control) { text+=&format!("  ·  {} {branch}",tr("当前分支","Current branch")); }
    }
    if repo.to_string_lossy().to_lowercase()!=cwd.to_string_lossy().to_lowercase() {
        text+=&format!("\r\n{}  {}",tr("会话目录","Session directory"),cwd.display());
    }
    text
}

pub fn confirm(command:&str,dir:&Path)->Decision {
    if let Some(path)=env::var_os("DECKLINE_GIT_TEST_DENY") {
        use std::io::Write;
        if let Ok(mut f)=std::fs::OpenOptions::new().append(true).open(path) { let _=writeln!(f,"blocked"); }
        return Decision::Denied
    }
    prompt::read_theme();
    let agent=env::var("DECKLINE_GIT_AGENT").unwrap_or_else(|_|"Deckline".into());
    let key=if agent=="Gemini" { "DECKLINE_GIT_SESSION" } else { "CODEX_THREAD_ID" };
    let id=env::var(key).or_else(|_|env::var("DECKLINE_GIT_SESSION")).unwrap_or_default();
    let result=prompt::confirm(&agent,&id,command,dir);
    // 审计只记时间、来源、会话和命令指纹，防止参数中的凭据落入日志。
    if let Some(root)=env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).filter(|p|p.is_absolute()) {
        use std::{hash::{Hash,Hasher,DefaultHasher},io::Write};
        let dir=root.join("Deckline/Workbench");
        let mut hash=DefaultHasher::new();
        command.hash(&mut hash);
        let timestamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let clean=|s:&str|s.chars().filter(|c|!c.is_control()).take(128).collect::<String>();
        if std::fs::create_dir_all(&dir).is_ok() && let Ok(mut f)=std::fs::OpenOptions::new().create(true).append(true).open(dir.join("approvals.log")) {
            let _=writeln!(f,"{timestamp}\t{}\t{}\t{:016x}\t{}",clean(&agent),clean(&id),hash.finish(),result.tag());
        }
    }
    result
}

#[test]
fn command_directory_tracks_shell_and_git_changes() {
    let root=crate::config::TempDir(crate::config::temp_path());
    let base=root.0.join("Main");
    let peer=root.0.join("Peer tree");
    for d in [&base,&peer] { std::fs::create_dir_all(d).unwrap(); }
    for line in ["git -C '../Peer tree' push",r#"git -C "..\Peer tree" commit"#,
        "cd /d '../Peer tree' && git push","Set-Location -LiteralPath '../Peer tree'; git push",
        "cd ..; git -C 'Peer tree' push","git -C .. -C 'Peer tree' push","git status && git -C '../Peer tree' push"] {
        assert_eq!(target(line,&base),normalized(&peer),"{line}");
        assert_eq!(details("Claude","#1",line,&base,&base).lines().count(),3);
    }
    assert_eq!(details("Claude","#1","git commit -m 'cd ..'",&base,&base).lines().count(),2);
    assert_eq!(details("Codex","#1","git push",&peer,&base).lines().count(),3);
}
