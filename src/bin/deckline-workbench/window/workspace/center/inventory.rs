//! 技能清单。三家各自报告的加载结果为准，再和硬盘上的文件对上号，写清放在哪、谁能用、为什么用不了。
use super::*;
use crate::{json::Json,language::tr};
use std::{collections::HashMap,fs,time::SystemTime};

pub(super) const CODEX:usize=Agent::Codex as usize;
pub(super) const CLAUDE:usize=Agent::Claude as usize;
pub(super) const GEMINI:usize=Agent::Gemini as usize;

/// 一个 AI 能不能用这个技能。`Name` 只看得到名字，`Manual` 要用户自己点名，`Off` 是配置里关掉的，`Asking` 还在等客户端回答。
#[derive(Clone,Copy,PartialEq,Eq,Debug,Default)]
pub(super) enum Load { #[default] No, Yes, Name, Manual, Off, Asking }

impl Load {
    pub(super) fn usable(self)->bool { matches!(self,Self::Yes|Self::Name|Self::Manual) }
}

/// 技能放在哪一处。
#[derive(Clone,Debug)]
pub(super) struct Place {
    pub label:String,
    pub path:Option<PathBuf>,
    /// 这一处会被哪几家读取。
    pub readers:[bool;3],
    /// 团队专用目录：三家的技能菜单都看不到，由队长按需读取。
    pub team:bool,
}

#[derive(Clone,Debug)]
pub(super) struct Skill {
    pub name:String,
    pub about:String,
    /// 客户端自带、硬盘上没有单独文件的为空。
    pub path:Option<PathBuf>,
    pub place:usize,
    pub loads:[Load;3],
    /// 介绍和正文各占多少 Token。介绍每轮都在上下文里，正文用到时才读。
    pub intro:usize,
    pub body:usize,
    /// 只是个入口文件，真正内容在这个路径。
    pub link:Option<String>,
    pub touched:Option<i64>,
    /// 另外还有几个同名的。
    pub twins:usize,
    /// 别处指到这一份的目录链接。
    pub shared:Vec<PathBuf>,
}

impl Skill {
    pub(super) fn folder(&self)->Option<&Path> { self.path.as_deref()?.parent() }
}

#[derive(Clone,Debug,Default)]
pub(super) struct Inventory { pub places:Vec<Place>, pub skills:Vec<Skill> }

/// 三家的回答。没回答的那家为空。
#[derive(Default)]
pub(super) struct Reports { pub codex:Option<Json>,pub claude:Option<Json>,pub gemini:Option<Vec<(String,String)>> }

/// 粗算 Token：中日韩一字约一个，其余四个字符约一个。
pub(super) fn tokens(text:&str)->usize {
    let (wide,rest)=text.chars().fold((0,0),|(a,b),c|if (c as u32)>=0x2e80 { (a+1,b) } else { (a,b+1) });
    wide+rest/4
}

pub(super) fn id(path:&Path)->String { path.display().to_string().replace('/',"\\").trim_start_matches(r"\\?\").to_lowercase() }

/// 文件头里的名字、介绍和中文简介。
pub(super) fn header(text:&str)->(Option<String>,String,Option<String>) {
    let mut lines=text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim_end)!=Some("---") { return (None,String::new(),None) }
    let clean=|s:&str|s.trim().trim_matches(['\'','"']).to_owned();
    let (mut name,mut about,mut zh,mut folded)=(None,String::new(),None,false);
    for line in lines {
        let line=line.trim_end();
        if line=="---" { break }
        if let Some(v)=line.strip_prefix("name:") { name=Some(clean(v)).filter(|s|!s.is_empty()); folded=false; }
        else if let Some(v)=line.strip_prefix("description:") {
            folded=matches!(v.trim(),""|">"|">-"|"|"|"|-");
            if !folded { about=clean(v); }
        } else if let Some(v)=line.trim_start().strip_prefix("summary-zh:") { zh=Some(clean(v)); folded=false; }
        else if folded && line.starts_with(char::is_whitespace) { if !about.is_empty() { about.push(' '); } about.push_str(line.trim()); }
        else if !line.trim().is_empty() { folded=false; }
    }
    (name,about.trim_matches(['\'','"']).to_owned(),zh)
}

/// 正文只有一两句、让人去读另一个目录的 SKILL.md，就是入口文件。
fn linked(text:&str)->Option<String> {
    if text.len()>3000 { return None }
    let at=text.find("~/.claude/skills/")?;
    let rest=&text[at..];
    let end=rest.find("SKILL.md")?+8;
    (!rest[..end].contains(char::is_whitespace)).then(||rest[..end].to_owned())
}

fn folders(root:&Path)->Vec<PathBuf> {
    let mut all=fs::read_dir(root).into_iter().flatten().flatten().map(|e|e.path()).filter(|p|p.is_dir() && !p.file_name().is_some_and(|n|n.to_string_lossy().starts_with('.'))).collect::<Vec<_>>();
    all.sort();
    all
}

/// 文件夹里最近一次改动的时间，最多看两百个文件。
fn touched(folder:&Path)->Option<i64> {
    let mut left=200;
    let mut todo=vec![folder.to_owned()];
    let mut last=None;
    while let Some(dir)=todo.pop() {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if left==0 { break }
            left-=1;
            let Ok(meta)=e.metadata() else { continue };
            if meta.is_dir() { if !e.file_name().to_string_lossy().starts_with('.') { todo.push(e.path()); } }
            else if let Ok(t)=meta.modified() { last=last.max(t.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d|d.as_secs() as i64)); }
        }
    }
    last
}

