//! 每条直连会话有自己的附加目录，续聊使用同一位置。规则只随本轮客户端加载，
//! 不修改用户项目和全局权限。依赖 Antigravity 的工具钩子，不提供操作系统隔离。
use super::*;
use std::{fs::{self,File,OpenOptions},io::{self,Write},os::windows::fs::{MetadataExt,OpenOptionsExt}};
use windows::Win32::System::Com::CoCreateGuid;

#[derive(Debug,Clone,Copy,Default,PartialEq,Eq)]
pub enum Access {
    #[default]
    Read,
    Review,
    Full,
}
impl Access {
    pub fn label(self)->&'static str {
        match self { Self::Read=>crate::codex::Access::Read,Self::Review=>crate::codex::Access::Review,Self::Full=>crate::codex::Access::Full }.label()
    }
    pub fn hint(self)->&'static str {
        match self {
            Self::Read=>"只读 · 允许读取项目文件，不执行命令",
            Self::Review=>"改动前询问 · 写文件、执行命令前确认",
            Self::Full=>"完整权限 · 可直接运行命令、联网和修改项目内外文件",
        }
    }
    pub(super) fn tag(self)->&'static str {
        match self { Self::Read=>"read",Self::Review=>"review",Self::Full=>"full" }
    }
    pub(super) fn load(v:Option<&Json>)->Option<Self> {
        match v {
            Some(Json::Str(s))=>match s.as_str() { "read"=>Some(Self::Read),"review"=>Some(Self::Review),"full"=>Some(Self::Full),_=>None },
            _=>None,
        }
    }
}

const UNAVAILABLE:&str="无法装载本轮 Gemini 权限规则，未发送。请检查工作台路径或关闭重复打开的会话";
pub(super) const MISSING:&str="Gemini 未确认加载本轮权限规则，已中断连接。请核对项目，未自动重发";
const DENY:&str=r#"{"decision":"deny","reason":"Deckline blocked this operation. Do not retry or use alternative tools."}"#;
const ASK:&str=r#"{"decision":"force_ask","reason":"Confirm this single change or command in Deckline."}"#;
const PASS:&str=r#"{"decision":"allow"}"#;

fn in_project(dir:&Path,path:&str)->bool {
    if path.is_empty() || !dir.is_absolute() { return false }
    let path=dir.join(path);
    let (Ok(base),Ok(real))=(dir.canonicalize(),path.canonicalize()) else { return false };
    real.starts_with(base)
}

pub(super) fn mutating(name:&str)->bool { matches!(name,"write_file"|"edit_file"|"run_command") }

// allow 只表示继续客户端原有的权限检查，绝不自动批准已有的请求。
fn decision(access:Access,j:&Json)->&'static str {
    if field(j,"hookEventName")!="PreToolUse" { return DENY }
    let tool=j.get("toolCall");
    if access==Access::Full {
        if !matches!(field(tool,"name"),"run_command"|"run_shell_command") { return PASS }
        let args=tool.get("args");
        let Some(line)=args.get("CommandLine").str().or_else(||args.get("command").str()) else { return DENY };
        let dir=args.get("Cwd").str().unwrap_or_else(||field(j,"cwd"));
        return if crate::guard::allow(line,Path::new(dir)) { PASS } else { DENY }
    }
    rule(access,field(tool,"name"),tool.get("args"),Path::new(field(j,"cwd")))
}

fn rule(access:Access,name:&str,args:&Json,dir:&Path)->&'static str {
    if !dir.is_absolute() || !matches!(args,Json::Obj(_)) { return DENY }
    match name {
        "read_file"|"list_dir"|"view_file" if in_project(dir,field(args,"Path"))=>PASS,
        "find_by_name"|"grep_search" if in_project(dir,field(args,"SearchPath"))=>PASS,
        _ if mutating(name) && access==Access::Review=>ASK,
        _=>DENY,
    }
}

// agy 在附加目录的 .agents 内启动，参数来自工作台固定模板。命令和文件内容只读 stdin。
fn folder(id:&str)->Checked<PathBuf> {
    if !valid(id) { return Err(UNAVAILABLE) }
    env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute())
        .map(|p|p.join("Deckline/Workbench/Gemini").join(id)).ok_or(UNAVAILABLE)
}

