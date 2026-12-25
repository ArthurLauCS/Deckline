//! 自带的分工约定、各流程的说明和入门团队技能，开箱就能用。
//! 用户没改过的跟着版本更新；改过的原样留着，自带的有了新版只提示，由用户决定换不换。换下来的那份放进「旧版」。
use crate::{language::{is_en,tr},profile::{self,Flow}};
use std::{fs,io,path::{Path,PathBuf}};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Piece { Rules, Flow(Flow), Skill(usize) }

/// 名字和正文，先中文后英文。
const SKILLS:[[(&str,&str);2];3]=[
    [("写任务书",include_str!("kit/brief.md")),("write-a-brief",include_str!("kit/en/brief.md"))],
    [("独立复核",include_str!("kit/review.md")),("review-independently",include_str!("kit/en/review.md"))],
    [("合并结论",include_str!("kit/merge.md")),("merge-findings",include_str!("kit/en/merge.md"))],
];

/// 团队目录里已经有哪种名字就接着用，都没有才照界面语言起名。换了语言不会多出一份。
fn named(dir:&Path,zh:&'static str,en:&'static str)->&'static str {
    let (first,second)=if is_en() { (en,zh) } else { (zh,en) };
    if !dir.join(first).exists() && dir.join(second).exists() { second } else { first }
}
fn rules_file(dir:&Path)->&'static str { named(dir,"分工约定.md","team-rules.md") }
fn flow_folder(dir:&Path)->&'static str { named(dir,"流程","flows") }
/// 换下来的内容放在哪个文件夹。
pub fn shelf(dir:&Path)->&'static str { named(dir,"旧版","Older versions") }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum State {
    /// 用的就是自带的。
    Factory,
    /// 用户改过。
    Edited,
    /// 用户改过，自带的后来又有了新版。
    Newer,
    /// 技能还没放进来。
    Absent,
    /// 文件在，但太长、打不开或不是 UTF-8 编码。先用自带的，文件原样留着。
    Unreadable,
}

/// 哪几份自带内容最后一次写出去时是什么样，记在这个文件里。
const LEDGER:&str="自带.txt";
/// 一份最长多少字节。每次都要发给队长，太长就不用了。
const MOST:usize=32*1024;

/// 换行和首尾空白不算改动。
fn plain(text:&str)->String { text.trim_start_matches('\u{feff}').replace("\r\n","\n").trim().to_owned() }

/// 稳定的指纹，换版本、换电脑都一样。
fn mark(text:&str)->u64 { plain(text).bytes().fold(0xcbf2_9ce4_8422_2325,|h,b|(h^u64::from(b)).wrapping_mul(0x100_0000_01b3)) }

impl Piece {
    pub fn all()->impl Iterator<Item=Self> { std::iter::once(Self::Rules).chain(Flow::ALL.map(Self::Flow)).chain((0..SKILLS.len()).map(Self::Skill)) }
    pub fn skills()->impl Iterator<Item=Self> { (0..SKILLS.len()).map(Self::Skill) }

