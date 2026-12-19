//! 规则 27：审批模式下的本机 Codex 执行规则提示。
//! Codex 0.177.3 先匹配执行规则（`rules/*.rules` 中的 `prefix_rule`），放行结果直接执行，不再走审批策略；
//! app-server 没有 `--ignore-rules` 一类开关。用户已拍板（2026-12-17）：遇到放行规则不再拒发，照常发送，
//! 但在审批模式的顶栏与状态条明确提示「本机 Codex 规则已放行部分常规命令，高危 Git 仍由工作台逐条弹窗确认」。
//! 高危 Git 由工作台受守卫进程逐条确认，不受这些规则影响。
use std::path::{Path,PathBuf};

/// 去掉 `#` 行尾注释（字符串里的 `#` 不算）。
fn strip_comments(text:&str)->String {
    let mut out=String::with_capacity(text.len());
    for line in text.lines() {
        let mut quote:Option<char>=None;
        let mut escaped=false;
        for ch in line.chars() {
            match (quote,ch) {
                (Some(_),_) if escaped=>escaped=false,
                (Some(_),'\\')=>escaped=true,
                (Some(q),c) if c==q=>quote=None,
                (None,'"'|'\'')=>quote=Some(ch),
                (None,'#')=>break,
                _=>{}
            }
            out.push(ch);
        }
        out.push('\n');
    }
    out
}

/// 一个规则文件里的放行规则条数。`prefix_rule` 不写 decision 时默认放行。只用于提示，宁可多算。
pub fn allow_rules(text:&str)->usize {
    let body=strip_comments(text);
    body.split("prefix_rule").skip(1).filter(|call|call.trim_start().starts_with('(')).filter(|call|{
        let compact=call.chars().filter(|c|!c.is_whitespace()).collect::<String>();
        // 只看本次调用的参数（到下一个 prefix_rule 为止已由 split 切开）。
        let decision=compact.split("decision=").nth(1).map(|v|v.trim_start_matches(['"','\'','r']).chars().take_while(|c|c.is_ascii_alphabetic()).collect::<String>());
        !matches!(decision.as_deref(),Some("prompt"|"forbidden"))
    }).count()
}

#[cfg(test)]
thread_local! { pub static HOME:std::cell::RefCell<Option<PathBuf>>=const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
fn home()->Option<PathBuf> { HOME.with_borrow(Clone::clone) }
#[cfg(not(test))]
fn home()->Option<PathBuf> {
    if let Some(h)=std::env::var_os("CODEX_HOME").filter(|h|!h.is_empty()) { return Some(h.into()) }
    std::env::var_os("USERPROFILE").map(|h|PathBuf::from(h).join(".codex"))
}

/// 用户层与项目层中会被 Codex 载入的规则目录。项目层同 Codex：从工作目录往上到含 `.git` 的项目根，
/// 每层的 `.codex/rules`；找不到项目根时只看工作目录本身。
pub fn folders(home:Option<&Path>,dir:&Path)->Vec<PathBuf> {
    let mut out:Vec<PathBuf>=home.map(|h|h.join("rules")).into_iter().collect();
    let root=dir.ancestors().find(|a|a.join(".git").exists()).unwrap_or(dir);
    for a in dir.ancestors() {
        let f=a.join(".codex").join("rules");
        if !out.contains(&f) { out.push(f); }
        if a==root { break }
    }
    out
}

/// 统计放行规则：返回（条数，所在文件）。无法列出的规则目录若存在，同样按「可能有放行规则」计入。
pub fn scan(folders:&[PathBuf])->(usize,Vec<PathBuf>) {
    let mut total=0;
    let mut files=Vec::new();
    for folder in folders {
        let entries=match std::fs::read_dir(folder) {
            Ok(e)=>e,
            Err(_) if folder.exists()=>{ total+=1; files.push(folder.clone()); continue }
            Err(_)=>continue,
        };
        let mut paths=entries.flatten().map(|e|e.path()).filter(|p|p.extension().is_some_and(|x|x.eq_ignore_ascii_case("rules"))).collect::<Vec<_>>();
        paths.sort();
        for p in paths {
            // 读不了的规则文件无法确认，同样按有放行规则处理。
            let n=std::fs::read_to_string(&p).map_or(1,|t|allow_rules(&t));
            if n>0 { total+=n; files.push(p); }
        }
    }
    (total,files)
}

/// 审批模式顶栏与状态条的提示（中英双语）。没有放行规则时为空。只提示，不拦截发送。
pub fn review_notice(dir:&Path)->Option<&'static str> {
    let (n,_)=scan(&folders(home().as_deref(),dir));
    (n>0).then(review_notice_text)
}

