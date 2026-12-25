//! 用协议字段判断结果。只有失败时才核对守卫的整行提示，避免读源码时误报拒绝。
use crate::{block::Block,protocol::Line as Kind};
use crate::json::Json;

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum State {
    Running, Passed, Failed, Declined, Stopped,
    #[default]
    Unknown,
}

pub(super) enum Body {
    Item(Json),
    Packed(Block),
}

#[derive(Default)]
pub struct Edits {
    pub paths:Vec<String>,
    pub lines:Option<(usize,usize)>,
}

/// 工具的真实类别，来自服务给出的条目类型、命令解析结果或工具名，不按显示标题猜。
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Activity { #[default] Command, Test, Read, Edit, Search, List, Web, Agent, Tool }

impl Activity {
    /// Claude、Gemini、Antigravity 的工具名。
    pub fn of_tool(tool:&str)->Self {
        match tool {
            "Read"|"read_file"|"read_many_files"|"view_file"|"NotebookRead"=>Self::Read,
            "Edit"|"Write"|"MultiEdit"|"NotebookEdit"|"edit_file"|"write_file"|"replace_file_content"|"multi_replace_file_content"|"write_to_file"|"replace"=>Self::Edit,
            "Grep"|"Glob"|"grep_search"|"find_by_name"|"search_file_content"|"glob"|"codebase_search"=>Self::Search,
            "LS"|"list_directory"|"list_dir"=>Self::List,
            "Bash"|"run_command"|"run_shell_command"|"PowerShell"=>Self::Command,
            "WebFetch"|"WebSearch"|"web_fetch"|"google_web_search"|"read_url_content"|"search_web"=>Self::Web,
            "Agent"|"Task"|"invoke_subagent"|"send_message"|"manage_subagents"|"run_workflow"=>Self::Agent,
            _=>Self::Tool,
        }
    }
}

pub struct Operation {
    pub id: String,
    /// 工具真实类别与对象。
    pub activity: (Activity,String),
    pub agent:Option<AgentCall>,
    pub edits:Edits,
    pub title: String,
    pub state: State,
    // 只有能核对测试命令和退出码时，才在过程摘要中单列测试失败。
    pub test_failed:bool,
    pub(super) body: Body,
    pub(crate) aggregate_bytes:usize,
    pub(crate) summary:Option<Summary>,
}

// 只有前端知道增量是否比最终回执完整。保留重算摘要所需的小字段。
pub(crate) struct Summary {
    pub(crate) start:usize,
    pub(crate) test:bool,
    pub(crate) stderr:Option<String>,
}

pub struct AgentCall {
    pub role:String,
    pub workers:Vec<(String,State,String)>,
    pub control:bool,
}

pub(crate) fn states(j:&Json)->&Json {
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

pub(crate) fn field<'a>(v: &'a Json, key: &str) -> &'a str { v.get(key).str().unwrap_or("") }

fn short(s: &str) -> String {
    let mut chars = s.trim().chars();
    let text = chars.by_ref().take(96).map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    if chars.next().is_some() { text+"…" } else { text }
}

pub(crate) fn command(item: &Json) -> &str {
    let cmd = item.get("command");
    cmd.str().or_else(|| cmd.arr().last()?.str()).unwrap_or("")
}

pub(crate) fn actions(item: &Json) -> &[Json] {
    if item.get("commandActions").arr().is_empty() { item.get("parsed_cmd").arr() } else { item.get("commandActions").arr() }
}

fn output(item: &Json) -> &str {
    item.get("aggregatedOutput").str().unwrap_or_else(||field(item,"aggregated_output"))
}

fn guard_denial(line:&str)->bool {
    use crate::guard::Decision;
    let message=line.trim_end_matches(" 本次 Git 操作未执行。").trim_end_matches(" Git was not started.");
    if [Decision::Denied,Decision::TimedOut,Decision::Changed,Decision::WindowFailed].iter().any(|d|d.reasons().contains(&message)) { return true }
    matches!(line,"Deckline 已拦截未授权的 Git 操作"|"Deckline: this Git operation was not approved"|"Deckline blocked this operation")
}

// Windows 的 commandActions 经常只有一条 unknown。只拆简单命令，组合脚本保留原样。
fn words(cmd: &str) -> Vec<String> {
    if cmd.trim().contains(['\n','\r']) { return Vec::new() }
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

// 跳过缺失的展示字段，保留查询、路径和命令内部的原始间距。
fn tool_label(action:&str,fields:&[&str])->String {
    let mut text=action.to_owned();
    for field in fields {
        let value=short(field);
        if !value.is_empty() { text.push(' '); text.push_str(&value); }
    }
    text
}

// 分类和用量统计使用同一套读文件参数。选项的值不是第二个文件。
fn read_arguments(args:&[String])->Vec<String> {
    let mut paths=Vec::new();
    let mut rest=args.iter();
    while let Some(arg)=rest.next() {
        let (flag,value)=arg.split_once(':').map_or((arg.as_str(),None),|(k,v)|(k,Some(v).filter(|v|!v.is_empty())));
        match flag.to_ascii_lowercase().as_str() {
            "-literalpath"|"-path"=>if let Some(path)=value { paths.push(path.to_owned()); }
            "-raw"|"-force"|"-wait"|"-asbytestream"|"-n"|"--number"|"-b"|"--number-nonblank"=>{}
            "-encoding"|"-totalcount"|"-first"|"-head"|"-tail"|"-last"|"-readcount"|"-delimiter"|"-erroraction"|"-ea"=>if value.is_none() { rest.next(); }
            "--"=>{ paths.extend(rest.cloned()); break }
            _ if arg.starts_with('-')=>break,
            _=>paths.push(arg.clone()),
        }
    }
    paths
}

fn classify(item: &Json,exit:Option<i64>) -> (String,bool,(Activity,String)) {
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
            "search" => return (tool_label("搜索",&[field(a,"query"),field(a,"path")]),false,(Activity::Search,short(field(a,"query")))),
            "listFiles" | "list_files" => return (tool_label("列出文件",&[field(a,"path")]),false,(Activity::List,short(field(a,"path")))),
            "unknown" => cmd = a.get("command").str().or_else(||a.get("cmd").str()).unwrap_or(cmd),
            _ => {}
        }
    }
    let args = words(cmd);
    if let Some((program,rest)) = args.split_first() {
        let exe = program.rsplit(['\\','/']).next().unwrap_or("").to_ascii_lowercase();
        let exe = exe.trim_end_matches(".exe");
        match exe {
            "get-content" | "cat" | "gc" | "type" if reads.is_empty() => reads=read_arguments(rest),
            "get-childitem" | "ls" | "dir" => return (tool_label("列出文件",&[&rest.join(" ")]),false,(Activity::List,short(&rest.join(" ")))),
            "rg" | "grep" | "select-string" | "git" if exe!="git" || rest.first().is_some_and(|v| v=="grep") => {
                return (tool_label("搜索",&[&rest.join(" ")]),false,(Activity::Search,short(&rest.join(" "))))
            }
            _ if !cmd.trim().contains(['\n','\r']) && is_test(exe,rest,exit) => return (short(cmd),true,(Activity::Test,String::new())),
            _ => {}
        }
    }
    if reads.is_empty() { (tool_label("执行",&[cmd]),false,(Activity::Command,String::new())) }
    else {
        reads.sort_unstable();
        reads.dedup();
        let file=short(reads[0].rsplit(['\\','/']).next().unwrap_or(&reads[0]));
        (read_title(reads.len(),&reads[0]),false,(Activity::Read,file))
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
    format!("读取 {count} 个文件 · {}{}",short(first),if count>1 { " 等" } else { "" })
}

pub(crate) struct Change<'a> {
    pub(crate) path: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) moved: &'a str,
    pub(crate) diff: &'a str,
}