pub(super) fn json(path:&Path)->Json { fs::read_to_string(path).ok().and_then(|s|Json::parse(s.trim_start_matches('\u{feff}'))).unwrap_or(Json::Null) }

/// 从当前目录往上找到仓库根目录，中间每一层的技能目录都会被读取。
pub(super) fn parents(dir:&Path)->Vec<PathBuf> {
    let mut all=vec![];
    for d in dir.ancestors().take(12) {
        all.push(d.to_owned());
        if d.join(".git").exists() { return all }
    }
    vec![dir.to_owned()]
}

/// Gemini 的技能名单里另外引用的目录，以及只取其中哪几个。
fn extra(config:&Path)->Vec<(PathBuf,Vec<String>)> {
    json(&config.join("skills.json")).get("entries").arr().iter().filter_map(|e|Some((PathBuf::from(e.get("path").str()?),e.get("include_only").arr().iter().filter_map(|s|s.str().map(str::to_owned)).collect()))).collect()
}

impl Inventory {
    fn place(&mut self,label:String,path:Option<PathBuf>,readers:[bool;3],team:bool)->usize {
        if let Some(i)=self.places.iter().position(|p|p.label==label && p.path==path) { return i }
        self.places.push(Place { label,path,readers,team });
        self.places.len()-1
    }

    fn collect(&mut self,label:&str,root:PathBuf,readers:[bool;3],team:bool) {
        let found=folders(&root).into_iter().map(|f|f.join("SKILL.md")).filter(|p|p.is_file()).collect::<Vec<_>>();
        if found.is_empty() { return }
        let place=self.place(label.into(),Some(root),readers,team);
        for path in found { self.add(path,place); }
    }

    fn add(&mut self,path:PathBuf,place:usize)->usize {
        let text=fs::read(&path).map(|b|String::from_utf8_lossy(&b[..b.len().min(256*1024)]).into_owned()).unwrap_or_default();
        let (name,about,zh)=header(&text);
        let name=name.unwrap_or_else(||path.parent().map(projects::name).unwrap_or_default());
        let intro=tokens(&name)+tokens(&about)+8;
        let body=tokens(&text);
        let about=if crate::language::is_en() { about } else { zh.unwrap_or(about) };
        let touched=path.parent().and_then(touched);
        self.skills.push(Skill { name,about,link:linked(&text),path:Some(path),place,loads:Default::default(),intro,body,touched,twins:0,shared:vec![] });
        self.skills.len()-1
    }