    /// 在团队目录里的位置，也当作它的编号。
    fn file(self,dir:&Path)->String {
        match self {
            Self::Rules=>rules_file(dir).into(),
            Self::Flow(f)=>format!("{}/{}.md",flow_folder(dir),f.key()),
            Self::Skill(i)=>format!("skills/{}/SKILL.md",named(&dir.join("skills"),SKILLS[i][0].0,SKILLS[i][1].0)),
        }
    }
    /// 自带的内容，先中文后英文。
    fn built_in(self)->[&'static str;2] { match self { Self::Rules=>[profile::RULES,profile::RULES_EN],Self::Flow(f)=>[f.chinese(),f.english()],Self::Skill(i)=>SKILLS[i].map(|s|s.1) } }
    fn factory(self)->&'static str { self.built_in()[usize::from(is_en())] }
    /// 是不是这一版自带的，中英文都算。
    fn ours(self,m:u64)->bool { self.built_in().iter().any(|t|mark(t)==m) }
    pub fn name(self)->&'static str { match self { Self::Rules=>tr("分工约定","Team rules"),Self::Flow(f)=>f.label(),Self::Skill(i)=>SKILLS[i][usize::from(is_en())].0 } }
    fn path(self,dir:&Path)->PathBuf { dir.join(self.file(dir)) }

    /// 磁盘上那份原样的字节，没有或是空文件就返回空。读不了的要报错，不能当成没有，不然会被自带的内容盖掉。
    fn raw(self,dir:&Path)->io::Result<Option<Vec<u8>>> {
        match fs::read(self.path(dir)) {
            Ok(b) if b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b).trim_ascii().is_empty()=>Ok(None),
            Ok(b)=>Ok(Some(b)),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e),
        }
    }
    fn mine(self,dir:&Path)->Option<String> { self.raw(dir).ok().flatten().and_then(|b|String::from_utf8(b).ok()) }

    /// 现在该用的内容。文件没有、清空了或者太长，都用自带的。
    pub fn text(self)->String { profile::folder().and_then(|d|self.mine(&d)).map(|s|plain(&s)).filter(|s|s.len()<=MOST).unwrap_or_else(||self.factory().into()) }

    pub fn state(self)->State { profile::folder().map_or(State::Factory,|d|self.state_in(&d)) }

    fn state_in(self,dir:&Path)->State {
        let text=match self.raw(dir).map(|b|b.map(String::from_utf8)) {
            Ok(Some(Ok(text))) if text.len()<=MOST=>text,
            Ok(None)=>return if matches!(self,Self::Skill(_)) { State::Absent } else { State::Factory },
            _=>return State::Unreadable,
        };
        let text=mark(&text);
        if self.ours(text) { return State::Factory }
        match seen(dir,&self.file(dir)) { Some(m) if m==text=>State::Factory,Some(m) if !self.ours(m)=>State::Newer,_=>State::Edited }
    }

    fn write(self,dir:&Path)->io::Result<PathBuf> {
        let path=self.path(dir);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path,self.factory())?;
        note(dir,&self.file(dir),mark(self.factory()))?;
        Ok(path)
    }

    /// 打开来编辑。还没有文件时先写入自带的内容。
    pub fn edit(self)->io::Result<PathBuf> {
        let dir=profile::folder().ok_or(io::ErrorKind::NotFound)?;
        self.open_in(&dir)
    }
    fn open_in(self,dir:&Path)->io::Result<PathBuf> { if self.raw(dir)?.is_some() { Ok(self.path(dir)) } else { self.write(dir) } }

    /// 换回自带的内容，自己改的那份挪进「旧版」。
    pub fn restore(self)->io::Result<()> {
        let dir=profile::folder().ok_or(io::ErrorKind::NotFound)?;
        self.shelve(&dir)?;
        self.write(&dir).map(drop)
    }

    fn shelve(self,dir:&Path)->io::Result<()> {
        if self.state_in(dir)==State::Factory { return Ok(()) }
        let Some(text)=self.raw(dir)? else { return Ok(()) };
        let old=dir.join(shelf(dir));
        fs::create_dir_all(&old)?;
        let stamp=crate::fault::stamp().replace([':','.'],"-");
        fs::write(old.join(format!("{} {stamp}.md",self.file(dir).replace('/',"-").trim_end_matches(".md"))),text)
    }

    /// 继续用自己改的这份，不再提示这一版。
    pub fn keep(self)->io::Result<()> { let dir=profile::folder().ok_or(io::ErrorKind::NotFound)?; note(&dir,&self.file(&dir),mark(self.factory())) }
}

fn ledger(dir:&Path)->Vec<(String,u64)> {
    fs::read_to_string(dir.join(LEDGER)).unwrap_or_default().lines().filter_map(|l|{ let (m,f)=l.split_once(' ')?; Some((f.into(),u64::from_str_radix(m,16).ok()?)) }).collect()
}
fn seen(dir:&Path,file:&str)->Option<u64> { ledger(dir).into_iter().find(|e|e.0==file).map(|e|e.1) }
fn note(dir:&Path,file:&str,mark:u64)->io::Result<()> {
    let mut all=ledger(dir);
    all.retain(|e|e.0!=file);
    all.push((file.into(),mark));
    fs::create_dir_all(dir)?;
    fs::write(dir.join(LEDGER),all.iter().map(|(f,m)|format!("{m:016x} {f}\n")).collect::<String>())
}

