mod command;
use std::{env,path::{Path,PathBuf},process::Command};

#[allow(unused_imports)]
pub use command::{Decision,prompt::{Session,CHANGED}};

const BIN:&[u8]=include_bytes!(concat!(std::env!("OUT_DIR"),"/deckline-git.exe"));

// 仅给工作台自己的 Codex 服务添加命令入口，不改系统 PATH、项目配置或全局钩子。
pub struct Commands(PathBuf,Option<std::fs::File>);

impl Commands {
    fn create(dir:PathBuf)->std::io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::create_dir(&dir)?;
        let lease=std::fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(dir.join("active"));
        match lease {
            Ok(file)=>Ok(Self(dir,Some(file))),
            Err(e)=>{ let _=std::fs::remove_dir(dir); Err(e) }
        }
    }
}

impl Commands {
    #[cfg(test)]
    pub fn path(&self)->&Path { &self.0 }
}

impl Drop for Commands {
    fn drop(&mut self) {
        for name in ["git.exe","gh.exe","glab.exe"] { let _=std::fs::remove_file(self.0.join(name)); }
        drop(self.1.take());
        let _=std::fs::remove_file(self.0.join("active"));
        let _=std::fs::remove_dir(&self.0);
    }
}

fn wrapper(dir:&Path,base:&Path)->bool {
    dir.parent().is_some_and(|parent|parent.components().map(|c|c.as_os_str().to_ascii_lowercase())
        .eq(base.components().map(|c|c.as_os_str().to_ascii_lowercase())))
}

// 规则 27：完整权限的 Codex 进程不装守卫入口。去掉外层工作台留下的入口和转发变量，命令直接找到真实工具。
pub fn plain(cmd:&mut Command)->Result<(),String> {
    let path=env::var_os("PATH").ok_or("无法读取命令路径")?;
    let base=env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).map(|p|p.join("Deckline/Workbench/Commands"));
    for tool in ["GIT","GH","GLAB"] { cmd.env_remove(format!("DECKLINE_REAL_{tool}")); }
    cmd.env("PATH",unguarded(&path,base.as_deref())?).env_remove("DECKLINE_GIT_AGENT");
    Ok(())
}

fn unguarded(path:&std::ffi::OsStr,base:Option<&Path>)->Result<std::ffi::OsString,String> {
    let dirs=env::split_paths(path).filter(|d|d.is_absolute() && base.is_none_or(|b|!wrapper(d,b)));
    env::join_paths(dirs).map_err(|_|"命令路径无效".into())
}

pub fn codex(cmd:&mut Command)->Result<Commands,String> {
    let path=env::var_os("PATH").ok_or("无法读取命令路径")?;
    let dirs=env::split_paths(&path).filter(|d|d.is_absolute()).collect::<Vec<_>>();
    let error="无法建立工作台命令守卫";
    let base=env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).ok_or(error)?.join("Deckline/Workbench/Commands");
    std::fs::create_dir_all(&base).map_err(|_|error)?;
    let dir=base.join(format!("{:?}",unsafe {windows::Win32::System::Com::CoCreateGuid()}.map_err(|_|error)?));
    let guard=Commands::create(dir).map_err(|_|error)?;
    let dirs=dirs.into_iter().filter(|dir|!wrapper(dir,&base)).collect::<Vec<_>>();
    for tool in ["git","gh","glab"] {
        let key=format!("DECKLINE_REAL_{}",tool.to_ascii_uppercase());
        cmd.env_remove(&key);
        // 在工作台内启动第二个服务时，PATH 首项可能是外层守卫。禁止把守卫本身作为转发目标。
        if let Some(exe)=dirs.iter().map(|d|d.join(format!("{tool}.exe"))).find(|p|p.is_file()) {
            std::fs::write(guard.0.join(format!("{tool}.exe")),BIN).map_err(|_|error)?;
            cmd.env(key,exe);
        }
    }
    let path=env::join_paths(std::iter::once(&guard.0).chain(&dirs)).map_err(|_|"命令路径无效")?;
    cmd.env("PATH",path).env("DECKLINE_GIT_AGENT","Codex");
    Ok(guard)
}

