mod command;
use std::{env,path::{Path,PathBuf},process::Command};

const BIN:&[u8]=include_bytes!(concat!(env!("OUT_DIR"),"/deckline-git.exe"));

// 仅给工作台自己的 Codex 服务添加命令入口，不改系统 PATH、项目配置或全局钩子。
pub struct Commands(PathBuf);

impl Drop for Commands {
    fn drop(&mut self) {
        for name in ["git.exe","gh.exe","glab.exe"] { let _=std::fs::remove_file(self.0.join(name)); }
        let _=std::fs::remove_dir(&self.0);
    }
}

fn wrapper(dir:&Path,base:&Path)->bool {
    dir.parent().is_some_and(|parent|parent.components().map(|c|c.as_os_str().to_ascii_lowercase())
        .eq(base.components().map(|c|c.as_os_str().to_ascii_lowercase())))
}

pub fn codex(cmd:&mut Command)->Result<Commands,String> {
    let path=env::var_os("PATH").ok_or("无法读取命令路径")?;
    let dirs=env::split_paths(&path).filter(|d|d.is_absolute()).collect::<Vec<_>>();
    let error="无法建立工作台命令守卫";
    let base=env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).ok_or(error)?.join("Deckline/Workbench/Commands");
    std::fs::create_dir_all(&base).map_err(|_|error)?;
    let dir=base.join(format!("{:?}",unsafe {windows::Win32::System::Com::CoCreateGuid()}.map_err(|_|error)?));
    std::fs::create_dir(&dir).map_err(|_|error)?;
    let guard=Commands(dir);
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

fn risky(line:&str)->bool {
    fn invocation(words:&[String])->bool {
        let Some((word,args))=words.split_first() else { return false };
        let name=word.rsplit(['\\','/']).next().unwrap_or("").to_ascii_lowercase();
        let tool=name.trim_end_matches(".exe");
        match tool {
            "git"|"gh"|"glab"=>command::dangerous(tool,args),
            "cmd"|"bash"|"sh"|"pwsh"|"powershell"=>args.iter().position(|v|matches!(v.to_ascii_lowercase().as_str(),"/c"|"-c"|"-lc"|"-command"))
                .is_some_and(|n|risky(&args[n+1..].join(" "))),
            "command"|"exec"|"call"|"if"|"then"|"else"|"do"|"!"=>invocation(args),
            _ if word.contains('=') && !word.starts_with('-')=>invocation(args),
            _=>false,
        }
    }
    let mut words=Vec::new();
    let mut word=String::new();
    let mut quote=None;
    for c in line.chars().chain(['\n']) {
        if let Some(end)=quote {
            if c==end { quote=None; } else { word.push(c); }
        } else if matches!(c,'\''|'"') { quote=Some(c); }
        else if c.is_whitespace() || matches!(c,';'|'|'|'&'|'('|')'|'{'|'}') {
            if !word.is_empty() { words.push(std::mem::take(&mut word)); }
            if c=='\n' || !c.is_whitespace() {
                if invocation(&words) { return true }
                words.clear();
            }
        } else { word.push(c); }
    }
    false
}

pub fn allow(line:&str,dir:&Path)->bool { !risky(line) || command::confirm(line,dir) }

#[test]
fn high_risk_commands_only() {
    for s in ["git commit -am test","git -C 'with space' push -f","git merge main","git rebase main","git branch -D x","pwsh -Command 'git push'","cmd /c git commit",
        "git branch --delete old","gh pr create","glab mr create","git status && git push","& 'C:\\Program Files\\Git\\cmd\\git.exe' push"] {
        assert!(risky(s),"{s}");
    }
    for s in ["git log","git diff --stat","git branch --list","git add src","git status","git show","cargo test","gh pr view 1","glab mr list","git merge-base HEAD main","echo 'git push'","rg 'git commit' src"] {
        assert!(!risky(s),"{s}");
    }
}

#[test]
fn launchers_forward_reads_and_deny_each_write_without_touching_a_repository() {
    use std::os::windows::process::CommandExt;
    let mut cmd=Command::new("git");
    let guard=codex(&mut cmd).unwrap();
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
}
