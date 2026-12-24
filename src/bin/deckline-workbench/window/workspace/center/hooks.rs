//! 钩子体检：把三家配置里的钩子列出来，看清什么时候跑、跑哪个脚本、脚本还在不在。只读配置，不代为运行。
use super::*;
use crate::{json::Json,language::tr};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Health { Ok, NoScript, NoProgram, Unsure }

impl Health { pub(super) fn broken(self)->bool { matches!(self,Self::NoScript|Self::NoProgram) } }

#[derive(Clone,Debug)]
pub(super) struct Hook { pub agent:usize,pub event:String,pub matcher:String,pub command:String,pub file:PathBuf,pub health:Health }

impl Hook {
    /// 一行里认得出的名字：脚本文件名，没有脚本就是命令开头。
    pub(super) fn name(&self)->String {
        words(&self.command).iter().skip(1).find(|w|script(w)).or(words(&self.command).first()).map(|w|w.replace('\\',"/").rsplit('/').next().unwrap_or("").to_owned()).unwrap_or_default()
    }
}

/// 什么时候跑，用大白话说。
pub(super) fn when(event:&str)->String {
    match event {
        "SessionStart"=>tr("会话开始","Session starts"),"SessionEnd"=>tr("会话结束","Session ends"),"UserPromptSubmit"=>tr("你发消息时","You send a message"),
        "PreToolUse"=>tr("动手之前","Before a tool runs"),"PostToolUse"=>tr("动手之后","After a tool runs"),"PostToolUseFailure"=>tr("动手失败时","A tool fails"),"PermissionRequest"=>tr("要你授权时","Permission needed"),
        "Stop"=>tr("答完一轮","Turn ends"),"SubagentStart"=>tr("子代理开工","Subagent starts"),"SubagentStop"=>tr("子代理做完","Subagent ends"),"Notification"=>tr("有提醒时","A notification"),
        "PreCompact"=>tr("压缩上下文前","Before compacting"),"PostCompact"=>tr("压缩上下文后","After compacting"),"PreInvocation"=>tr("每次问模型前","Before each model call"),"PostInvocation"=>tr("每次问模型后","After each model call"),
        other=>other,
    }.into()
}

/// 按空格拆开命令，引号里的不拆，`&&`、`|`、`;` 单独成一项。
fn words(command:&str)->Vec<String> {
    let (mut all,mut word,mut quote)=(vec![],String::new(),None);
    let mut chars=command.chars().peekable();
    while let Some(c)=chars.next() {
        match (quote,c) {
            // 引号里再套引号时写成 \"。
            (Some(q),'\\') if chars.peek()==Some(&q)=>word.push(chars.next().unwrap()),
            (Some(q),c) if c==q=>quote=None,
            (None,'"')=>quote=Some(c),
            // 路径里的 O'Brien 不是引号。
            (None,'\'') if word.is_empty()=>quote=Some(c),
            (None,'&'|'|'|';')=>{
                if !word.is_empty() { all.push(std::mem::take(&mut word)); }
                let mut op=c.to_string();
                if chars.next_if_eq(&c).is_some() { op.push(c); }
                all.push(op);
            }
            (None,c) if c.is_whitespace()=>if !word.is_empty() { all.push(std::mem::take(&mut word)); },
            _=>word.push(c),
        }
    }
    if !word.is_empty() { all.push(word); }
    all
}

fn script(word:&str)->bool { !word.starts_with('-') && !word.contains("://") && [".js",".cjs",".mjs",".ts",".py",".ps1",".sh",".cmd",".bat",".rb",".exe"].iter().any(|e|word.to_lowercase().ends_with(e)) }