pub(crate) fn changes(j: &Json) -> Vec<Change<'_>> {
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
    pub(crate) fn lines(&self, mut visit: impl FnMut(Kind,Option<u32>,&str)) -> (usize,usize) {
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
    found.then(||format!("通过 {passed} 失败 {failed}"))
}

impl Operation {
    // 只使用工具的结构化读取路径或单条明确的读文件命令。输出里的路径举例不算加载。
    pub(crate) fn read_summary(&self)->(Vec<String>,usize) {
        if self.state!=State::Passed { return (vec![],self.aggregate_bytes) }
        let decoded;
        let j=match &self.body {
            Body::Item(j)=>j,
            Body::Packed(b)=>{
                if self.activity.0!=Activity::Read { return (vec![],self.aggregate_bytes) }
                let Some(record)=b.unpack().and_then(|s|Json::parse(&s)) else { return (vec![],self.aggregate_bytes) };
                decoded=record;
                decoded.get("params").get("item")
            }
        };
        let size=self.aggregate_bytes.max(field(j,"stdout").len());
        let mut paths:Vec<String>=actions(j).iter().filter(|v|field(v,"type")=="read")
            .filter_map(|v|v.get("path").str().or_else(||v.get("name").str()).map(str::to_owned)).collect();
        if self.activity.0==Activity::Read && let Some(path)=j.get("path").str().filter(|s|!s.is_empty()) {
            paths.push(path.into());
        }
        if paths.is_empty() && matches!(self.activity.0,Activity::Read|Activity::Command) {
            let cmd=match actions(j) {
                [a] if field(a,"type")=="unknown"=>a.get("command").str().or_else(||a.get("cmd").str()).unwrap_or_else(||command(j)),
                _=>command(j),
            };
            let args=words(cmd);
            if let Some((exe,rest))=args.split_first() {
                let exe=exe.rsplit(['\\','/']).next().unwrap_or("").to_ascii_lowercase();
                if matches!(exe.trim_end_matches(".exe"),"cat"|"type"|"get-content"|"gc") {
                    paths=read_arguments(rest);
                }
            }
        }
        (paths,size)
    }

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
        let kind=Activity::of_tool(tool);
        let target=match kind {
            Activity::Read|Activity::Edit=>short(path.rsplit(['\\','/']).next().unwrap_or(path)),
            Activity::Command|Activity::Test=>String::new(),
            Activity::Tool=>short(tool),
            _=>short(path),
        };
        Self { id:id.to_owned(),activity:(kind,target),agent,edits,title,state,test_failed:false,body:Body::Item(Json::Obj(fields)),aggregate_bytes:0,summary:None }
    }

    // 在通信线程压缩完成事件，展开或复制时才在读取线程解压。
    pub fn pack(&mut self, line: &str) {
        if self.state==State::Declined { return }
        if let Ok(size)=u32::try_from(line.len()) && line.len()>=8192
            && let Some(p)=Block::compress(line,vec![size]) {
            self.body=Body::Packed(p);
        }
    }

    pub fn new(item: Json, complete: bool) -> Option<Self> { Self::streamed(item,complete,"") }

    /// `tail` 是结束前分段送来的最后一截输出。结束事件里常常不带输出，Git 有没有执行只写在这一截里。
    pub fn streamed(item: Json, complete: bool, tail: &str) -> Option<Self> {
        let j = &item;
        let id = field(j,"id").to_owned();
        let exit = j.get("exitCode").num().or_else(||j.get("exit_code").num()).map(|n|n as i64);
        let kind = field(j,"type");
        let cmd = matches!(kind,"commandExecution"|"CommandExecution");
        let mut edits=Edits::default();
        let agent=matches!(kind,"collabAgentToolCall"|"CollabAgentToolCall").then(||collab(j));
        let (label,test,activity) = match kind {
            _ if agent.is_some()=>(format!("子代理 · {}",agent.as_ref().unwrap().role),false,(Activity::Agent,agent.as_ref().unwrap().role.clone())),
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
                (tool_label(&format!("文件改动 {} 个 +{add} −{del}",files.len()),&[path]),false,(Activity::Edit,short(path)))
            }
            "mcpToolCall" | "McpToolCall" | "dynamicToolCall" | "DynamicToolCall" =>
                (tool_label("工具",&[field(j,"server"),field(j,"tool")]),false,(Activity::Tool,short(field(j,"tool")))),
            "webSearch" | "Extension" if kind=="webSearch" || field(j,"kind")=="web_search" =>
                (tool_label("网页搜索",&[field(j,"query")]),false,(Activity::Web,short(field(j,"query")))),
            "imageView" | "ImageView" => (tool_label("查看图片",&[field(j,"path")]),false,(Activity::Read,short(field(j,"path").rsplit(['\\','/']).next().unwrap_or("")))),
            _ => return None,
        };
        if id.is_empty() { return None }
        let tool_error=j.get("success")==&Json::Bool(false) || j.get("result").get("isError").bool() || !matches!(j.get("error"),Json::Null);
        let status=field(j,"status");
        let nonzero=exit.is_some_and(|n|n!=0);
        let test_failed=complete && test && !tool_error && matches!(status,"completed"|"failed") && nonzero;
        let lines=||field(j,"stderr").lines().chain(output(j).lines()).chain(tail.lines()).map(str::trim);
        let state = match status {
            _ if cmd && (nonzero || status=="failed") && lines().any(guard_denial) => State::Declined,
            _ if cmd && exit==Some(125) && lines().any(|s|crate::guard::UNKNOWN.iter().any(|text|s.starts_with(text)))=>State::Unknown,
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
        let mut title = if state==State::Declined && cmd {
            lines().find(|s|guard_denial(s)).unwrap_or(crate::language::tr("本次操作已拒绝，未执行","This action was declined. Not run")).to_string()
        } else { format!("{status} · {label}") };
        title+=&metrics(j);
        let summary=(complete && (test || state==State::Failed)).then(||Summary {
            start:title.len(),test,stderr:location(field(j,"stderr")),
        });
        let aggregate_bytes=output(j).len();
        Self::summarize(&mut title,state,summary.as_ref(),output(j));
        Some(Self { id,activity,agent,edits,title,state,test_failed,body:Body::Item(item),aggregate_bytes,summary })
    }

    fn summarize(title:&mut String,state:State,summary:Option<&Summary>,log:&str) {
        let Some(meta)=summary else { return };
        title.truncate(meta.start);
        if meta.test && let Some(counts)=test_counts(log) { *title+=&format!(" · {counts}"); }
        if state==State::Failed && let Some(at)=location(log).or_else(||meta.stderr.clone()) { *title+=&format!("\n{at}"); }
    }

    pub fn use_output(&mut self,log:&str)->bool {
        if log.len()<=self.aggregate_bytes { return false }
        Self::summarize(&mut self.title,self.state,self.summary.as_ref(),log);
        true
    }
}