/// 可以让 AI 代劳的几件事。说明放进输入框，由用户看过再发。
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Help { Skill, Hook, Flow }

impl Help {
    pub fn label(self)->&'static str {
        match self { Self::Skill=>tr("让 AI 写一个技能","Have an AI write a skill"),Self::Hook=>tr("让 AI 配一个钩子","Have an AI set up a hook"),Self::Flow=>tr("让 AI 调整协作方式","Have an AI tune the teamwork") }
    }
    pub fn text(self)->String {
        let text=match self {
            Self::Skill=>tr(include_str!("kit/ask-skill.md"),include_str!("kit/en/ask-skill.md")),
            Self::Hook=>tr(include_str!("kit/ask-hook.md"),include_str!("kit/en/ask-hook.md")),
            Self::Flow=>tr(include_str!("kit/ask-flow.md"),include_str!("kit/en/ask-flow.md")),
        };
        let dir=profile::folder().unwrap_or_default();
        plain(text).replace("{TEAM}",&dir.display().to_string().replace('/',"\\")).replace("{RULES}",rules_file(&dir)).replace("{FLOWS}",flow_folder(&dir))
    }
}

/// 打开工作台和换界面语言时对一遍：没改过的内容换成这一版、这种语言的，改过的只记下来。
pub fn sync() { if let Some(dir)=profile::folder() { let _=sync_in(&dir); } }

fn sync_in(dir:&Path)->io::Result<()> {
    for piece in Piece::all() {
        let Some(text)=piece.mine(dir) else { continue };
        let (text,factory)=(mark(&text),mark(piece.factory()));
        let file=piece.file(dir);
        match seen(dir,&file) {
            // 没改过，但不是这一版、这种语言的。
            m if text!=factory && (m==Some(text) || piece.ours(text))=>{ piece.write(dir)?; }
            Some(m) if m==factory=>{}
            // 以前的版本没有这份记录。内容一样就记上；不一样算用户改过，从这一版开始跟。
            None=>note(dir,&file,factory)?,
            _ if text==factory=>note(dir,&file,factory)?,
            _=>{}
        }
    }
    Ok(())
}

/// 把入门技能放进团队目录，已经有的不动。
pub fn add_skills()->io::Result<()> {
    let dir=profile::folder().ok_or(io::ErrorKind::NotFound)?;
    for piece in Piece::skills() { if piece.state_in(&dir)==State::Absent { piece.write(&dir)?; } }
    Ok(())
}

#[test]
fn untouched_content_follows_the_app_and_edits_are_never_overwritten() {
    let dir=std::env::temp_dir().join(format!("deckline-kit-{}",std::process::id()));
    let _=fs::remove_dir_all(&dir);
    let rules=Piece::Rules;
    assert_eq!((rules.state_in(&dir),Piece::Skill(0).state_in(&dir)),(State::Factory,State::Absent));
    // 旧版本写出去、用户没动过的，换成这一版的。
    fs::create_dir_all(&dir).unwrap();
    let path=rules.path(&dir);
    fs::write(&path,"旧的自带内容\r\n").unwrap();
    note(&dir,&rules.file(&dir),mark("旧的自带内容")).unwrap();
    assert_eq!(rules.state_in(&dir),State::Factory);
    sync_in(&dir).unwrap();
    assert_eq!(plain(&fs::read_to_string(&path).unwrap()),plain(profile::RULES));
    // 用户改过的不动。
    fs::write(&path,"只派给 Codex。").unwrap();
    sync_in(&dir).unwrap();
    assert_eq!((rules.state_in(&dir),fs::read_to_string(&path).unwrap().as_str()),(State::Edited,"只派给 Codex。"));
    // 改过以后自带的又更新了：只提示。
    note(&dir,&rules.file(&dir),mark("上一版自带的")).unwrap();
    sync_in(&dir).unwrap();
    assert_eq!((rules.state_in(&dir),fs::read_to_string(&path).unwrap().as_str()),(State::Newer,"只派给 Codex。"));
    // 换回自带的，自己那份留在「旧版」。
    rules.shelve(&dir).unwrap();
    rules.write(&dir).unwrap();
    assert_eq!(rules.state_in(&dir),State::Factory);
    let old=fs::read_dir(dir.join("旧版")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read_to_string(old).unwrap(),"只派给 Codex。");
    // 别的编码存的也是用户的内容：编辑时打开原文件，换回自带前一字不差地留一份。
    let gbk=[0xb7u8,0xd6,0xb9,0xa4];
    fs::write(&path,gbk).unwrap();
    sync_in(&dir).unwrap();
    assert_eq!((rules.state_in(&dir),rules.open_in(&dir).unwrap(),fs::read(&path).unwrap()),(State::Unreadable,path.clone(),gbk.to_vec()));
    rules.shelve(&dir).unwrap();
    rules.write(&dir).unwrap();
    assert!(fs::read_dir(dir.join("旧版")).unwrap().flatten().any(|e|fs::read(e.path()).unwrap()==gbk));
    // 没有记录的老文件：和自带的一样就算没改过。
    fs::remove_file(dir.join(LEDGER)).unwrap();
    sync_in(&dir).unwrap();
    assert_eq!(seen(&dir,&rules.file(&dir)),Some(mark(profile::RULES)));
    fs::remove_dir_all(dir).unwrap();
}