// 返回替换正文和尾部。单引号里的括号不闭合外层，双引号允许嵌套替换。
fn substitution(s:&str,depth:usize)->Option<(&str,&str)> {
    let backtick=s.starts_with('`');
    let body=if backtick { &s[1..] } else { s.strip_prefix("$(")? };
    let mut rest=body;
    let mut quote=None;
    let mut level=1;
    while let Some(c)=rest.chars().next() {
        let tail=&rest[c.len_utf8()..];
        if c=='\\' && quote!=Some('\'') {
            rest=tail.chars().next().map_or(tail,|ch|&tail[ch.len_utf8()..]);
            continue
        }
        if backtick {
            if c=='`' { return Some((&body[..body.len()-rest.len()],tail)) }
        } else if Some(c)==quote { quote=None; }
        else if quote!=Some('\'') && (c=='`' || rest.starts_with("$(")) {
            if depth>=64 { return None }
            rest=substitution(rest,depth+1)?.1;
            continue
        } else if quote.is_none() {
            match c {
                '\''|'"'=>quote=Some(c),
                '('=>level+=1,
                ')'=>{
                    level-=1;
                    if level==0 { return Some((&body[..body.len()-rest.len()],tail)) }
                }
                _=>{}
            }
        }
        rest=tail;
    }
    None
}

fn heredoc(s:&str)->Option<(String,bool,bool,&str)> {
    let s=s.strip_prefix("<<")?;
    if s.starts_with('<') { return None }
    let tabs=s.starts_with('-');
    let mut rest=s[usize::from(tabs)..].trim_start_matches([' ','\t']);
    let mut end=String::new();
    let mut quoted=false;
    let mut quote=None;
    while let Some(c)=rest.chars().next() {
        if quote.is_none() && (c.is_whitespace() || ";&|()<>".contains(c)) { break }
        rest=&rest[c.len_utf8()..];
        if quote==Some(c) { quote=None; }
        else if quote.is_none() && matches!(c,'\''|'"') { quoted=true; quote=Some(c); }
        else if c=='\\' && quote!=Some('\'') {
            quoted=true;
            let next=rest.chars().next()?;
            end.push(next);
            rest=&rest[next.len_utf8()..];
        } else { end.push(c); }
    }
    (!end.is_empty() || quoted).then_some((end,quoted,tabs,rest))
}

fn risky(line:&str)->bool { scan_shell(line,0,false) }

fn scan_shell(line:&str,depth:usize,expansions_only:bool)->bool {
    if depth>=64 { return true }
    fn invocation(words:&[String],depth:usize)->bool {
        let Some((word,args))=words.split_first() else { return false };
        let name=word.rsplit(['\\','/']).next().unwrap_or("").to_ascii_lowercase();
        let tool=name.strip_suffix(".exe").or_else(||name.strip_suffix(".cmd")).or_else(||name.strip_suffix(".bat")).unwrap_or(&name);
        if matches!(tool,"pwsh"|"powershell") && args.iter().any(|v|{
            let flag=v.to_ascii_lowercase();
            flag.len()>=2 && "-encodedcommand".starts_with(&flag) || flag.starts_with("-enc:") || flag=="-ec"
        }) { return true }
        match tool {
            "git"|"gh"|"glab"=>command::dangerous(tool,args),
            "cmd"|"bash"|"sh"|"pwsh"|"powershell"=>args.iter().position(|v|matches!(v.to_ascii_lowercase().as_str(),"/c"|"-c"|"-lc"|"-command"))
                .is_some_and(|n|scan_shell(&args[n+1..].join(" "),depth+1,false)),
            "command"|"exec"|"call"|"if"|"then"|"else"|"do"|"!"=>invocation(args,depth),
            _ if word.contains('=') && !word.starts_with('-')=>invocation(args,depth),
            _=>false,
        }
    }
    let mut words=Vec::new();
    let mut word=String::new();
    let mut quote=None;
    let mut documents=Vec::new();
    let mut rest=line;
    while let Some(c)=rest.chars().next() {
        let tail=&rest[c.len_utf8()..];
        if quote!=Some('\'') {
            if c=='\\' && tail.starts_with("$(") && quote.is_none() && !expansions_only && let Some((body,after))=substitution(tail,depth) {
                if scan_shell(body,depth+1,true) { return true }
                rest=after;
                continue
            }
            if let Some(ch)=tail.chars().next() && (c=='\\' && matches!(ch,'`'|'$'|'\\'|'"'|'\''|'\n') || c=='^' && matches!(ch,'"'|'\'')) {
                if ch!='\n' { word.push(ch); }
                rest=&tail[ch.len_utf8()..];
                continue
            }
            if c=='`' || rest.starts_with("$(") {
                if let Some((body,after))=substitution(rest,depth) {
                    if scan_shell(body,depth+1,false) { return true }
                    rest=after;
                    continue
                }
                // PowerShell 也会用单个反引号转义命令名。
                if c=='`' { rest=tail; continue }
            }
        }
        if expansions_only { rest=tail; continue }
        if quote.is_none() && c=='<' && let Some((end,quoted,tabs,after))=heredoc(rest) {
            if !word.is_empty() { words.push(std::mem::take(&mut word)); }
            documents.push((end,quoted,tabs));
            rest=after;
            continue
        }
        rest=tail;
        if let Some(end)=quote {
            if c==end { quote=None; } else { word.push(c); }
        } else if matches!(c,'\''|'"') { quote=Some(c); }
        else if c.is_whitespace() || matches!(c,';'|'|'|'&'|'('|')'|'{'|'}') {
            if !word.is_empty() { words.push(std::mem::take(&mut word)); }
            if c=='\n' || !c.is_whitespace() {
                if invocation(&words,depth) { return true }
                words.clear();
            }
            if c=='\n' {
                for (end,quoted,tabs) in documents.drain(..) {
                    let start=rest;
                    let mut len=0;
                    for row in start.split_inclusive('\n') {
                        rest=&rest[row.len()..];
                        let text=row.trim_end_matches(['\r','\n']);
                        if (if tabs { text.trim_start_matches('\t') } else { text })==end { break }
                        len+=row.len();
                    }
                    if !quoted && scan_shell(&start[..len],depth+1,true) { return true }
                }
            }
        } else { word.push(c); }
    }
    if expansions_only { return false }
    if !word.is_empty() { words.push(word); }
    invocation(&words,depth)
}