pub(crate) fn hook(mode:&str,id:&str) {
    let Ok(root)=folder(id) else { println!("{DENY}"); return };
    if env::current_dir().ok().as_ref()!=Some(&root.join(".agents")) { println!("{DENY}"); return }
    let policy=match mode { "read"=>Access::Read,"review"=>Access::Review,"full"=>Access::Full,_=>{ println!("{DENY}"); return } };
    let mut line=String::new();
    let input=io::stdin().take(16*1024*1024).read_to_string(&mut line).ok().and_then(|_|Json::parse(&line));
    let response=match input {
        Some(j) if field(&j,"hookEventName")=="PreInvocation"=>{
            let ready=OpenOptions::new().write(true).create_new(true).open("ready")
                .and_then(|mut f|f.write_all(mode.as_bytes()));
            if ready.is_ok() || fs::read_to_string("ready").is_ok_and(|s|s==mode) { "{}" } else { DENY }
        }
        Some(j)=>decision(policy,&j),
        None=>DENY,
    };
    println!("{response}");
}

pub(super) fn scope()->Checked<String> {
    let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|UNAVAILABLE)?).to_ascii_lowercase();
    valid(&id).then_some(id).ok_or(UNAVAILABLE)
}

pub(super) struct Gate {
    folder:PathBuf,
    pub(super) policy:Access,
    lease:Option<File>,
    rules:Option<File>,
    confirmed:bool,
}

impl Gate {
    pub(super) fn permits(&self,call:&Json,tree:&str)->bool {
        rule(self.policy,field(call,"name"),call.get("rawInput"),Path::new(tree))!=DENY
    }

    pub(super) fn attach(cmd:&mut Command,policy:Access,id:&str)->Checked<Option<Self>> {
        let full_id;
        let id=if policy==Access::Full { full_id=scope()?; full_id.as_str() } else { id };
        let exe=if cfg!(test) { env::var_os("DECKLINE_GEMINI_TEST_BIN").map(PathBuf::from) }
            else { env::current_exe().ok() }.filter(|p|p.is_absolute() && p.is_file()).ok_or(UNAVAILABLE)?;
        Self::install(cmd,policy,id,&exe).map(Some)
    }