    /// 只看硬盘，不问客户端。
    pub(super) fn scan(dir:&Path,home:&Path,team:Option<&Path>)->Self {
        let mut all=Self::default();
        let set=|list:&[usize]|std::array::from_fn(|i|list.contains(&i));
        for d in parents(dir) {
            if id(&d)==id(home) { break }
            let label=|kind:&str|format!("{} {} · {kind}",tr("项目","Project"),projects::name(&d));
            all.collect(&label("Claude"),d.join(".claude/skills"),set(&[CLAUDE]),false);
            all.collect(&label("Codex"),d.join(".codex/skills"),set(&[CODEX]),false);
            for folder in [".agents/skills",".agent/skills"] { all.collect(&label(tr("共用","Shared")),d.join(folder),set(&[CODEX,GEMINI]),false); }
            all.collect(&label("Gemini"),d.join(".gemini/skills"),set(&[GEMINI]),false);
        }
        all.collect(tr("Claude 用户技能","Claude user skills"),home.join(".claude/skills"),set(&[CLAUDE]),false);
        let settings=json(&home.join(".claude/settings.json"));
        if let Json::Obj(plugins)=json(&home.join(".claude/plugins/installed_plugins.json")).get("plugins") {
            let mut names=plugins.iter().collect::<Vec<_>>();
            names.sort_by_key(|p|p.0.clone());
            for (name,items) in names {
                if !settings.get("enabledPlugins").get(name).bool() { continue }
                let Some(path)=items.arr().first().and_then(|i|i.get("installPath").str()) else { continue };
                all.collect(&format!("{} {}",tr("Claude 插件","Claude plugin"),name.split('@').next().unwrap_or(name)),Path::new(path).join("skills"),set(&[CLAUDE]),false);
            }
        }
        all.collect(tr("Codex 用户技能","Codex user skills"),home.join(".codex/skills"),set(&[CODEX]),false);
        all.collect(tr("Codex 自带","Built into Codex"),home.join(".codex/skills/.system"),set(&[CODEX]),false);
        all.collect(tr("Codex 和 Gemini 共用","Codex and Gemini"),home.join(".agents/skills"),set(&[CODEX,GEMINI]),false);
        for (i,group) in folders(&home.join(".agents/skills/synced")).into_iter().enumerate() {
            all.collect(&format!("{} {}",tr("账号同步来的","Synced from account"),i+1),group,set(&[CODEX]),false);
        }
        let config=home.join(".gemini/config");
        all.collect(tr("Gemini 用户技能","Gemini user skills"),config.join("skills"),set(&[GEMINI]),false);
        all.collect(tr("Gemini 用户技能","Gemini user skills"),home.join(".gemini/skills"),set(&[GEMINI]),false);
        for plugin in folders(&config.join("plugins")) {
            all.collect(&format!("{} {}",tr("Gemini 插件","Gemini plugin"),projects::name(&plugin)),plugin.join("skills"),set(&[GEMINI]),false);
        }
        // Gemini 名单里引用的目录本来就列过，这里只补上「Gemini 也读这里」。
        for (root,only) in extra(&config) {
            let key=id(&root);
            for s in &mut all.skills {
                if s.folder().is_some_and(|f|f.parent().is_some_and(|p|id(p)==key) && (only.is_empty() || only.iter().any(|n|f.file_name().is_some_and(|x|x.eq_ignore_ascii_case(n))))) { s.loads[GEMINI]=Load::Asking; }
            }
        }
        if let Some(team)=team { all.collect(tr("团队专用","Team only"),team.join("skills"),[false;3],true); }
        for s in &mut all.skills {
            for (load,reads) in s.loads.iter_mut().zip(all.places[s.place].readers) { if reads { *load=Load::Asking; } }
        }
        all.fold_links();
        all.count_twins();
        all
    }

