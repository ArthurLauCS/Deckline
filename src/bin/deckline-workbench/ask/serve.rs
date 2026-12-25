//! CLI 启动的小工具。按 MCP 约定一行一条 JSON，读标准输入，写标准输出。它自己不派单，只替 CLI 去问工作台。
use crate::{dispatch::pipe,json::{Json,quote},language::tr};
use std::{io::{BufRead,Write},sync::mpsc::{self,RecvTimeoutError},time::{Duration,Instant}};

/// 一次最多等多久，到时间先回一句进度再接着等。Gemini 的工具三分钟不回就算失败，另外两家能一直等。
const LONG:Duration=Duration::from_secs(50*60);
const SHORT:Duration=Duration::from_secs(150);

const TOOLS:&str=r#"[{"name":"ask","description":"把任务交给队友（另外两家 AI），等他们做完，返回他们的答复。队友会出现在工作台的队友栏，用户能看到过程。","inputSchema":{"type":"object","properties":{"to":{"type":"array","items":{"type":"string","enum":["Codex","Claude","Gemini"]},"minItems":1,"maxItems":2,"description":"交给谁。chain 按先后顺序写"},"mode":{"type":"string","enum":["one","parallel","chain","debate"],"description":"one 交给一位，parallel 两位分头做，chain 前一位做完交给后一位，debate 两位拿证据互相反驳几轮、由你裁决。不写时一位按 one，两位按 parallel"},"task":{"type":"string","description":"完整任务书，让没看过本对话的人能直接开工：背景、要做什么、可以改哪些文件、不能碰什么、怎样算完成、用什么格式交回"},"read_only":{"type":"boolean","description":"只调查或复核、不许改文件时写 true，要队友改文件时写 false"},"files":{"type":"array","items":{"type":"string"},"maxItems":32,"description":"任务要读、但不在项目里的文件，逐个写绝对路径。只放行写到的这些文件，只能读。只读的 Claude 读不到项目外的文件，派给它时把要用的内容写进 task"},"follow":{"type":"string","description":"接着问同一任务的同一位队友时，写上次的八位任务号"}},"required":["to","task"]}},{"name":"wait","description":"接着等上一次派的任务，或取它的结果。等待中断、结果没取完时用，不会重派。","inputSchema":{"type":"object","properties":{"id":{"type":"string","description":"八位任务号，不写就是最近一次"},"part":{"type":"integer","description":"结果分几段时，取第几段"}}}}]"#;

const TOOLS_EN:&str=r#"[{"name":"ask","description":"Hand a task to your teammates (the other two AIs), wait until they finish and get their replies. They appear in the workbench's teammate column, where the user can watch them work.","inputSchema":{"type":"object","properties":{"to":{"type":"array","items":{"type":"string","enum":["Codex","Claude","Gemini"]},"minItems":1,"maxItems":2,"description":"Who gets the task. For chain, in the order they work"},"mode":{"type":"string","enum":["one","parallel","chain","debate"],"description":"one: a single teammate. parallel: two work side by side. chain: the first hands over to the second. debate: two rebut each other with evidence for a few rounds and you decide. Default: one for one name, parallel for two"},"task":{"type":"string","description":"The complete brief, so that someone who has not seen this chat can start right away: background, what to do, which files may change, what must not be touched, what counts as done and the format to report back in"},"read_only":{"type":"boolean","description":"true for research or review with no file changes, false when the teammates should change files"},"files":{"type":"array","items":{"type":"string"},"maxItems":32,"description":"Files the task needs to read that are not in the project, each as an absolute path. Only these files are opened up, for reading only. A read-only Claude can't read files outside the project, so put what it needs into task"},"follow":{"type":"string","description":"The eight-character number of the last task, to ask the same teammate about the same task again"}},"required":["to","task"]}},{"name":"wait","description":"Keep waiting for the last task, or get its result. Use it when the wait was cut off or the result was not read to the end. It never dispatches again.","inputSchema":{"type":"object","properties":{"id":{"type":"string","description":"The eight-character task number. Leave it out for the latest task"},"part":{"type":"integer","description":"Which part to get when the result comes in several parts"}}}}]"#;

struct Link { pipe:String,pass:String,told:bool,hold:Duration }
impl Link {
    fn say(&self,text:&str)->Option<String> { pipe::call(&self.pipe,&format!("{}\n{text}",self.pass)) }
}