    fn install(cmd:&mut Command,policy:Access,id:&str,exe:&Path)->Checked<Self> {
        if policy==Access::Full {
            cmd.arg("--dangerously-skip-permissions").env("DECKLINE_GIT_AGENT","Gemini").env("DECKLINE_GIT_SESSION",id).env_remove("CODEX_THREAD_ID");
        }
        let root=folder(id)?;
        let path=exe.to_str().filter(|s|!s.contains(['"','%','!','\r','\n'])).ok_or(UNAVAILABLE)?;
        let invoke=quote(&format!("\"{path}\" --gemini-hook {} {id}",policy.tag()));
        let timeout=if policy==Access::Full { 120 } else { 8 };
        let handler=format!(r#"{{"type":"command","command":{invoke},"timeout":{timeout}}}"#);
        let hooks=format!(r#"{{"deckline-{id}":{{"PreInvocation":[{handler}],"PreToolUse":[{{"matcher":"*","hooks":[{handler}]}}]}}}}"#);
        let folder=root.join(".agents");
        let base=root.parent().ok_or(UNAVAILABLE)?;
        for dir in [base,&root,&folder] {
            fs::create_dir_all(dir).map_err(|_|UNAVAILABLE)?;
            let meta=fs::symlink_metadata(dir).map_err(|_|UNAVAILABLE)?;
            if !meta.is_dir() || meta.file_attributes() & 0x400!=0 { return Err(UNAVAILABLE) }
        }
        let lease=OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0)
            .open(root.join("active")).map_err(|_|UNAVAILABLE)?;
        let mut gate=Self { folder,policy,lease:Some(lease),rules:None,confirmed:false };
        // 上轮异常退出可能留下规则。只替换本会话写过的文件，不截断原文件或追随链接。
        let path=gate.folder.join("hooks.json");
        if path.try_exists().map_err(|_|UNAVAILABLE)? {
            if !fs::read_to_string(&path).is_ok_and(|s|s.starts_with(&format!(r#"{{"deckline-{id}":"#))) { return Err(UNAVAILABLE) }
            fs::remove_file(&path).map_err(|_|UNAVAILABLE)?;
        }
        let rules=gate.rules.insert(OpenOptions::new().write(true).create_new(true).share_mode(1).open(path).map_err(|_|UNAVAILABLE)?);
        let ready=gate.folder.join("ready");
        if ready.try_exists().map_err(|_|UNAVAILABLE)? { fs::remove_file(ready).map_err(|_|UNAVAILABLE)?; }
        rules.write_all(hooks.as_bytes()).map_err(|_|UNAVAILABLE)?;
        cmd.arg("--add-dir").arg(root);
        Ok(gate)
    }

    pub(super) fn verify(&mut self)->Checked<()> {
        if !self.confirmed {
            let ready=fs::read_to_string(self.folder.join("ready")).map_err(|_|MISSING)?;
            if ready!=self.policy.tag() { return Err(MISSING) }
            self.confirmed=true;
        }
        Ok(())
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        if let Some(rules)=self.rules.take() {
            drop(rules);
            let _=fs::remove_file(self.folder.join("hooks.json"));
            let _=fs::remove_file(self.folder.join("ready"));
        }
        let _=fs::remove_dir(&self.folder);
        drop(self.lease.take());
        if let Some(root)=self.folder.parent() {
            let _=fs::remove_file(root.join("active"));
            let _=fs::remove_dir(root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_access_is_an_explicit_launch_option_not_local_defaults() {
        {
            let policy=Access::Full;
            let mut cmd=Command::new("agy.exe");
            let guard=Gate::install(&mut cmd,policy,&scope().unwrap(),&env::current_exe().unwrap()).unwrap();
            assert!(guard.folder.join("hooks.json").is_file());
            assert_eq!(cmd.get_args().any(|arg|arg=="--dangerously-skip-permissions"),policy==Access::Full);
        }
    }

    #[test]
    fn check_project_paths_changes_and_unknown_tools() {
        let exe=env::current_exe().unwrap();
        let dir=exe.parent().unwrap();
        let path=quote(exe.to_str().unwrap());
        let args=Json::parse(&format!(r#"{{"Path":{path},"SearchPath":"."}}"#)).unwrap();
        let outside=Json::parse(r#"{"Path":"..","SearchPath":".."}"#).unwrap();
        for access in [Access::Read,Access::Review] {
            for tool in ["read_file","list_dir","view_file","find_by_name","grep_search"] {
                assert_eq!(rule(access,tool,&args,dir),PASS);
                assert_eq!(rule(access,tool,&outside,dir),DENY);
                assert_eq!(rule(access,tool,&Json::Null,dir),DENY);
            }
            for tool in ["run_command","write_file","edit_file"] {
                assert_eq!(rule(access,tool,&args,dir),if access==Access::Read { DENY } else { ASK });
            }
            assert_eq!(rule(access,"unknown",&args,dir),DENY);
            assert_eq!(decision(access,&args),DENY);
        }
    }

    #[test]
    fn a_single_owner_checks_the_loaded_policy_and_releases_it() {
        let id=scope().unwrap();
        let root=folder(&id).unwrap();
        let exe=env::current_exe().unwrap();
        let open=|access|Gate::install(&mut Command::new(&exe),access,&id,&exe);
        assert!(folder("../bad").is_err());
        let mut g=open(Access::Read).unwrap();
        assert!(open(Access::Review).is_err());
        assert_eq!(g.verify(),Err(MISSING));
        let ready=g.folder.join("ready");
        fs::write(&ready,"review").unwrap();
        assert_eq!(g.verify(),Err(MISSING));
        fs::write(&ready,"read").unwrap();
        assert!(g.verify().is_ok());
        assert!(fs::write(g.folder.join("hooks.json"),"bad").is_err());
        drop(g);
        assert!(!root.exists());
        drop(open(Access::Review).unwrap());
        assert!(!root.exists());
    }

    #[test]
    fn restore_cannot_silently_change_access() {
        let legacy=Json::parse(r#"{"transport":"acp"}"#).unwrap();
        assert!(Session::load(&legacy).is_none());
        for mode in [Access::Read,Access::Review,Access::Full] {
            let mut s=Session::with_access(mode);
            s.link=Link {id:scope().unwrap(),tree:"project".into()};
            if matches!(mode,Access::Read|Access::Review) { s.native.scope=scope().unwrap(); }
            let j=Json::parse(&s.snapshot()).unwrap();
            let restored=Session::load(&j).unwrap();
            assert_eq!(restored.permission_key(),s.permission_key());
            let Json::Obj(mut bad)=j else { unreachable!() };
            bad.insert("access".into(),Json::Null);
            assert!(Session::load(&Json::Obj(bad.clone())).is_none());
            bad.insert("access".into(),Json::Str(if matches!(mode,Access::Full) { "read" } else { "local" }.into()));
            assert!(Session::load(&Json::Obj(bad)).is_none());
        }
    }
}