/// 换掉常见的变量写法。还剩认不出的变量就返回空，不瞎猜。
fn expand(word:&str,home:&Path,dir:&Path,plugin:Option<&Path>)->Option<PathBuf> {
    let mut s=word.to_owned();
    for (name,to) in [("CLAUDE_PLUGIN_ROOT",plugin),("CLAUDE_PROJECT_DIR",Some(dir)),("USERPROFILE",Some(home)),("HOME",Some(home))] {
        let Some(to)=to.map(|p|p.display().to_string()) else { continue };
        for form in [format!("${{{name}}}"),format!("%{name}%"),format!("$env:{name}")] { s=s.replace(&form,&to); }
        // $HOME 后面紧跟着字母的是另一个变量。
        let short=format!("${name}");
        while let Some(i)=s.match_indices(&short).map(|m|m.0).find(|i|!s[i+short.len()..].starts_with(|c:char|c.is_ascii_alphanumeric() || c=='_')) { s.replace_range(i..i+short.len(),&to); }
    }
    if let Some(rest)=s.strip_prefix("~/").or(s.strip_prefix("~\\")) { s=home.join(rest).display().to_string(); }
    // Git Bash 的 /c/… 写法。
    let b=s.as_bytes();
    if b.len()>3 && b[0]==b'/' && b[1].is_ascii_alphabetic() && b[2]==b'/' { s=format!("{}:{}",b[1] as char,&s[2..]); }
    (!s.contains(['$','%','*','`'])).then(||PathBuf::from(s))
}

/// 找得到这个程序没有。Git 自带的命令不在 PATH 里，钩子里也能用。
fn found(program:&Path,dir:&Path)->bool {
    let hit=|p:PathBuf|p.is_file() || ["exe","cmd","bat","com"].iter().any(|e|{ let mut s=p.clone().into_os_string(); s.push(format!(".{e}")); Path::new(&s).is_file() });
    if program.is_absolute() || program.components().count()>1 { return hit(dir.join(program)) }
    std::env::var_os("PATH").is_some_and(|p|std::env::split_paths(&p).any(|d|{
        let git=d.ends_with(r"Git\cmd").then(||d.parent().map(Path::to_owned)).flatten();
        hit(d.join(program)) || git.is_some_and(|g|["usr/bin","bin","mingw64/bin"].iter().any(|b|hit(g.join(b).join(program))))
    }))
}

/// 只看第一条命令，管道和 && 后面的不猜。看不准的写法如实说没核对，不当成正常，也不报坏。
fn check(command:&str,home:&Path,dir:&Path,plugin:Option<&Path>)->Health {
    let all=words(command);
    let first=all.into_iter().skip_while(|w|w=="&" || matches!(w.as_str(),"call"|"exec"|"env"|"nohup") || w.split_once('=').is_some_and(|(k,_)|!k.is_empty() && k.chars().all(|c|c.is_ascii_alphanumeric() || c=='_')))
        .take_while(|w|!matches!(w.as_str(),"&"|"&&"|"||"|"|"|";")).collect::<Vec<_>>();
    let Some((head,args))=first.split_first() else { return Health::Unsure };
    let Some(program)=expand(head,home,dir,plugin) else { return Health::Unsure };
    let name=program.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let bare=program.components().count()==1;
    // 命令行自己带的命令，不是单独的程序。
    if bare && ["echo","type","dir","copy","del","move","rem","start","if","for","set","cd","exit","test","[","true","false","read","export","source",":","write-output","write-host"].contains(&name.as_str()) { return Health::Ok }
    // Git Bash 的 /usr/bin/… 对不上 Windows 的路径。
    if program.to_string_lossy().starts_with('/') { return Health::Unsure }
    if !found(&program,dir) { return if script(head) { Health::NoScript } else { Health::NoProgram } }
    let flag=|w:&str,names:&[&str]|names.iter().any(|n|w.eq_ignore_ascii_case(n));
    let run=match name.as_str() {
        // 后面跟着一整句命令的，拆开再看一遍。
        "cmd"=>{ let Some(at)=args.iter().position(|w|flag(w,&["/c","/k","/s/c","/d/c"])) else { return Health::Unsure }; return check(&args[at+1..].iter().map(|w|if w.contains(' ') && args.len()>at+2 { format!("\"{w}\"") } else { w.clone() }).collect::<Vec<_>>().join(" "),home,dir,plugin) }
        "bash"|"sh" if args.first().is_some_and(|w|w.starts_with('-') && w.ends_with('c'))=>return args.get(1).map_or(Health::Unsure,|w|check(w,home,dir,plugin)),
        "powershell"|"pwsh"=>{
            if args.iter().any(|w|flag(w,&["-command","-c","-encodedcommand","-enc","-e"])) { return Health::Unsure }
            args.iter().position(|w|flag(w,&["-file","-f"])).map_or_else(||args.iter().find(|w|script(w)),|i|args.get(i+1))
        }
        // 直接写代码或跑模块的，没有脚本文件可对。
        "node"|"bun"|"deno"|"python"|"python3"|"pythonw"|"py"|"ruby"|"bash"|"sh"=>{
            if args.iter().take_while(|w|!script(w)).any(|w|flag(w,&["-e","-p","-c","-m","--eval","--print"])) { return Health::Unsure }
            // 只认第一个，再往后是传给脚本的参数。
            args.iter().find(|w|script(w) || !w.starts_with('-') && w.contains(['/','\\']))
        }
        _=>return Health::Ok,
    };
    match run {
        None=>Health::Unsure,
        Some(w)=>match expand(w,home,dir,plugin) { None=>Health::Unsure,Some(p) if dir.join(&p).is_file()=>Health::Ok,Some(p) if p.to_string_lossy().starts_with('/')=>Health::Unsure,Some(_)=>Health::NoScript },
    }
}

