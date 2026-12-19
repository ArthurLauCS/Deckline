//! 项目线程靠 Claude Code 的原会话编号续聊。工作台另外保存自己创建的会话的可见问答，
//! 不扫描 Claude 用户目录，不把工具输出、系统提示或附件原文复制到列表。
use super::*;
use std::{fs::{self,OpenOptions},path::{Path,PathBuf},io::{self,BufRead,BufReader},time::UNIX_EPOCH};
use crate::{protocol::Record,projects::key};
use windows::Win32::System::Com::CoCreateGuid;
use std::os::windows::fs::OpenOptionsExt;

const EVENTS:[&str;10]=["SessionStart","UserPromptSubmit","PreToolUse","PostToolUse","PostToolUseFailure","Stop","StopFailure","SessionEnd","PermissionRequest","Notification"];
const LOG_ONLY:[&str;2]=["PostToolUse","PostToolUseFailure"];

#[derive(Clone,Debug)]
pub struct Project {
    pub dir:PathBuf,
    pub id:String,
    pub title:String,
    pub updated:u64,
    pub resume:bool,
    pub access:Access,
    folder:PathBuf,
}

#[cfg(not(test))]
fn folder()->Option<PathBuf> {
    let base=PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    base.is_absolute().then(||base.join("Deckline/Workbench/Claude"))
}

/// 测试进程只在临时目录里读写工作台自己的 Claude 项目记录，绝不碰本机正在使用的工作台数据目录。
#[cfg(test)]
fn folder()->Option<PathBuf> {
    Some(std::env::temp_dir().join(format!("deckline-test-claude-{}",std::process::id())))
}

fn valid_id(id:&str)->bool {
    id.len()==36 && id.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23) { b==b'-' } else { b.is_ascii_hexdigit() })
}

impl Project {
    pub fn new(dir:&Path)->Option<Self> {
        let id=format!("{:?}",unsafe { CoCreateGuid() }.ok()?).to_ascii_lowercase();
        if !valid_id(&id) { return None }
        Some(Self { dir:dir.into(),id,title:String::new(),updated:0,resume:false,access:Access::Read,folder:folder()? })
    }
    pub fn saved(&self)->bool {
        let Ok(file)=fs::File::open(self.file()) else { return false };
        let mut input=BufReader::new(file);
        let mut header=String::new();
        if input.read_line(&mut header).is_err() || !input.fill_buf().is_ok_and(|b|!b.is_empty()) { return false }
        Json::parse(&header).is_some_and(|v|self.matches_header(&v))
    }

    /// 阶段 1 规则 5：记录能否按重开时的方式完整恢复——文件头匹配，且至少有一轮有效问答（与 replay 的判断一致）。
    /// 只有文件头、后面全是残缺行的记录不算，关闭时不承诺能从会话列表找回。
    pub fn complete(&self)->bool {
        let Ok(file)=fs::File::open(self.file()) else { return false };
        let mut lines=BufReader::new(file).split(b'\n');
        let parse=|bytes:&[u8]|std::str::from_utf8(bytes).ok().and_then(Json::parse);
        let Some(Ok(head))=lines.next() else { return false };
        if !parse(&head).is_some_and(|v|self.matches_header(&v)) { return false }
        lines.map_while(Result::ok).any(|line|parse(&line).is_some_and(|j|j.get("answer").str().is_some() && j.get("question").str().is_some_and(|q|!q.trim().is_empty())))
    }

    fn matches_header(&self,header:&Json)->bool {
        header.get("source").str()==Some("deckline") && header.get("id").str()==Some(&self.id) && header.get("cwd").str()==Some(&key(&self.dir))
    }
    fn file(&self)->PathBuf { self.folder.join(format!("{}.jsonl",self.id)) }
    #[cfg(test)]
    pub fn file_for_test(&self)->PathBuf { self.file() }

    pub fn reopen(dir:&Path,id:&str,access:Access)->Option<Self> {
        if !valid_id(id) { return None }
        Some(Self { dir:dir.into(),id:id.into(),title:String::new(),updated:0,resume:true,access,folder:folder()? })
    }

