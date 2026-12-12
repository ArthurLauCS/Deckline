//! 只用协议字段判断结果。命令的用途可以从参数补足，终端打印的文案不改变状态。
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

pub struct Operation {
    pub id: String,
    pub title: String,
    pub state: State,
    pub reads: Vec<String>,
    pub(super) body: Body,
    pub stream: Stream,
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

fn classify(item: &Json, reads: &mut Vec<String>) -> (String,bool) {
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
            _ if is_test(exe,rest) => return (short(cmd),true),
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

fn is_test(exe: &str, args: &[String]) -> bool {
    if args.iter().any(|a| matches!(a.as_str(),"--no-run"|"--list"|"--help"|"-h"|"--version"|"--collect-only"|"--co"|"--listTests"|"-c"|"--dry-run")) { return false }
    match exe {
        "pytest" | "jest" | "vitest" => true,
        "python" | "python3" => matches!(args,[m,t,..] if m=="-m" && matches!(t.as_str(),"pytest"|"unittest")),
        "cargo" | "go" | "dotnet" | "npm" | "pnpm" | "yarn" | "bun" => args.first().is_some_and(|a|a=="test"),
        _ => false,
    }
}

pub fn read_title(count: usize, first: &str) -> String {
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
        let mut reads = Vec::new();
        let (label,test) = match kind {
            "commandExecution" | "CommandExecution" => classify(j,&mut reads),
            "fileChange" | "FileChange" => {
                let files = changes(j);
                let (mut add,mut del) = (0,0);
                for f in &files {
                    let (a,d) = f.lines(|_,_,_|{});
                    add+=a;
                    del+=d;
                }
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
        let state = match field(j,"status") {
            "declined" => State::Declined,
            "interrupted" | "cancelled" => State::Stopped,
            "failed" => State::Failed,
            _ if exit.is_some_and(|n|n!=0) || j.get("success")==&Json::Bool(false) || j.get("result").get("isError").bool()
                || !matches!(j.get("error"),Json::Null) => State::Failed,
            _ if !complete => State::Running,
            "completed" if !cmd || exit==Some(0) => State::Passed,
            _ => State::Unknown,
        };
        let status = match state {
            State::Running => "运行中",
            State::Passed if test => "测试通过",
            State::Passed => "完成",
            State::Failed if test => "测试失败",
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
        Some(Self { id,title,state,reads,body:Body::Item(item),stream })
    }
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

pub(super) fn details(item: &Json, stream: Option<&Stream>) -> Vec<Row> {
    let mut h = History::default();
    let cmd = command(item);
    for (key,label) in [("query","搜索"),("path","文件"),("server","服务"),("tool","工具")] {
        let value=field(item,key);
        if !value.is_empty() { h.line(Kind::Label,label); h.line(Kind::Output,value); }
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
