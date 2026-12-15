//! 用协议字段判断结果。只有失败时才核对守卫的整行提示，避免读源码时误报拒绝。
use super::{History,Kind,Row,content};
use crate::json::Json;
use std::sync::{Arc,Mutex};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum State {
    Running, Passed, Failed, Declined, Stopped,
    #[default]
    Unknown,
}

pub type Stream = Arc<Mutex<String>>;

pub(super) enum Body {
    Item(Arc<Json>),
    Packed(Arc<super::pages::Page>),
}

#[derive(Default)]
pub struct Edits {
    pub paths:Vec<String>,
    pub lines:Option<(usize,usize)>,
}

pub struct Operation {
    pub id: String,
    pub agent:Option<AgentCall>,
    pub edits:Edits,
    pub title: String,
    pub state: State,
    // 只有能核对测试命令和退出码时，才在过程摘要中单列测试失败。
    pub test_failed:bool,
    pub(super) body: Body,
    pub stream: Stream,
}

pub struct AgentCall {
    pub role:String,
    pub workers:Vec<(String,State,String)>,
    pub control:bool,
}

fn states(j:&Json)->&Json {
    if matches!(j.get("agentsStates"),Json::Obj(_)) { j.get("agentsStates") } else { j.get("agents_states") }
}

fn collab(j:&Json)->AgentCall {
    let verb=match field(j,"tool") {
        "spawnAgent"=>"启动","sendInput"|"sendMessage"=>"发消息","wait"|"waitAgent"=>"等待","closeAgent"=>"关闭",
        "resumeAgent"=>"恢复","followupTask"=>"续问","interruptAgent"=>"中断","listAgents"=>"查看",s=>s,
    };
    let mut workers=Vec::new();
    let mut names=Vec::new();
    if let Json::Obj(states)=states(j) {
        for (id,state) in states {
            let status=match field(state,"status") {
                "failed"|"error"|"notFound"=>State::Failed,
                "completed"|"shutdown"|"closed"=>State::Passed,
                "interrupted"|"cancelled"=>State::Stopped,
                _ if verb=="关闭"=>State::Passed,
                _=>State::Running,
            };
            workers.push((id.clone(),status,field(state,"message").into()));
            if let Some(n)=state.get("agentNickname").str().or_else(||state.get("role").str()) { names.push(n); }
        }
    }
    for id in j.get("receiverThreadIds").arr().iter().chain(j.get("receiver_thread_ids").arr()).filter_map(Json::str) {
        if workers.iter().all(|(k,..)|k!=id) && matches!(verb,"启动"|"恢复"|"关闭"|"中断"|"等待") {
            let status=match verb {
                "关闭"=>State::Passed,"中断"=>State::Stopped,
                "等待" if !j.get("timedOut").bool() && !j.get("timed_out").bool() && !matches!(states(j),Json::Obj(_))=>State::Passed,
                _=>State::Running,
            };
            workers.push((id.into(),status,String::new()));
        }
    }
    let role=["agentRole","agent_role","role","agentNickname","agentType","agentPath"].iter().find_map(|k|j.get(k).str())
        .or_else(||names.first().copied()).or_else(||j.get("model").str()).unwrap_or("助手");
    let task=short(field(j,"prompt"));
    let role=if task.is_empty() { format!("{role} · {verb}") } else { format!("{role} · {task}") };
    AgentCall { role,workers,control:matches!(verb,"等待"|"关闭"|"中断"|"发消息"|"查看") }
}

fn field<'a>(v: &'a Json, key: &str) -> &'a str { v.get(key).str().unwrap_or("") }

fn short(s: &str) -> String {
    let mut chars = s.trim().chars();
    let text = chars.by_ref().take(96).map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    if chars.next().is_some() { text+"…" } else { text }
}

fn command(item: &Json) -> &str {
    let cmd = item.get("command");
    cmd.str().or_else(|| cmd.arr().last()?.str()).unwrap_or("")
}

