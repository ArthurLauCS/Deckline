//! 每条直连会话有自己的附加目录，续聊使用同一位置。规则只随本轮客户端加载，
//! 不修改用户项目和全局权限。依赖 Antigravity 的工具钩子，不提供操作系统隔离。
use super::*;
pub(super) mod long_prompt;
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
    pub fn hint(self)->&'static str { let (zh,en)=self.hints(); tr(zh,en) }
    /// 中英文两种说法。换过语言后，会话状态里可能还留着另一种。
    pub fn hints(self)->(&'static str,&'static str) {
        match self {
            Self::Read=>("只读 · 允许读取项目文件，不执行命令","Read only · reads project files, runs no commands"),
            Self::Review=>("改动前询问 · 写文件、执行命令和 Git 操作前确认","Ask first · confirms before writing files, running commands and Git"),
            Self::Full=>("完整权限 · 可直接运行命令、Git 操作、联网和修改项目内外文件","Full access · runs commands, Git and the network, edits files anywhere"),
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
const OUTSIDE:&str=r#"{"decision":"deny","reason":"Deckline：未执行。这个路径在项目外。能读的是项目内文件、三家的技能和规则文档，以及派单时列出的文件。"}"#;
const LIMITED:&str=r#"{"decision":"deny","reason":"Deckline：未执行。当前会话只读，只能读文件、搜索和列目录。需要这个工具时，请用户把权限改成「改动前询问」或「完整权限」。"}"#;
pub(super) const WORDS:&[(&str,&str)]=&[
    (UNAVAILABLE,"Could not load this turn's Gemini permission rules. Not sent. Check the workbench path, or close the chat if it is open twice"),
    (MISSING,"Gemini did not confirm this turn's permission rules, so it was disconnected. Check the project. Nothing was resent"),
];
/// 回执在代码里用中文比对，打印给客户端时换成界面语言。
fn spoken(reply:&str)->&str {
    if !crate::language::is_en() { return reply }
    match reply {
        DENY=>r#"{"decision":"deny","reason":"Deckline: not run. The tool, its input or the chat identity does not fit the current access. Check it before trying again."}"#,
        READ_ONLY=>r#"{"decision":"deny","reason":"Deckline: not run. This chat is read-only. It can't run commands or change files."}"#,
        OUTSIDE=>r#"{"decision":"deny","reason":"Deckline: not run. This path is outside the project. You can read project files, the skills and rule files of all three clients, and files listed with the task."}"#,
        LIMITED=>r#"{"decision":"deny","reason":"Deckline: not run. This chat is read-only. It can only read files, search and list folders. If you need this tool, ask the user to switch access to Ask first or Full access."}"#,
        long_prompt::HALT=>r#"{"terminationBehavior":"terminate","injectSteps":[{"errorMessage":{"userMessage":"Deckline could not deliver all of this turn's text, so the turn was stopped."}}]}"#,
        _=>reply,
    }
}
const ASK:&str=r#"{"decision":"force_ask","reason":"Confirm this single change or command in Deckline."}"#;
const PASS:&str=r#"{"decision":"allow"}"#;
const TEAM:&str="mcp_config.json";
const BRIEF:&str="team.md";
const TOLD:&str="told";
const FILES:&str="DECKLINE_GEMINI_FILES";
/// 终端一直开着，每次派单能多读的文件写在这里，做完就收回。
const LENT:&str="files.json";

const PATHS:[&str;7]=["Path","SearchPath","AbsolutePath","TargetFile","path","dir_path","file_path"];

/// 还不存在的文件按最近一层已有的目录算，放行后由客户端自己报「没有这个文件」。
fn in_project(dir:&Path,path:&str)->bool {
    if path.is_empty() || !dir.is_absolute() { return false }
    // `\\?\` 这类写法里的 `..` 不会被折叠，判断不了；项目不在网络位置时，也不去碰网络路径。
    let raw=path.replace('/',"\\");
    if [r"\\?\",r"\\.\",r"\??\"].iter().any(|s|raw.starts_with(s)) || raw.starts_with(r"\\") && !dir.to_string_lossy().starts_with(r"\\") { return false }
    let (Ok(base),Ok(path))=(dir.canonicalize(),std::path::absolute(dir.join(path))) else { return false };
    for at in path.ancestors() {
        match fs::symlink_metadata(at) {
            Ok(_)=>return at.canonicalize().is_ok_and(|real|real.starts_with(&base)),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
            Err(_)=>return false,
        }
    }
    false
}

/// 能单独放行的文件：本机已有的普通文件，写的就是它的真实位置。目录、链接和带 `..` 的写法都不算。
pub(crate) fn plain_file(path:&str)->bool {
    let file=Path::new(path);
    if path.as_bytes().get(1)!=Some(&b':') || path[2..].contains(':') || !file.is_absolute() || path.split(['\\','/']).any(|s|s=="..") { return false }
    file.canonicalize().is_ok_and(|real|real.is_file() && key(&real)==key(file))
}

/// 读文件的工具只带了一个路径时，返回这个路径。
fn target<'a>(name:&str,args:&'a Json)->Option<&'a str> {
    if !matches!(name,"read_file"|"view_file") { return None }
    let mut paths=PATHS.iter().filter(|k|!matches!(args.get(k),Json::Null));
    let (Some(k),None)=(paths.next(),paths.next()) else { return None };
    Some(field(args,k))
}

/// 派单时列出的项目外文件。只放行文件本身，只能读，同目录的其他文件照旧拦下。
fn listed(files:&[String],name:&str,args:&Json)->bool {
    let Some(path)=target(name,args) else { return false };
    // 按磁盘上的真实名字比：有的目录里 A.txt 和 a.txt 是两个文件。
    let real=Path::new(path).canonicalize().ok();
    plain_file(path) && files.iter().any(|f|Path::new(f).canonicalize().ok()==real)
}

/// 不在项目里、但任何权限都该读得到的说明：三家的技能和规则文档，工作台的分工约定和团队技能，接上的小工具说明，这条会话自己的工作文件。
fn manual(home:&Path,team:Option<&Path>,sid:&str,name:&str,args:&Json)->bool {
    let Some(path)=target(name,args) else { return false };
    if path.as_bytes().get(1)!=Some(&b':') || path[2..].contains(':') || path.split(['\\','/']).any(|s|s=="..") { return false }
    let path=Path::new(path);
    let Some(real)=path.canonicalize().ok().filter(|p|p.is_file()) else { return false };
    let doc=real.extension().is_some_and(|e|e.eq_ignore_ascii_case("md"));
    // 真实位置就在这个目录里。
    let inside=|root:PathBuf|root.canonicalize().is_ok_and(|root|real.starts_with(root));
    // 技能目录里的一个文件夹可以是指向正本的链接，读到的文件仍要在那个文件夹里面。
    let skill=|root:PathBuf|{
        let base=key(&root);
        inside(root) || path.ancestors().zip(path.ancestors().skip(1)).find(|(_,up)|key(up)==base)
            .is_some_and(|(item,_)|item.canonicalize().is_ok_and(|item|item.is_dir() && real.starts_with(item)))
    };
    if doc && [".claude/skills",".codex/skills",".agents/skills",".gemini/skills",".gemini/config/skills"].iter().any(|d|skill(home.join(d))) { return true }
    if doc && (inside(home.join(".gemini/config/rules")) || team.is_some_and(|d|inside(d.to_owned()) || skill(d.join("skills")))) { return true }
    if doc && [".claude",".codex",".gemini"].iter().any(|d|path.parent().is_some_and(|p|key(p)==key(&home.join(d))) && plain_file(&path.to_string_lossy())) { return true }
    let own=home.join(".gemini/antigravity-cli");
    ["deckline",files::SERVER].iter().any(|s|inside(own.join("mcp").join(s))) || valid(sid) && inside(own.join("brain").join(sid))
}

fn open_book(sid:&str,name:&str,args:&Json)->bool {
    env::var_os("USERPROFILE").is_some_and(|home|manual(Path::new(&home),crate::profile::folder().as_deref(),sid,name,args))
}

pub(super) fn mutating(name:&str)->bool { matches!(name,"write_file"|"edit_file"|"run_command"|"run_shell_command"|"write_to_file"|"replace_file_content"|"multi_replace_file_content"|"replace") }

// allow 只表示继续客户端原有的权限检查，绝不自动批准已有的请求。
fn decision(access:Access,files:&[String],j:&Json)->String {
    if field(j,"hookEventName")!="PreToolUse" { return DENY.into() }
    let tool=j.get("toolCall");
    // 完整权限不再弹 Git 确认，命令与其他工具一样交回客户端，审批模式仍逐条询问。
    if access==Access::Full { return PASS.into() }
    let name=field(tool,"name");
    if listed(files,name,tool.get("args")) || open_book(field(j,"conversationId"),name,tool.get("args")) { return PASS.into() }
    let result=rule(access,name,tool.get("args"),Path::new(field(j,"cwd")));
    if result!=DENY { return result.into() }
    if access==Access::Read && mutating(name) { return READ_ONLY.into() }
    if matches!(name,"read_file"|"view_file"|"glob"|"list_directory"|"search_file_content"|"find_by_name"|"grep_search"|"list_dir") { return OUTSIDE.into() }
    if access==Access::Read && !name.is_empty() { LIMITED.into() } else { DENY.into() }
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
            for key in PATHS {
                if matches!(args.get(key),Json::Null) { continue }
                if !in_project(dir,field(args,key)) { return DENY }
                found=true;
            }
            if found || matches!(name,"glob"|"search_file_content"|"list_directory") && dir.is_dir() { PASS } else { DENY }
        }
        // 叫队友的工具是工作台自己接上去的，任何权限都能用，队友的权限不会比这条会话高。
        "call_mcp_tool" if field(args,"ServerName")=="deckline" && matches!(field(args,"ToolName"),"ask"|"wait")=>PASS,
        "call_mcp_tool" if access==Access::Read && field(args,"ServerName")==files::SERVER && matches!(field(args,"ToolName"),"search"|"list")=>PASS,
        // 客户端自己的步骤清单，不碰文件也不联网。
        "update_steps"=>PASS,
        // 没单独列出的工具，例如联网搜索和用户自己接的 MCP，也由用户逐次确认。
        _ if !name.is_empty() && access==Access::Review=>ASK,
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
    let deny=spoken(DENY);
    let Ok(root)=folder(id) else { println!("{deny}"); return };
    if env::current_dir().ok().as_ref()!=Some(&root.join(".agents")) { println!("{deny}"); return }
    let policy=match mode { "btw"|"read"=>Access::Read,"review"=>Access::Review,"full"=>Access::Full,_=>{ println!("{deny}"); return } };
    let mut line=String::new();
    let input=io::stdin().take(16*1024*1024).read_to_string(&mut line).ok().and_then(|_|Json::parse(&line));
    if let Some(j)=&input {
        let mut out=io::stdout().lock();
        if let Some(result)=long_prompt::route(&root.join(".agents"),mode,j,&mut out) {
            // 长任务的正文占了第一次，说明等下一次再给。
            if result=="{}" { let _=writeln!(out,"{}",brief(Path::new(""),j)); }
            else if !result.is_empty() { let _=writeln!(out,"{}",spoken(result)); }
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
            let files=lent(Path::new(""));
            let mut result=decision(policy,&files,&j);
            if policy!=Access::Full && result!=DENY && env::var_os("DECKLINE_GEMINI_DIR").is_some_and(|dir|
                crate::projects::key(Path::new(&dir))!=crate::projects::key(Path::new(field(&j,"cwd")))) {
                result=OUTSIDE.into();
            }
            println!("{}",spoken(&result));
            return
        }
        None=>DENY,
    };
    println!("{}",spoken(response));
}