/// 一个「事件 → 钩子」的对象。Claude 和 Codex 的条目里还有一层 hooks，Gemini 有的直接写命令。
fn events(events:&Json,mut add:impl FnMut(&str,&str,&str)) {
    let Json::Obj(map)=events else { return };
    let mut names=map.iter().collect::<Vec<_>>();
    names.sort_by_key(|n|n.0.clone());
    for (event,entries) in names {
        for entry in entries.arr() {
            let matcher=entry.get("matcher").str().unwrap_or("");
            let inner=entry.get("hooks").arr();
            for h in if inner.is_empty() { std::slice::from_ref(entry) } else { inner } {
                if let Some(c)=h.get("command").str().filter(|c|!c.trim().is_empty()) { add(event,matcher,c); }
            }
        }
    }
}

pub(super) fn scan(home:&Path,dir:&Path)->Vec<Hook> {
    let mut all=Vec::new();
    let mut read=|agent:usize,file:PathBuf,plugin:Option<&Path>|{
        let j=inventory::json(&file);
        let mut add=|event:&str,matcher:&str,command:&str|all.push(Hook { agent,event:event.into(),matcher:matcher.into(),command:command.into(),file:file.clone(),health:check(command,home,dir,plugin) });
        if agent!=inventory::GEMINI { return events(j.get("hooks"),&mut add) }
        let Json::Obj(groups)=&j else { return };
        let mut groups=groups.iter().collect::<Vec<_>>();
        groups.sort_by_key(|g|g.0.clone());
        for (_,group) in groups { if !matches!(group.get("enabled"),Json::Bool(false)) { events(group,&mut add); } }
    };
    let mut layers=inventory::parents(dir);
    layers.retain(|d|inventory::id(d)!=inventory::id(home));
    for d in &layers { for f in ["settings.json","settings.local.json"] { read(inventory::CLAUDE,d.join(".claude").join(f),None); } }
    for f in ["settings.json","settings.local.json"] { read(inventory::CLAUDE,home.join(".claude").join(f),None); }
    let settings=inventory::json(&home.join(".claude/settings.json"));
    if let Json::Obj(plugins)=inventory::json(&home.join(".claude/plugins/installed_plugins.json")).get("plugins") {
        for (name,items) in plugins {
            if !settings.get("enabledPlugins").get(name).bool() { continue }
            if let Some(root)=items.arr().first().and_then(|i|i.get("installPath").str()).map(PathBuf::from) { read(inventory::CLAUDE,root.join("hooks/hooks.json"),Some(&root)); }
        }
    }
    for d in &layers { read(inventory::CODEX,d.join(".codex/hooks.json"),None); }
    read(inventory::CODEX,home.join(".codex/hooks.json"),None);
    for d in &layers { read(inventory::GEMINI,d.join(".agents/hooks.json"),None); }
    read(inventory::GEMINI,home.join(".gemini/config/hooks.json"),None);
    all.sort_by_key(|h|h.agent);
    all
}

