//! 项目线程靠 Claude Code 的原会话编号续聊。工作台另外保存自己创建的会话的可见问答，
//! 不扫描 Claude 用户目录，不把工具输出、系统提示或附件原文复制到列表。
use super::*;
use crate::language::tr;
use std::{fs::{self,OpenOptions},path::{Path,PathBuf},io::{self,BufRead,BufReader},time::UNIX_EPOCH};
use crate::{protocol::Record,projects::key};
use windows::Win32::System::Com::CoCreateGuid;
use std::os::windows::fs::OpenOptionsExt;

#[derive(Clone,Debug)]
pub struct Project {
    pub dir:PathBuf,
    pub id:String,
    pub title:String,
    pub updated:u64,
    pub resume:bool,
    pub access:Access,
    pub profile:crate::profile::Profile,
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
        Some(Self { dir:dir.into(),id,title:String::new(),updated:0,resume:false,access:Access::Read,profile:Default::default(),folder:folder()? })
    }
    pub fn saved(&self)->bool {
        let Ok(file)=fs::File::open(self.file()) else { return false };
        let mut input=BufReader::new(file);
        let mut header=String::new();
        if input.read_line(&mut header).is_err() || !input.fill_buf().is_ok_and(|b|!b.is_empty()) { return false }
        Json::parse(&header).is_some_and(|v|self.matches_header(&v))
    }

    /// 记录能否按重开时的方式完整恢复——文件头匹配，且至少有一轮有效问答。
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
        Some(Self { dir:dir.into(),id:id.into(),title:String::new(),updated:0,resume:true,access,profile:Default::default(),folder:folder()? })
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
            let title=j.get("title").str().unwrap_or(tr("项目对话","Project chat")).to_owned();
            list.push(Self { dir:dir.into(),id:id.into(),title,updated,resume:true,access:Access::Read,profile:Default::default(),folder:base.into() });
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
                emit(Record::Note(tr("有一轮记录不完整，已跳过","One turn was incomplete and was skipped").into()));
                continue
            };
            any|=!question.trim().is_empty();
            emit(Record::Claude { question:question.into(),usage:usage::Tokens::parse(&j) });
            for action in j.get("actions").arr() {
                if let Some(title)=action.str() {
                    let state=if title.starts_with("失败") { State::Failed } else if title.starts_with("拒绝") { State::Declined }
                        else if title.starts_with("完成") { State::Passed } else { State::Unknown };
                    emit(Record::Tool(Operation::local("","",title.into(),state,"",tr("旧记录只保留操作摘要","Only a summary was kept for this older record"))));
                    continue
                }
                let Some(data)=action.get("protected").str().and_then(crate::protected::read).and_then(|s|Json::parse(&s)) else {
                    emit(Record::Note(tr("本轮操作详情无法解密","The details of this turn can't be decrypted").into()));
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

    /// 在终端里接着这条会话。
    pub(crate) fn interactive(&self)->Result<Command,&'static str> {
        let mut cmd=Command::new(claude_exe::find().ok_or(tr("未找到 Claude Code","Claude Code not found"))?);
        crate::guard::plain(&mut cmd).map_err(|_|tr("无法隔离 Claude 命令入口","Could not isolate Claude's command path"))?;
        self.configure(&mut cmd,true)?;
        Ok(cmd)
    }

    /// 只指定会话编号、权限和要隐藏的技能。提示词、技能、指令、插件、MCP、钩子和记忆都用 Claude 自己的。
    pub(super) fn configure(&self,cmd:&mut Command,interactive:bool)->Result<(),&'static str> {
        if !self.dir.is_dir() { return Err(tr("项目目录已移动，请重新打开项目","The project folder moved. Open the project again")) }
        let mut settings=r#"{"attribution":{"commit":"","pr":"","sessionUrl":false}"#.to_owned();
        if self.access==Access::Review { settings+=r#","permissions":{"ask":["Edit","Write","NotebookEdit","Bash","PowerShell"]}"#; }
        if !self.profile.hide.is_empty() { settings+=&format!(r#","skillOverrides":{{{}}}"#,self.profile.claude_overrides()); }
        settings.push('}');
        match self.access {
            Access::Full=>cmd.args(["--permission-mode","bypassPermissions"]),
            Access::Review=>cmd.args(["--permission-mode","default"]),
            Access::Read=>cmd.args(["--restricted","--tools","Read,Glob,Grep","--permission-mode","dontAsk","--permission-prompts","none"]),
        };
        if !interactive {
            if self.access!=Access::Read { cmd.args(["--permission-prompts","host","--permission-prompt-tool","stdio"]); }
            // 聊天按轮次收尾，后台任务稍后的输出没有归属的轮次，统一放到前台做完。终端里不受影响。
            cmd.env("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS","1");
        }
        cmd.current_dir(&self.dir).args(["--settings",&settings,if self.resume { "--resume" } else { "--session-id" },&self.id]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