/// 绘制时用的缓存版本：同一目录 5 秒内不重复读盘。
pub fn cached_notice(dir:&Path)->Option<&'static str> {
    use std::cell::RefCell;
    use std::time::{Duration,Instant};
    thread_local! { static CACHE:RefCell<Option<(PathBuf,Instant,bool)>>=const { RefCell::new(None) }; }
    let hit=CACHE.with_borrow(|c|c.as_ref().filter(|(d,t,_)|d==dir && t.elapsed()<Duration::from_secs(5)).map(|v|v.2));
    let has=hit.unwrap_or_else(||{
        let has=review_notice(dir).is_some();
        CACHE.set(Some((dir.to_path_buf(),Instant::now(),has)));
        has
    });
    has.then(||review_notice_text())
}

fn review_notice_text()->&'static str {
    crate::language::tr("本机 Codex 规则已放行部分常规命令，高危 Git 仍由工作台逐条弹窗确认",
        "Local Codex rules allow some routine commands; risky Git still asks here one by one")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allow_rules_count_default_and_explicit_allow_but_not_prompt_or_forbidden() {
        let text=r#"
# prefix_rule(pattern=["rm"], decision="allow")
prefix_rule(pattern=["git", "status"], decision="allow")
prefix_rule(pattern=["ls"])
prefix_rule(
    pattern = ["cargo", "test"],
    decision = 'prompt',
)
prefix_rule(pattern=["rm"], decision="forbidden")
"#;
        assert_eq!(allow_rules(text),2);
        assert_eq!(allow_rules(""),0);
        // 行尾注释、字符串里的 #、多余空白都不影响判断。
        let text="prefix_rule( pattern = [\"echo\", \"#x\"] , decision = \"allow\" ) # 注释 decision=\"prompt\"\nprefix_rule (pattern=[\"ls\"]) # decision=\"forbidden\"\n";
        assert_eq!(allow_rules(text),2);
    }

    #[test]
    fn review_notice_appears_when_user_or_project_rules_allow_commands() {
        let root=std::env::temp_dir().join(format!("deckline-rules-{}",std::process::id()));
        let home=root.join("home");
        let project=root.join("repo").join("sub");
        std::fs::create_dir_all(home.join("rules")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        // 没有 .git 时只看工作目录本身；项目根以上（含用户目录）不算项目层。
        assert_eq!(folders(None,&project),vec![project.join(".codex").join("rules")]);
        std::fs::create_dir_all(root.join("repo").join(".git")).unwrap();
        let dirs=folders(Some(&home),&project);
        assert_eq!(dirs,vec![home.join("rules"),project.join(".codex").join("rules"),root.join("repo").join(".codex").join("rules")]);
        assert_eq!(scan(&dirs).0,0,"没有规则时可以保证逐次询问");
        std::fs::write(home.join("rules").join("default.rules"),r#"prefix_rule(pattern=["cargo"], decision="prompt")"#).unwrap();
        assert_eq!(scan(&dirs).0,0,"只有询问规则也不放行");
        let project_rules=root.join("repo").join(".codex").join("rules");
        std::fs::create_dir_all(&project_rules).unwrap();
        std::fs::write(project_rules.join("team.rules"),r#"prefix_rule(pattern=["git","push"], decision="allow")"#).unwrap();
        let (n,files)=scan(&dirs);
        assert_eq!((n,files),(1,vec![project_rules.join("team.rules")]));
        // 用户层的放行规则同样计入。
        std::fs::write(home.join("rules").join("mine.rules"),r#"prefix_rule(pattern=["npm"])"#).unwrap();
        assert_eq!(scan(&dirs).0,2);
        HOME.set(Some(home.clone()));
        assert!(review_notice(&project).is_some_and(|n|n.contains("高危 Git")));
        HOME.set(None);
        let _=std::fs::remove_dir_all(&root);
    }
}