impl Page {
    pub(super) fn draw_hooks(&self,s:&mut super::settings::Sheet) {
        use super::settings::button;
        use crate::{kit::Help,style::Agent};
        for a in Agent::ALL {
            let mine=self.hooks.iter().filter(|h|h.agent==a as usize).collect::<Vec<_>>();
            let file=self.home.join([".codex/hooks.json",".claude/settings.json",".gemini/config/hooks.json"][a as usize]);
            s.head(a.tone(),&format!("{} · {}",a.name(),mine.len()),file.is_file().then(||(tr("打开配置","Open config"),Act::File(file.clone()))));
            if mine.is_empty() { s.quiet(if self.scanned { tr("没有钩子","No hooks") } else { tr("正在读取…","Reading…") }); }
            for h in mine {
                let (state,ink)=match h.health { Health::Ok=>("",PAL.muted),Health::NoScript=>(tr("脚本不在了","Script missing"),PAL.gold),Health::NoProgram=>(tr("找不到程序","Program not found"),PAL.gold),Health::Unsure=>(tr("没核对","Not checked"),PAL.muted) };
                s.entry(&when(&h.event),&h.name(),&h.matcher,state,ink,Act::File(h.file.clone()));
            }
        }
        s.group(tr("工作台自带的保护","Built-in protection"));
        s.fact(Permission::Read.label(),tr("读文件和查看状态，写入一律拦下","Reads only. Every write is blocked"));
        s.fact(Permission::Review.label(),tr("改文件、跑命令先问你，推送和删分支这类 Git 操作单独确认","Asks before edits and commands. Risky Git needs its own confirmation"));
        s.fact(Permission::Full.label(),tr("不拦，只有上面的钩子管用","Nothing is blocked except by the hooks above"));
        s.y+=8.;
        s.buttons(vec![button(Help::Hook.label(),Act::Ask(Help::Hook))]);
    }
}