// 换界面语言：没改过的跟着换，改过的不动，也不提示有新版。文件和文件夹沿用原来的名字，不多出一份。
#[test]
fn built_in_content_follows_the_interface_language() {
    let dir=std::env::temp_dir().join(format!("deckline-kit-language-{}",std::process::id()));
    let _=fs::remove_dir_all(&dir);
    let (rules,flow,skill)=(Piece::Rules,Piece::Flow(Flow::Build),Piece::Skill(0));
    for piece in [rules,flow,skill] { piece.write(&dir).unwrap(); }
    fs::write(flow.path(&dir),"只用 one。").unwrap();
    crate::language::set(true);
    sync_in(&dir).unwrap();
    assert_eq!(plain(&fs::read_to_string(dir.join("分工约定.md")).unwrap()),plain(profile::RULES_EN));
    assert!(fs::read_to_string(dir.join("skills/写任务书/SKILL.md")).unwrap().contains("name: write-a-brief"));
    assert_eq!((flow.state_in(&dir),fs::read_to_string(dir.join("流程/build.md")).unwrap().as_str()),(State::Edited,"只用 one。"));
    assert_eq!((rules.state_in(&dir),skill.state_in(&dir)),(State::Factory,State::Factory));
    assert!(!dir.join("team-rules.md").exists() && !dir.join("flows").exists());
    // 一开始就用英文的，名字也是英文的，之后换成中文照旧用它。
    fs::remove_dir_all(&dir).unwrap();
    for piece in [rules,flow,skill] { piece.write(&dir).unwrap(); }
    assert!(["team-rules.md","flows/build.md","skills/write-a-brief/SKILL.md"].iter().all(|f|dir.join(f).is_file()));
    crate::language::set(false);
    sync_in(&dir).unwrap();
    assert_eq!(plain(&fs::read_to_string(dir.join("team-rules.md")).unwrap()),plain(profile::RULES));
    assert!(!dir.join("分工约定.md").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn starter_skills_have_a_name_and_a_reason_to_be_read() {
    for (name,text) in SKILLS.into_iter().flatten() { assert!(text.starts_with(&format!("---\nname: {name}\ndescription: ")) || text.starts_with(&format!("---\r\nname: {name}\r\ndescription: ")),"{name}"); }
    let han=|s:&str|s.contains(|c:char|('\u{4e00}'..='\u{9fff}').contains(&c));
    for en in [false,true] {
        crate::language::set(en);
        for help in [Help::Skill,Help::Hook,Help::Flow] { let text=help.text(); assert!(!["{TEAM}","{RULES}","{FLOWS}"].iter().any(|s|text.contains(s)) && !help.label().is_empty() && han(&text)!=en,"{text}"); }
        for piece in Piece::all() { assert!(han(piece.factory())!=en && !piece.name().is_empty(),"{:?}",piece); }
    }
    crate::language::set(false);
}