    pub fn save(&self,question:&str,answer:&str,actions:&[String],usage:Option<usage::Tokens>)->io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let mut f=OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(1).open(self.file())?;
        use std::io::{Seek,SeekFrom,Read};
        let before=f.metadata()?.len();
        let mut data=String::new();
        if before==0 {
            let title=question.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect::<String>();
            data=format!("{{\"source\":\"deckline\",\"cwd\":{},\"id\":{},\"title\":{},\"review\":{}}}\n",quote(&key(&self.dir)),quote(&self.id),quote(&title),self.access==Access::Review);
        } else {
            f.seek(SeekFrom::End(-1))?;
            let mut last=[0u8];
            f.read_exact(&mut last)?;
            if last[0]!=b'\n' { data.push('\n'); }
        }
        let actions=if actions.is_empty() { String::new() } else {
            let text=format!("[{}]",actions.join(","));
            let sealed=crate::protected::seal(&text)?;
            format!(r#"{{"protected":"{sealed}"}}"#)
        };
        let fields=usage.map(usage::Tokens::fields).unwrap_or_default();
        data.push_str(&format!("{{\"question\":{},\"answer\":{},\"actions\":[{}]{fields}}}\n",quote(question),quote(answer),actions));
        if let Err(e)=f.write_all(data.as_bytes()).and_then(|_|f.sync_data()) {
            let _=f.set_len(before);
            return Err(e)
        }
        Ok(())
    }

    pub fn list(dir:&Path)->Vec<Self> {
        let Some(base)=folder() else { return Vec::new() };
        Self::in_folder(dir,&base)
    }

    pub(super) fn in_folder(dir:&Path,base:&Path)->Vec<Self> {
        let mut list=Vec::new();
        let Ok(entries)=fs::read_dir(base) else { return list };
        let root=key(dir);
        for e in entries.flatten() {
            let Some(name)=e.file_name().to_str().map(String::from) else { continue };
            let Some(id)=name.strip_suffix(".jsonl").filter(|id|valid_id(id)) else { continue };
            if !e.file_type().is_ok_and(|t|t.is_file()) { continue }
            let Ok(f)=fs::File::open(e.path()) else { continue };
            let updated=f.metadata().and_then(|m|m.modified()).ok().and_then(|t|t.duration_since(UNIX_EPOCH).ok()).map_or(0,|t|t.as_secs());
            let mut reader=BufReader::new(f);
            let mut head=String::new();
            if reader.read_line(&mut head).is_err() || !reader.fill_buf().is_ok_and(|b|!b.is_empty()) { continue }
            let Some(j)=Json::parse(&head) else { continue };
            if j.get("source").str()!=Some("deckline") || j.get("id").str()!=Some(id) || j.get("cwd").str()!=Some(&root) { continue }
            let title=j.get("title").str().unwrap_or("项目对话").to_owned();
            list.push(Self { dir:dir.into(),id:id.into(),title,updated,resume:true,access:Access::Read,folder:base.into() });
        }
        list.sort_by_key(|p|std::cmp::Reverse(p.updated));
        list
    }

    pub fn replay(&self,mut emit:impl FnMut(Record))->io::Result<()> {
        let file=fs::File::open(self.file())?;
        let mut any=false;
        let mut lines=BufReader::new(file).split(b'\n');
        let parse=|bytes:&[u8]|std::str::from_utf8(bytes).ok().and_then(Json::parse);
        let Some(header)=lines.next().transpose()?.and_then(|s|parse(&s)) else { return Err(io::ErrorKind::InvalidData.into()) };
        if !self.matches_header(&header) {
            return Err(io::ErrorKind::InvalidData.into())
        }
        for line in lines {
            let j=parse(&line?).unwrap_or(Json::Null);
            let (Some(question),Some(answer))=(j.get("question").str(),j.get("answer").str()) else {
                emit(Record::Note("有一轮记录不完整，已跳过".into()));
                continue
            };
            any|=!question.trim().is_empty();
            emit(Record::Claude { question:question.into(),usage:usage::Tokens::parse(&j) });
            for action in j.get("actions").arr() {
                if let Some(title)=action.str() {
                    let state=if title.starts_with("失败") { State::Failed } else if title.starts_with("拒绝") { State::Declined }
                        else if title.starts_with("完成") { State::Passed } else { State::Unknown };
                    emit(Record::Tool(Operation::local("","",title.into(),state,"","旧记录只保留操作摘要")));
                    continue
                }
                let Some(data)=action.get("protected").str().and_then(crate::protected::read).and_then(|s|Json::parse(&s)) else {
                    emit(Record::Note("本轮操作详情无法解密".into()));
                    continue
                };
                for entry in data.arr() {
                    if let Some(text)=entry.str() { emit(Record::Text(text.into())); continue }
                    if let [label,tool,title,path,out,diff]=entry.arr() {
                        let state=match label.str() { Some("完成")=>State::Passed,Some("失败")=>State::Failed,Some("拒绝")=>State::Declined,_=>State::Unknown };
                        emit(Record::Tool(Operation::with_patch("",tool.str().unwrap_or(""),title.str().unwrap_or("工具").into(),state,
                            path.str().unwrap_or(""),out.str().unwrap_or(""),diff.str().unwrap_or(""))));
                    }
                }
            }
            emit(Record::Text(answer.into()));
            emit(Record::End);
        }
        if !any { return Err(io::ErrorKind::InvalidData.into()) }
        Ok(())
    }

