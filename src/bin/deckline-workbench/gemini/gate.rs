//! 每条直连会话有自己的附加目录，续聊使用同一位置。规则只随本轮客户端加载，
//! 不修改用户项目和全局权限。依赖 Antigravity 的工具钩子，不提供操作系统隔离。
use super::*;
mod long_prompt;
use std::{fs::{self,File,OpenOptions},io::{self,Write},os::windows::fs::{MetadataExt,OpenOptionsExt},time::SystemTime};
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
            Self::Review=>"改动前询问 · 写文件、执行命令和 Git 操作前确认",
            Self::Full=>"完整权限 · 可直接运行命令、Git 操作、联网和修改项目内外文件",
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
const DENY:&str=r#"{"decision":"deny","reason":"Deckline：未执行。工具、参数或会话身份不符合当前权限，请核对后再操作。"}"#;
const READ_ONLY:&str=r#"{"decision":"deny","reason":"Deckline：未执行。当前会话只读，不能运行命令或修改文件。"}"#;
const OUTSIDE:&str=r#"{"decision":"deny","reason":"Deckline：未执行。当前工具只能读取项目内文件，请核对路径和链接目标。"}"#;
const ASK:&str=r#"{"decision":"force_ask","reason":"Confirm this single change or command in Deckline."}"#;
const PASS:&str=r#"{"decision":"allow"}"#;
const TEAM:&str="mcp_config.json";
const BRIEF:&str="team.md";
const TOLD:&str="told";

fn in_project(dir:&Path,path:&str)->bool {
    if path.is_empty() || !dir.is_absolute() { return false }
    let path=dir.join(path);
    let (Ok(base),Ok(real))=(dir.canonicalize(),path.canonicalize()) else { return false };
    real.starts_with(base)
}

pub(super) fn mutating(name:&str)->bool { matches!(name,"write_file"|"edit_file"|"run_command"|"run_shell_command"|"write_to_file"|"replace_file_content"|"multi_replace_file_content"|"replace") }

// allow 只表示继续客户端原有的权限检查，绝不自动批准已有的请求。
fn decision(access:Access,j:&Json)->String {
    if field(j,"hookEventName")!="PreToolUse" { return DENY.into() }
    let tool=j.get("toolCall");
    // 规则 27：完整权限不再弹 Git 确认，命令与其他工具一样交回客户端，审批模式仍逐条询问。
    if access==Access::Full { return PASS.into() }
    let name=field(tool,"name");
    let result=rule(access,name,tool.get("args"),Path::new(field(j,"cwd")));
    if result!=DENY { return result.into() }
    if access==Access::Read && mutating(name) { return READ_ONLY.into() }
    if matches!(name,"read_file"|"view_file"|"glob"|"list_directory"|"search_file_content"|"find_by_name"|"grep_search"|"list_dir") { return OUTSIDE.into() }
    DENY.into()
}

fn rule(access:Access,name:&str,args:&Json,dir:&Path)->&'static str {
    if !dir.is_absolute() || !matches!(args,Json::Obj(_)) { return DENY }
    match name {
        "read_file"|"list_dir"|"view_file"|"find_by_name"|"grep_search"|"list_directory"|"search_file_content"|"glob"=>{
            if matches!(name,"glob"|"find_by_name") {
                for key in ["pattern","Pattern","glob","Glob"] {
                    if let Some(value)=args.get(key).str() {
                        let path=Path::new(value);
                        if path.has_root() || path.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::Prefix(_))) { return DENY }
                    }
                }
            }
            let mut found=false;
            for key in ["Path","SearchPath","AbsolutePath","TargetFile","path","dir_path","file_path"] {
                if matches!(args.get(key),Json::Null) { continue }
                if !in_project(dir,field(args,key)) { return DENY }
                found=true;
            }
            if found || matches!(name,"glob"|"search_file_content"|"list_directory") && dir.is_dir() { PASS } else { DENY }
        }
        // 叫队友的工具是工作台自己接上去的，任何权限都能用，队友的权限不会比这条会话高。
        "call_mcp_tool" if field(args,"ServerName")=="deckline" && matches!(field(args,"ToolName"),"ask"|"wait")=>PASS,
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
    let policy=match mode { "btw"|"read"=>Access::Read,"review"=>Access::Review,"full"=>Access::Full,_=>{ println!("{DENY}"); return } };
    let mut line=String::new();
    let input=io::stdin().take(16*1024*1024).read_to_string(&mut line).ok().and_then(|_|Json::parse(&line));
    if let Some(j)=&input {
        let mut out=io::stdout().lock();
        if let Some(result)=long_prompt::route(&root.join(".agents"),mode,j,&mut out) {
            if !result.is_empty() { let _=writeln!(out,"{result}"); }
            return
        }
    }
    let response=match input {
        Some(j) if field(&j,"hookEventName")=="Stop"=>{ report(&j,"idle"); "{}" }
        Some(j) if field(&j,"hookEventName")=="PreInvocation"=>{
            report(&j,"busy");
            let ready=OpenOptions::new().write(true).create_new(true).open("ready")
                .and_then(|mut f|f.write_all(mode.as_bytes()));
            if ready.is_ok() || fs::read_to_string("ready").is_ok_and(|s|s==mode) { println!("{}",brief(Path::new(""),&j)); return }
            DENY
        }
        Some(_) if mode=="btw"=>{
            // 客户端拦截后可能不再上报工具事件，通信线程仍须立即停止。
            let _=OpenOptions::new().write(true).create_new(true).open("blocked");
            DENY
        }
        Some(j)=>{
            let mut result=decision(policy,&j);
            if policy!=Access::Full && result!=DENY && env::var_os("DECKLINE_GEMINI_DIR").is_some_and(|dir|
                crate::projects::key(Path::new(&dir))!=crate::projects::key(Path::new(field(&j,"cwd")))) {
                result=OUTSIDE.into();
            }
            println!("{result}");
            return
        }
        None=>DENY,
    };
    println!("{response}");
}

