//! 一份技能给几家用。正本只有一份，别处放目录链接，改一处都生效。
//! 只动用户自己的技能目录；换下来的旧内容挪进工作台的「旧版」，不直接删。
use super::*;
use crate::language::tr;
use std::{collections::BTreeSet,fs,os::windows::process::CommandExt,process::{Command,Stdio}};

/// 三家还差谁用不了，就要在哪几处放链接。Codex 和 Gemini 都差时放一处两家都读的。
fn missing(loads:&[Load;3])->Vec<&'static str> {
    let no=|i:usize|loads[i]==Load::No;
    let mut all=vec![];
    if no(inventory::CLAUDE) { all.push(".claude/skills"); }
    match (no(inventory::CODEX),no(inventory::GEMINI)) {
        (true,true)=>all.push(".agents/skills"),
        (true,false)=>all.push(".codex/skills"),
        (false,true)=>all.push(".gemini/config/skills"),
        _=>{}
    }
    all
}

pub(super) fn complete(loads:&[Load;3])->bool { missing(loads).is_empty() }

/// 用户自己放的、只有一份、还不是三家都能用的技能。只留给团队的和在 Claude 里关掉的不算。
pub(super) fn apart(all:&Inventory,home:&Path)->Vec<(PathBuf,[Load;3])> {
    let rules=inventory::json(&home.join(".claude/settings.json"));
    let rules=rules.get("skillOverrides");
    all.skills.iter().filter(|s|rules.get(&s.name).str()!=Some("off") && s.twins==0 && s.link.is_none() && !complete(&s.loads))
        .filter_map(|s|Some((s.folder()?.to_owned(),s.loads))).filter(|(f,_)|home_skill(home,f) && !is_link(f)).collect()
}

/// 目录链接。网盘的占位目录也带特殊标记，但不算。
pub(super) fn is_link(path:&Path)->bool { fs::symlink_metadata(path).is_ok_and(|m|m.file_type().is_symlink()) }

/// 真实位置。两处的真实位置相同就是同一份。
fn real(path:&Path)->Option<PathBuf> { fs::canonicalize(path).ok() }

/// 用户自己放技能的几处，加上工作台的团队技能。项目、插件、客户端自带和账号同步来的都不在内。
pub(super) fn own(home:&Path,folder:&Path)->bool {
    home_skill(home,folder) || crate::profile::skill_folder().is_some_and(|t|folder.parent().is_some_and(|p|inventory::id(&t)==inventory::id(p)))
}
fn home_skill(home:&Path,folder:&Path)->bool {
    folder.parent().is_some_and(|p|[".claude/skills",".codex/skills",".agents/skills",".gemini/skills",".gemini/config/skills"].iter().any(|r|inventory::id(&home.join(r))==inventory::id(p)))
}