fn actions(item: &Json) -> &[Json] {
    if item.get("commandActions").arr().is_empty() { item.get("parsed_cmd").arr() } else { item.get("commandActions").arr() }
}

fn output(item: &Json) -> &str {
    item.get("aggregatedOutput").str().unwrap_or_else(||field(item,"aggregated_output"))
}

fn guard_denial(line:&str)->bool {
    matches!(line,"Deckline 已拦截未授权的 Git 操作"|"Deckline: this Git operation was not approved"|"Deckline blocked this operation")
}

// Windows 的 commandActions 经常只有一条 unknown。只拆简单命令，组合脚本保留原样。
fn words(cmd: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    for c in cmd.chars() {
        if let Some(q) = quote {
            if c==q { quote=None } else { token.push(c); }
        } else if matches!(c, '"' | '\'') {
            quote=Some(c);
        } else if c.is_whitespace() || c==',' {
            if !token.is_empty() { result.push(std::mem::take(&mut token)); }
        } else if matches!(c,';'|'|'|'&'|'>'|'<'|'(' | ')') {
            return Vec::new()
        } else { token.push(c); }
    }
    if quote.is_some() { return Vec::new() }
    if !token.is_empty() { result.push(token); }
    result
}

fn classify(item: &Json,exit:Option<i64>) -> (String,bool) {
    let mut reads=Vec::new();
    let mut cmd = command(item);
    let specs = actions(item);
    if !specs.is_empty() && specs.iter().all(|a| field(a,"type")=="read") {
        for a in specs {
            let path = a.get("path").str().unwrap_or_else(||field(a,"name"));
            if !path.is_empty() { reads.push(path.to_owned()); }
        }
    } else if let [a] = specs {
        match field(a,"type") {
            "search" => return (format!("搜索  {}  {}",short(field(a,"query")),short(field(a,"path"))),false),
            "listFiles" | "list_files" => return (format!("列出文件  {}",short(field(a,"path"))),false),
            "unknown" => cmd = a.get("command").str().or_else(||a.get("cmd").str()).unwrap_or(cmd),
            _ => {}
        }
    }
    let args = words(cmd);
    if let Some((program,rest)) = args.split_first() {
        let exe = program.rsplit(['\\','/']).next().unwrap_or("").to_ascii_lowercase();
        let exe = exe.trim_end_matches(".exe");
        match exe {
            "get-content" | "cat" | "gc" | "type" if reads.is_empty() => {
                for s in rest {
                    match s.to_ascii_lowercase().as_str() {
                        "-literalpath"|"-path"|"-raw" => continue,
                        _ if s.starts_with('-') => break,
                        _ => reads.push(s.clone()),
                    }
                }
            }
            "get-childitem" | "ls" | "dir" => return (format!("列出文件  {}",short(&rest.join(" "))),false),
            "rg" | "grep" | "select-string" | "git" if exe!="git" || rest.first().is_some_and(|v| v=="grep") => {
                return (format!("搜索  {}",short(&rest.join(" "))),false)
            }
            _ if !cmd.trim().contains(['\n','\r']) && is_test(exe,rest,exit) => return (short(cmd),true),
            _ => {}
        }
    }
    if reads.is_empty() { (format!("执行  {}",short(cmd)),false) }
    else {
        reads.sort_unstable();
        reads.dedup();
        (read_title(reads.len(),&reads[0]),false)
    }
}

fn is_test(exe: &str, args: &[String],exit:Option<i64>) -> bool {
    if args.iter().any(|a| matches!(a.as_str(),"--no-run"|"--list"|"--help"|"-h"|"--version"|"--collect-only"|"--co"|"--listTests"|"-c"|"--dry-run")) { return false }
    match exe {
        "pytest" | "jest" | "vitest" => true,
        "python" | "python3" => {
            let args=match args { [flag,rest @ ..] if flag=="-B"=>rest, _=>args };
            if matches!(args,[m,t,..] if m=="-m" && matches!(t.as_str(),"pytest"|"unittest")) { return true }
            // 直接运行测试脚本时，断言失败返回 1，找不到脚本返回 2。后者归入普通命令失败。
            let [script]=args else { return false };
            let name=script.rsplit(['\\','/']).next().unwrap_or("");
            !script.starts_with('-') && matches!(exit,None|Some(0|1)) &&
                name.strip_suffix(".py").is_some_and(|s|s.starts_with("test_") || s.ends_with("_test"))
        }
        "cargo" | "go" | "dotnet" | "npm" | "pnpm" | "yarn" | "bun" => args.first().is_some_and(|a|a=="test"),
        _ => false,
    }
}