/// CLI 最近一次报出的会话编号、是不是还在回答、报告的时刻（毫秒）和这一轮的提问。
pub(crate) type Seat=(String,bool,u64,String);

/// 主会话的编号，子代理的不算。
fn lead(j:&Json)->Option<&str> {
    let (id,root)=(field(j,"conversationId"),field(j,"rootConversationId"));
    (valid(id) && (root.is_empty() || root==id) && field(j,"parentConversationId").is_empty()).then_some(id)
}

/// 队长的说明直接放进会话，每条会话一次。附加目录里的工具不会出现在 Gemini 开场看到的清单里，不说它就要翻半天文件才找得到。
fn brief(dir:&Path,j:&Json)->String {
    let (Some(id),Ok(text))=(lead(j),fs::read_to_string(dir.join(BRIEF))) else { return "{}".into() };
    if fs::read_to_string(dir.join(TOLD)).is_ok_and(|s|s==id) || fs::write(dir.join(TOLD),id).is_err() { return "{}".into() }
    format!(r#"{{"injectSteps":[{{"systemMessage":{{"systemMessage":{}}}}}]}}"#,quote(&text))
}

/// 记下主会话的编号和忙闲。工作台按这份记录跟着 CLI 走。
fn report(j:&Json,state:&str) {
    if let Some(id)=lead(j) {
        let now=SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0,|d|d.as_millis());
        let _=fs::write("seat",format!("{id} {state} {now} {}",field(j,"lastUserInput").chars().take(200).collect::<String>()));
    }
}

pub(crate) fn scope()->Checked<String> {
    let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|UNAVAILABLE)?).to_ascii_lowercase();
    valid(&id).then_some(id).ok_or(UNAVAILABLE)
}

pub(crate) struct Gate {
    folder:PathBuf,
    pub(super) policy:Access,
    pub(super) btw:bool,
    lease:Option<File>,
    rules:Option<File>,
    confirmed:bool,
    delivery:Option<long_prompt::Holding>,
}

impl Gate {
    pub(super) fn permits(&self,call:&Json,tree:&str)->bool {
        !self.btw && rule(self.policy,field(call,"name"),call.get("rawInput"),Path::new(tree))!=DENY
    }

    pub(crate) fn attach(cmd:&mut Command,policy:Access,id:&str,btw:bool)->Checked<Option<Self>> { Self::open(cmd,policy,id,btw,false) }

    /// 终端里用的同一套权限，另外让钩子报出现在是哪条会话、答完没有。
    /// `team` 是叫队友的工具配置和给队长的说明，和权限规则放在同一个附加目录里，一起清掉。
    pub(crate) fn watch(cmd:&mut Command,policy:Access,id:&str,team:Option<(String,String)>)->Checked<Option<Self>> {
        let gate=Self::open(cmd,policy,id,false,true)?;
        if let (Some(g),Some((tools,text)))=(&gate,team) {
            fs::write(g.folder.join(TEAM),tools).and_then(|_|fs::write(g.folder.join(BRIEF),text)).map_err(|_|UNAVAILABLE)?;
        }
        Ok(gate)
    }

