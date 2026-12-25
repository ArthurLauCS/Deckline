//! 单人和团队两种工作方式。单人会话就是三家原生用法，不附加任何约定，团队专用技能也不出现。
//! 团队会话在同样的原生能力上多出队友派单、分工流程和团队技能，全部只对这一条会话生效，不改动三家自己的配置。
use crate::{json::quote,kit::Piece,language::tr};
use std::{fs,path::PathBuf};

/// 团队会话的分工流程。
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Flow { #[default] Auto, Build, Research, Review, Compare, Debate }

impl Flow {
    pub const ALL:[Self;6]=[Self::Auto,Self::Build,Self::Research,Self::Review,Self::Compare,Self::Debate];

    pub fn key(self)->&'static str {
        match self { Self::Auto=>"auto",Self::Build=>"build",Self::Research=>"research",Self::Review=>"review",Self::Compare=>"compare",Self::Debate=>"debate" }
    }
    pub fn parse(s:&str)->Option<Self> { Self::ALL.into_iter().find(|f|f.key()==s) }

    pub fn label(self)->&'static str {
        match self {
            Self::Auto=>tr("自动","Auto"),Self::Build=>tr("分工实现","Build"),Self::Research=>tr("并行调研","Research"),
            Self::Review=>tr("独立复核","Review"),Self::Compare=>tr("双方案","Compare"),Self::Debate=>tr("拉群讨论","Debate"),
        }
    }
    /// 菜单里的一句话说明。
    pub fn about(self)->&'static str {
        match self {
            Self::Auto=>tr("小事自己做，大事按任务分工","Solo for small work, split the rest"),
            Self::Build=>tr("队长定方案，一位实现，一位审查","Plan, build, then review"),
            Self::Research=>tr("两位分头查，队长汇总","Two look into it, lead merges"),
            Self::Review=>tr("队长做，队友挑错","Lead builds, a peer checks"),
            Self::Compare=>tr("两位各出方案，队长比较","Two proposals, lead compares"),
            Self::Debate=>tr("两位当面争，队长裁决","Two argue, lead decides"),
        }
    }
    /// 自带的流程说明。交给队长的是 `kit` 里那份，用户可以改。
    #[cfg(test)]
    pub(crate) fn steps(self)->&'static str { if crate::language::is_en() { self.english() } else { self.chinese() } }
    pub(crate) fn chinese(self)->&'static str {
        match self {
            Self::Auto=>"按任务自己选分工。要读大量资料或代码时用 parallel 分头查；要找全的，例如查错，用 parallel 让两位各自完整查一遍，再由你核实合并；改动较大时用 chain 先实现再审查；结论影响大时用 one 请一位队友独立复核；两条可行路线各有明显得失、没有明显优胜者，又无需互相反驳时，用 parallel 让两位按同一任务书只读、独立出方案，由你列出两案得失并推荐一个；方案有争议、选错代价大时用 debate 让两位当面争，它要花好几倍的时间和额度，读代码或跑一下就能确定的不用争。简单提问和小改动自己做完，不派单。",
            Self::Build=>"先由你读代码、定方案并写好任务书，再用 chain 派给两位队友：第一位按任务书实现，第二位对照任务书审查实际改动。收到结果后由你处理审查意见并收尾。",
            Self::Research=>"把问题拆成两块互不重叠的调查，用 parallel 派给两位队友，都只读不改。收齐后由你核对证据，合并成一份结论。",
            Self::Review=>"先由你自己完成并验证，再用 one 派一位队友独立复核。任务书只写目标、改动范围和验收办法，不写你的结论和怀疑。收到结果后由你修正再答复。",
            Self::Compare=>"用 parallel 让两位队友按同一份任务书各自给出方案，互不透露，都只读不改。收齐后由你比较取舍，给出推荐和理由。",
            Self::Debate=>"把要决定的事写成任务书，用 debate 派给两位队友。任务书只写问题、约束、相关文件和怎样算好，不写你倾向哪个方案。他们先各写各的，再互相反驳，轮数由工作台控制。收到结果后由你裁决：在方案里挑的只选一个，不拼凑；查错、列清单的逐条核实，成立的都收。写明证据，没被说服的意见原样列出。用户只是提问或者答案很明显时，自己答完，不派单。",
        }
    }
}