fn read_title(count: usize, first: &str) -> String {
    let first=first.rsplit(['\\','/']).next().unwrap_or(first);
    format!("读取 {count} 个文件  ·  {}{}",short(first),if count>1 { " 等" } else { "" })
}

struct Change<'a> {
    path: &'a str,
    kind: &'a str,
    moved: &'a str,
    diff: &'a str,
}

fn changes(j: &Json) -> Vec<Change<'_>> {
    let mut files = Vec::new();
    match j.get("changes") {
        Json::Arr(list) => for f in list {
            files.push(Change { path:field(f,"path"),kind:field(f.get("kind"),"type"),moved:field(f.get("kind"),"move_path"),diff:field(f,"diff") });
        },
        Json::Obj(map) => for (path,f) in map {
            files.push(Change { path,kind:field(f,"type"),moved:field(f,"move_path"),diff:f.get("unified_diff").str().unwrap_or_else(||field(f,"content")) });
        },
        _ => {}
    }
    files.sort_unstable_by_key(|f| f.path);
    files
}

impl Change<'_> {
    // 新增、删除给的是整份文件。更新才是统一差异格式，旧行号和新行号分别推进。
    fn lines(&self, mut visit: impl FnMut(Kind,Option<u32>,&str)) -> (usize,usize) {
        let (mut add,mut del) = (0,0);
        let (mut old,mut new) = (None,None);
        for (i,line) in self.diff.lines().enumerate() {
            let (kind,num) = match self.kind {
                "add" => (Kind::Add,Some(i as u32+1)),
                "delete" => (Kind::Remove,Some(i as u32+1)),
                _ if line.starts_with("@@ ") => {
                    let mut fields = line.split_whitespace().skip(1);
                    let mut start = |sign| fields.next()?.strip_prefix(sign)?.split(',').next()?.parse::<u32>().ok();
                    old = start('-');
                    new = start('+');
                    (Kind::Label,None)
                }
                _ if line.starts_with('+') && (new.is_some() || !line.starts_with("+++ ")) => (Kind::Add,new),
                _ if line.starts_with('-') && (old.is_some() || !line.starts_with("--- ")) => (Kind::Remove,old),
                _ if line.starts_with(' ') => (Kind::Code,new),
                _ => (Kind::Label,None),
            };
            if kind==Kind::Add { add+=1; }
            if kind==Kind::Remove { del+=1; }
            visit(kind,num,line);
            if matches!(kind,Kind::Remove|Kind::Code) { old = old.map(|n| n.saturating_add(1)); }
            if matches!(kind,Kind::Add|Kind::Code) { new = new.map(|n| n.saturating_add(1)); }
        }
        (add,del)
    }
}

fn location(log: &str) -> Option<String> {
    log.lines().flat_map(str::split_whitespace).find_map(|word| {
        let word = word.trim_matches(['\'','"',',','(',')',':']);
        let (file,rest) = word.split_once('.')?;
        let (_,line) = rest.split_once(':')?;
        if file.is_empty() || !line.as_bytes().first()?.is_ascii_digit() { return None }
        Some(short(word))
    })
}

fn test_counts(log: &str) -> Option<String> {
    let (mut passed,mut failed) = (0u64,0u64);
    let mut found = false;
    for line in log.lines().filter(|l| l.starts_with("test result: ")) {
        for part in line.split(';') {
            let mut words = part.split_whitespace().rev();
            let label = words.next();
            let Some(n) = words.next().and_then(|s|s.parse::<u64>().ok()) else { continue };
            match label {
                Some("passed") => passed=passed.saturating_add(n),
                Some("failed") => failed=failed.saturating_add(n),
                _ => continue,
            }
            found = true;
        }
    }
    found.then(||format!("通过 {passed}  失败 {failed}"))
}

