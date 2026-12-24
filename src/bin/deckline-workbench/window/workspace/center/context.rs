//! 上下文：每个 AI 还没开口就先占掉多少，是哪些规则文件占的。Claude 会给出准确数字，另外两家按文件大小估算。
use super::*;
use super::inventory::{Inventory,Reports,CODEX,CLAUDE,json,parents,tokens};
use crate::{json::Json,language::tr};
use std::fs;

#[derive(Clone,Debug,PartialEq)]
pub(super) struct Rule { pub path:PathBuf,pub tokens:usize,pub scope:&'static str }

#[derive(Clone,Debug,Default,PartialEq)]
pub(super) struct Usage {
    /// 客户端自己报的数字，不是估算。
    pub real:bool,
    pub max:usize,
    /// 用到多少会自动压缩，不知道就是 0。
    pub compact:usize,
    pub parts:Vec<(&'static str,usize)>,
    pub rules:Vec<Rule>,
}

impl Usage { pub(super) fn total(&self)->usize { self.parts.iter().map(|p|p.1).sum() } }

pub(super) fn usage(agent:usize,dir:&Path,home:&Path,all:&Inventory,reports:&Reports)->Usage {
    match agent {
        CLAUDE=>if let Some(j)=&reports.claude { claude(j) } else { estimate(agent,claude_rules(dir,home),all) },
        CODEX=>estimate(agent,codex_rules(dir,home),all),
        _=>estimate(agent,gemini_rules(dir,home),all),
    }
}

fn claude(j:&Json)->Usage {
    let parts=j.get("categories").arr().iter().filter(|c|c.get("kind").str()==Some("used")).filter_map(|c|{
        let label=match c.get("id").str()? {
            "system_prompt"=>tr("自带说明","System prompt"),"system_tools"=>tr("自带工具","Tools"),"mcp_tools"=>tr("外接工具","MCP tools"),
            "memory_files"=>tr("规则文件","Rule files"),"skills"=>tr("技能介绍","Skill list"),"messages"=>tr("开场消息","Messages"),"custom_agents"=>tr("子代理","Agents"),_=>tr("其他","Other"),
        };
        Some((label,c.get("tokens").u64() as usize))
    }).filter(|p|p.1>0).collect();
    let rules=j.get("memoryFiles").arr().iter().filter_map(|m|{
        let scope=match m.get("type").str().unwrap_or_default() { "User"=>tr("所有项目","All projects"),"Managed"=>tr("系统","Managed"),"AutoMem"|"TeamMem"=>tr("记忆","Memory"),_=>tr("这个项目","This project") };
        Some(Rule { path:m.get("path").str()?.into(),tokens:m.get("tokens").u64() as usize,scope })
    }).collect();
    Usage { real:true,max:j.get("maxTokens").u64() as usize,compact:if j.get("isAutoCompactEnabled").bool() { j.get("autoCompactThreshold").u64() as usize } else { 0 },parts,rules }
}

/// 规则文件和技能介绍能从硬盘算出来，自带说明和工具各家不公布。
fn estimate(agent:usize,rules:Vec<Rule>,all:&Inventory)->Usage {
    let skills=all.skills.iter().filter(|s|s.loads[agent].usable()).map(|s|s.intro).sum::<usize>();
    let files=rules.iter().map(|r|r.tokens).sum::<usize>();
    Usage { real:false,max:0,compact:0,parts:[(tr("规则文件","Rule files"),files),(tr("技能介绍","Skill list"),skills)].into_iter().filter(|p|p.1>0).collect(),rules }
}

fn rule(path:PathBuf,scope:&'static str)->Option<Rule> {
    let text=fs::read_to_string(&path).ok()?;
    (!text.trim().is_empty()).then(||Rule { path,tokens:tokens(&text),scope })
}

fn claude_rules(dir:&Path,home:&Path)->Vec<Rule> {
    let mut all=Vec::new();
    all.extend(rule(home.join(".claude/CLAUDE.md"),tr("所有项目","All projects")));
    for d in parents(dir).into_iter().rev() { for name in ["CLAUDE.md","CLAUDE.local.md"] { all.extend(rule(d.join(name),tr("这个项目","This project"))); } }
    all
}

/// Codex 每一层目录只读一份：先看覆盖文件，再看 AGENTS.md，再看配置里写的备用文件名。
fn codex_rules(dir:&Path,home:&Path)->Vec<Rule> {
    let config=fs::read_to_string(home.join(".codex/config.toml")).unwrap_or_default();
    let spare=config.lines().find(|l|l.trim_start().starts_with("project_doc_fallback_filenames")).map(|l|l.split('"').skip(1).step_by(2).map(str::to_owned).collect::<Vec<_>>()).unwrap_or_default();
    let mut names=vec!["AGENTS.override.md".to_owned(),"AGENTS.md".into()];
    let mut all=Vec::new();
    all.extend(names.iter().find_map(|n|rule(home.join(".codex").join(n),tr("所有项目","All projects"))));
    names.extend(spare);
    for d in parents(dir).into_iter().rev() { all.extend(names.iter().find_map(|n|rule(d.join(n),tr("这个项目","This project")))); }
    all
}

fn gemini_rules(dir:&Path,home:&Path)->Vec<Rule> {
    let config=home.join(".gemini/config");
    let markdown=|root:&Path|{
        let mut files=fs::read_dir(root).into_iter().flatten().flatten().map(|e|e.path()).filter(|p|p.extension().is_some_and(|e|e=="md")).collect::<Vec<_>>();
        files.sort();
        files
    };
    let mut all=Vec::new();
    all.extend(rule(home.join(".gemini/GEMINI.md"),tr("所有项目","All projects")));
    for p in markdown(&config.join("rules")) { all.extend(rule(p,tr("所有项目","All projects"))); }
    for e in json(&config.join("rules.json")).get("entries").arr() {
        let Some(root)=e.get("path").str().map(PathBuf::from) else { continue };
        let only=e.get("include_only").arr().iter().filter_map(|n|n.str()).map(|n|root.join(n)).collect::<Vec<_>>();
        for p in if only.is_empty() { markdown(&root) } else { only } { all.extend(rule(p,tr("所有项目","All projects"))); }
    }
    for d in parents(dir).into_iter().rev() {
        for name in ["GEMINI.md","AGENTS.md"] { all.extend(rule(d.join(name),tr("这个项目","This project"))); }
        for p in markdown(&d.join(".agents/rules")) { all.extend(rule(p,tr("这个项目","This project"))); }
    }
    all
}

/// 数字写短一点：1.2k、45k、1M。
pub(super) fn short(n:usize)->String {
    match n {
        0..1000=>n.to_string(),
        1000..10_000=>format!("{:.1}k",n as f64/1000.),
        10_000..1_000_000=>format!("{}k",(n+500)/1000),
        _=>format!("{:.1}M",n as f64/1e6).replace(".0M","M"),
    }
}

#[test]
fn each_client_reads_its_own_rule_files() {
    let root=std::env::temp_dir().join(format!("deckline-context-{}",std::process::id()));
    let (home,dir)=(root.join("home"),root.join("repo/sub"));
    fs::create_dir_all(&dir).unwrap();
    for (file,text) in [("repo/.git/HEAD","x"),("repo/AGENTS.md","仓库说明"),("repo/CLAUDE.md","仓库给 Claude"),("repo/sub/CLAUDE.local.md","本地"),("home/.codex/AGENTS.md","全局"),("home/.codex/config.toml","model=\"x\"\nproject_doc_fallback_filenames = [\"CLAUDE.local.md\", \"CLAUDE.md\"]\n"),
        ("home/.claude/CLAUDE.md","全局"),("home/.claude/shared.md","共用"),("home/.gemini/config/rules/a.md","规则一"),("home/.gemini/config/rules.json","")] {
        let p=root.join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p,text).unwrap();
    }
    fs::write(home.join(".gemini/config/rules.json"),format!(r#"{{"entries":[{{"path":{},"include_only":["shared.md"]}}]}}"#,crate::json::quote(&home.join(".claude").display().to_string()))).unwrap();
    let names=|rules:Vec<Rule>|rules.iter().map(|r|r.path.strip_prefix(&root).unwrap().display().to_string().replace('\\',"/")).collect::<Vec<_>>();
    assert_eq!(names(codex_rules(&dir,&home)),["home/.codex/AGENTS.md","repo/AGENTS.md","repo/sub/CLAUDE.local.md"],"每层只读一份");
    assert_eq!(names(claude_rules(&dir,&home)),["home/.claude/CLAUDE.md","repo/CLAUDE.md","repo/sub/CLAUDE.local.md"]);
    assert_eq!(names(gemini_rules(&dir,&home)),["home/.gemini/config/rules/a.md","home/.claude/shared.md","repo/AGENTS.md"]);
    let j=Json::parse(r#"{"maxTokens":1000000,"autoCompactThreshold":967000,"isAutoCompactEnabled":true,"categories":[{"id":"system_prompt","tokens":2152,"kind":"used"},{"id":"system_tools_deferred","tokens":13578,"kind":"deferred"},{"id":"skills","tokens":1838,"kind":"used"},{"id":"free_space","tokens":9,"kind":"free"}],"memoryFiles":[{"path":"C:/a.md","type":"User","tokens":70}]}"#).unwrap();
    let u=claude(&j);
    assert_eq!((u.real,u.total(),u.compact,u.rules.len()),(true,2152+1838,967000,1),"没真正占用的不算");
    assert_eq!([999,1200,29_914,967_000,1_000_000].map(short),["999","1.2k","30k","967k","1M"]);
    fs::remove_dir_all(root).unwrap();
}