#[cfg(test)]
#[test]
fn tool_summaries_skip_absent_fields_and_preserve_content_spacing() {
    let item=Json::parse(r#"{"type":"dynamicToolCall","id":"a","tool":"sample","status":"completed","durationMs":125}"#).unwrap();
    assert_eq!(Operation::new(item,true).unwrap().title,"完成 · 工具 sample · 125 毫秒");
    let item=Json::parse(r#"{"type":"commandExecution","id":"b","command":"echo  keep","status":"completed","exitCode":0,"durationMs":1234}"#).unwrap();
    assert_eq!(Operation::new(item,true).unwrap().title,"完成 · 执行 echo  keep · 1.23 秒 · 退出码 0");
}

#[cfg(test)]
#[test]
fn english_step_titles_leave_commands_and_paths_alone() {
    let titles=[
        ("完成 · 执行 echo  完成 · 1.23 秒 · 退出码 0","Done · Run echo  完成 · 1.23 s · exit 0"),
        ("运行中 · 读取 1 个文件 · split.py","Running · Read 1 file · split.py"),
        ("完成 · 读取 3 个文件 · split.py 等 · 640 毫秒 · 退出码 0","Done · Read 3 files · split.py and more · 640 ms · exit 0"),
        ("完成 · 文件改动 2 个 +5 −1 split.py","Done · Edit 2 files +5 −1 split.py"),
        ("测试通过 · python -m unittest · 1.00 秒 · 退出码 0 · 通过 3 失败 0","Tests passed · python -m unittest · 1.00 s · exit 0 · 3 passed, 0 failed"),
        ("失败 · 搜索 round( src · 退出码 2\nsrc/a.rs:3","Failed · Search round( src · exit 2\nsrc/a.rs:3"),
        ("运行命令 · echo 失败 · 3 秒","Run · echo 失败 · 3 秒"),
        ("读取文件 split.py · 已完成","Read split.py · Done"),
        ("子代理 · 启动 检查 · 已取消","Subagent · start 检查 · Canceled"),
        ("已拒绝 · 未执行","Declined · Not run"),
        ("Codex #4 · 第 1 份 · Returned","Codex #4 · Reply 1 · Returned"),
        ("第1次检查","第1次检查"),
    ];
    for (zh,_) in titles { assert_eq!(shown(zh),zh); }
    crate::language::set(true);
    for (zh,en) in titles { assert_eq!(shown(zh),en); }
}

#[cfg(test)]
#[test]
fn missing_status_does_not_hide_pending_or_failed_operations() {
    let check=|kind:&str,fields:&str,complete:bool|{
        let raw=format!(r#"{{"id":"t","type":"{kind}"{fields}}}"#);
        Operation::new(Json::parse(&raw).unwrap(),complete).unwrap().state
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
fn git_guard_requires_an_explicit_denial_not_exit_126_alone() {
    let command=|fields:&str|{
        let raw=format!(r#"{{"id":"t","type":"commandExecution",{fields}}}"#);
        Operation::new(Json::parse(&raw).unwrap(),true).unwrap().state
    };
    let local=|log:&str|Operation::with_patch("t","Bash","检查".into(),State::Failed,"",log,"").state;
    assert_eq!(command(r#""status":"completed","exitCode":0,"aggregatedOutput":"eprintln!(\"Deckline 已拦截未授权的 Git 操作\");""#),State::Passed);
    assert_eq!(command(r#""status":"failed","exitCode":126"#),State::Failed);
    assert_eq!(command(r#""status":"failed","exitCode":126,"stderr":"Deckline 用户拒绝了本次 Git 操作，请勿重试""#),State::Declined);
    // 已经启动、不知道成没成，两种语言都要停下来等人核对。
    for message in crate::guard::UNKNOWN { assert_eq!(command(&format!(r#""status":"failed","exitCode":125,"stderr":"{message}""#)),State::Unknown); }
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
        Operation::new(Json::parse(&raw).unwrap(),complete).unwrap().test_failed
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

/// 英文界面里的步骤标题。存下的记录一直是中文，只在显示时换，命令、路径和查询原样。
pub(crate) fn shown(title:&str)->std::borrow::Cow<'_,str> {
    const STATES:&[(&str,&str)]=&[("运行中","Running"),("完成","Done"),("已完成","Done"),("测试通过","Tests passed"),("测试失败","Tests failed"),("失败","Failed"),("拒绝","Declined"),("已拒绝","Declined"),
        ("已停止","Stopped"),("已取消","Canceled"),("结果未知","Unknown result"),("结果未知，请先核对","Unknown result. Check it first"),("待核对","Check the result"),("结果待核对","Check the result"),("只读已拦截","Blocked, read-only"),
        ("未见返回","No result yet"),("未见对应操作","No matching action")];
    const VERBS:&[(&str,&str)]=&[("读取文件","Read"),("修改文件","Edit"),("写入文件","Write"),("查找文件","Find files"),("列出文件","List files"),("查看目录","List folder"),("查看图片","View image"),
        ("搜索内容","Search"),("搜索","Search"),("搜索网页","Web search"),("网页搜索","Web search"),("访问网页","Open page"),("运行命令","Run"),("执行","Run"),("未执行","Not run"),
        ("使用技能","Use skill"),("查找工具","Find tools"),("工具","Tool"),("工具调用","Tool call"),("子代理","Subagent"),("提问","Question"),("先做计划","Plan first"),("提交计划","Submit plan"),
        ("执行命令","Run command"),("网页查询","Web lookup"),("执行工具","Run tool"),("等待运行结果","Wait for the result"),("工具输出","Tool output")];
    const WORKERS:&[(&str,&str)]=&[("启动","start"),("发消息","message"),("管理","manage"),("工作流","workflow"),("通用","general"),("助手","helper")];
    if !crate::language::is_en() { return title.into() }
    // 只认整个词，或者词后面空一格再接内容。
    let word=|list:&[(&str,&str)],s:&str|{ let (w,rest)=s.split_at(s.find(' ').unwrap_or(s.len())); list.iter().find(|v|v.0==w).map(|v|format!("{}{rest}",v.1)) };
    let files=|s:&str,zh:&str,en:&str|{ let (n,rest)=s.strip_prefix(zh)?.split_once(" 个")?; Some(format!("{en} {n} {}{}",if n=="1" { "file" } else { "files" },rest.trim_start_matches("文件"))) };
    let metric=|s:&str|{
        let number=|n:&&str|n.parse::<f64>().is_ok();
        if let Some(n)=s.strip_suffix(" 毫秒").filter(number) { return Some(format!("{n} ms")) }
        if let Some(n)=s.strip_suffix(" 秒").filter(number) { return Some(format!("{n} s")) }
        if let Some(n)=s.strip_prefix("退出码 ").filter(number) { return Some(format!("exit {n}")) }
        let (a,b)=s.strip_prefix("通过 ")?.split_once(" 失败 ").filter(|(a,b)|number(a) && number(b))?;
        Some(format!("{a} passed, {b} failed"))
    };
    let (line,rest)=title.split_at(title.find('\n').unwrap_or(title.len()));
    let parts=line.split(" · ").collect::<Vec<_>>();
    // Codex 把状态写在最前，后面跟耗时和退出码。Gemini 写在最后。
    let verb=usize::from(word(STATES,parts[0]).is_some());
    let text=parts.iter().enumerate().map(|(i,&s)|(match i {
        _ if i<verb=>word(STATES,s),
        _ if i==verb=>files(s,"读取 ","Read").or_else(||files(s,"文件改动 ","Edit")).or_else(||word(VERBS,s)),
        _ if i==verb+1 && parts[verb]=="子代理"=>word(WORKERS,s),
        _ if i==verb+1 && s.ends_with(" 等")=>Some(s.replace(" 等"," and more")),
        _ if s.starts_with("第 ") && s.ends_with(" 份")=>Some(s.replace("第 ","Reply ").replace(" 份","")),
        _ if s=="已返回"=>Some("Returned".into()),
        _ if verb==1 || parts[0]=="执行命令"=>metric(s).or_else(||word(STATES,s)),
        _ if i+1==parts.len()=>word(STATES,s),
        _=>None,
    }).unwrap_or_else(||s.into())).collect::<Vec<_>>().join(" · ");
    (text+rest).into()
}

pub(crate) fn metrics(j: &Json) -> String {
    let mut text=String::new();
    let duration=j.get("duration");
    let ms=j.get("durationMs").num().or_else(|| Some(duration.get("secs").num()?*1000.+duration.get("nanos").u64() as f64/1e6));
    if let Some(ms)=ms {
        if ms<1000. { text+=&format!(" · {ms:.0} 毫秒"); }
        else { text+=&format!(" · {:.2} 秒",ms/1000.); }
    }
    if let Some(n)=j.get("exitCode").num().or_else(||j.get("exit_code").num()) { text+=&format!(" · 退出码 {n}"); }
    text
}

pub(crate) fn best_log<'a>(item: &'a Json, stream: Option<&'a str>) -> &'a str {
    let log=output(item);
    stream.filter(|s|s.len()>log.len()).unwrap_or(log)
}