impl Operation {
    pub fn local(id:&str,tool:&str,title:String,state:State,path:&str,output:&str)->Self {
        Self::with_patch(id,tool,title,state,path,output,"")
    }

    pub fn with_patch(id:&str,tool:&str,title:String,state:State,path:&str,output:&str,diff:&str)->Self {
        // Claude 和 Gemini 的守卫还会在同一行附上禁止重试的提示。
        let state=if state==State::Failed && output.lines().map(str::trim).any(|line|guard_denial(line) || matches!(line,
            "Deckline: this Git operation was not approved. Do not retry."|"Deckline blocked this operation. Do not retry or use alternative tools."
        )) { State::Declined } else { state };
        let input_field=match tool { "Bash"|"run_command"|"run_shell_command"=>"command","Grep"|"Glob"|"grep_search"|"find_by_name"=>"query",_=>"path" };
        let agent=matches!(tool,"Agent"|"Task"|"invoke_subagent"|"send_message"|"manage_subagents"|"run_workflow")
            .then(||{
                let mut workers=Vec::new();
                if matches!(tool,"invoke_subagent"|"manage_subagents"|"send_message") && let Some(v)=Json::parse(output) {
                    if let Some(child)=v.get("conversationId").str().or_else(||v.get("conversation_id").str()).filter(|s|!s.is_empty()) {
                        let status=match field(&v,"status") {
                            "failed"|"error"=>State::Failed,
                            "completed"|"closed"|"done"=>State::Passed,
                            _ if tool=="manage_subagents" && !field(&v,"result").is_empty()=>State::Passed,
                            _=>State::Running,
                        };
                        workers.push((child.into(),status,field(&v,"result").into()));
                    }
                }
                AgentCall { role:short(title.trim_start_matches("子代理 · ").trim_start_matches("启动   ")),workers,control:matches!(tool,"manage_subagents"|"send_message") }
            });
        let field=if agent.is_some() { "prompt" } else { input_field };
        let mut fields=std::collections::HashMap::from([(field.into(),Json::Str(path.into())),("stdout".into(),Json::Str(output.into()))]);
        let mut edits=Edits::default();
        if matches!(tool,"Edit"|"Write"|"edit_file"|"write_file"|"replace_file_content"|"multi_replace_file_content"|"write_to_file"|"replace") && !path.is_empty() {
            edits.paths.push(path.into());
            if !diff.is_empty() {
                let change=Change { path,kind:"update",moved:"",diff };
                edits.lines=Some(change.lines(|_,_,_|{}));
                let item=Json::Obj([("type".into(),Json::Str("update".into())),("unified_diff".into(),Json::Str(diff.into()))].into());
                fields.insert("changes".into(),Json::Obj([(path.into(),item)].into()));
            }
        }
        Self { id:id.to_owned(),agent,edits,title,state,test_failed:false,body:Body::Item(Arc::new(Json::Obj(fields))),stream:Default::default() }
    }

    // 在通信线程压缩完成事件，展开或复制时才在读取线程解压。
    pub fn pack(&mut self, line: &str) {
        if let Ok(size)=u32::try_from(line.len()) && line.len()>=8192
            && let Some(p)=super::pages::Page::compress(line,vec![size]) {
            self.body=Body::Packed(Arc::new(p));
        }
    }