/// 这次派单多放行的项目外文件：终端里的随时会换，每次用工具都重新看；聊天里的一轮一换，启动时就定下。
fn lent(dir:&Path)->Vec<String> {
    fs::read_to_string(dir.join(LENT)).ok().or_else(||env::var(FILES).ok()).and_then(|s|Json::parse(&s))
        .map_or_else(Vec::new,|v|v.arr().iter().filter_map(|s|s.str().map(str::to_owned)).collect())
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

/// 记下主会话的编号和忙闲。工作台按这份记录跟着 CLI 走。提问要写全：「只看不改」常常写在最后。
/// 贴进去的提问里 agy 会夹许多空字符，去掉。
fn report(j:&Json,state:&str) {
    if let Some(id)=lead(j) {
        let now=SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0,|d|d.as_millis());
        let _=fs::write("seat",format!("{id} {state} {now} {}",field(j,"lastUserInput").replace('\0',"")));
    }
}

pub(crate) fn scope()->Checked<String> {
    let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|UNAVAILABLE)?).to_ascii_lowercase();
    valid(&id).then_some(id).ok_or(UNAVAILABLE)
}

/// 钩子和小工具都由后台程序自己充当。
fn host()->Checked<PathBuf> {
    if cfg!(test) { env::var_os("DECKLINE_GEMINI_TEST_BIN").map(PathBuf::from) } else { env::current_exe().ok() }
        .filter(|p|p.is_absolute() && p.is_file()).ok_or(UNAVAILABLE)
}