impl Flow {
    pub(crate) fn english(self)->&'static str {
        match self {
            Self::Auto=>"Pick the split that fits the task. When there is a lot of code or material to read, use parallel and give each teammate a different part. When everything has to be found, as in a bug hunt, use parallel and have both go through all of it, then check and merge the results. For a larger change use chain: build first, then review. When a conclusion matters a lot, use one and ask a teammate for an independent review. When two workable routes each have clear pros and cons, neither is clearly better and nothing needs rebutting, use parallel and have both write a proposal from the same brief, read-only and on their own, then list the trade-offs of both and recommend one. When the design is disputed and a wrong choice is expensive, use debate and let the two argue it out. That takes several times the time and quota, so don't use it for anything that reading the code or running it would settle. Answer simple questions and make small changes yourself, without dispatching.",
            Self::Build=>"First read the code, settle the design and write the brief yourself. Then use chain for both teammates: the first builds to the brief, the second reviews the actual changes against it. When the results are back, deal with the review comments and finish up.",
            Self::Research=>"Split the question into two parts that don't overlap and hand them out with parallel. Both only read and change nothing. When both are back, check the evidence and merge it into one conclusion.",
            Self::Review=>"Do the work and verify it yourself first, then use one and have a teammate review it independently. The brief states only the goal, the scope of the change and how to check it, not your conclusions or suspicions. When the review is back, fix what needs fixing before you answer.",
            Self::Compare=>"Use parallel and have both teammates propose a solution from the same brief, without seeing each other's. Both only read and change nothing. When both are back, weigh them, recommend one and say why.",
            Self::Debate=>"Write the decision to be made as a brief and hand it to both teammates with debate. The brief states only the question, the constraints, the files involved and what a good answer looks like, not which option you lean towards. They first write on their own, then rebut each other. The workbench controls the number of rounds. When the result is back, you decide. When choosing between options, pick one and don't patch them together. For a bug hunt or a list, check every item and keep all that hold up. State the evidence, and quote any opinion that was not won over. When the user is only asking a question or the answer is obvious, answer it yourself without dispatching.",
        }
    }
}

/// 一轮消息交给后台时带上的工作方式。
#[derive(Clone,Debug,Default,PartialEq,Eq)]
pub struct Profile {
    pub team:bool,
    /// 这条会话看不到的技能名。
    pub hide:Vec<String>,
    /// 队长的分工说明，随团队会话的消息送出。
    pub guide:String,
}