    pub fn new(item: Arc<Json>, stream: Stream, complete: bool) -> Option<Self> {
        let j = &*item;
        let id = field(j,"id").to_owned();
        let exit = j.get("exitCode").num().or_else(||j.get("exit_code").num()).map(|n|n as i64);
        let kind = field(j,"type");
        let cmd = matches!(kind,"commandExecution"|"CommandExecution");
        let mut edits=Edits::default();
        let agent=matches!(kind,"collabAgentToolCall"|"CollabAgentToolCall").then(||collab(j));
        let (label,test) = match kind {
            _ if agent.is_some()=>(format!("子代理 · {}",agent.as_ref().unwrap().role),false),
            "commandExecution" | "CommandExecution" => classify(j,exit),
            "fileChange" | "FileChange" => {
                let files = changes(j);
                let (mut add,mut del) = (0,0);
                for f in &files {
                    let (a,d) = f.lines(|_,_,_|{});
                    add+=a;
                    del+=d;
                }
                edits.paths=files.iter().map(|f|f.path.to_owned()).collect();
                edits.lines=Some((add,del));
                let path = files.first().map_or("",|f| f.path.rsplit(['\\','/']).next().unwrap_or(""));
                (format!("文件改动  {} 个  +{add}  −{del}  {}",files.len(),short(path)),false)
            }
            "mcpToolCall" | "McpToolCall" | "dynamicToolCall" | "DynamicToolCall" =>
                (format!("工具  {}  {}",short(field(j,"server")),short(field(j,"tool"))),false),
            "webSearch" | "Extension" if kind=="webSearch" || field(j,"kind")=="web_search" =>
                (format!("网页搜索  {}",short(field(j,"query"))),false),
            "imageView" | "ImageView" => (format!("查看图片  {}",short(field(j,"path"))),false),
            _ => return None,
        };
        if id.is_empty() { return None }
        let tool_error=j.get("success")==&Json::Bool(false) || j.get("result").get("isError").bool() || !matches!(j.get("error"),Json::Null);
        let status=field(j,"status");
        let nonzero=exit.is_some_and(|n|n!=0);
        let test_failed=complete && test && !tool_error && matches!(status,"completed"|"failed") && nonzero;
        let state = match status {
            _ if cmd && (nonzero || status=="failed") && (exit==Some(126) ||
                field(j,"stderr").lines().chain(output(j).lines()).map(str::trim).any(guard_denial)) => State::Declined,
            "declined" => State::Declined,
            "interrupted" | "cancelled" => State::Stopped,
            "failed" => State::Failed,
            _ if nonzero || tool_error => State::Failed,
            _ if !complete => State::Running,
            "" if matches!(kind,"imageView"|"ImageView"|"webSearch"|"Extension") => State::Passed,
            "completed" if !cmd || exit==Some(0) => State::Passed,
            _ => State::Unknown,
        };
        let status = match state {
            State::Running => "运行中",
            State::Passed if test => "测试通过",
            State::Passed => "完成",
            State::Failed if test_failed => "测试失败",
            State::Failed => "失败",
            State::Declined => "已拒绝",
            State::Stopped => "已停止",
            State::Unknown => "结果未知",
        };
        let mut title = format!("{status}    {label}");
        title+=&metrics(j);
        if complete && (test || state==State::Failed) {
            let live = stream.lock().ok();
            let log = best_log(item.as_ref(),live.as_deref());
            if test && let Some(summary) = test_counts(log) { title+=&format!("   ·   {summary}"); }
            if state==State::Failed && let Some(at) = location(log).or_else(||location(field(j,"stderr"))) { title+=&format!("\n{at}"); }
        }
        Some(Self { id,agent,edits,title,state,test_failed,body:Body::Item(item),stream })
    }
}

