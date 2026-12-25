//! 团队里三家各干什么。存在工作台自己的目录里，队长的分工说明和派给队友的任务都照这里写，不改三家自己的配置。
use crate::{dispatch::agent_bit,json::{Json,quote},language::tr};
use std::{fs,path::{Path,PathBuf}};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Duty { #[default] Any, Build, Review, Research, Design, Test }

impl Duty {
    pub const ALL:[Self;6]=[Self::Any,Self::Build,Self::Review,Self::Research,Self::Design,Self::Test];

    fn key(self)->&'static str { match self { Self::Any=>"any",Self::Build=>"build",Self::Review=>"review",Self::Research=>"research",Self::Design=>"design",Self::Test=>"test" } }
    fn parse(s:&str)->Self { Self::ALL.into_iter().find(|d|d.key()==s).unwrap_or_default() }

    pub fn label(self)->&'static str {
        match self {
            Self::Any=>tr("不限","Any"),Self::Build=>tr("写代码","Build"),Self::Review=>tr("挑错","Review"),
            Self::Research=>tr("查资料","Research"),Self::Design=>tr("定方案","Design"),Self::Test=>tr("测试","Test"),
        }
    }
    /// 交给 AI 的说明，也原样显示给用户看。
    pub fn brief(self)->&'static str {
        match self {
            Self::Any=>"",
            Self::Build=>tr("按任务书改代码，改完自己跑一遍，写明改了哪些文件、怎么验证的。","Change the code as the brief says, run it yourself when done, and say which files changed and how you checked them."),
            Self::Review=>tr("对照任务书找实际问题，每条给出文件、行号和触发步骤，没有证据的只写成疑问。","Check against the brief for real problems. Give the file, line and steps to trigger each one. Without evidence it is only a question."),
            Self::Research=>tr("查代码和资料，每个结论附出处，查不到就写查不到。","Look through code and sources. Back every finding with its source, and say so when something can't be found."),
            Self::Design=>tr("给出方案、取舍理由和放弃的做法，写清哪些地方要用户决定。","Propose a design with its trade-offs and what you decided against. Say clearly what the user has to decide."),
            Self::Test=>tr("先写能复现或能证明的测试，再实际运行，贴出命令和结果。","Write a test that reproduces or proves it first, then actually run it. Paste the command and its result."),
        }
    }
}

/// 派活时要它先读的技能。写上路径，它自己的技能菜单里没有也能读到。
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Reading { pub name:String,pub path:PathBuf }

#[derive(Clone,Debug,Default,PartialEq,Eq)]
pub struct Role {
    pub duty:Duty,pub note:String,pub skills:Vec<Reading>,pub read_only:bool,
    /// 用户让这一家先歇着，不给它派活。
    pub paused:bool,
}

/// 顺序是 Codex、Claude、Gemini。
pub type Roles=[Role;3];

pub const AGENTS:[&str;3]=["Codex","Claude","Gemini"];

impl Role {
    fn plain(&self)->bool { *self==Self { paused:self.paused,..Self::default() } }

    /// 列表里的一行：职责、只读、补充要求和要先读的技能。没设过为空。
    pub fn line(&self)->String {
        let mut all=Vec::new();
        if self.duty!=Duty::Any { all.push(self.duty.label().to_owned()); }
        if self.read_only { all.push(tr("只看不改","Read only").into()); }
        if let Some(note)=self.note.lines().map(str::trim).find(|l|!l.is_empty()) { all.push(note.into()); }
        if !self.skills.is_empty() { all.push(format!("{} {}",tr("先读","Reads"),self.skills.iter().map(|s|s.name.as_str()).collect::<Vec<_>>().join(tr("、",", ")))); }
        all.join(" · ")
    }

    /// 一段话说清职责。`lead` 是给队长看的，说的是别人；否则是说给它自己听。
    fn text(&self,lead:bool)->String {
        let mut all=Vec::new();
        if self.duty!=Duty::Any { all.push(if lead { format!("{}{}{}",tr("负责",""),self.duty.label(),tr(""," duty")) } else { self.duty.brief().to_owned() }); }
        let note=self.note.lines().map(str::trim).filter(|l|!l.is_empty()).collect::<Vec<_>>().join(" ");
        if !note.is_empty() { all.push(note); }
        if self.read_only { all.push(if lead { tr("只看不改，派给它的任务一律只读","read only, so every task for it is read-only") } else { tr("只看不改，不写任何文件。","Read only. Do not write any files.") }.into()); }
        if !self.skills.is_empty() {
            let list=self.skills.iter().map(|s|if lead { s.name.clone() } else { format!("{}{}{}{}",s.name,tr("（"," ("),s.path.display(),tr("）",")")) }).collect::<Vec<_>>().join(tr("、",", "));
            all.push(if lead { format!("{}{list}",tr("开工前会先读技能 ","reads these skills before starting: ")) } else { format!("{}{list}{}",tr("动手前先读这些技能的 SKILL.md 并照做：","Before you start, read the SKILL.md of these skills and follow them: "),tr("。",".")) });
        }
        if lead { all.join(tr("；","; ")) } else { all.join("\n") }
    }
}

/// 职责前面的标题，按界面语言写，重开历史时两种都认。
pub(crate) const MARKS:[&str;2]=["\n\n〔工作台 · 你的职责〕\n","\n\n〔Workbench · your role〕\n"];
pub(crate) fn mark()->&'static str { MARKS[usize::from(crate::language::is_en())] }

