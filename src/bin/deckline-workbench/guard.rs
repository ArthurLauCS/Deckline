mod command;
use std::{env,path::{Path,PathBuf},process::Command};
use crate::language::tr;

#[allow(unused_imports)]
pub use command::{Decision,Scope,UNKNOWN,prompt::{Session,CHANGED}};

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

// 完整权限的 Codex 进程不装守卫入口。去掉外层工作台留下的入口和转发变量，命令直接找到真实工具。
// 新客户端只接收本次会话的工作台标识，保留客户端自己的全局策略及 Orca 身份核查。
pub fn clear_session(cmd:&mut Command) {
    for name in ["DECKLINE_GIT_SESSION","DECKLINE_GIT_AGENT","DECKLINE_GEMINI_DIR","DECKLINE_GEMINI_FILES","DECKLINE_PIPE","DECKLINE_TOKEN","DECKLINE_EXE"] {
        cmd.env_remove(name);
    }
}

pub fn plain(cmd:&mut Command)->Result<(),String> {
    clear_session(cmd);
    let path=env::var_os("PATH").ok_or(tr("无法读取命令路径","Could not read the command path"))?;
    let base=env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).map(|p|p.join("Deckline/Workbench/Commands"));
    for tool in ["GIT","GH","GLAB"] { cmd.env_remove(format!("DECKLINE_REAL_{tool}")); }
    cmd.env("PATH",unguarded(&path,base.as_deref())?).env_remove("DECKLINE_GIT_AGENT");
    Ok(())
}

fn unguarded(path:&std::ffi::OsStr,base:Option<&Path>)->Result<std::ffi::OsString,String> {
    let dirs=env::split_paths(path).filter(|d|d.is_absolute() && base.is_none_or(|b|!wrapper(d,b)));
    env::join_paths(dirs).map_err(|_|tr("命令路径无效","The command path is invalid").into())
}

pub fn codex(cmd:&mut Command)->Result<Commands,String> {
    clear_session(cmd);
    let path=env::var_os("PATH").ok_or(tr("无法读取命令路径","Could not read the command path"))?;
    let dirs=env::split_paths(&path).filter(|d|d.is_absolute()).collect::<Vec<_>>();
    let error=tr("无法建立工作台命令守卫","Could not set up Deckline's command guard");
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
    let path=env::join_paths(std::iter::once(&guard.0).chain(&dirs)).map_err(|_|tr("命令路径无效","The command path is invalid"))?;
    cmd.env("PATH",path).env("DECKLINE_GIT_AGENT","Codex");
    Ok(guard)
}

#[test]
fn clients_do_not_reuse_parent_dispatch_or_approval_identity() {
    let mut cmd=Command::new("git");
    cmd.env("ORCA_PANE_KEY","preserve");
    for k in ["DECKLINE_TOKEN","DECKLINE_GIT_AGENT","DECKLINE_GEMINI_DIR","DECKLINE_GEMINI_FILES"] {
        cmd.env(k,"stale");
    }
    plain(&mut cmd).unwrap();
    assert!(!cmd.get_envs().any(|(_,v)|v==Some(std::ffi::OsStr::new("stale"))));
    assert!(cmd.get_envs().any(|(k,v)|k=="ORCA_PANE_KEY" && v==Some(std::ffi::OsStr::new("preserve"))));
}

#[test]
fn only_high_risk_git_commands_need_confirmation() {
    let risky=|line:&str|{ let mut words=line.split_whitespace().map(str::to_owned); let tool=words.next().unwrap(); command::dangerous(&tool,&words.collect::<Vec<_>>()) };
    for line in ["git fetch origin","git worktree add folder","git worktree remove folder","git branch topic","git remote set-url origin local","git lfs push origin main","glab api --method POST projects","gh api -X POST repos","git push -o merge_request.target=feat_topic",
        "git reset --hard","git clean -fd","git checkout -- a","git restore a","git pull","git cherry-pick x","git revert x","git branch -M old new","git branch -f b",
        "git tag -d v","git commit -am test","git push -f","git merge main","git rebase main","git branch -D x","git branch --delete old",
        "gh repo delete r","gh release delete v","gh pr create","glab mr create"] {
        assert!(risky(line),"{line}");
    }
    for line in ["git branch -a","git ls-remote origin","git worktree list","git remote -v","git lfs status","gh api --method GET repos","glab api -X GET projects",
        "git log","git diff --stat","git branch --list","git add src","git status","git show","gh pr view 1","glab mr list","git merge-base HEAD main"] {
        assert!(!risky(line),"{line}");
    }
}

// 受守卫进程的入口不认任何线程编号或标记，高危命令一律确认；完整权限进程的命令路径里没有入口。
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