#[test]
fn shell_literals_and_substitutions() {
    for line in ["python - <<'EOF'\n... `git push -u` ...\nEOF","cat <<-\"END\"\n\t`git reset --hard`\n\tEND",
        "echo '`git push`'","cat <<\\EOF\n$(git push)\ngit push\nEOF","cat <<EOF\ngit reset --hard\nEOF",
        r"echo \`git push\`",r"echo \$(git push)","echo \"\\$(git push)\""] {
        assert!(!risky(line),"{line}");
    }
    for line in ["echo `git push`","echo \"`git push`\"","echo $(git push)","cat <<EOF\n`git push`\nEOF",
        "echo \"$(echo $(git push))\"","cat <<EOF\n'$(git push)'\nEOF","cat <<'END'\nEND text\nEND\ngit push"] {
        assert!(risky(line),"{line}");
    }
}

#[test]
fn high_risk_commands_only() {
    for line in ["git reset --hard","git.cmd clean -fd","git.bat checkout -- a","git restore a","git pull","git cherry-pick x",
        "git revert x","git branch -M old new","git branch -f b","git tag -d v","gh repo delete r","gh release delete v",
        "echo `git push`","pwsh -Enc X","powershell.exe -EncodedCommand X",r#"pwsh -c "git -C \"a b\" push""#] {
        assert!(risky(line),"{line}");
    }
    for s in ["git commit -am test","git -C 'with space' push -f","git merge main","git rebase main","git branch -D x","pwsh -Command 'git push'","cmd /c git commit",
        "git branch --delete old","gh pr create","glab mr create","git status && git push","& 'C:\\Program Files\\Git\\cmd\\git.exe' push"] {
        assert!(risky(s),"{s}");
    }
    for s in ["git log","git diff --stat","git branch --list","git add src","git status","git show","cargo test","gh pr view 1","glab mr list","git merge-base HEAD main","echo 'git push'","rg 'git commit' src"] {
        assert!(!risky(s),"{s}");
    }
}