pub(crate) struct Gate {
    folder:PathBuf,
    pub(super) policy:Access,
    pub(super) btw:bool,
    lease:Option<File>,
    rules:Option<File>,
    confirmed:bool,
    delivery:Option<long_prompt::Holding>,
    files:Vec<String>,
    /// 本轮接给客户端的小工具，只读时是搜索和列目录。
    pub(super) tools:String,
}

impl Gate {
    pub(super) fn permits(&self,call:&Json,tree:&str,sid:&str)->bool {
        let (name,args)=(field(call,"name"),call.get("rawInput"));
        !self.btw && (listed(&self.files,name,args) || open_book(sid,name,args) || rule(self.policy,name,args,Path::new(tree))!=DENY)
    }

    /// `files` 是派单时列出的项目外文件，只对这一轮有效。
    pub(crate) fn attach(cmd:&mut Command,policy:Access,id:&str,btw:bool,dir:&Path,files:Vec<String>)->Checked<Self> {
        cmd.env(FILES,format!("[{}]",files.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",")));
        let mut gate=Self::open(cmd,policy,id,btw,false)?;
        if policy==Access::Read && !btw {
            fs::write(gate.folder.join(BRIEF),files::how()).map_err(|_|UNAVAILABLE)?;
            gate.tools=files::server(&host()?,dir).ok_or(UNAVAILABLE)?;
        }
        gate.files=files;
        Ok(gate)
    }

    /// 终端里用的同一套权限，另外让钩子报出现在是哪条会话、答完没有。
    /// `team` 是叫队友的工具配置和给队长的说明，和权限规则放在同一个附加目录里，一起清掉。
    pub(crate) fn watch(cmd:&mut Command,policy:Access,id:&str,team:Option<(String,String)>)->Checked<Option<Self>> {
        let gate=Self::open(cmd,policy,id,false,true)?;
        if let Some((tools,text))=team {
            fs::write(gate.folder.join(TEAM),tools).and_then(|_|fs::write(gate.folder.join(BRIEF),text)).map_err(|_|UNAVAILABLE)?;
        }
        Ok(Some(gate))
    }

    /// 换成这次派单列出的项目外文件，当场生效。空的就是全部收回。
    pub(crate) fn lend(&self,files:&[String])->bool {
        let file=self.folder.join(LENT);
        if files.is_empty() { return fs::remove_file(&file).is_ok() || !file.exists() }
        fs::write(file,format!("[{}]",files.iter().map(|s|quote(s)).collect::<Vec<_>>().join(","))).is_ok()
    }

    fn open(cmd:&mut Command,policy:Access,id:&str,btw:bool,watched:bool)->Checked<Self> {
        let full_id;
        let id=if policy==Access::Full && id.is_empty() { full_id=scope()?; full_id.as_str() } else { id };
        Self::install(cmd,policy,id,&host()?,btw,watched)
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
        let mut gate=Self { folder,policy,btw,lease:Some(lease),rules:None,confirmed:false,delivery:None,files:Vec::new(),tools:String::new() };
        // 上轮异常退出可能留下规则。只替换本会话写过的文件，不截断原文件或追随链接。
        let path=gate.folder.join("hooks.json");
        if path.try_exists().map_err(|_|UNAVAILABLE)? {
            if !fs::read_to_string(&path).is_ok_and(|s|s.starts_with(&format!(r#"{{"deckline-{id}":"#))) { return Err(UNAVAILABLE) }
            fs::remove_file(&path).map_err(|_|UNAVAILABLE)?;
        }
        let rules=gate.rules.insert(OpenOptions::new().write(true).create_new(true).share_mode(1).open(path).map_err(|_|UNAVAILABLE)?);
        for old in ["ready",long_prompt::RECEIPT,LENT].map(|n|gate.folder.join(n)) {
            if old.try_exists().map_err(|_|UNAVAILABLE)? { fs::remove_file(old).map_err(|_|UNAVAILABLE)?; }
        }
        rules.write_all(hooks.as_bytes()).map_err(|_|UNAVAILABLE)?;
        cmd.arg("--add-dir").arg(root);
        Ok(gate)
    }

    /// 测试里替 CLI 写一份报告。
    #[cfg(test)]
    pub(crate) fn told(folder:PathBuf,text:&str)->Self {
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("seat"),text).unwrap();
        Self { folder,policy:Access::Full,btw:false,lease:None,rules:None,confirmed:false,delivery:None,files:Vec::new(),tools:String::new() }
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
            let holds=|file:&str,text:&str|fs::read_to_string(self.folder.join(file)).is_ok_and(|s|s==text);
            if let Some(x)=&self.delivery && !holds(long_prompt::RECEIPT,&x.receipt) { return Err(long_prompt::UNCONFIRMED) }
            if !holds("ready",if self.btw { "btw" } else { self.policy.tag() }) { return Err(MISSING) }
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
            for name in ["ready",long_prompt::RECEIPT,"seat",LENT] { let _=fs::remove_file(self.folder.join(name)); }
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
        assert!(!guard.permits(&Json::parse(r#"{"name":"list_directory","rawInput":{}}"#).unwrap(),exe.parent().unwrap().to_str().unwrap(),&id));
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
        let reply=decision(Access::Read,&[],&cmd);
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
            for tool in ["search_web","manage_task","invoke_subagent"] { assert_eq!(rule(access,tool,&args,dir),if access==Access::Read { DENY } else { ASK },"{tool}"); }
            assert_eq!(rule(access,"update_steps",&args,dir),PASS);
            assert_eq!(rule(access,"",&args,dir),DENY);
            assert_eq!(decision(access,&[],&args),DENY);
        }
        let web=Json::parse(r#"{"hookEventName":"PreToolUse","cwd":"C:/Repo","toolCall":{"name":"search_web","args":{"query":"x"}}}"#).unwrap();
        assert_eq!(decision(Access::Read,&[],&web),LIMITED);
    }

    #[test]
    fn a_file_that_does_not_exist_yet_counts_as_inside_or_outside_by_its_folder() {
        let root=env::temp_dir().join(format!("deckline-missing-{}",std::process::id()));
        let project=root.join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::create_dir_all(root.join("outside")).unwrap();
        assert!(Command::new("cmd").args(["/c","mklink","/J"]).arg(project.join("link")).arg(root.join("outside")).stdout(Stdio::null()).status().unwrap().success());
        for good in ["src/none.rs","none/deep/x.rs",r"src\..\none.rs"] { assert!(in_project(&project,good),"{good}"); }
        let verbatim=format!(r"\\?\{}\src\..\..\outside\x.rs",project.display());
        for bad in ["../none.rs","link/none.rs","link",r"src\..\..\outside\none.rs","C:/none/x.rs",&verbatim,&verbatim.replace(r"\\?\","//?/"),r"\\server\share\x.rs","//./C:/x.rs"] { assert!(!in_project(&project,bad),"{bad}"); }
        assert!(!in_project(&project,root.join("outside/none.rs").to_str().unwrap()));
        // 链接的目标没了，也不能当成项目里的新文件。
        fs::remove_dir(root.join("outside")).unwrap();
        assert!(!in_project(&project,"link/none.rs"));
        fs::remove_dir(project.join("link")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn skills_rules_and_its_own_notes_open_without_opening_the_rest_of_home() {
        let home=env::temp_dir().join(format!("deckline-manual-{}",std::process::id()));
        let sid=scope().unwrap();
        let team=home.join("team");
        let put=|p:&str|{ let f=home.join(p); fs::create_dir_all(f.parent().unwrap()).unwrap(); fs::write(&f,"x").unwrap(); };
        for p in [".claude/skills/a/SKILL.md",".claude/skills/a/key.json",".claude/CLAUDE.md",".claude/projects/x.md",".claude/.credentials.json","secret/note.md","shared/b/SKILL.md","team/skills/审查/SKILL.md","team/分工约定.md","team/流程/build.md","team/分工.json"] { put(p); }
        put(&format!(".gemini/antigravity-cli/brain/{sid}/plan.txt"));
        for p in [".gemini/antigravity-cli/brain/other/plan.txt",".gemini/antigravity-cli/mcp/deckline-files/list.json",".gemini/antigravity-cli/mcp/other/list.json"] { put(p); }
        fs::create_dir_all(home.join(".agents/skills")).unwrap();
        let (brain,tool)=(format!(".gemini/antigravity-cli/brain/{sid}/out"),".gemini/antigravity-cli/mcp/deckline-files/out");
        for (link,to) in [(".agents/skills/b","shared/b"),(".claude/skills/a/out","secret"),(&brain,"secret"),(tool,"secret")] {
            assert!(Command::new("cmd").args(["/c","mklink","/J"]).args([link,to].map(|p|home.join(p.replace('/',"\\")))).stdout(Stdio::null()).status().unwrap().success());
        }
        let ask=|tool:&str,p:&str|manual(&home,Some(&team),&sid,tool,&Json::parse(&format!(r#"{{"AbsolutePath":{},"StartLine":1}}"#,quote(home.join(p).to_str().unwrap()))).unwrap());
        for good in [".claude/skills/a/SKILL.md",".agents/skills/b/SKILL.md",".claude/CLAUDE.md","team/skills/审查/SKILL.md","team/分工约定.md","team/流程/build.md",".gemini/antigravity-cli/mcp/deckline-files/list.json"] { assert!(ask("read_file",good),"{good}"); }
        assert!(ask("view_file",&format!(".gemini/antigravity-cli/brain/{sid}/plan.txt")));
        for bad in [".claude/skills/a/key.json",".claude/skills/a/out/note.md",".claude/skills/a/../../CLAUDE.md",".claude/projects/x.md",".claude/.credentials.json","secret/note.md","shared/b/SKILL.md",
            ".gemini/antigravity-cli/brain/other/plan.txt",".gemini/antigravity-cli/mcp/other/list.json",".claude/skills/a",".claude/skills/a/SKILL.md:x","team/分工.json",&format!("{brain}/note.md"),&format!("{tool}/note.md")] { assert!(!ask("read_file",bad),"{bad}"); }
        assert!(!ask("write_file",".claude/skills/a/SKILL.md"));
        for link in [".agents/skills/b",".claude/skills/a/out",&brain,tool] { fs::remove_dir(home.join(link)).unwrap(); }
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn only_the_listed_file_itself_opens_outside_the_project() {
        let root=env::temp_dir().canonicalize().unwrap().join(format!("deckline-files-{}",std::process::id()));
        let root=PathBuf::from(root.to_str().unwrap().trim_start_matches(r"\\?\"));
        let (project,outside)=(root.join("project"),root.join("outside"));
        for d in [&project,&outside] { fs::create_dir_all(d).unwrap(); }
        for name in ["note.md","other.md"] { fs::write(outside.join(name),"x").unwrap(); }
        assert!(Command::new("cmd").args(["/c","mklink","/J"]).arg(root.join("link")).arg(&outside).stdout(Stdio::null()).status().unwrap().success());
        let at=|p:&str|root.join(p).to_str().unwrap().to_owned();
        assert!(plain_file(&at(r"outside\note.md")));
        for bad in [r"outside",r"link\note.md",r"outside\..\outside\note.md",r"outside\none.md",r"outside\note.md:x"] { assert!(!plain_file(&at(bad)),"{bad}"); }
        // 藏在文件名后面的附加内容，磁盘上真有也不算这个文件。
        fs::write(at(r"outside\note.md:x"),"x").unwrap();
        assert!(!plain_file(&at(r"outside\note.md:x")));
        let files=[at(r"outside\note.md")];
        let ask=|access,tool:&str,path:&str|decision(access,&files,&Json::parse(&format!(r#"{{"hookEventName":"PreToolUse","cwd":{},"toolCall":{{"name":"{tool}","args":{{"Path":{},"StartLine":1}}}}}}"#,quote(project.to_str().unwrap()),quote(path))).unwrap());
        for access in [Access::Read,Access::Review] {
            assert_eq!(ask(access,"read_file",&files[0]),PASS);
            assert_eq!(ask(access,"read_file",&files[0].replace('\\',"/").to_uppercase()),PASS,"大小写和斜杠方向不影响");
            for bad in [r"outside\other.md","outside",r"link\note.md",r"outside\..\outside\note.md",r"project\..\outside\note.md",r"outside\note.md:x"] { assert_eq!(ask(access,"read_file",&at(bad)),OUTSIDE,"{bad}"); }
            assert_eq!(ask(access,"list_dir",&files[0]),OUTSIDE,"只能读，不能当目录列");
            assert_ne!(ask(access,"write_file",&files[0]),PASS);
        }
        assert_eq!(ask(Access::Read,"write_file",&files[0]),READ_ONLY);
        fs::remove_dir(root.join("link")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn search_and_list_are_the_only_extra_tools_and_only_while_read_only() {
        let dir=env::current_dir().unwrap();
        let ask=|access,server:&str,tool:&str|rule(access,"call_mcp_tool",&Json::parse(&format!(r#"{{"ServerName":"{server}","ToolName":"{tool}","Arguments":{{}}}}"#)).unwrap(),&dir);
        for tool in ["search","list"] {
            assert_eq!(ask(Access::Read,files::SERVER,tool),PASS);
            assert_eq!(ask(Access::Review,files::SERVER,tool),ASK);
            assert_eq!(ask(Access::Read,"other",tool),DENY);
        }
        assert_eq!(ask(Access::Read,files::SERVER,"write"),DENY);
        assert_eq!(ask(Access::Read,"deckline","search"),DENY);
    }

    #[test]
    fn full_access_passes_git_commands_and_review_forces_a_question() {
        let dir=env::current_exe().unwrap().parent().unwrap().to_string_lossy().into_owned();
        for line in ["git push --force","git commit -am x","gh pr create","glab mr create"] {
            for name in ["run_command","run_shell_command"] {
                let call=|access|decision(access,&[],&Json::parse(&format!(r#"{{"hookEventName":"PreToolUse","cwd":{},"toolCall":{{"name":"{name}","args":{{"CommandLine":{},"Cwd":{}}}}}}}"#,quote(&dir),quote(line),quote(&dir))).unwrap());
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
        // 终端里多放行的文件随派单换，做完当场收回。
        let files=[r#"C:\资料\a "b".md"#.to_owned(),"C:/c.md".into()];
        assert!(lent(&g.folder).is_empty() && g.lend(&files) && lent(&g.folder)==files);
        assert!(g.lend(&files[1..]) && lent(&g.folder)==files[1..]);
        assert!(g.lend(&[]) && lent(&g.folder).is_empty() && g.lend(&[]) && g.lend(&files));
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