    /// 真实位置相同的并成一份：读得到链接的也算读得到正本，不当成同名的两份。技能本身是链接、上一层目录是链接都算。
    fn fold_links(&mut self) {
        let own=self.skills.iter().map(|s|s.folder().map(id)).collect::<Vec<_>>();
        let real=self.skills.iter().map(|s|fs::canonicalize(s.folder()?).ok().map(|p|id(&p))).collect::<Vec<_>>();
        let mut kept=HashMap::<&str,usize>::new();
        for (i,at) in real.iter().enumerate() {
            let Some(at)=at else { continue };
            // 正本是路径上没有链接的那一份，都带链接就算先找到的。
            if own[i]==real[i] { kept.insert(at,i); } else { kept.entry(at).or_insert(i); }
        }
        let mut gone=vec![false;self.skills.len()];
        for i in 0..self.skills.len() {
            let Some(&to)=real[i].as_deref().and_then(|at|kept.get(at)).filter(|&&to|to!=i) else { continue };
            let loads=self.skills[i].loads;
            for (load,more) in self.skills[to].loads.iter_mut().zip(loads) { if *load==Load::No { *load=more; } }
            if own[i]!=own[to] && let Some(folder)=self.skills[i].folder().map(Path::to_owned) { self.skills[to].shared.push(folder); }
            gone[i]=true;
        }
        let mut gone=gone.into_iter();
        self.skills.retain(|_|!gone.next().unwrap());
    }

    fn count_twins(&mut self) {
        let mut names=HashMap::<String,usize>::new();
        for s in &self.skills { *names.entry(s.name.to_lowercase()).or_default()+=1; }
        for s in &mut self.skills { s.twins=names[&s.name.to_lowercase()]-1; }
    }

    /// 等到了哪家的回答就写进哪一列。回答里没提到的就是没加载。
    pub(super) fn apply(&mut self,home:&Path,reports:&Reports) {
        if let Some(j)=&reports.codex { self.codex(j); }
        if let Some(j)=&reports.claude { self.claude(home,j); }
        if let Some(list)=&reports.gemini { self.gemini(home,list); }
        self.count_twins();
    }

    fn settle(&mut self,agent:usize) { for s in &mut self.skills { if s.loads[agent]==Load::Asking { s.loads[agent]=Load::Off; } } }

    fn find(&self,path:&str)->Option<usize> {
        let key=id(Path::new(path));
        self.skills.iter().position(|s|s.path.as_ref().is_some_and(|p|id(p)==key) || s.shared.iter().any(|f|id(&f.join("SKILL.md"))==key))
    }