#[test]
fn every_client_s_hooks_are_listed_and_missing_scripts_are_named() {
    let root=std::env::temp_dir().join(format!("deckline-hooks-{}",std::process::id()));
    let (home,dir)=(root.join("home"),root.join("repo"));
    let put=|p:&str,text:&str|{ let f=root.join(p); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f,text).unwrap(); };
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    put("home/.claude/hooks/lint.ps1","");
    put("home/.claude/settings.json",r#"{"hooks":{"PostToolUse":[{"matcher":"Edit|Write","hooks":[{"type":"command","command":"powershell -NoProfile -File ~/.claude/hooks/lint.ps1 --hook"},{"type":"command","command":"powershell \"$HOME/.claude/hooks/gone away.ps1\""}]}],"Stop":[{"hooks":[{"type":"command","command":"no-such-program-x --now"}]}]},"enabledPlugins":{"p@m":true}}"#);
    put("home/.claude/plugins/installed_plugins.json",&format!(r#"{{"plugins":{{"p@m":[{{"installPath":{}}}]}}}}"#,crate::json::quote(&root.join("plug").display().to_string())));
    put("plug/hooks/hooks.json",r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"powershell ${CLAUDE_PLUGIN_ROOT}/a.ps1"}]}]}}"#);
    put("plug/a.ps1","");
    put("home/.codex/hooks.json",r#"{"hooks":{"PreToolUse":[{"matcher":"^Bash$","hooks":[{"type":"command","command":"powershell %UNKNOWN%/x.ps1"}]}]}}"#);
    put("home/.gemini/config/hooks.json",r#"{"b":{"enabled":false,"PreToolUse":[{"command":"powershell z.ps1"}]},"a":{"PreInvocation":[{"type":"command","command":"powershell gone.ps1"}]}}"#);
    put("repo/.claude/settings.json",r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo done"}]}]}}"#);
    let all=scan(&home,&dir);
    let find=|name:&str|all.iter().find(|h|h.name()==name).unwrap_or_else(||panic!("{name}"));
    assert_eq!((find("lint.ps1").health,find("lint.ps1").matcher.as_str()),(Health::Ok,"Edit|Write"));
    assert_eq!(find("gone away.ps1").health,Health::NoScript,"引号里的空格不拆");
    assert_eq!(find("no-such-program-x").health,Health::NoProgram);
    assert_eq!(find("a.ps1").health,Health::Ok,"插件目录会换成真实位置");
    assert_eq!((find("x.ps1").health,find("x.ps1").agent),(Health::Unsure,inventory::CODEX),"认不出的变量不瞎报");
    assert_eq!((find("gone.ps1").health,find("gone.ps1").agent),(Health::NoScript,inventory::GEMINI));
    assert!(!all.iter().any(|h|h.command.contains("z.ps1")),"关掉的不列");
    assert_eq!(find("echo").health,Health::Ok);
    assert_eq!(all.len(),7);

    // 只有真正要跑的那个脚本才算脚本，后面的参数、内层命令和变量都不乱报。
    for p in ["repo/here.js","repo/here.py","repo/O'Brien/here.js","repo/tool.cmd"] { put(p,""); }
    // 用一个准能找到的程序顶替 node 和 python，不看这台电脑装没装。
    for p in ["node.exe","python.exe","npx.cmd","bash.exe"] { put(&format!("bin/{p}"),""); }
    let bin=|s:&str|["node","python","npx","bash"].iter().fold(s.to_owned(),|s,n|if s.starts_with(n) { format!("\"{}\"{}",root.join("bin").join(n).display(),&s[n.len()..]) } else { s });
    let look=|s:&str|check(s,&home,&dir,None);
    for (command,want) in [("node here.js --output gone.js",Health::Ok),("node gone.js",Health::NoScript),("node --config=gone.js here.js",Health::Ok),("npx --yes eslint gone.js",Health::Ok),
        ("bash -c \"echo hi\"",Health::Ok),("bash -lc 'no-such-program-x a.js'",Health::NoProgram),("node here.js&&no-such-program-x",Health::Ok),("node O'Brien/here.js",Health::Ok),("python -m http.server",Health::Unsure),
        ("node $HOMEPATH/a.js",Health::Unsure),("node /usr/lib/a.js",Health::Unsure),("python -X utf8 here.py",Health::Ok)] { assert_eq!(look(&bin(command)),want,"{command}"); }
    for (command,want) in [("PYTHONUTF8=1 no-such-program-x a.py",Health::NoProgram),("call tool",Health::NoProgram),("call .\\tool.cmd",Health::Ok),("./tool",Health::Ok),("./gone.cmd",Health::NoScript),("cmd /d /c \"echo hi\"",Health::Ok),("cmd /c .\\gone.cmd",Health::NoScript),
        ("powershell -Command \"& 'C:\\none\\a.ps1'\"",Health::Unsure),("/usr/bin/env node a.js",Health::Unsure)] { assert_eq!(look(command),want,"{command}"); }
    std::fs::remove_dir_all(root).unwrap();
}