/// 随任务一起发给队友的职责。没设过就不加。
pub fn brief(agent:&str)->String { brief_of(&load(),agent) }

pub fn brief_of(roles:&Roles,agent:&str)->String {
    AGENTS.iter().position(|a|*a==agent).map(|i|&roles[i]).filter(|r|!r.plain()).map_or_else(String::new,|r|format!("{}{}",mark(),r.text(false)))
}

/// 队长的分工说明里关于三家职责的一段。
pub fn guide(roles:&Roles)->String {
    let list=AGENTS.iter().zip(roles).filter(|(_,r)|!r.plain()).map(|(a,r)|format!("- {a}{}{}{}",tr("：",": "),r.text(true).trim_end_matches(['。','.']),tr("。","."))).collect::<Vec<_>>();
    if list.is_empty() { String::new() } else { format!("\n{}\n{}",tr("用户给三家定好了分工，派单时按分工选人，流程里没点名的位置也照这个来：","The user has set who does what. Follow it when you pick people, also for the places a flow leaves open:"),list.join("\n")) }
}

/// 设成只看不改的几家，派给它们的会话直接用只读权限打开。
pub fn read_only()->u8 { AGENTS.iter().zip(load()).filter(|(_,r)|r.read_only).fold(0,|m,(a,_)|m|agent_bit(a)) }

fn file()->Option<PathBuf> {
    // 测试并行跑，各用各的文件。
    #[cfg(test)]
    { Some(std::env::temp_dir().join(format!("deckline-roles-{}-{:?}/分工.json",std::process::id(),std::thread::current().id()).replace(['(',')'],""))) }
    #[cfg(not(test))]
    { crate::profile::folder().map(|d|d.join("分工.json")) }
}

pub fn load()->Roles { file().map(|f|read(&f)).unwrap_or_default() }

fn read(path:&Path)->Roles {
    let Some(j)=fs::read_to_string(path).ok().and_then(|s|Json::parse(&s)) else { return Default::default() };
    AGENTS.map(|a|{
        let r=j.get(&a.to_lowercase());
        Role { duty:Duty::parse(r.get("duty").str().unwrap_or_default()),note:r.get("note").str().unwrap_or_default().chars().take(4000).collect(),read_only:r.get("read_only").bool(),paused:r.get("paused").bool(),
            skills:r.get("skills").arr().iter().filter_map(|s|Some(Reading { name:s.get("name").str()?.into(),path:s.get("path").str()?.into() })).take(16).collect() }
    })
}

pub fn save(roles:&Roles)->std::io::Result<()> {
    let path=file().ok_or(std::io::ErrorKind::NotFound)?;
    let text=AGENTS.iter().zip(roles).map(|(a,r)|format!(r#"  {}:{{"duty":"{}","note":{},"read_only":{},"paused":{},"skills":[{}]}}"#,quote(&a.to_lowercase()),r.duty.key(),quote(&r.note),r.read_only,r.paused,
        r.skills.iter().map(|s|format!(r#"{{"name":{},"path":{}}}"#,quote(&s.name),quote(&s.path.display().to_string()))).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(",\n");
    fs::create_dir_all(path.parent().unwrap())?;
    // 先写临时文件再换上，写到一半断电也不会丢掉原来的分工。
    let temp=path.with_extension("json.new");
    fs::write(&temp,format!("{{\n{text}\n}}\n"))?;
    fs::rename(temp,path)
}

#[test]
fn duties_reach_both_the_lead_and_the_teammate() {
    let mut roles=Roles::default();
    assert!(guide(&roles).is_empty() && brief_of(&roles,"Codex").is_empty(),"没设过就和以前一样");
    roles[0]=Role { duty:Duty::Build,note:"只改 src\n\n别动界面".into(),..Default::default() };
    roles[1]=Role { duty:Duty::Review,note:String::new(),skills:vec![Reading { name:"审查清单".into(),path:"C:/s/SKILL.md".into() }],read_only:true,paused:true };
    let guide=guide(&roles);
    assert!(guide.contains("- Codex：负责写代码；只改 src 别动界面。") && guide.contains("- Claude：负责挑错；只看不改") && !guide.contains("Gemini：") && !guide.contains("\n\n"),"{guide}");
    let own=brief_of(&roles,"Claude");
    assert!(own.starts_with(mark()) && own.contains("找实际问题") && own.contains("不写任何文件") && own.contains("审查清单（C:/s/SKILL.md）"),"{own}");
    assert!(brief_of(&roles,"Gemini").is_empty());
    roles[2].paused=true;
    assert!(brief_of(&roles,"Gemini").is_empty(),"只是暂停，不算设过职责");
    let dir=std::env::temp_dir().join(format!("deckline-roles-{}",std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path=dir.join("分工.json");
    assert_eq!(read(&path),Roles::default());
    fs::write(&path,r#"{"codex":{"duty":"build","note":"a\nb","skills":[{"name":"x","path":"C:/x"}]},"claude":{"duty":"没有这个","read_only":true}}"#).unwrap();
    let back=read(&path);
    assert_eq!((back[0].duty,back[0].note.as_str(),back[0].skills.len(),back[1].duty,back[1].read_only,back[2].plain()),(Duty::Build,"a\nb",1,Duty::Any,true,true));
    fs::remove_dir_all(dir).unwrap();
}
