pub(super) mod prompt;
use std::{env,path::{Path,PathBuf}};
use crate::language::tr;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
#[repr(u8)]
pub enum Decision { Approved=1, Denied, TimedOut, WindowFailed }

impl Decision {
    fn tag(self)->&'static str {
        match self { Self::Approved=>"allow",Self::Denied=>"deny",Self::TimedOut=>"timeout",Self::WindowFailed=>"error" }
    }
    pub fn reason(self)->&'static str {
        match self {
            Self::Approved=>tr("Deckline 已批准本次 Git 操作","Deckline approved this Git operation."),
            Self::Denied=>tr("Deckline 用户拒绝了本次 Git 操作，请勿重试","Deckline user denied this Git operation. Do not retry."),
            Self::TimedOut=>tr("Deckline Git 确认弹窗超时未点击，请告知用户，不要自动重试","Deckline Git confirmation timed out without a click. Tell the user. Do not retry automatically."),
            Self::WindowFailed=>tr("Deckline Git 确认弹窗创建失败，请告知用户手动执行","Deckline could not open the Git confirmation window. Ask the user to run the command manually."),
        }
    }
}

pub fn dangerous(tool:&str,args:&[String])->bool {
    let mut rest=args.iter().map(String::as_str);
    while let Some(word)=rest.next() {
        if matches!(word,"-C"|"-c"|"--git-dir"|"--work-tree"|"--namespace"|"--config-env"|"--repo"|"-R"|"--hostname"|"-H") {
            rest.next();
            continue
        }
        if word.starts_with('-') { continue }
        let flag=|s:&str,letters:&[char]|s.starts_with('-') && !s.starts_with("--") && s.contains(letters);
        return match (tool,word) {
            ("git","reset"|"clean"|"restore"|"pull"|"cherry-pick"|"revert"|"switch"|"checkout")=>true,
            ("git","tag")=>rest.any(|s|s=="--delete" || s=="--force" || flag(s,&['d','f'])),
            ("gh","repo"|"release"|"branch"|"issue"|"secret"|"variable"|"run"|"workflow"|"cache"|"ruleset"|"project"|"label"|"gist"|"ssh-key"|"gpg-key"|"extension")=>
                rest.any(|s|matches!(s,"delete"|"remove"|"archive"|"unarchive"|"rename"|"edit"|"transfer"|"close"|"reopen"|"disable"|"cancel"|"set"|"lock"|"unlock"|"sync"|"create"|"upload"|"merge"|"rerun"|"run")),
            ("gh","api")=>rest.any(|s|matches!(s.to_ascii_lowercase().as_str(),"delete"|"post"|"patch"|"put"|"graphql") || s.starts_with("-X") || s.starts_with("--method") || s.starts_with("-f") || s.starts_with("-F") || s.starts_with("--field") || s.starts_with("--raw-field") || s.starts_with("--input")),
            ("git","commit"|"push"|"merge"|"rebase")=>true,
            ("git","branch")=>rest.any(|s|matches!(s,"--delete"|"--move"|"--force") || flag(s,&['d','D','f','M','m'])),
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
    let key=match agent.as_str() { "Claude"=>"DECKLINE_CLAUDE_ID","Gemini"=>"DECKLINE_GIT_SESSION",_=>"CODEX_THREAD_ID" };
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