    fn open(cmd:&mut Command,policy:Access,id:&str,btw:bool,watched:bool)->Checked<Option<Self>> {
        let full_id;
        let id=if policy==Access::Full && id.is_empty() { full_id=scope()?; full_id.as_str() } else { id };
        let exe=if cfg!(test) { env::var_os("DECKLINE_GEMINI_TEST_BIN").map(PathBuf::from) }
            else { env::current_exe().ok() }.filter(|p|p.is_absolute() && p.is_file()).ok_or(UNAVAILABLE)?;
        Self::install(cmd,policy,id,&exe,btw,watched).map(Some)
    }

    fn install(cmd:&mut Command,policy:Access,id:&str,exe:&Path,btw:bool,watched:bool)->Checked<Self> {
        if btw && policy!=Access::Read { return Err(UNAVAILABLE) }
        if policy==Access::Full {
            cmd.arg("--dangerously-skip-permissions").env("DECKLINE_GIT_AGENT","Gemini").env("DECKLINE_GIT_SESSION",id).env_remove("CODEX_THREAD_ID");
        }
        let root=folder(id)?;
        let path=exe.to_str().filter(|s|!s.contains(['"','%','!','\r','\n'])).ok_or(UNAVAILABLE)?;
        let invoke=quote(&format!("\"{path}\" --gemini-hook {} {id}",if btw { "btw" } else { policy.tag() }));
        let timeout=if policy==Access::Full { 150 } else { 8 };
        let handler=format!(r#"{{"type":"command","command":{invoke},"timeout":{timeout}}}"#);
        let hooks=format!(r#"{{"deckline-{id}":{{"PreInvocation":[{handler}],"PreToolUse":[{{"matcher":"*","hooks":[{handler}]}}]{}}}}}"#,
            if watched { format!(r#","Stop":[{handler}]"#) } else { String::new() });
        let folder=root.join(".agents");
        let base=root.parent().ok_or(UNAVAILABLE)?;
        for dir in [base,&root,&folder] {
            fs::create_dir_all(dir).map_err(|_|UNAVAILABLE)?;
            let meta=fs::symlink_metadata(dir).map_err(|_|UNAVAILABLE)?;
            if !meta.is_dir() || meta.file_attributes() & 0x400!=0 { return Err(UNAVAILABLE) }
        }
        let lease=OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0)
            .open(root.join("active")).map_err(|_|UNAVAILABLE)?;
        let mut gate=Self { folder,policy,btw,lease:Some(lease),rules:None,confirmed:false,delivery:None };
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

    /// 测试里替 CLI 写一份报告。
    #[cfg(test)]
    pub(crate) fn told(folder:PathBuf,text:&str)->Self {
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("seat"),text).unwrap();
        Self { folder,policy:Access::Full,btw:false,lease:None,rules:None,confirmed:false,delivery:None }
    }

    pub(crate) fn seat(&self)->Option<Seat> {
        let text=fs::read_to_string(self.folder.join("seat")).ok()?;
        let [id,state,at,question]=text.splitn(4,' ').collect::<Vec<_>>()[..] else { return None };
        valid(id).then_some((id.into(),state=="busy",at.parse().ok()?,question.into()))
    }

    pub(super) fn blocked(&self)->bool { self.btw && self.folder.join("blocked").exists() }

    pub(super) fn prepare_long(&mut self,sid:&str,text:&str)->Checked<&'static str> {
        if self.delivery.is_some() || self.confirmed { return Err(UNAVAILABLE) }
        let mode=if self.btw { "btw" } else { self.policy.tag() };
        self.delivery=Some(long_prompt::hold(&self.folder,mode,sid,text)?);
        Ok(long_prompt::HEADER)
    }

    pub(super) fn verify(&mut self)->Checked<()> {
        if !self.confirmed {
            let (expected,err)=match self.delivery.as_ref() {
                Some(x)=>(x.receipt.as_str(),long_prompt::UNCONFIRMED),
                None=>(if self.btw { "btw" } else { self.policy.tag() },MISSING),
            };
            if !fs::read_to_string(self.folder.join("ready")).is_ok_and(|s|s==expected) { return Err(err) }
            self.confirmed=true;
        }
        Ok(())
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        drop(self.delivery.take());
        if let Some(rules)=self.rules.take() {
            drop(rules);
            let _=fs::remove_file(self.folder.join("hooks.json"));
            for name in [TEAM,BRIEF,TOLD] { let _=fs::remove_file(self.folder.join(name)); }
            let _=fs::remove_file(self.folder.join("ready"));
            let _=fs::remove_file(self.folder.join("seat"));
            if self.btw { let _=fs::remove_file(self.folder.join("blocked")); }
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
    fn btw_installs_a_distinct_deny_all_policy_and_rejects_read_receipts() {
        let mut cmd=Command::new("agy.exe");
        let exe=env::current_exe().unwrap();
        let id=scope().unwrap();
        let mut guard=Gate::install(&mut cmd,Access::Read,&id,&exe,true,false).unwrap();
        assert!(fs::read_to_string(guard.folder.join("hooks.json")).unwrap().contains("--gemini-hook btw "));
        fs::write(guard.folder.join("ready"),"read").unwrap();
        assert!(guard.verify().is_err());
        fs::write(guard.folder.join("ready"),"btw").unwrap();
        guard.verify().unwrap();
        assert!(!guard.permits(&Json::parse(r#"{"name":"list_directory","rawInput":{}}"#).unwrap(),exe.parent().unwrap().to_str().unwrap()));
        assert!(Gate::install(&mut cmd,Access::Full,&id,&exe,true,false).is_err());
    }

    #[test]
    fn the_lead_is_told_about_its_teammates_once_per_conversation() {
        let dir=env::temp_dir().join(format!("deckline-brief-{}",std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let turn=|id:&str,parent:&str|Json::parse(&format!(r#"{{"hookEventName":"PreInvocation","conversationId":{},"parentConversationId":{}}}"#,quote(id),quote(parent))).unwrap();
        let (a,b)=("2597255c-3ecd-4563-bb1c-5693ccf62059","6cfa3827-81f4-4bd0-8aa3-9991dacf2c01");
        assert_eq!(brief(&dir,&turn(a,"")),"{}","没开团队模式就不说");
        fs::write(dir.join(BRIEF),"找\"队友\"").unwrap();
        assert_eq!(brief(&dir,&turn(b,a)),"{}","子代理不派单");
        let said=Json::parse(&brief(&dir,&turn(a,""))).unwrap();
        assert_eq!(said.get("injectSteps").arr()[0].get("systemMessage").get("systemMessage").str(),Some("找\"队友\""));
        assert_eq!(brief(&dir,&turn(a,"")),"{}","同一条会话只说一次");
        assert_ne!(brief(&dir,&turn(b,"")),"{}","换了会话要再说");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn full_access_is_an_explicit_launch_option_not_local_defaults() {
        {
            let policy=Access::Full;
            let mut cmd=Command::new("agy.exe");
            let guard=Gate::install(&mut cmd,policy,&scope().unwrap(),&env::current_exe().unwrap(),false,false).unwrap();
            assert!(fs::read_to_string(guard.folder.join("hooks.json")).unwrap().contains(r#""timeout":150"#));
            assert_eq!(cmd.get_args().any(|arg|arg=="--dangerously-skip-permissions"),policy==Access::Full);
        }
    }

    #[test]
    fn readonly_diagnostics_are_specific_and_path_globs_cannot_escape() {
        let cwd=env::current_dir().unwrap();
        let args=Json::parse(r#"{"pattern":"../*.txt"}"#).unwrap();
        assert_eq!(rule(Access::Read,"glob",&args,&cwd),DENY);
        let cmd=Json::parse(r#"{"hookEventName":"PreToolUse","cwd":"C:/Repo","toolCall":{"name":"run_command","args":{"CommandLine":"pwd"}}}"#).unwrap();
        let reply=decision(Access::Read,&cmd);
        assert!(reply.contains("只读") && reply.contains("未执行"));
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
    fn full_access_passes_git_commands_and_review_forces_a_question() {
        let dir=env::current_exe().unwrap().parent().unwrap().to_string_lossy().into_owned();
        for line in ["git push --force","git commit -am x","gh pr create","glab mr create"] {
            for name in ["run_command","run_shell_command"] {
                let call=|access|decision(access,&Json::parse(&format!(r#"{{"hookEventName":"PreToolUse","cwd":{},"toolCall":{{"name":"{name}","args":{{"CommandLine":{},"Cwd":{}}}}}}}"#,quote(&dir),quote(line),quote(&dir))).unwrap());
                assert_eq!(call(Access::Full),PASS,"{line}");
                assert_eq!(call(Access::Review),ASK,"{line}");
                assert_eq!(call(Access::Read),READ_ONLY,"{line}");
            }
        }
    }

    #[test]
    fn a_single_owner_checks_the_loaded_policy_and_releases_it() {
        let id=scope().unwrap();
        let root=folder(&id).unwrap();
        let exe=env::current_exe().unwrap();
        let open=|access|Gate::install(&mut Command::new(&exe),access,&id,&exe,false,false);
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