// 规则 27：受守卫进程的入口不认任何线程编号或标记，高危命令一律确认；完整权限进程的命令路径里没有入口。
#[test]
fn guarded_launcher_ignores_thread_ids_and_full_processes_have_no_launcher() {
    use std::os::windows::process::CommandExt;
    let mut cmd=Command::new("git");
    let guard=codex(&mut cmd).unwrap();
    let exe=guard.0.join("git.exe");
    if !exe.exists() { std::fs::write(&exe,BIN).unwrap(); }
    let log=guard.0.join("denied");
    std::fs::write(&log,"").unwrap();
    let real=PathBuf::from(env::var_os("SystemRoot").unwrap()).join("System32/where.exe");
    // 旧版的标记目录即使被伪造出来也不再生效。
    std::fs::create_dir_all(guard.0.join("full")).unwrap();
    std::fs::write(guard.0.join("full").join("forged-thread"),"").unwrap();
    for thread in [Some("forged-thread"),None] {
        let mut c=Command::new(&exe);
        c.creation_flags(0x08000000).current_dir(&guard.0).env("DECKLINE_GIT_TEST_DENY",&log).env("DECKLINE_REAL_GIT",&real)
            .env_remove("CODEX_THREAD_ID").args(["push","--force"]);
        if let Some(t)=thread { c.env("CODEX_THREAD_ID",t); }
        let out=c.output().unwrap();
        assert_eq!(out.status.code(),Some(126),"{thread:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("Deckline"));
    }
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(),2);
    std::fs::remove_file(guard.0.join("full").join("forged-thread")).unwrap();
    std::fs::remove_dir(guard.0.join("full")).unwrap();
    std::fs::remove_file(&log).unwrap();
    // 完整权限进程：PATH 里没有任何工作台入口，也不带转发变量。
    let base=guard.0.parent().unwrap();
    let system=PathBuf::from(env::var_os("SystemRoot").unwrap());
    let path=unguarded(&env::join_paths([guard.0.clone(),system.clone()]).unwrap(),Some(base)).unwrap();
    assert_eq!(env::split_paths(&path).collect::<Vec<_>>(),[system]);
    let mut full=Command::new("git");
    full.env("DECKLINE_REAL_GIT","x").env("DECKLINE_GIT_AGENT","Codex");
    plain(&mut full).unwrap();
    let path=full.get_envs().find(|(k,_)|*k=="PATH").and_then(|(_,v)|v).unwrap().to_owned();
    assert!(env::split_paths(&path).all(|d|!wrapper(&d,base)));
    assert!(["DECKLINE_REAL_GIT","DECKLINE_GIT_AGENT"].iter().all(|n|full.get_envs().any(|(k,v)|k==*n && v.is_none())));
    let dir=guard.0.clone();
    drop(guard);
    assert!(!dir.exists());
}

#[test]
fn launchers_forward_reads_and_deny_each_write_without_touching_a_repository() {
    use std::os::windows::process::CommandExt;
    let mut cmd=Command::new("git");
    let guard=codex(&mut cmd).unwrap();
    let dir=guard.0.clone();
    assert!(std::fs::File::open(dir.join("active")).is_err());
    assert!(dir.join("active").is_file());
    let log=guard.0.join("denied");
    std::fs::write(&log,"").unwrap();
    for (name,args) in [("git","commit -m demo"),("git","push --force"),("git","merge main"),("git","rebase main"),
        ("git","branch -D test"),("gh","pr create"),("glab","mr create")] {
        let exe=guard.0.join(format!("{name}.exe"));
        if !exe.exists() { std::fs::write(&exe,BIN).unwrap(); }
        let result=Command::new(exe).creation_flags(0x08000000).current_dir(&guard.0)
            .env("DECKLINE_GIT_TEST_DENY",&log).env(format!("DECKLINE_REAL_{}",name.to_ascii_uppercase()),"missing-test-only.exe")
            .args(args.split_whitespace()).output().unwrap();
        assert_eq!(result.status.code(),Some(126));
        assert!(String::from_utf8_lossy(&result.stderr).contains("Deckline"));
    }
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(),7);
    std::fs::remove_file(log).unwrap();
    if let Some((_,Some(real)))=cmd.get_envs().find(|(k,_)|*k=="DECKLINE_REAL_GIT") {
        assert!(!wrapper(Path::new(real).parent().unwrap(),guard.0.parent().unwrap()));
        let out=Command::new(guard.0.join("git.exe")).env("DECKLINE_REAL_GIT",real).creation_flags(0x08000000).arg("--version").output().unwrap();
        assert!(out.status.success() && out.stdout.starts_with(b"git version"));
    }
    drop(guard);
    assert!(!dir.exists());
}
