//! 三家客户端自带的指令和本机查询。指令表由客户端自己给出，装了新技能或升级后不用改这里。
use super::*;
use crate::json::{Json,quote};
use std::{io::{Read,Write},path::Path,process::{Command,Stdio},sync::Mutex,thread,time::Duration};

type Query<T>=std::result::Result<T,&'static str>;
fn unavailable()->&'static str { tr("请检查客户端","Check client") }
fn timeout()->&'static str { tr("查询超时，请重试","Timed out. Retry") }

/// 一个目录里能用的自带指令。单人会话隐藏的技能不同，分开记。
struct List { agent:String,dir:PathBuf,hide:Vec<String>,at:Option<Instant>,loading:bool,entries:Vec<Entry> }
static LISTS:Mutex<Vec<List>>=Mutex::new(Vec::new());

/// 读过的指令表，和是否还在读第一次。超过十分钟在后台重读，读完通知窗口。
pub(super) fn list(hwnd:HWND,agent:&'static str,dir:&Path,hide:Vec<String>)->(Vec<Entry>,bool) {
    if agent=="Codex" { return (codex(),false) }
    let mut lists=LISTS.lock().unwrap_or_else(|e|e.into_inner());
    let i=lists.iter().position(|l|l.agent==agent && l.dir==dir && l.hide==hide).unwrap_or_else(||{
        if lists.len()>=12 { lists.remove(0); }
        lists.push(List { agent:agent.into(),dir:dir.into(),hide:hide.clone(),at:None,loading:false,entries:sample() });
        lists.len()-1
    });
    let l=&mut lists[i];
    let old=l.at.is_none_or(|t|t.elapsed()>Duration::from_secs(if l.entries.is_empty() { 30 } else { 600 }));
    if old && !l.loading && !cfg!(test) {
        l.loading=true;
        let (target,dir)=(hwnd.0 as usize,dir.to_owned());
        thread::spawn(move ||{
            let found=if agent=="Claude" { claude_commands(&dir,&hide) } else { gemini_commands(&dir,&hide) };
            let mut lists=LISTS.lock().unwrap_or_else(|e|e.into_inner());
            if let Some(l)=lists.iter_mut().find(|l|l.agent==agent && l.dir==dir && l.hide==hide) {
                l.loading=false;
                l.at=Some(Instant::now());
                if let Ok(entries)=found { l.entries=entries; }
            }
            drop(lists);
            unsafe { let _=PostMessageW(Some(HWND(target as _)),READY,WPARAM(0),LPARAM(0)); }
        });
    }
    (l.entries.clone(),l.loading && l.at.is_none())
}

#[cfg(not(test))]
fn sample()->Vec<Entry> { Vec::new() }
#[cfg(test)]
fn sample()->Vec<Entry> { ["doctor","compact","init"].into_iter().map(|n|entry(n,"","")).collect() }

/// 工作台已经提供的同名功能，以及聊天里用不上的内部指令。
fn skipped(name:&str)->bool {
    name.starts_with("__") || matches!(name,"clear"|"model"|"effort"|"usage"|"resume"|"new"|"agents"|"extra-usage"|"ultrareview"|"heapdump"|"color"|"focus"|"workflow-launch-exec"|"config")
}

/// 参数可省略的选中就发，必须带参数的先填进输入框。
fn entry(name:&str,hint:&str,about:&str)->Entry {
    let fill=matches!(name,"goal"|"loop"|"advisor"|"deep-research") || !hint.is_empty() && !hint.starts_with('[') && !hint.contains("optional");
    let note=note(name).unwrap_or_else(||about.lines().next().unwrap_or("").trim());
    Entry { name:name.into(),note:note.into(),run:if fill { Run::Fill } else { Run::Send } }
}