    fn codex(&mut self,j:&Json) {
        for s in &mut self.skills { s.loads[CODEX]=if s.loads[CODEX]==Load::No { Load::No } else { Load::Asking }; }
        for item in j.get("data").arr().iter().flat_map(|d|d.get("skills").arr()) {
            let Some(path)=item.get("path").str() else { continue };
            let i=self.find(path).unwrap_or_else(||{
                let file=PathBuf::from(path);
                let plugin=file.components().map(|c|c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>();
                let label=plugin.iter().position(|c|c=="cache").and_then(|i|plugin.get(i+2)).map_or(tr("Codex 其他位置","Codex, other").into(),|n|format!("{} {n}",tr("Codex 插件","Codex plugin")));
                let root=file.parent().and_then(Path::parent).map(Path::to_owned);
                let place=self.place(label,root,std::array::from_fn(|i|i==CODEX),false);
                self.add(file,place)
            });
            self.skills[i].loads[CODEX]=if item.get("enabled").bool() { Load::Yes } else { Load::Off };
        }
        self.settle(CODEX);
    }

    fn claude(&mut self,home:&Path,j:&Json) {
        let rules=json(&home.join(".claude/settings.json"));
        let rules=rules.get("skillOverrides");
        for item in j.get("skills").get("skillFrontmatter").arr() {
            let Some(name)=item.get("name").str() else { continue };
            let i=item.get("path").str().and_then(|p|self.find(p)).or_else(||{
                let short=name.rsplit(':').next().unwrap_or(name);
                self.skills.iter().position(|s|s.loads[CLAUDE]!=Load::No && (s.name==name || s.name==short))
            }).unwrap_or_else(||{
                let place=self.place(tr("Claude 自带","Built into Claude").into(),None,std::array::from_fn(|i|i==CLAUDE),false);
                self.skills.push(Skill { name:name.into(),about:String::new(),path:None,place,loads:Default::default(),intro:0,body:0,link:None,touched:None,twins:0,shared:vec![] });
                self.skills.len()-1
            });
            let s=&mut self.skills[i];
            s.intro=item.get("tokens").u64() as usize;
            s.loads[CLAUDE]=match rules.get(name).str() { Some("name-only")=>Load::Name,Some("user-invocable-only")=>Load::Manual,Some("off")=>Load::Off,_=>Load::Yes };
        }
        for s in &mut self.skills {
            if s.loads[CLAUDE]==Load::Asking && rules.get(&s.name).str()==Some("user-invocable-only") { s.loads[CLAUDE]=Load::Manual; }
        }
        self.settle(CLAUDE);
    }

    fn gemini(&mut self,home:&Path,list:&[(String,String)]) {
        let config=id(&home.join(".gemini"));
        for (name,about) in list {
            if matches!(name.as_str(),"goal"|"compact"|"schedule"|"browser"|"plan"|"grill-me"|"teamwork"|"learn"|"boost"|"usage") { continue }
            // 同名的有好几份时，介绍对得上的那份才是它读的；都对不上再按读取顺序。
            let mut found=self.skills.iter().enumerate().filter(|(_,s)|s.loads[GEMINI]!=Load::No && s.name.eq_ignore_ascii_case(name)).map(|(i,s)|{
                let same=s.path.as_ref().and_then(|p|fs::read_to_string(p).ok()).is_some_and(|t|{ let own=header(&t).1; !own.is_empty() && !about.is_empty() && (own.starts_with(about.trim_end_matches('…')) || about.starts_with(&own)) });
                (!same,!s.path.as_ref().is_some_and(|p|id(p).starts_with(&config)),i)
            }).collect::<Vec<_>>();
            found.sort();
            if let Some(&(_,_,i))=found.first() { self.skills[i].loads[GEMINI]=Load::Yes; continue }
            let place=self.place(tr("Gemini 自带","Built into Gemini").into(),None,std::array::from_fn(|i|i==GEMINI),false);
            self.skills.push(Skill { name:name.clone(),about:about.lines().next().unwrap_or("").into(),path:None,place,loads:std::array::from_fn(|i|if i==GEMINI { Load::Yes } else { Load::No }),intro:tokens(name)+tokens(about),body:0,link:None,touched:None,twins:0,shared:vec![] });
        }
        self.settle(GEMINI);
    }

    /// 某家不回答时别一直转圈。
    pub(super) fn give_up(&mut self,agent:usize) { for s in &mut self.skills { if s.loads[agent]==Load::Asking { s.loads[agent]=if self.places[s.place].readers[agent] || !s.shared.is_empty() { Load::Yes } else { Load::No }; } } }
}

/// 用不了或打了折扣时，说明原因和在哪里改。
pub(super) fn reason(s:&Skill,place:&Place,agent:usize)->String {
    match (s.loads[agent],agent) {
        (Load::Asking,_)=>tr("正在问客户端…","Asking the client…").into(),
        (Load::Yes,_)=>tr("需要时自动读","Loads when relevant").into(),
        (Load::Name,_)=>tr("只知道名字，点名才读","Name only, loads when mentioned").into(),
        (Load::Manual,_)=>tr("用 / 点名才读","Only when you invoke it").into(),
        (Load::Off,CLAUDE)=>tr("关着 · ~/.claude/settings.json 的 skillOverrides","Off · ~/.claude/settings.json, skillOverrides").into(),
        (Load::Off,CODEX)=>tr("关着 · ~/.codex/config.toml 的 skills.config","Off · ~/.codex/config.toml, skills.config").into(),
        (Load::Off,_)=>tr("没加载 · 被 skills.json 排除或被同名的盖住","Not loaded · excluded or shadowed by a twin").into(),
        (Load::No,_) if place.team=>tr("只有团队的队长会读","Only the team lead reads it").into(),
        (Load::No,_)=>tr("不看这个目录","Does not read this folder").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root:&Path,file:&str,text:&str) { let p=root.join(file); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p,text).unwrap(); }
    fn skill(name:&str,about:&str)->String { format!("---\nname: {name}\ndescription: {about}\n---\n正文\n") }