impl Profile {
    /// `lead` 是这条会话用的那一家，团队里由它当队长。
    pub fn new(flow:Option<Flow>,hide:Vec<String>,lead:&str)->Self {
        match flow {
            None=>Self { team:false,hide,guide:String::new() },
            Some(flow)=>Self { team:true,hide:Vec::new(),guide:guide(flow,lead) },
        }
    }
    /// Claude 会话设置里的技能开关。
    pub fn claude_overrides(&self)->String { self.hide.iter().map(|s|format!(r#"{}:"off""#,quote(s))).collect::<Vec<_>>().join(",") }
    /// Codex 会话配置里的技能开关。
    pub fn codex_skills(&self)->String { self.hide.iter().map(|s|format!(r#"{{"name":{},"enabled":false}}"#,quote(s))).collect::<Vec<_>>().join(",") }
    /// Gemini 从会话的附加目录读技能排除名单。返回要附加的目录，没有要隐藏的就不附加。
    pub fn gemini_folder(&self)->Option<PathBuf> {
        if self.hide.is_empty() { return None }
        let root=folder()?.join("单人");
        let file=root.join(".agents/skills.json");
        let text=format!(r#"{{"exclude":[{}]}}"#,self.hide.iter().map(|s|quote(s)).collect::<Vec<_>>().join(","));
        if fs::read_to_string(&file).is_ok_and(|old|old==text) { return Some(root) }
        fs::create_dir_all(file.parent()?).and_then(|_|fs::write(&file,text)).ok()?;
        Some(root)
    }
}

/// 技能名只用于隐藏同名技能，去掉空白和引号类字符，避免写进各家配置时变成别的内容。
pub fn skill_name(s:&str)->Option<String> {
    let s=s.trim();
    (!s.is_empty() && s.len()<=96 && !s.contains(['"','\\','\n','\r','\t'])).then(||s.to_owned())
}

/// 整条消息是客户端自带的指令，例如 `/doctor` 或 `/loop 5m 检查构建`。路径不算。
pub fn native_command(text:&str)->bool {
    text.strip_prefix('/').and_then(|s|s.split_whitespace().next().filter(|n|s.starts_with(n))).is_some_and(|n|n.starts_with(|c:char|c.is_ascii_alphabetic()) && n.bytes().all(|b|b.is_ascii_alphanumeric() || b"-_:".contains(&b)))
}

/// 默认只在团队会话里出现的技能。
pub const TEAM_SKILLS:&str="collab";

pub(crate) const RULES:&str="你是这条会话的队长，另外两家 AI 是队友。用户打开团队模式，就是授权你在这条会话里把工作派给队友，不用再征求同意；用户说不派，本轮就不派。
- 派单前先弄清目标、相关文件和验收办法。任务书要让没看过本对话的人直接开工，写明背景、要做什么、可以改哪些文件、不能碰什么、怎样算完成、用什么格式交回。
- 两位队友不能同时修改同一个文件。调查和复核一律只读。
- 队友的结果会送回给你。你负责核对事实、处理分歧、补完剩余工作，再给用户一份完整答复，写明谁做了什么、哪些已经验证、哪些还没有。
- 派单不等于允许提交、推送、合并或删除，这些仍要用户单独同意。";
pub(crate) const RULES_EN:&str="You lead this chat. The other two AIs are your teammates. By turning on team mode, the user has authorized you to hand work to them in this chat without asking again. When the user says not to dispatch, don't dispatch this turn.
- Before you dispatch, settle the goal, the files involved and how the result will be checked. Write the brief so that someone who has not seen this chat can start right away: background, what to do, which files may change, what must not be touched, what counts as done and the format to report back in.
- Two teammates must not edit the same file at the same time. Research and review are always read-only.
- Your teammates' results come back to you. You check the facts, settle disagreements and finish what is left, then give the user one complete answer that says who did what, what has been verified and what has not.
- Dispatching does not allow anyone to commit, push, merge or delete. Those still need the user's separate consent.";

pub(crate) fn folder()->Option<PathBuf> {
    #[cfg(test)]
    { Some(std::env::temp_dir().join(format!("deckline-team-{}-{:?}",std::process::id(),std::thread::current().id()).replace(['(',')'],""))) }
    #[cfg(not(test))]
    { std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).map(|p|p.join("Deckline/Workbench/Team")) }
}

/// 只属于团队的技能目录。
pub fn skill_folder()->Option<PathBuf> { folder().map(|d|d.join("skills")) }

/// 只属于团队的技能放在工作台自己的目录里，三家的技能菜单都看不到，由队长按需读取。
fn skills()->String {
    let Some(dir)=folder().map(|d|d.join("skills")) else { return String::new() };
    let mut names=fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e|e.path().join("SKILL.md").is_file())
        .filter_map(|e|e.file_name().into_string().ok()).collect::<Vec<_>>();
    if names.is_empty() { return String::new() }
    names.sort();
    names.truncate(64);
    if crate::language::is_en() { return format!("\nTeam skills are in {}. When one applies, read the SKILL.md in its folder first: {}.",dir.display(),names.join(", ")) }
    format!("\n团队技能在 {}，适用时先读对应目录里的 SKILL.md：{}。",dir.display(),names.join("、"))
}

// 阅读区按固定的派单约定段落隐藏这些文字，段落里不能出现空行。
fn guide(flow:Flow,lead:&str)->String {
    let text=format!("{}{}{}{}\n{}{}{}{}",Piece::Rules.text(),crate::members::roster(lead),crate::roles::guide(&crate::roles::load()),skills(),
        tr("本次流程「","Flow for this chat: "),flow.label(),tr("」。",". "),Piece::Flow(flow).text());
    text.lines().filter(|l|!l.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

impl crate::wire::Wire for Profile {
    fn put(&self,b:&mut Vec<u8>) { self.team.put(b); self.hide.put(b); self.guide.put(b); }
    fn get(b:&mut &[u8])->Option<Self> { Some(Self { team:crate::wire::Wire::get(b)?,hide:crate::wire::Wire::get(b)?,guide:crate::wire::Wire::get(b)? }) }
}

#[test]
fn solo_adds_nothing_and_team_carries_an_editable_guide() {
    let solo=Profile::new(None,vec!["collab".into()],"Claude");
    assert!(!solo.team && solo.guide.is_empty());
    assert_eq!(solo.claude_overrides(),r#""collab":"off""#);
    assert_eq!(solo.codex_skills(),r#"{"name":"collab","enabled":false}"#);
    let list=solo.gemini_folder().unwrap().join(".agents/skills.json");
    assert_eq!(fs::read_to_string(list).unwrap(),r#"{"exclude":["collab"]}"#);
    assert!(Profile::new(None,vec![],"Claude").gemini_folder().is_none());
    for flow in Flow::ALL {
        assert_eq!(Flow::parse(flow.key()),Some(flow));
        let team=Profile::new(Some(flow),vec!["collab".into()],"Claude");
        assert!(team.team && team.hide.is_empty() && team.guide.contains(flow.steps()) && team.guide.contains("你是这条会话的队长"));
        assert!(!team.guide.contains("\n\n"));
    }
    let file=Piece::Rules.edit().unwrap();
    fs::write(&file,"\u{feff}只派给 Codex。\n\n\n第二条").unwrap();
    let dir=file.parent().unwrap();
    fs::create_dir_all(dir.join("skills/审查清单")).unwrap();
    fs::write(dir.join("skills/审查清单/SKILL.md"),"---\nname: x\n---").unwrap();
    let text=Profile::new(Some(Flow::Review),vec![],"Claude").guide;
    assert!(text.starts_with("只派给 Codex。\n第二条\n团队技能在 ") && text.contains("审查清单。"),"{text}");
    let mut bytes=Vec::new();
    crate::wire::Wire::put(&solo,&mut bytes);
    assert_eq!(<Profile as crate::wire::Wire>::get(&mut bytes.as_slice()),Some(solo));
    assert_eq!(skill_name(" collab "),Some("collab".into()));
    assert_eq!(skill_name("a\"b"),None);
    assert!(["/doctor","/loop 5m 检查","/claude-hud:hud"].into_iter().all(native_command));
    assert!(["/usr/bin","/ doctor","/","看看 /doctor","/中文"].into_iter().all(|s|!native_command(s)));
    fs::remove_dir_all(dir).unwrap();
}