/// 常用自带指令的中文说明。没列到的显示客户端给的原文。
fn note(name:&str)->Option<&'static str> {
    if crate::language::is_en() { return None }
    Some(match name {
        "compact"=>"压缩上下文，留下要点接着聊",
        "context"=>"上下文占用明细",
        "goal"=>"设定目标，一直做到满足为止",
        "doctor"=>"体检安装和配置，并修好问题",
        "code-review"|"review"=>"审查当前改动",
        "security-review"=>"检查改动里的安全问题",
        "simplify"=>"精简刚改过的代码",
        "verify"=>"运行起来，确认改动有效",
        "init"=>"为项目生成说明文件",
        "loop"=>"按间隔重复执行",
        "schedule"=>"定时任务",
        "batch"=>"把大改动拆开并行执行",
        "deep-research"=>"多来源深入调研",
        "advisor"=>"关键时刻请更强的模型给意见",
        "fast"=>"快速模式",
        "output-style"=>"切换回复风格",
        "autocompact"=>"设置自动压缩的时机",
        "reload-skills"=>"重新读取技能",
        "reload-plugins"=>"重新加载插件",
        "skill-doctor"=>"找出占上下文又没用的技能",
        "fewer-permission-prompts"=>"减少权限询问",
        "insights"=>"生成使用情况报告",
        "recap"=>"一句话回顾本次会话",
        "import"=>"导入其他 AI 的配置",
        "update-config"=>"修改客户端配置",
        "debug"=>"打开调试日志排查问题",
        "run"=>"启动项目看效果",
        "rename"=>"给会话改名",
        "mcp"=>"管理工具服务",
        "plan"=>"先做计划再动手",
        "browser"=>"用浏览器完成任务",
        "grill-me"=>"让 AI 追问，把需求问清楚",
        "teamwork"=>"多个子代理一起做",
        "learn"=>"把经验记下来",
        _=>return None,
    })
}

fn cli(name:&str,zh:&str,en:&str)->Entry { Entry { name:name.into(),note:tr_owned(zh,en),run:Run::Cli } }
fn tr_owned(zh:&str,en:&str)->String { if crate::language::is_en() { en.into() } else { zh.into() } }

/// Codex 的后台接口不提供指令表。压缩和审查走它的原生接口，其余切到 CLI 执行。
fn codex()->Vec<Entry> {
    let mut all=vec![entry("compact","","Summarize the conversation to free context"),entry("review","","Review current changes and find issues")];
    all.extend([
        ("status","会话配置和用量","Session configuration and token usage"),
        ("init","为项目生成 AGENTS.md","Create an AGENTS.md file"),
        ("goal","设定目标，一直做到满足为止","Set a goal for a long-running task"),
        ("plan","切到计划模式","Switch to plan mode"),
        ("side","开一段旁支对话","Start a side conversation"),
        ("fork","复制会话另走一条路","Fork this chat"),
        ("agent","切换子代理","Switch between subagents"),
        ("mcp","管理工具服务","MCP servers and tools"),
        ("plugins","浏览插件","Browse plugins"),
        ("apps","管理应用连接","Manage apps"),
        ("hooks","管理生命周期钩子","Lifecycle hooks"),
        ("memories","设置记忆","Memory use and generation"),
        ("experimental","开关实验功能","Experimental features"),
        ("ps","查看后台终端","Background terminals"),
        ("debug-config","查看配置来自哪里","Config layers"),
    ].map(|(name,zh,en)|cli(name,zh,en)));
    all
}

/// 只在 Claude 的终端界面里有面板的指令。
fn claude_panels()->Vec<Entry> {
    [("config","全部设置","All settings"),("plugin","管理插件","Manage plugins"),("hooks","管理钩子","Manage hooks"),("memory","编辑记忆文件","Edit memory files"),
        ("mcp","管理工具服务","Manage MCP servers"),("rewind","回到之前的某一步","Rewind the conversation"),("login","切换登录账号","Sign in")].map(|(n,zh,en)|cli(n,zh,en)).into()
}