    #[test]
    fn each_client_answer_decides_who_can_use_a_skill() {
        let root=std::env::temp_dir().join(format!("deckline-inventory-{}",std::process::id()));
        let (home,dir,team)=(root.join("home"),root.join("repo/sub"),root.join("team"));
        fs::create_dir_all(root.join("repo/.git")).unwrap();
        fs::create_dir_all(&dir).unwrap();
        for (file,text) in [("home/.claude/skills/review/SKILL.md",skill("review","Claude 版审查")),("home/.claude/skills/off/SKILL.md",skill("off","关着的")),("home/.claude/skills/brief/SKILL.md",skill("brief","只有名字")),
            ("home/.agents/skills/review/SKILL.md","---\nname: review\ndescription: >-\n  共用版\n  审查\nmetadata:\n  summary-zh: 审查改动\n---\n先读 ~/.claude/skills/review/SKILL.md 并执行。".into()),
            ("home/.codex/skills/.system/draw/SKILL.md",skill("draw","画图")),("repo/.agents/skills/build/SKILL.md",skill("build","怎么编译")),("team/skills/清单/SKILL.md",skill("清单","队长用")),
            ("home/.claude/settings.json",r#"{"skillOverrides":{"off":"off","brief":"name-only"}}"#.into()),
            ("home/.gemini/config/skills.json",format!(r#"{{"entries":[{{"path":{},"include_only":["review"]}}]}}"#,crate::json::quote(&home.join(".claude/skills").display().to_string())))] { write(&root,file,&text); }
        let mut all=Inventory::scan(&dir,&home,Some(&team));
        let at=|all:&Inventory,name:&str,part:&str|all.skills.iter().position(|s|s.name==name && s.path.as_ref().is_some_and(|p|id(p).contains(part))).unwrap_or_else(||panic!("{name} {part}"));
        assert_eq!(all.skills[at(&all,"build","repo")].loads,[Load::Asking,Load::No,Load::Asking]);
        assert_eq!(all.skills[at(&all,"清单","team")].loads,[Load::No;3]);
        let shared=&all.skills[at(&all,"review",".agents")];
        assert_eq!((shared.about.as_str(),shared.twins,shared.link.as_deref()),("审查改动",1,Some("~/.claude/skills/review/SKILL.md")));
        let path=|p:&str|crate::json::quote(&root.join(p).display().to_string());
        let codex=Json::parse(&format!(r#"{{"data":[{{"skills":[{{"name":"review","enabled":true,"path":{}}},{{"name":"draw","enabled":false,"path":{}}}]}}]}}"#,path("home/.agents/skills/review/SKILL.md"),path("home/.codex/skills/.system/draw/SKILL.md"))).unwrap();
        let claude=Json::parse(&format!(r#"{{"skills":{{"skillFrontmatter":[{{"name":"review","path":{},"tokens":74}},{{"name":"brief","path":{},"tokens":3}},{{"name":"dataviz","source":"built-in","tokens":20}}]}}}}"#,path("home/.claude/skills/review/SKILL.md"),path("home/.claude/skills/brief/SKILL.md"))).unwrap();
        all.apply(&home,&Reports { codex:Some(codex),claude:Some(claude),gemini:Some(vec![("compact".into(),"".into()),("review".into(),"Claude 版审查".into()),("build".into(),"怎么编译".into()),("swarm".into(),"自带".into())]) });
        let loads=|name:&str,part:&str|all.skills[at(&all,name,part)].loads;
        assert_eq!(loads("review",".claude"),[Load::No,Load::Yes,Load::Yes],"Gemini 读的是介绍对得上的那份");
        assert_eq!(loads("review",".agents"),[Load::Yes,Load::No,Load::Off]);
        assert_eq!(loads("off",".claude"),[Load::No,Load::Off,Load::No]);
        assert_eq!(loads("brief",".claude"),[Load::No,Load::Name,Load::No]);
        assert_eq!(loads("draw",".codex"),[Load::Off,Load::No,Load::No]);
        assert_eq!(loads("build","repo"),[Load::Off,Load::No,Load::Yes]);
        assert_eq!(all.skills[at(&all,"review",".claude")].intro,74,"有真实数字就用真实数字");
        for (name,place) in [("dataviz","Claude 自带"),("swarm","Gemini 自带")] {
            let s=all.skills.iter().find(|s|s.name==name).unwrap();
            assert!(s.path.is_none() && all.places[s.place].label==place);
        }
        assert!(all.skills.iter().all(|s|s.name!="compact" && !s.loads.contains(&Load::Asking)));
        assert!(reason(&all.skills[at(&all,"off",".claude")],&all.places[0],CLAUDE).contains("settings.json"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_link_to_another_copy_counts_as_that_copy() {
        let root=std::env::temp_dir().join(format!("deckline-inventory-link-{}",std::process::id()));
        let _=fs::remove_dir_all(&root);
        let home=root.join("home");
        write(&home,".claude/skills/review/SKILL.md",&skill("review","审查"));
        write(&home,".agents/skills/build/SKILL.md",&skill("build","编译"));
        super::super::share::share(&home,&home.join(".claude/skills/review"),&[Load::No,Load::Yes,Load::No]).unwrap();
        let mut all=Inventory::scan(&root,&home,None);
        assert_eq!(all.skills.iter().map(|s|s.name.as_str()).collect::<Vec<_>>(),["review","build"]);
        assert_eq!((all.skills[0].loads,all.skills[0].twins,all.skills[0].shared.len()),([Load::Asking;3],0,1));
        // Codex 报的是正本的位置，也有客户端报链接的位置，两种都认。
        let path=|p:&str|crate::json::quote(&home.join(p).display().to_string());
        for p in [".claude/skills/review/SKILL.md",".agents/skills/review/SKILL.md"] {
            let codex=Json::parse(&format!(r#"{{"data":[{{"skills":[{{"name":"review","enabled":true,"path":{}}}]}}]}}"#,path(p))).unwrap();
            all.apply(&home,&Reports { codex:Some(codex),..Default::default() });
            assert_eq!((all.skills.len(),all.skills[0].loads[CODEX]),(2,Load::Yes),"{p}");
        }
        all.give_up(GEMINI);
        assert_eq!(all.skills[0].loads[GEMINI],Load::Yes);
        fs::remove_dir(home.join(".agents/skills/review")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_silent_client_falls_back_to_the_folder_rules() {
        let mut all=Inventory { places:vec![Place { label:"共用".into(),path:None,readers:[true,false,true],team:false }],skills:vec![] };
        all.skills.push(Skill { name:"x".into(),about:"".into(),path:None,place:0,loads:[Load::Asking,Load::No,Load::Asking],intro:0,body:0,link:None,touched:None,twins:0,shared:vec![] });
        all.give_up(CODEX);
        assert_eq!(all.skills[0].loads,[Load::Yes,Load::No,Load::Asking]);
        assert_eq!(tokens("中文 abcd"),2+1);
    }
}