#[cfg(test)]
#[test]
fn missing_status_does_not_hide_pending_or_failed_operations() {
    let check=|kind:&str,fields:&str,complete:bool|{
        let raw=format!(r#"{{"id":"t","type":"{kind}"{fields}}}"#);
        Operation::new(Json::parse(&raw).unwrap().into(),Default::default(),complete).unwrap().state
    };
    assert_eq!(check("imageView","",false),State::Running);
    assert_eq!(check("webSearch",r#","exitCode":1"#,true),State::Failed);
    assert_eq!(check("ImageView",r#","error":"读取失败""#,true),State::Failed);
    for kind in ["collabAgentToolCall","fileChange","mcpToolCall","commandExecution"] {
        assert_eq!(check(kind,"",true),State::Unknown,"{kind}");
    }
}

#[cfg(test)]
#[test]
fn git_guard_requires_failure_and_an_exact_line_or_exit_126() {
    let command=|fields:&str|{
        let raw=format!(r#"{{"id":"t","type":"commandExecution",{fields}}}"#);
        Operation::new(Json::parse(&raw).unwrap().into(),Default::default(),true).unwrap().state
    };
    let local=|log:&str|Operation::with_patch("t","Bash","检查".into(),State::Failed,"",log,"").state;
    assert_eq!(command(r#""status":"completed","exitCode":0,"aggregatedOutput":"eprintln!(\"Deckline 已拦截未授权的 Git 操作\");""#),State::Passed);
    assert_eq!(command(r#""status":"failed","exitCode":126"#),State::Declined);
    for message in ["Deckline 已拦截未授权的 Git 操作","Deckline: this Git operation was not approved","Deckline blocked this operation"] {
        assert_eq!(command(&format!(r#""status":"failed","stderr":"log\n  {message}  \r\n""#)),State::Declined);
        assert_eq!(command(&format!(r#""status":"completed","exitCode":1,"aggregatedOutput":"{message}""#)),State::Declined);
        assert_eq!(command(&format!(r#""status":"failed","stderr":"src.rs:20: {message}""#)),State::Failed);
        assert_eq!(local(&format!("log\n  {message}  \r\n")),State::Declined);
        assert_eq!(local(&format!("eprintln!(\"{message}\");")),State::Failed);
    }
}

#[cfg(test)]
#[test]
fn test_exit_requires_a_finished_test_and_no_tool_error() {
    let check=|cmd:&str,status:&str,fields:&str,complete:bool|{
        let raw=format!(r#"{{"id":"t","type":"commandExecution","command":"{cmd}","status":"{status}",{fields}}}"#);
        Operation::new(Json::parse(&raw).unwrap().into(),Default::default(),complete).unwrap().test_failed
    };
    let exit=r#""exitCode":1"#;
    for cmd in ["cargo test","pytest -q","python -m unittest","npm test","python -B test_add.py","python3 tests/add_test.py","python -B -m pytest"] {
        assert!(check(cmd,"completed",exit,true));
        assert!(check(cmd,"failed",exit,true));
    }
    for cmd in ["cargo test --no-run","pytest --collect-only","cargo test && cargo build","cargo build","python -B add.py","python tool.py test_add.py",r"cargo test\ncargo build"] {
        assert!(!check(cmd,"failed",exit,true));
    }
    assert!(!check("python -B test_add.py","failed",r#""exitCode":2"#,true));
    for status in ["declined","interrupted","cancelled","unknown"] {
        assert!(!check("cargo test",status,exit,true));
    }
    for fields in [r#""exitCode":null"#,r#""exitCode":0"#,r#""exitCode":1,"error":"启动失败""#,r#""exitCode":1,"result":{"isError":true}"#] {
        assert!(!check("cargo test","failed",fields,true));
    }
    assert!(!check("cargo test","failed",exit,false));
    assert!(!Operation::local("t","Bash","测试失败".into(),State::Failed,"cargo test","exit code 1").test_failed);
}

fn metrics(j: &Json) -> String {
    let mut text=String::new();
    let duration=j.get("duration");
    let ms=j.get("durationMs").num().or_else(|| Some(duration.get("secs").num()?*1000.+duration.get("nanos").u64() as f64/1e6));
    if let Some(ms)=ms {
        if ms<1000. { text+=&format!("  ·  {ms:.0} 毫秒"); }
        else { text+=&format!("  ·  {:.2} 秒",ms/1000.); }
    }
    if let Some(n)=j.get("exitCode").num().or_else(||j.get("exit_code").num()) { text+=&format!("  ·  退出码 {n}"); }
    text
}

fn best_log<'a>(item: &'a Json, stream: Option<&'a String>) -> &'a str {
    let log=output(item);
    stream.filter(|s|s.len()>log.len()).map_or(log,String::as_str)
}

// 只展开工具公开的参数和结构化输出，不复制整个协议事件。
fn argument_text(v:&Json)->String {
    use crate::json::quote;
    match v {
        Json::Null=>"null".into(),
        Json::Bool(b)=>b.to_string(),
        Json::Num(n)=>n.to_string(),
        Json::Str(s)=>quote(s),
        Json::Arr(a)=>format!("[{}]",a.iter().map(argument_text).collect::<Vec<_>>().join(", ")),
        Json::Obj(map)=>{
            let mut fields=map.iter().map(|(k,v)|format!("{}: {}",quote(k),argument_text(v))).collect::<Vec<_>>();
            fields.sort_unstable();
            format!("{{{}}}",fields.join(", "))
        }
    }
}

pub(super) fn details(item: &Json, stream: Option<&Stream>) -> Vec<Row> {
    let mut h = History::default();
    let cmd = command(item);
    if let Some(task)=item.get("prompt").str().filter(|s|!s.is_empty()) {
        h.line(Kind::Label,"委派任务");
        for line in task.lines() { h.line(Kind::Text,line); }
    }
    if let Json::Obj(states)=states(item) {
        for (id,state) in states {
            h.line(Kind::Label,&format!("子代理 · {id} · {}",field(state,"status")));
            for line in field(state,"message").lines() { h.line(Kind::Output,line); }
        }
    }
    for (key,label) in [("query","搜索"),("path","文件"),("server","服务"),("tool","工具")] {
        let value=field(item,key);
        if !value.is_empty() { h.line(Kind::Label,label); h.line(Kind::Output,value); }
    }
    for (v,label) in [(item.get("arguments"),"工具参数"),(item.get("result").get("structuredContent"),"结构化输出")] {
        if matches!(v,Json::Null) { continue }
        h.line(Kind::Label,label);
        let text=v.str().map(str::to_owned).unwrap_or_else(||argument_text(v));
        for line in text.lines() { h.line(Kind::Code,line); }
    }

    if !cmd.is_empty() {
        h.line(Kind::Label,&format!("执行命令{}",metrics(item)));
        if let [exe,args @ ..,_] = item.get("command").arr() {
            let parts=std::iter::once(exe).chain(args).filter_map(Json::str).collect::<Vec<_>>();
            h.line(Kind::Output,&parts.join(" "));
        }
        for line in cmd.lines() { h.line(Kind::Code,line); }
        let cwd = field(item,"cwd");
        if !cwd.is_empty() { h.line(Kind::Label,cwd); }
        for action in actions(item) {
            let path = field(action,"path");
            if !path.is_empty() { h.line(Kind::Output,path); }
        }
    }
    for f in changes(item) {
        let (a,d) = f.lines(|_,_,_|{});
        let moved = if f.moved.is_empty() { String::new() } else { format!(" → {}",f.moved) };
        let action=match f.kind {
            "add" => "新增",
            "delete" => "删除",
            "update" if !f.moved.is_empty() => "移动",
            "update" => "修改",
            _ => "未知改动",
        };
        h.line(Kind::Label,&format!("{action}    {}{moved}    +{a}  −{d}",f.path));
        if f.diff.is_empty() && matches!(f.kind,"add"|"delete") { h.line(Kind::Output,"〔空文件〕"); }
        f.lines(|kind,number,line| {
            let start = h.rows.len();
            h.line(kind,line);
            h.rows[start].number = number;
        });
    }
    let live = stream.and_then(|s|s.lock().ok().map(|v|v.clone()));
    let log = best_log(item,live.as_ref());
    for text in [log,field(item,"stdout"),field(item,"stderr"),field(item.get("error"),"message"),
        &content(item.get("result").get("content"),false),&content(item.get("contentItems"),false)] {
        if text.is_empty() { continue }
        h.push(Kind::Label,"原始输出");
        for line in text.lines() { h.line(Kind::Output,line); }
    }
    if h.rows.is_empty() { h.line(Kind::Label,"没有文字输出"); }
    h.rows
}