fn claude_commands(dir:&Path,hide:&[String])->Query<Vec<Entry>> {
    let off=hide.iter().map(|s|format!(r#"{}:"off""#,quote(s))).collect::<Vec<_>>().join(",");
    let settings=format!(r#"{{"disableAllHooks":true,"skillOverrides":{{{off}}}}}"#);
    let args=["-p","--input-format","stream-json","--output-format","stream-json","--verbose","--no-session-persistence","--settings",&settings];
    let reply=claude_control(dir,&args,"initialize")?;
    let panels=claude_panels();
    let mut all=reply.get("commands").arr().iter().filter_map(|c|{
        let name=c.get("name").str()?;
        (!skipped(name) && panels.iter().all(|p|p.name!=name)).then(||entry(name,c.get("argumentHint").str().unwrap_or(""),c.get("description").str().unwrap_or("")))
    }).collect::<Vec<_>>();
    if all.is_empty() { return Err(unavailable()) }
    // 有中文说明的都是客户端自带功能，排在用户技能前面。
    all.sort_by_key(|e|note(&e.name).is_none());
    all.extend(panels);
    Ok(all)
}

fn gemini_commands(dir:&Path,hide:&[String])->Query<Vec<Entry>> {
    let mut all=gemini_list(dir,hide,|c|{
        let name=c.get("name").str()?.trim_start_matches('/');
        (!skipped(name)).then(||entry(name,c.get("input").get("hint").str().unwrap_or(""),c.get("description").str().unwrap_or("")))
    })?;
    all.sort_by_key(|e|note(&e.name).is_none());
    Ok(all)
}

fn gemini_list<T>(dir:&Path,hide:&[String],pick:impl Fn(&Json)->Option<T>)->Query<Vec<T>> {
    let exe=client("Gemini").ok_or_else(unavailable)?;
    let folder=crate::profile::Profile::new(None,hide.to_vec(),"Gemini").gemini_folder().map(|p|p.display().to_string());
    let mut args=vec!["acp","--stdio","--disable-telemetry"];
    if let Some(dir)=&folder { args.extend(["--add-dir",dir]); }
    let hello=r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"deckline","version":"0.3.0"}}}"#;
    let open=format!(r#"{{"jsonrpc":"2.0","id":2,"method":"session/new","params":{{"cwd":{},"mcpServers":[]}}}}"#,quote(&dir.display().to_string()));
    // 没发过消息的会话不会留在 Gemini 的历史里。
    ask(&exe,dir,&args,hello,|j|{
        if j.get("id").num()==Some(1.) { return Step::Send(open.clone()) }
        let update=j.get("params").get("update");
        if update.get("sessionUpdate").str()!=Some("available_commands_update") { return Step::Wait }
        Step::Done(update.get("availableCommands").arr().iter().filter_map(&pick).collect())
    })
}

enum Step<T> { Wait,Send(String),Done(T) }

/// 按行问答。得到答案就结束客户端，最多等 25 秒。
fn ask<T>(exe:&Path,dir:&Path,args:&[&str],first:&str,mut step:impl FnMut(&Json)->Step<T>)->Query<T> {
    let mut cmd=Command::new(exe);
    cmd.args(args).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::guard::clear_session(&mut cmd);
    let (mut child,job)=crate::process::spawn_job(&mut cmd).map_err(|_|unavailable())?;
    let mut input=child.stdin.take().unwrap();
    let (tx,rx)=mpsc::sync_channel(64);
    let stdout=child.stdout.take().unwrap();
    thread::spawn(move ||for line in crate::process::lines(stdout) { if tx.send(line).is_err() { break } });
    let end=Instant::now()+Duration::from_secs(25);
    let mut talk=||{
        writeln!(input,"{first}").map_err(|_|unavailable())?;
        loop {
            let line=rx.recv_timeout(end.saturating_duration_since(Instant::now())).map_err(|e|if e==mpsc::RecvTimeoutError::Timeout { timeout() } else { unavailable() })?;
            let Some(j)=line.ok().and_then(|s|Json::parse(&s)) else { continue };
            match step(&j) { Step::Wait=>{} Step::Send(s)=>writeln!(input,"{s}").map_err(|_|unavailable())?,Step::Done(v)=>return Ok(v) }
        }
    };
    let result=talk();
    let _=child.kill();
    drop(job);
    let _=child.wait();
    result
}

/// 只发控制请求，不发送用户消息，不写对话记录，没有费用。
fn claude_control(dir:&Path,args:&[&str],subtype:&str)->Query<Json> {
    let exe=client("Claude").ok_or_else(unavailable)?;
    let request=format!(r#"{{"type":"control_request","request_id":"deckline-query","request":{{"subtype":"{subtype}"}}}}"#);
    ask(&exe,dir,args,&request,|j|answer(j).map_or(Step::Wait,|v|Step::Done(v.clone())))
}

fn answer(j:&Json)->Option<&Json> {
    let response=j.get("response");
    (j.get("type").str()==Some("control_response") && response.get("request_id").str()==Some("deckline-query") && response.get("subtype").str()==Some("success")).then(||response.get("response"))
}

/// Claude 开口之前就占掉的上下文：说明、工具、规则文件和技能各多少，技能还带着路径。和平时用的是同一套设置。
pub(in crate::window) fn claude_context(dir:&Path)->Query<Json> {
    let args=["-p","--input-format","stream-json","--output-format","stream-json","--verbose","--no-session-persistence","--settings",r#"{"disableAllHooks":true}"#];
    claude_control(dir,&args,"get_context_usage")
}

/// Codex 在这个目录里认得的技能，连同开着还是关着。
pub(in crate::window) fn codex_skills(dir:&Path)->Query<Json> {
    let exe=client("Codex").ok_or_else(unavailable)?;
    let hello=r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"deckline_workbench","version":"0.3.0"}}}"#;
    let list=format!(r#"{{"method":"initialized"}}{}{{"id":2,"method":"skills/list","params":{{"cwds":[{}]}}}}"#,'\n',quote(&dir.display().to_string()));
    ask(&exe,dir,&["app-server","--stdio"],hello,|j|match j.get("id").num() {
        Some(1.)=>Step::Send(list.clone()),
        Some(2.)=>Step::Done(j.get("result").clone()),
        _=>Step::Wait,
    })
}

/// Gemini 报告的技能名和原文介绍。它不给路径，由调用方按介绍对上硬盘上的文件。
pub(in crate::window) fn gemini_skills(dir:&Path)->Query<Vec<(String,String)>> { gemini_list(dir,&[],|c|Some((c.get("name").str()?.trim_start_matches('/').to_owned(),c.get("description").str().unwrap_or("").to_owned()))) }

/// 不加载项目设置和工具的 Claude 参数。
const BARE:[&str;14]=["-p","--strict-mcp-config","--disable-slash-commands","--setting-sources","","--input-format","stream-json",
    "--output-format","stream-json","--verbose","--safe-mode","--tools","","--no-session-persistence"];

/// 普通命令的输出。限制时间、进程树和输出量。
fn run(exe:&Path,dir:&Path,args:&[&str])->Query<String> {
    let mut cmd=Command::new(exe);
    cmd.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let (mut child,job)=crate::process::spawn_job(&mut cmd).map_err(|_|unavailable())?;
    let out=child.stdout.take().unwrap();
    let reader=thread::spawn(move ||{ let mut s=Vec::new(); out.take(1024*1024).read_to_end(&mut s).ok()?; Some(String::from_utf8_lossy(&s).into_owned()) });
    let start=Instant::now();
    let ok=loop {
        if let Some(status)=child.try_wait().map_err(|_|unavailable())? { break status.success() }
        if start.elapsed()>Duration::from_secs(25) {
            drop(job);
            let _=child.wait();
            return Err(timeout())
        }
        thread::sleep(Duration::from_millis(45));
    };
    drop(job);
    reader.join().ok().flatten().filter(|_|ok).ok_or_else(unavailable)
}

pub(in crate::window) fn client(agent:&str)->Option<PathBuf> {
    match agent {
        "Claude"=>crate::claude_exe::find(),
        "Codex"=>crate::codex::executable(),
        "Gemini"=>crate::gemini::acp::executable(),
        _=>None,
    }.filter(|p|p.is_absolute())
}

pub(in crate::window) fn installed(agent:&str)->Option<String> {
    run(&client(agent)?,&std::env::temp_dir(),&["--version"]).ok()?.split_whitespace().find(|v|v.matches('.').count()==2).map(str::to_owned)
}

pub(in crate::window) fn claude_models(refresh:bool)->Query<Vec<crate::codex::usage::Model>> {
    static CACHE:Mutex<Option<(Instant,Json)>>=Mutex::new(None);
    let mut cache=CACHE.lock().unwrap_or_else(|e|e.into_inner());
    let config=crate::claude::preferences();
    if !refresh && let Some((at,data))=&*cache && at.elapsed()<Duration::from_secs(300) { return Ok(crate::claude::catalog(data,&config)) }
    let args=["-p","--input-format","stream-json","--output-format","stream-json","--verbose","--no-session-persistence","--tools","","--strict-mcp-config","--setting-sources",""];
    let data=claude_control(&std::env::temp_dir(),&args,"initialize")?;
    let models=crate::claude::catalog(&data,&config);
    if models.is_empty() { return Err(tr("未能读取 Claude 型号，请刷新重试","Could not load Claude models. Refresh to retry.")) }
    *cache=Some((Instant::now(),data));
    Ok(models)
}

pub(in crate::window) fn claude_usage()->Option<crate::quota::Fetch> { claude_summary(&claude_control(&std::env::temp_dir(),&BARE,"get_usage").ok()?) }

fn claude_summary(data:&Json)->Option<crate::quota::Fetch> {
    if !data.get("rate_limits_available").bool() { return None }
    crate::quota::parse_value(data.get("rate_limits")).map(crate::quota::Fetch::Ok)
}

pub(in crate::window) fn gemini_usage()->Option<crate::quota::Fetch> {
    let exe=client("Gemini")?;
    gemini_summary(&Json::parse(run(&exe,exe.parent()?,&["usage","--json"]).ok()?.trim())?)
}

// 只取 Gemini 自身的周期，第三方模型池不计。
fn gemini_summary(doc:&Json)->Option<crate::quota::Fetch> {
    use crate::quota::{Fetch,Kind,Window};
    let windows=doc.get("command").get("data").get("groups").arr().iter().flat_map(|group|group.get("buckets").arr()).filter_map(|bucket|{
        let kind=match bucket.get("id").str()? { "gemini-5h"=>Kind::Session,"gemini-weekly"=>Kind::Week,_=>return None };
        let remaining=bucket.get("remaining_fraction").num().filter(|n|(0.0..=1.).contains(n))?;
        Some(Window { kind,pct:(1.-remaining)*100.,resets:bucket.get("reset_time").str().and_then(crate::clock::parse_iso) })
    }).collect::<Vec<_>>();
    (!windows.is_empty()).then_some(Fetch::Ok(windows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_commands_run_directly_unless_they_need_an_argument() {
        for (name,hint,run) in [("doctor","[prompt-audit [<path>]]",Run::Send),("compact","<optional custom instructions>",Run::Send),("batch","<instruction>",Run::Fill),
            ("goal","",Run::Fill),("my-skill","",Run::Send)] { assert_eq!(entry(name,hint,"about").run,run,"{name}"); }
        assert_eq!(entry("my-skill","","第一行\n第二行").note,"第一行");
        assert!(["clear","model","__internal"].into_iter().all(skipped) && !skipped("doctor"));
        assert!(codex().iter().any(|e|e.name=="compact" && e.run==Run::Send) && codex().iter().any(|e|e.name=="mcp" && e.run==Run::Cli));
    }

    #[test]
    fn quota_response_must_match_the_control_request() {
        let line=r#"{"type":"control_response","response":{"subtype":"success","request_id":"deckline-query","response":{"rate_limits_available":true,"rate_limits":{"five_hour":{"utilization":12.5}}}}}"#;
        let read=|s:&str|claude_summary(answer(&Json::parse(s).unwrap())?);
        assert_eq!(read(line).unwrap().window(&crate::quota::Kind::Session).unwrap().pct,12.5);
        assert!(read(&line.replace("deckline-query","other")).is_none());
        assert!(read(&line.replace("true","false")).is_none());
        let doc=Json::parse(r#"{"command":{"data":{"groups":[{"buckets":[{"id":"gemini-5h","remaining_fraction":0.375},{"id":"bad","remaining_fraction":2}]}]}}}"#).unwrap();
        let summary=gemini_summary(&doc).unwrap();
        assert_eq!(summary.window(&crate::quota::Kind::Session).unwrap().pct,62.5);
        assert!(summary.window(&crate::quota::Kind::Week).is_none());
    }

    #[test]
    #[ignore="本机已装的三家客户端，只问技能和上下文，没有费用"]
    fn installed_clients_report_their_skills_and_context() {
        let dir=std::env::current_dir().unwrap();
        thread::scope(|s|{
            s.spawn(||{
                let all=claude_context(&dir).unwrap();
                assert!(all.get("maxTokens").u64()>0 && !all.get("categories").arr().is_empty() && !all.get("skills").get("skillFrontmatter").arr().is_empty(),"{all:?}");
            });
            s.spawn(||{
                let all=codex_skills(&dir).unwrap();
                assert!(all.get("data").arr().iter().flat_map(|d|d.get("skills").arr()).any(|s|s.get("path").str().is_some()),"{all:?}");
            });
            s.spawn(||assert!(gemini_skills(&dir).unwrap().iter().any(|s|s.0=="compact")));
        });
    }

    #[test]
    #[ignore="本机已登录的 Claude 和 Gemini，只读取指令表和额度，没有费用"]
    fn installed_clients_list_their_own_commands() {
        let dir=std::env::current_dir().unwrap();
        thread::scope(|s|{
            s.spawn(||{
                let all=claude_commands(&dir,&["collab".into()]).unwrap();
                assert!(all.iter().any(|e|e.name=="doctor") && all.iter().all(|e|e.name!="collab"),"{all:?}");
                eprintln!("Claude {}",all.len());
            });
            s.spawn(||{
                let all=gemini_commands(&dir,&["collab".into()]).unwrap();
                assert!(all.iter().any(|e|e.name=="compact") && all.iter().all(|e|e.name!="collab"),"{all:?}");
                eprintln!("Gemini {:?}",all.iter().map(|e|(&e.name,&e.run)).collect::<Vec<_>>());
            });
            s.spawn(||assert!(claude_models(true).unwrap().len()>2));
            s.spawn(||assert!(claude_usage().is_some()));
            s.spawn(||assert!(gemini_usage().is_some()));
        });
    }
}