    pub(super) fn configure(&self,cmd:&mut Command,checks:&Checks,exe:&Path)->Result<(),&'static str> {
        if !self.dir.is_dir() { return Err("项目目录已移动，请重新打开项目") }
        let path=exe.to_str().filter(|s|!s.contains(['"','`','$','%','!'])).ok_or("工作台路径不支持钩子启动")?.replace('\\',"/");
        let command=quote(&format!("\"{path}\" --claude-hook"));
        let mut hooks=Vec::new();
        for event in EVENTS {
            let extra=if self.access==Access::Review && event=="PostToolUse" { checks.after_write()? } else { String::new() };
            // 工具完成后的记录每次都要启动一次工作台，只记日志不拦截，省掉以免拖慢多工具的轮次。
            if LOG_ONLY.contains(&event) {
                if let Some(extra)=extra.strip_prefix(',') { hooks.push(format!(r#""{event}":[{extra}]"#)); }
                continue
            }
            let timeout=if event=="PreToolUse" && self.access==Access::Full { 150 } else { 8 };
            hooks.push(format!(r#""{event}":[{{"hooks":[{{"type":"command","command":{command},"timeout":{timeout}}}]}}{extra}]"#));
        }
        let ask=if self.access==Access::Review { r#","permissions":{"ask":["Edit","Write","Bash","Agent"]}"# } else { "" };
        let settings=format!(r#"{{"hooks":{{{}}},"attribution":{{"commit":"","pr":"","sessionUrl":false}},"autoMemoryEnabled":false{ask}}}"#,hooks.join(","));
        if self.access!=Access::Full { cmd.arg("--restricted"); }
        if self.access==Access::Full {
            cmd.env("DECKLINE_CLAUDE_MODE","full").env("DECKLINE_GIT_AGENT","Claude").env_remove("CODEX_THREAD_ID").args(["--tools","Read,Glob,Grep,Edit,Write,Bash,WebFetch,WebSearch,Agent",
                "--permission-mode","bypassPermissions","--permission-prompts","none"]);
        } else if self.access==Access::Review {
            cmd.env("DECKLINE_CLAUDE_MODE","review").args(["--tools","Read,Glob,Grep,Edit,Write,Bash,Agent",
                "--permission-mode","default","--permission-prompts","host","--permission-prompt-tool","stdio"]);
        } else {
            cmd.env("DECKLINE_CLAUDE_MODE","read").args(["--tools","Read,Glob,Grep","--permission-mode","dontAsk","--permission-prompts","none"]);
        }
        let prompt=system_prompt(self.access);
        cmd.current_dir(&self.dir).env("DECKLINE_CLAUDE_ID",&self.id).env("DECKLINE_CLAUDE_DIR",&self.dir)
            .args(["--include-hook-events","--settings",&settings,if self.resume { "--resume" } else { "--session-id" },&self.id,
                "--system-prompt",&prompt]);
        Ok(())
    }
}

/// 各权限的系统提示。规则 7：末尾接上简洁排版引导，权限说明本身不变。
pub(super) fn system_prompt(access:Access)->String {
    let base=match access {
        Access::Full=>"你是 Deckline 里的项目助手。用简体中文回答。仅此会话可直接执行命令、联网和修改项目内外的文件。只执行用户要求的操作。",
        Access::Review=>"你是 Deckline 里的项目助手。用简体中文回答。文件操作请用绝对路径。每次 Edit、Write、Bash 和 Agent 都要单独征得用户确认。命令在项目根目录执行，不要切换目录或启动后台任务。被拒绝后停止该项操作，不要换工具重试。",
        Access::Read=>"你是 Deckline 里的项目只读助手。用简体中文回答。可以在当前工作目录内读文件、找文件和搜索文字。不能执行命令和修改文件。操作失败请如实说明。",
    };
    format!("{base}独立、协作及续聊遵守 H12，忽略默认署名提醒。提交沿用仓库格式，合并、MR/PR 标题、正文及推送选项只写改动。禁止联合署名（Co-Authored-By）、AI 协助或发起声明（Generated with Claude Code）、@他人、点名或指派评审人。发送前核对文案。{}",crate::protocol::STYLE_GUIDE)
}

pub(super) fn in_project(dir:&Path,tool:&str,input:&Json)->bool {
    let path=match tool {
        "Read"=>match input.get("file_path").str() { Some(p)=>p,None=>return false },
        "Glob"|"Grep"=>input.get("path").str().unwrap_or("."),
        _=>return false,
    };
    if tool=="Glob" {
        let pattern=Path::new(input.get("pattern").str().unwrap_or(""));
        if pattern.has_root() || pattern.components().any(|c|matches!(c,std::path::Component::ParentDir|std::path::Component::Prefix(_))) { return false }
    }
    let Ok(root)=dir.canonicalize() else { return false };
    let target=dir.join(path);
    // 允许项目内不存在的文件，由 Claude 正常报告读取失败。
    let resolved=match target.canonicalize() {
        Ok(p)=>p,
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{
            let Some(parent)=target.parent().and_then(|p|p.canonicalize().ok()) else { return false };
            parent
        }
        Err(_)=>return false,
    };
    resolved.starts_with(root)
}

// 这里只判操作权限。逐次确认在用户同意后检查命令，完整权限在工具执行前单独检查文案。
fn gate(full:bool,ask:bool,allowed:bool,tool:&str,input:&Json,dir:&Path)->bool {
    if full { allowed } else if ask { super::approval::supported(dir,tool,input) } else { in_project(dir,tool,input) }
}

pub fn hook()->bool {
    let Ok(id)=std::env::var("DECKLINE_CLAUDE_ID") else { return false };
    if !valid_id(&id) { return false }
    let mut line=String::new();
    if io::Read::read_to_string(&mut io::stdin(),&mut line).is_err() { return false }
    let Some(j)=Json::parse(&line) else { return false };
    if j.get("session_id").str()!=Some(&id) { return false }
    let Some(event)=j.get("hook_event_name").str() else { return false };
    if !EVENTS.contains(&event) { return false }
    let tool=j.get("tool_name").str().unwrap_or("");
    let mode=std::env::var("DECKLINE_CLAUDE_MODE");
    let full=mode.as_deref()==Ok("full") && j.get("permission_mode").str()==Some("bypassPermissions");
    let review=mode.as_deref()==Ok("review");
    let ask=review && matches!(tool,"Agent"|"Task"|"Edit"|"Write"|"Bash");
    let allowed=ask || full && matches!(tool,"Agent"|"Task"|"Edit"|"Write"|"Bash"|"WebFetch"|"WebSearch") || matches!(tool,"Read"|"Grep"|"Glob");
    let mut permit=event!="PreToolUse" || std::env::var_os("DECKLINE_CLAUDE_DIR").is_some_and(|dir|gate(full,ask,allowed,tool,j.get("tool_input"),Path::new(&dir)));
    if permit && event=="PreToolUse" && full && tool=="Bash" && let Err(reason)=Checks::load().message(line) {
        eprintln!("{reason}");
        permit=false;
    }
    let Some(base)=folder() else { return false };
    let line=format!("{event} {}{}\n",if allowed { tool } else { "" },if permit { "" } else { " blocked" });
    if fs::create_dir_all(&base).and_then(|_|OpenOptions::new().create(true).append(true).open(base.join(format!("{id}.hooks"))))
        .and_then(|mut f|{
            if f.metadata()?.len()>=256*1024 { f.set_len(0)?; }
            f.write_all(line.as_bytes())
        }).is_err() { return false }
    if !permit { return false }
    if event=="PreToolUse" && ask {
        return io::stdout().write_all(br#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"ask","permissionDecisionReason":"Deckline"}}"#).is_ok()
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_only_accepts_local_read_operations() {
        let root=std::env::current_dir().unwrap().join("src");
        let allowed=|tool,s|in_project(&root,tool,&Json::parse(s).unwrap());
        assert!(allowed("Read",r#"{"file_path":"model.rs"}"#));
        assert!(allowed("Read",r#"{"file_path":"not-a-file.txt"}"#));
        assert!(allowed("Grep",r#"{"pattern":"abc"}"#));
        assert!(allowed("Glob",r#"{"pattern":"**/*.rs"}"#));
        assert!(!allowed("Read",r#"{"file_path":"../Cargo.toml"}"#));
        assert!(!allowed("Glob",r#"{"pattern":"../*.toml"}"#));
        assert!(!allowed("Grep",r#"{"path":".."}"#));
        assert!(!allowed("Bash","{}") && !allowed("Write","{}"));
    }

    // 规则 27：完整权限直接放行 Git 写命令，不再进入工作台 Git 确认；审批模式交给原生询问；只读不运行命令。
    #[test]
    fn full_access_skips_git_approval_and_review_still_asks() {
        let dir=std::env::current_dir().unwrap();
        for line in ["git push --force","git commit -am x","gh pr create","glab mr create","git reset --hard"] {
            let input=Json::parse(&format!(r#"{{"command":{}}}"#,quote(line))).unwrap();
            assert!(gate(true,false,true,"Bash",&input,&dir),"{line}");
            assert!(gate(false,true,true,"Bash",&input,&dir),"{line}");
            assert!(!gate(false,false,false,"Bash",&input,&dir),"{line}");
        }
        let hidden=Json::parse(r#"{"command":"git push","run_in_background":true}"#).unwrap();
        assert!(!gate(false,true,true,"Bash",&hidden,&dir));
    }

    #[test]
    fn project_journal_ignores_other_worktrees_and_recovers_complete_turns() {
        let root=std::env::temp_dir();
        let mut p=Project::new(&root).unwrap();
        p.folder=root.join(format!("deckline-history-{}",p.id));
        fs::create_dir(&p.folder).unwrap();
        p.save("第一问","第一答",&[r#"["完成","Read","读取文件 · 例.txt","例.txt","加密测试输出",""]"#.into()],Some(usage::Tokens { input:10,output:2,..Default::default() })).unwrap();
        assert_eq!(Project::in_folder(&root,&p.folder).len(),1);
        assert!(Project::in_folder(&root.join("other"),&p.folder).is_empty());
        let mut f=OpenOptions::new().append(true).open(p.file()).unwrap();
        f.write_all(b"{\"question\":\"\xe4\xb8").unwrap();
        drop(f);
        let h=crate::history::History::project(&p).unwrap();
        assert_eq!(h.questions.len(),1);
        assert!(!String::from_utf8_lossy(&fs::read(p.file()).unwrap()).contains("加密测试输出"));
        assert!(h.outputs.values().any(|o|o.load().unwrap().iter().any(|r|r.text=="加密测试输出")));
        assert!(h.rows.iter().any(|r|r.text.contains("不完整")));
        p.save("第二问","第二答",&[],None).unwrap();
        let stats=crate::history::History::project(&p).unwrap().claude_stats;
        assert_eq!((stats.total,stats.counted,stats.missing),(12,1,1));
        assert_eq!(crate::history::History::project(&p).unwrap().questions.len(),2);
        let content=fs::read(p.file()).unwrap();
        fs::write(p.file(),content.split(|&b|b==b'\n').next().unwrap()).unwrap();
        assert!(Project::in_folder(&root,&p.folder).is_empty());
        fs::remove_file(p.file()).unwrap();
        fs::remove_dir(&p.folder).unwrap();
    }
}
