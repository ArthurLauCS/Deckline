mod prompt;
use std::{env,path::Path};

pub fn dangerous(tool:&str,args:&[String])->bool {
    let mut rest=args.iter().map(String::as_str);
    while let Some(word)=rest.next() {
        if matches!(word,"-C"|"-c"|"--git-dir"|"--work-tree"|"--namespace"|"--config-env"|"--repo"|"-R"|"--hostname"|"-H") {
            rest.next();
            continue
        }
        if word.starts_with('-') { continue }
        return match (tool,word) {
            ("git","commit"|"push"|"merge"|"rebase")=>true,
            ("git","branch")=>rest.any(|s|s=="--delete" || s.starts_with('-') && !s.starts_with("--") && s.contains(['d','D'])),
            ("gh","pr")|("glab","mr")=>rest.find(|s|!s.starts_with('-')).is_some_and(|s|
                matches!(s,"create"|"new"|"merge"|"close"|"reopen"|"edit"|"update"|"delete"|"approve"|"review"|"comment"|"ready"|"note"|"rebase")),
            _=>false,
        }
    }
    false
}

// 不解析 AI 输出里的授权，也不缓存允许结果。每条命令都由新的本机对话框做决定。
pub fn confirm(command:&str,dir:&Path)->bool {
    if let Some(path)=env::var_os("DECKLINE_GIT_TEST_DENY") {
        use std::io::Write;
        if let Ok(mut f)=std::fs::OpenOptions::new().append(true).open(path) { let _=writeln!(f,"blocked"); }
        return false
    }
    let agent=env::var("DECKLINE_GIT_AGENT").unwrap_or_else(|_|"Deckline".into());
    let key=match agent.as_str() { "Claude"=>"DECKLINE_CLAUDE_ID","Gemini"=>"DECKLINE_GIT_SESSION",_=>"CODEX_THREAD_ID" };
    let id=env::var(key).or_else(|_|env::var("DECKLINE_GIT_SESSION")).unwrap_or_default();
    let details=format!("{agent}    {id}\r\n{}",dir.display());
    if command.contains('\0') || details.contains('\0') || details.len()+command.len()>16384 { return false }
    prompt::show(details,command.to_owned())
}