fn junction(at:&Path,to:&Path)->bool {
    let plain=|p:&Path|p.to_str().map(|s|s.trim_start_matches(r"\\?\").replace('/',"\\")).filter(|s|!s.contains(['"','%']));
    let (Some(from),Some(to))=(plain(at),plain(to)) else { return false };
    if at.parent().is_none_or(|p|fs::create_dir_all(p).is_err()) { return false }
    Command::new("cmd").raw_arg(format!("/d /c mklink /J \"{from}\" \"{to}\"")).creation_flags(0x08000000).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s|s.success())
}

/// 建好以后要真能读到技能，读不到就把刚建的那个去掉。
fn link(at:&Path,to:&Path)->std::result::Result<(),String> {
    if !to.join("SKILL.md").is_file() { return Err(tr("读不到这份技能的 SKILL.md，没有动","Its SKILL.md cannot be read. Nothing changed").into()) }
    let made=junction(at,to);
    if made && at.join("SKILL.md").is_file() { return Ok(()) }
    if made { let _=fs::remove_dir(at); }
    Err(tr("建不了目录链接","Could not create the link").into())
}

/// 在用不了它的几家那边放指向正本的链接。哪边已经有同名的就一处都不动。
pub(super) fn share(home:&Path,folder:&Path,loads:&[Load;3])->std::result::Result<(),String> {
    let name=folder.file_name().ok_or("")?;
    let places=missing(loads).into_iter().map(|r|home.join(r).join(name)).collect::<Vec<_>>();
    if places.iter().any(|p|fs::symlink_metadata(p).is_ok()) { return Err(tr("别处已经有一份同名的，先选好以哪份为准","Another copy has this name. Choose which one to keep first").into()) }
    for (n,p) in places.iter().enumerate() {
        // 要放两处、第二处没成的，第一处也撤掉。
        if let Err(e)=link(p,folder) { for made in &places[..n] { let _=fs::remove_dir(made); } return Err(e) }
    }
    Ok(())
}

/// 这条链接能不能由工作台去掉：在用户自己放技能的地方。项目、插件里的链接是别处建的，只列出来。
pub(super) fn removable(home:&Path,at:&Path)->bool { own(home,at) && is_link(at) }

/// 取消共用：只去掉指向 `keep` 的链接本身，正本不动。
pub(super) fn unshare(home:&Path,keep:&Path,at:&Path)->std::result::Result<(),String> {
    if !removable(home,at) || real(at).is_none() || real(at)!=real(keep) { return Err(tr("这里不是指向它的链接，没有动","Not a link to this skill. Left as is").into()) }
    fs::remove_dir(at).map_err(|e|e.to_string())
}

/// 同名的另一份换成指向 `keep` 的链接，原来的内容挪进 `old`。
pub(super) fn adopt(home:&Path,keep:&Path,other:&Path,old:&Path)->std::result::Result<(),String> {
    if !own(home,other) || !own(home,keep) || is_link(keep) { return Err(tr("只能替换自己放的技能","Only your own skills can be replaced").into()) }
    // 整个技能目录就是链接时，两个位置其实是同一份，挪走一个就全没了。
    if real(keep).is_none() || real(keep)==real(other) { return Err(tr("这两处本来就是同一份，没有动","Both are the same copy. Left as is").into()) }
    if is_link(other) {
        let was=fs::read_link(other).map_err(|e|e.to_string())?;
        fs::remove_dir(other).map_err(|e|e.to_string())?;
        return link(other,keep).map_err(|e|if junction(other,&was) { e } else { format!("{e}。{}{}",tr("原来的链接指向 ","The old link pointed to "),was.display()) })
    }
    let label=other.parent().and_then(|p|p.strip_prefix(home).ok()).map(|p|p.display().to_string().replace(['\\','/'],"-")).unwrap_or_default();
    let away=old.join(format!("{} {} {}",other.file_name().unwrap_or_default().to_string_lossy(),label.trim_start_matches('.'),crate::fault::stamp().replace([':','.'],"-")));
    fs::create_dir_all(old).and_then(|_|fs::rename(other,&away)).map_err(|e|e.to_string())?;
    link(other,keep).map_err(|e|if fs::rename(&away,other).is_ok() { e } else { format!("{e}。{}{}",tr("原来那份在 ","The other copy is in "),away.display()) })
}

/// 两份同名技能的内容是不是一样，换行不算。里面有链接、太多太大或者读不出来的返回空，不替用户下结论。
pub(super) fn same(a:&Path,b:&Path)->Option<bool> {
    let list=|root:&Path|{
        let (mut todo,mut all,mut seen,mut size)=(vec![root.to_owned()],BTreeSet::new(),0,0);
        while let Some(dir)=todo.pop() {
            for e in fs::read_dir(dir).ok()? {
                let e=e.ok()?;
                let m=e.metadata().ok()?;
                (seen,size)=(seen+1,size+m.len());
                if seen>2000 || size>32<<20 || m.file_type().is_symlink() { return None }
                if m.is_dir() { todo.push(e.path()); } else { all.insert(e.path().strip_prefix(root).ok()?.to_owned()); }
            }
        }
        Some(all)
    };
    let files=list(a)?;
    if files!=list(b)? { return Some(false) }
    for f in files {
        let (mut x,mut y)=(fs::read(a.join(&f)).ok()?,fs::read(b.join(&f)).ok()?);
        // 图片这类不是文字的，一个字节都不能差。
        if !x.contains(&0) && !y.contains(&0) { for t in [&mut x,&mut y] { t.retain(|c|*c!=b'\r'); } }
        if x!=y { return Some(false) }
    }
    Some(true)
}

#[test]
fn one_copy_serves_everyone_and_nothing_is_lost_on_the_way() {
    let root=std::env::temp_dir().join(format!("deckline-share-{}",std::process::id()));
    let _=fs::remove_dir_all(&root);
    let (home,old)=(root.join("home"),root.join("old"));
    let put=|p:&str,text:&str|{ let f=home.join(p); fs::create_dir_all(f.parent().unwrap()).unwrap(); fs::write(f,text).unwrap(); };
    put(".claude/skills/review/SKILL.md","新版\r\n");
    put(".claude/skills/draw/SKILL.md","画图");
    put(".agents/skills/review/SKILL.md","旧版\n");
    let at=|p:&str|home.join(p);
    // 没有同名的，直接放链接，改正本那边跟着变。
    let claude=[Load::No,Load::Yes,Load::No];
    share(&home,&at(".claude/skills/draw"),&claude).unwrap();
    fs::write(at(".claude/skills/draw/SKILL.md"),"改过").unwrap();
    assert_eq!(fs::read_to_string(at(".agents/skills/draw/SKILL.md")).unwrap(),"改过");
    assert!(is_link(&at(".agents/skills/draw")) && !is_link(&at(".claude/skills/draw")));
    // 有同名的先不动，由用户选。
    assert!(share(&home,&at(".claude/skills/review"),&claude).is_err());
    assert_eq!(same(&at(".claude/skills/review"),&at(".agents/skills/review")),Some(false));
    adopt(&home,&at(".claude/skills/review"),&at(".agents/skills/review"),&old).unwrap();
    assert!(is_link(&at(".agents/skills/review")) && same(&at(".claude/skills/review"),&at(".agents/skills/review"))==Some(true));
    let away=fs::read_dir(&old).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read_to_string(away.join("SKILL.md")).unwrap(),"旧版\n","换下来的还在");
    // 本来就是同一份的不再换，不然正本会被挪走。
    assert!(adopt(&home,&at(".claude/skills/review"),&at(".agents/skills/review"),&old).is_err() && at(".agents/skills/review/SKILL.md").is_file());
    // 取消共用只去掉指向它的链接，项目里的链接不动。
    fs::create_dir_all(at("repo/.claude/skills")).unwrap();
    assert!(junction(&at("repo/.claude/skills/draw"),&at(".claude/skills/draw")));
    for (keep,link) in [(".claude/skills/draw","repo/.claude/skills/draw"),(".claude/skills/draw",".agents/skills/review")] { assert!(unshare(&home,&at(keep),&at(link)).is_err() && is_link(&at(link)),"{link}"); }
    fs::remove_dir(at("repo/.claude/skills/draw")).unwrap();
    unshare(&home,&at(".claude/skills/draw"),&at(".agents/skills/draw")).unwrap();
    assert!(at(".claude/skills/draw/SKILL.md").is_file() && !at(".agents/skills/draw").exists());
    assert!(unshare(&home,&at(".claude/skills/draw"),&at(".claude/skills/draw")).is_err() && at(".claude/skills/draw").exists());
    put("repo/.claude/skills/x/SKILL.md","项目的");
    assert!(adopt(&home,&at(".claude/skills/draw"),&at("repo/.claude/skills/x"),&old).is_err(),"项目里的不动");
    // 只差 Gemini 时放在它自己那处，不让 Codex 看到两份。
    put(".codex/skills/fix/SKILL.md","修");
    share(&home,&at(".codex/skills/fix"),&[Load::Yes,Load::No,Load::No]).unwrap();
    assert!(is_link(&at(".claude/skills/fix")) && is_link(&at(".gemini/config/skills/fix")) && !at(".agents/skills/fix").exists());
    put(".claude/skills/quiet/SKILL.md","关着的");
    put(".claude/settings.json",r#"{"skillOverrides":{"quiet":"off"}}"#);
    let all=Inventory::scan(&root,&home,None);
    assert_eq!(apart(&all,&home).into_iter().map(|a|a.0).collect::<Vec<_>>(),[at(".claude/skills/draw")],"共用好的和关掉的都不列");
    for p in [".agents/skills/review",".claude/skills/fix",".gemini/config/skills/fix"] { fs::remove_dir(at(p)).unwrap(); }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_failed_swap_puts_everything_back_and_a_linked_skills_folder_is_one_copy() {
    let root=std::env::temp_dir().join(format!("deckline-swap-{}",std::process::id()));
    let _=fs::remove_dir_all(&root);
    let (home,old)=(root.join("home"),root.join("old"));
    let at=|p:&str|home.join(p);
    let put=|p:&str,text:&str|{ let f=home.join(p); fs::create_dir_all(f.parent().unwrap()).unwrap(); fs::write(f,text).unwrap(); };
    put(".claude/skills/a/SKILL.md","正本");
    put(".codex/skills/a/SKILL.md","另一份");
    put("else/SKILL.md","别处");
    // 正本读不到了：真目录和旧链接都还在原处。
    fs::rename(at(".claude/skills/a/SKILL.md"),at("kept.md")).unwrap();
    assert!(adopt(&home,&at(".claude/skills/a"),&at(".codex/skills/a"),&old).is_err());
    assert_eq!(fs::read_to_string(at(".codex/skills/a/SKILL.md")).unwrap(),"另一份");
    fs::create_dir_all(at(".agents/skills")).unwrap();
    assert!(junction(&at(".agents/skills/a"),&at("else")));
    assert!(adopt(&home,&at(".claude/skills/a"),&at(".agents/skills/a"),&old).is_err());
    assert_eq!(fs::read_to_string(at(".agents/skills/a/SKILL.md")).unwrap(),"别处");
    assert!(share(&home,&at(".claude/skills/a"),&[Load::Yes,Load::Yes,Load::No]).is_err() && !at(".gemini/config/skills/a").exists());
    fs::rename(at("kept.md"),at(".claude/skills/a/SKILL.md")).unwrap();
    // 里面有链接的不比，免得一直绕圈。
    assert!(junction(&at(".codex/skills/a/up"),&at(".codex/skills")));
    assert_eq!(same(&at(".claude/skills/a"),&at(".codex/skills/a")),None);
    fs::remove_dir(at(".codex/skills/a/up")).unwrap();
    fs::remove_dir(at(".agents/skills/a")).unwrap();
    // 整个目录都是链接：清单里只有一份，也不能拿它替换自己。
    fs::remove_dir_all(at(".agents/skills")).unwrap();
    assert!(junction(&at(".agents/skills"),&at(".claude/skills")));
    assert!(adopt(&home,&at(".claude/skills/a"),&at(".agents/skills/a"),&old).is_err() && at(".claude/skills/a/SKILL.md").is_file());
    let all=Inventory::scan(&root,&home,None);
    let mine=all.skills.iter().filter(|s|s.folder().is_some_and(|f|f.starts_with(at(".claude")))).collect::<Vec<_>>();
    assert_eq!((all.skills.len(),mine.len(),mine[0].loads,mine[0].twins),(2,1,[Load::Asking;3],1),"另一份在 .codex 里，算同名");
    fs::remove_dir(at(".agents/skills")).unwrap();
    fs::remove_dir_all(root).unwrap();
}