/// 一次还没回的工具调用。
struct Wait { rpc:String,id:String,part:u64,token:Option<String>,told:String,at:Instant,beat:u32,since:Instant,lost:u8 }

pub fn serve() {
    let args=std::env::args().skip(2).collect::<Vec<_>>();
    let [pipe,pass,how]=&args[..] else { std::process::exit(2) };
    let link=Link { pipe:pipe.clone(),pass:pass.clone(),told:how=="told",hold:if how=="short" { SHORT } else { LONG } };
    let (tx,rx)=mpsc::channel();
    std::thread::spawn(move ||for line in std::io::stdin().lock().lines() { let Ok(line)=line else { break }; if tx.send(line).is_err() { break } });
    let mut waits:Vec<Wait>=Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(if waits.is_empty() { 60_000 } else { 300 })) {
            Ok(line)=>if let Some(m)=Json::parse(&line) { handle(&m,&link,&mut waits); }
            // CLI 走了，小工具也走。
            Err(RecvTimeoutError::Disconnected)=>return,
            Err(RecvTimeoutError::Timeout)=>{}
        }
        waits.retain_mut(|w|!w.step(&link));
    }
}

fn write(text:&str) {
    let mut out=std::io::stdout().lock();
    if writeln!(out,"{text}").and_then(|_|out.flush()).is_err() { std::process::exit(0); }
}
fn result(id:&str,body:&str) { write(&format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{body}}}"#)); }
pub fn text(id:&str,s:&str,bad:bool) { result(id,&format!(r#"{{"content":[{{"type":"text","text":{}}}],"isError":{bad}}}"#,quote(s))); }

/// 每个小工具都要回的几句：握手、心跳、工具清单和不认识的方法。
pub fn answer(m:&Json,tools:&str,guide:impl FnOnce()->String) {
    let id=m.get("id").to_string();
    match m.get("method").str().unwrap_or_default() {
        "initialize"=>result(&id,&format!(r#"{{"protocolVersion":{},"capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"deckline","version":"1"}},"instructions":{}}}"#,
            quote(m.get("params").get("protocolVersion").str().unwrap_or("2025-06-18")),quote(&guide()))),
        "ping"=>result(&id,"{}"),
        "tools/list"=>result(&id,&format!(r#"{{"tools":{tools}}}"#)),
        _ if *m.get("id")!=Json::Null && *m.get("method")!=Json::Null=>write(&format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32601,"message":"Method not found"}}}}"#)),
        _=>{}
    }
}

fn handle(m:&Json,link:&Link,waits:&mut Vec<Wait>) {
    let id=m.get("id").to_string();
    let p=m.get("params");
    match m.get("method").str().unwrap_or_default() {
        "tools/call"=>{
            let a=p.get("arguments");
            let token=Some(p.get("_meta").get("progressToken")).filter(|t|**t!=Json::Null).map(Json::to_string);
            let (job,part)=match p.get("name").str() {
                Some("ask")=>match link.say(&order(a)) {
                    Some(s) if s.starts_with('+')=>(s[1..].to_owned(),1),
                    s=>return text(&id,s.as_deref().map_or(tr("连不上工作台，没有派出去","Could not reach the workbench. Not sent"),|s|&s[1..]),true),
                },
                Some("wait")=>(a.get("id").str().map(str::trim).filter(|s|!s.is_empty() && !s.contains(char::is_whitespace)).unwrap_or("-").to_owned(),a.get("part").u64().max(1)),
                _=>return text(&id,tr("没有这个工具","No such tool"),true),
            };
            let now=Instant::now();
            waits.push(Wait { rpc:id,id:job,part,token,told:String::new(),at:now,beat:0,since:now,lost:0 });
        }
        // 用户按了停止：不再回这一次，队友照样做完，之后还能取。
        "notifications/cancelled"=>{ let id=p.get("requestId").to_string(); waits.retain(|w|w.rpc!=id); }
        _=>answer(m,tr(TOOLS,TOOLS_EN),||if link.told { None } else { link.say("guide").and_then(|s|s.strip_prefix('+').map(str::to_owned)) }
            .unwrap_or_else(||tr("叫队友干活。什么时候派、派给谁，见系统说明里的分工约定。","Hand work to your teammates. The team rules in your system prompt say when to dispatch and to whom.").into())),
    }
}

/// 把工具参数写成工作台认的派单格式。
fn order(a:&Json)->String {
    let list=|key|match a.get(key) { Json::Str(s)=>vec![s.trim()],v=>v.arr().iter().filter_map(Json::str).map(str::trim).collect() };
    let (to,files)=(list("to"),list("files"));
    let mode=a.get("mode").str().unwrap_or(if to.len()>1 { "parallel" } else { "one" });
    let follow=a.get("follow").str().map(str::trim).filter(|s|!s.is_empty()).map_or(String::new(),|id|format!(" follow {id}"));
    let count=if files.is_empty() { String::new() } else { format!(" {}",files.len()) };
    // 一行一个文件。带换行的路径本来就不存在，换成问号让工作台退回。
    let files=files.iter().map(|s|s.replace(['\r','\n'],"?")+"\n").collect::<String>();
    format!("ask{}{count}\n{files}{mode} {}{follow}\n{}",match a.get("read_only") { Json::Bool(true)=>" readonly",Json::Bool(false)=>" writable",_=>"" },to.join(","),a.get("task").str().unwrap_or_default())
}

impl Wait {
    /// 问一次工作台。返回这次调用回完了没有。
    fn step(&mut self,link:&Link)->bool {
        let Some(s)=link.say(&format!("poll {} {}",self.id,self.part)) else {
            self.lost+=1;
            if self.lost<20 { return false }
            text(&self.rpc,tr("工作台没有回应，可能已经关闭。队友做完的内容在工作台里还能看到。","The workbench does not respond and may have been closed. What your teammates finished can still be seen in the workbench."),true);
            return true
        };
        self.lost=0;
        let (kind,body)=s.split_at(1);
        match kind {
            "D"=>text(&self.rpc,body,false),
            "W" if self.since.elapsed()>link.hold=>text(&self.rpc,&tr("还没做完：{}\n现在就用 wait 接着等，不要重派，也不要先结束回答。","Not finished yet: {}\nUse wait right now to keep waiting. Do not dispatch again, and do not end your answer first.").replace("{}",body),false),
            "W"=>{ self.tell(body); return false }
            _=>text(&self.rpc,body,true),
        }
        true
    }

    /// 进度变了就告诉 CLI，没变也隔一会儿报一次，免得它当成断了。
    fn tell(&mut self,status:&str) {
        let Some(token)=&self.token else { return };
        if self.told==status && self.at.elapsed().as_secs()<15 { return }
        self.beat+=1;
        self.at=Instant::now();
        self.told=status.into();
        write(&format!(r#"{{"jsonrpc":"2.0","method":"notifications/progress","params":{{"progressToken":{token},"progress":{},"message":{}}}}}"#,self.beat,quote(status)));
    }
}

#[test]
fn tool_arguments_become_one_valid_order() {
    let parse=|s:&str|{ let o=order(&Json::parse(s).unwrap()); let (head,body)=o.split_once('\n').unwrap(); (head.to_owned(),crate::dispatch::Proposal::parse(body)) };
    let (head,p)=parse(r#"{"to":["Codex","claude"],"mode":"debate","task":"用哪种写法\n带 \"引号\"","read_only":true}"#);
    let p=p.unwrap();
    assert_eq!((head.as_str(),p.first,p.second,p.debate,p.body.as_str()),("ask readonly","Codex",Some("Claude"),true,"用哪种写法\n带 \"引号\""));
    let (head,p)=parse(r#"{"to":"Gemini","task":"查资料","follow":"ab12cd34"}"#);
    let p=p.unwrap();
    assert_eq!((head.as_str(),p.first,p.second,p.follow,p.task.as_deref()),("ask","Gemini",None,true,Some("AB12CD34")));
    assert_eq!(order(&Json::parse(r#"{"to":["Gemini"],"task":"查","read_only":true,"files":["C:\\a b\\x.md","D:\\y\n.md"]}"#).unwrap()),"ask readonly 2\nC:\\a b\\x.md\nD:\\y?.md\none Gemini\n查");
    assert!(parse(r#"{"to":["Codex","Claude"],"task":"分头查"}"#).1.unwrap().parallel,"两位没写方式就分头做");
    assert_eq!(parse(r#"{"to":["Codex"],"task":"改","read_only":false}"#).0,"ask writable");
    assert!(parse(r#"{"to":[],"task":"x"}"#).1.is_none() && parse(r#"{"to":["Codex"],"task":" "}"#).1.is_none() && parse(r#"{"to":["Codex","Codex"],"task":"x"}"#).1.is_none());
    assert_eq!(Json::parse(TOOLS).unwrap().arr().len(),2);
}
