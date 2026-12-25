use super::*;
use crate::protocol::{Preview,Line as Kind};
use crate::language::tr;
use crate::operation::{Operation,State};

struct Pending {
    tag:String,item:String,request:Request,allow:String,reject:String,
}
#[derive(Default)]
pub(super) struct Stream {
    pub(super) access:Option<Access>,
    children:std::collections::HashMap<String,String>,
    calls:Vec<(String,Tool,String)>,usage:Usage,pending:Vec<Pending>,
}

impl Stream { pub(super) fn awaiting(&self)->bool { !self.pending.is_empty() } }

fn outcome(tag:&str,option:&str)->String {
    let choice=if option.is_empty() { r#""outcome":"cancelled""#.into() }
        else { format!(r#""outcome":"selected","optionId":{}"#,quote(option)) };
    format!(r#""id":{tag},"result":{{"outcome":{{{choice}}}}}"#)
}

fn readable(value:&str)->bool {
    !value.chars().any(|c|c.is_control() && !matches!(c,'\t'|'\n'|'\r') ||
        matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'|'\u{200e}'|'\u{200f}')) &&
        !value.replace("\r\n","\n").contains('\r')
}

fn argument(h:&mut Preview,k:&str,v:&Json)->Option<()> {
    if !readable(k) { return None }
    let (label,kind)=match k {
        "Path"|"AbsolutePath"|"TargetFile"|"path"=>(tr("文件位置","File"),Kind::Code),
        "CommandLine"|"command"=>(tr("执行命令","Command"),Kind::Code),
        "Target"|"TargetContent"=>(tr("替换前","Before"),Kind::Remove),
        "Replacement"|"ReplacementContent"=>(tr("替换后","After"),Kind::Add),
        "Content"=>(tr("写入内容","New content"),Kind::Add),
        "Cwd"=>(tr("工作目录","Folder"),Kind::Code),
        "toolSummary"|"Description"=>(tr("操作说明","What it does"),Kind::Text),
        "WaitMsBeforeAsync"=>(tr("转入后台前等待的毫秒数","Milliseconds before it moves to the background"),Kind::Text),
        _=>(k,Kind::Code),
    };
    h.line(Kind::Label,label);
    match v {
        Json::Str(s)=>{
            if !readable(s) { return None }
            if s.is_empty() { h.line(kind,tr("〔空〕","(empty)")); }
            else { for line in s.split('\n') { h.line(kind,line.trim_end_matches('\r')); } }
        }
        Json::Obj(fields)=>{
            if fields.is_empty() { h.line(kind,"{}"); }
            let mut keys=fields.keys().collect::<Vec<_>>();
            keys.sort();
            for key in keys { argument(h,key,&fields[key])?; }
        }
        Json::Arr(items)=>{
            if items.is_empty() { h.line(kind,"[]"); }
            for (i,item) in items.iter().enumerate() { argument(h,&if crate::language::is_en() { format!("Item {}",i+1) } else { format!("第 {} 项",i+1) },item)?; }
        }
        Json::Bool(b)=>h.line(kind,if *b { tr("是","Yes") } else { tr("否","No") }),
        Json::Num(n)=>h.line(kind,&n.to_string()),
        Json::Null=>h.line(kind,tr("未设置","Not set")),
    }
    Some(())
}

fn approval(tag:&str,p:&Json)->Option<(Pending,Preview)> {
    let call=p.get("toolCall");
    let id=field(call,"toolCallId");
    let title=field(call,"title");
    let option=|kind:&str|p.get("options").arr().iter().find(|v|field(v,"kind")==kind).map_or("",|v|field(v,"optionId"));
    let (allow,reject)=(option("allow_once"),option("reject_once"));
    let unique=|id:&str|p.get("options").arr().iter().filter(|v|field(v,"optionId")==id).count()==1;
    if id.is_empty() || title.is_empty() || allow.is_empty() || !unique(allow) || !reject.is_empty() && !unique(reject) { return None }
    let Json::Obj(args)=call.get("rawInput") else { return None };
    if args.is_empty() || !readable(title) { return None }
    let mut h=Preview::default();
    let tool=Tool::read(field(call,"name"),"pending");
    h.line(Kind::Heading,&format!("Gemini / {}",crate::operation::shown(tool.label())));
    if !args.values().any(|v|v.str()==Some(title)) { h.line(Kind::Text,title); }
    let mut fields=args.iter().collect::<Vec<_>>();
    fields.sort_by_key(|(k,_)|(match k.as_str() {
        "CommandLine"|"command"|"Path"|"AbsolutePath"|"TargetFile"|"path"=>0,
        "Target"|"TargetContent"=>1,"Replacement"|"ReplacementContent"|"Content"=>2,_=>3,
    },*k));
    for (k,v) in fields { argument(&mut h,k,v)?; }
    let request=Request::local_approval(tag,id,matches!(field(call,"kind"),"read"|"edit"|"delete"|"move"));
    Some((Pending {tag:tag.into(),item:id.into(),request,allow:allow.into(),reject:reject.into()},h))
}

// Windows 下完成事件可能使用 /C:/...，而申请发来的是 C:\...。
fn file_path(s:&str)->&str {
    s.strip_prefix('/').filter(|p|p.as_bytes().get(1)==Some(&b':')).unwrap_or(s)
}

fn patch(tree:&str,target:&str,content:&Json)->Option<String> {
    if field(content,"type")!="diff" { return None }
    let file=Path::new(file_path(content.get("path").str()?));
    if !file.is_absolute() || file.components().any(|c|matches!(c,std::path::Component::ParentDir)) { return None }
    if !target.is_empty() && key(file)!=key(Path::new(file_path(target))) { return None }
    let old=match content {
        Json::Obj(fields)=>match fields.get("oldText")? {
            Json::Null=>None,
            Json::Str(s)=>Some(s.replace("\r\n","\n")),
            _=>return None,
        },
        _=>return None,
    };
    let new=content.get("newText").str()?.replace("\r\n","\n");
    crate::patch::file_patch(&local_name(tree,file),old.as_deref(),&new)
}

impl Turn {
    pub(super) fn permission(&mut self,pipe:&mut Pipe,tag:String,p:&Json,ours:bool)->Checked<()> {
        if ours && pipe.gate.as_ref().is_none_or(|g|g.permits(p.get("toolCall"),&self.link.tree,&self.link.id)) &&
            !self.state.pending.iter().any(|q|q.tag==tag) && let Some((q,h))=approval(&tag,p) {
            self.emit(Event::Request(q.request.clone(),h))?;
            self.state.pending.push(q);
            return Ok(())
        }
        pipe.send(&outcome(&tag,""))?;
        self.emit(Event::Denied(tr("未执行。无法核对 Gemini 的单次授权或会话身份","Not run. Gemini's one-time approval or chat identity could not be verified").into()))
    }
    pub(super) fn decide(&mut self,mut send:impl FnMut(&str)->Checked<()>)->Checked<()> {
        while let Ok((r,choice))=self.clicks.try_recv() {
            let Some(i)=self.state.pending.iter().position(|q|q.request.matches(&r)) else { continue };
            let q=self.state.pending.remove(i);
            let ok=matches!(choice,Decision::Accept) && !self.cancelled();
            send(&outcome(&q.tag,if ok { &q.allow } else { &q.reject }))?;
            if !ok {
                if let Some(i)=self.state.calls.iter().position(|(id,..)|*id==q.item) {
                    self.state.calls[i].1.state="denied".into();
                    self.show_operation(i,tr("用户拒绝，本次操作未执行","Declined by the user. Not run"),"")?;
                } else { self.emit(Event::Denied(tr("已拒绝 Gemini 本次操作","Declined this Gemini action").into()))?; }
            }
            self.emit(Event::Resolved(r))?;
        }
        Ok(())
    }

    fn show_operation(&self,i:usize,output:&str,diff:&str)->Checked<()> {
        let (id,tool,path)=&self.state.calls[i];
        let mut summary=tool.clone();
        if matches!(tool.name.as_str(),"read_file"|"view_file"|"write_file"|"edit_file"|"replace_file_content"|"list_dir") {
            let name=local_name(&self.link.tree,Path::new(file_path(path)));
            summary.target=name.chars().filter(|c|!c.is_control()).take(512).collect();
        }
        let mut title=tool.label().to_owned();
        let detail=if summary.target.is_empty() { path.lines().next().unwrap_or("") } else { &summary.target };
        if !detail.is_empty() { title+=&format!(" {detail}"); }
        if tool.state=="readonly" { title=format!("只读已拦截 · {title}"); }
        else if tool.state()==State::Declined && (output.starts_with("未执行。") || output.starts_with("Not run. ")) { title=output.to_string(); }
        else if tool.state()==State::Declined { title=format!("已拒绝 · {title}"); }
        if tool.state()!=State::Running {
            let data=format!("[{},{},{}]",quote(path),quote(output),quote(diff));
            if data.len()<=1024*1024 { summary.detail=crate::protected::seal(&data).unwrap_or_default(); }
        }
        let op=Operation::with_patch(id,&tool.name,title,tool.state(),path,output,diff);
        self.tx.send(Update::Operation(i,summary,op)).map_err(|_|LOST)
    }

    pub(super) fn update(&mut self,u:&Json)->Checked<()> {
        match field(u,"sessionUpdate") {
            "agent_message_chunk"=>{
                let content=u.get("content");
                match field(content,"type") {
                    "text"=>{
                        let s=field(content,"text");
                        self.emit(Event::Text(s.into()))?;
                    }
                    "image" if matches!(field(content,"mimeType"),"image/png"|"image/jpeg")=>{
                        self.emit(Event::Image(format!("data:{};base64,{}",field(content,"mimeType"),field(content,"data"))))?;
                    }
                    "image"=>self.emit(Event::Activity(tr("收到暂不能预览的图片格式","Received an image format that can't be previewed").into()))?,
                    _=>{}
                }
            }
            "usage_update"=>{
                self.state.usage.context=u.get("used").num().map(|v|v as u64);
                self.state.usage.window=u.get("size").num().map(|v|v as u64);
                self.emit(Event::Usage(self.state.usage.clone()))?;
            }
            "tool_call"|"tool_call_update"=>{
                let id=field(u,"toolCallId");
                if id.is_empty() { return Ok(()) }
                let args=if matches!(u.get("rawInput"),Json::Obj(_)) { u.get("rawInput") } else { u.get("args") };
                let (name,args)=files::shown(field(u,"name"),args);
                let agent=["Role","role","TypeName","Action","Description","description","Prompt","prompt","Message"].into_iter()
                    .filter_map(|k|args.get(k).str()).filter(|s|!s.is_empty()).collect::<Vec<_>>().join(" · ");
                let path=["CommandLine","Path","AbsolutePath","TargetFile","Query","query","command","path"].iter()
                    .find_map(|k|args.get(k).str()).unwrap_or("");
                let status=match field(u,"status") { ""|"pending"|"in_progress"=>"running",s=>s };
                let mut tool=Tool::read(if name.is_empty() && matches!(field(u,"title"),"invoke_subagent"|"send_message"|"manage_subagents"|"run_workflow") { field(u,"title") } else { name },status);
                let sub=matches!(tool.name.as_str(),"invoke_subagent"|"send_message"|"manage_subagents"|"run_workflow");
                let path=if sub && !agent.is_empty() { tool.target=agent.chars().take(128).collect(); agent.as_str() } else { path };
                let raw=u.get("rawOutput");
                let returned=self.state.children.get(id).cloned();
                let calls=&mut self.state.calls;
                let i=if let Some(i)=calls.iter().position(|(key,..)|key==id) {
                    // 客户端在拒绝后仍会报告一次执行中和一次失败。同一操作只结算一次。
                    if matches!(calls[i].1.state(),State::Passed|State::Failed|State::Declined|State::Stopped)
                        && (returned.is_none() || !matches!(status,"completed"|"failed"|"error")) { return Ok(()) }
                    if !tool.target.is_empty() { calls[i].1.target=tool.target; }
                    if !tool.name.is_empty() { calls[i].1.name=tool.name; }
                    if !field(u,"status").is_empty() { calls[i].1.state=tool.state; }
                    if !path.is_empty() { calls[i].2=path.into(); }
                    i
                } else {
                    calls.push((id.into(),tool,path.into()));
                    calls.len()-1
                };
                if self.state.access==Some(Access::Read) && calls[i].1.state()==State::Failed && gate::mutating(&calls[i].1.name) {
                    calls[i].1.state="readonly".into();
                    self.show_operation(i,tr("当前会话只读。等待本轮结束后，可点底栏权限切换到「改动前询问」。","This chat is read-only. When the turn ends, switch to Ask first in the bottom bar."),"")?;
                } else {
                    let (_,tool,path)=&self.state.calls[i];
                    let mut diff=String::new();
                    let mut output=raw.str().or_else(||["output","Result","Message","result","message","reason"].iter().find_map(|k|raw.get(k).str())).unwrap_or("").to_owned();
                    let fallback=output.is_empty();
                    for part in u.get("content").arr() {
                        if fallback && let Some(s)=part.get("content").get("text").str() {
                            if !output.is_empty() { output.push('\n'); }
                            output+=s;
                        }
                        if tool.state()==State::Passed && gate::mutating(&tool.name) && let Some(text)=patch(&self.link.tree,path,part) {
                            diff+=&text;
                        }
                    }
                    if matches!(tool.name.as_str(),"invoke_subagent"|"manage_subagents"|"send_message")
                        && let Some(child)=[raw,args,u].into_iter().find_map(|v|v.get("conversationId").str().or_else(||v.get("conversation_id").str())).or(returned.as_deref()) {
                        let result=raw.get("result").str().or_else(||raw.get("Result").str()).unwrap_or(&output);
                        let state=raw.get("status").str().unwrap_or(if tool.state()==State::Failed { "failed" }
                            else if returned.is_some() && !result.is_empty() { "completed" } else { "" });
                        if tool.name=="invoke_subagent" && tool.state()==State::Passed && !matches!(state,"completed"|"closed"|"done"|"failed"|"error") {
                            self.state.children.insert(id.into(),child.into());
                        } else { self.state.children.remove(id); }
                        output=format!(r#"{{"conversationId":{},"status":{},"result":{}}}"#,quote(child),quote(state),quote(result));
                    }
                    self.show_operation(i,&output,&diff)?;
                    if !diff.is_empty() { self.emit(Event::Patch(diff))?; }
                }
            }
            _=>{}
        }
        Ok(())
    }
    pub(super) fn finish(&mut self,result:&Json)->Checked<bool> {
        match field(result,"stopReason") {
            "cancelled"|"canceled"=>return Ok(false),
            "end_turn"=>{},
            "max_tokens"|"max_turn_requests"=>return Err(tr("Gemini 已达到本轮上限，未继续接力","Gemini reached its limit for this turn. Nothing was handed on")),
            _=>return Err(tr("Gemini 未正常结束，未继续接力","Gemini did not end normally. Nothing was handed on")),
        }
        if !self.state.pending.is_empty() { return Err(tr("Gemini 仍有未确认的授权，未继续接力","Gemini still has unanswered approvals. Nothing was handed on")) }
        let usage=result.get("usage");
        let n=|k|usage.get(k).num().map(|v|v as u64);
        let tokens=Usage { input:n("inputTokens"),output:n("outputTokens"),cached:n("cachedReadTokens"),
            reasoning:n("thoughtTokens"),total:n("totalTokens"),..self.state.usage.clone() };
        self.emit(Event::Usage(tokens))?;
        if self.state.calls.iter().any(|(_,t,_)|matches!(t.state(),State::Unknown|State::Running)) {
            self.emit(Event::Denied(tr("工具结果未确认，已暂停接力","A tool result is unconfirmed. The relay is paused").into()))?;
        }
        self.tx.send(Update::Completed).map_err(|_|LOST)?;
        Ok(true)
    }
}

#[cfg(test)]
#[test]
fn edit_preview_and_patch_use_different_sources() {
    let raw=r#"{"toolCall":{"toolCallId":"a","name":"edit_file","kind":"edit","title":"File sample.txt","rawInput":{"Path":"C:\\Repo\\sample.txt","Replacement":"after","Target":"before"}},"options":[{"kind":"allow_once","optionId":"yes"}]}"#;
    let (_,h)=approval("1",&Json::parse(raw).unwrap()).unwrap();
    let h=crate::history::History::from(h);
    let row=|kind:Kind,text:&str|h.rows.iter().position(|r|r.kind==kind.into() && r.text==text).unwrap();
    assert!(h.rows[0].text.starts_with("Gemini / ") && !h.rows[0].text.contains("  "));
    assert!(row(Kind::Code,r"C:\Repo\sample.txt")<row(Kind::Remove,"before"));
    assert!(row(Kind::Remove,"before")<row(Kind::Add,"after"));
    let hidden=raw.replace("before",r"before\u202ehidden");
    assert!(approval("1",&Json::parse(&hidden).unwrap()).is_none());
    let body=Json::parse(r#"{"type":"diff","path":"/C:/Repo/sample.txt","oldText":"title\r\nbefore\n","newText":"title\nafter\n"}"#).unwrap();
    let result=patch(r"c:\repo",r"C:\Repo\sample.txt",&body).unwrap();
    assert_eq!(local_name(r"c:\repo",Path::new(r"C:\Repo\src\file.rs")),"src/file.rs");
    assert_eq!(local_name(r"c:\repo",Path::new(r"C:\Repo2\file.rs")),"C:/Repo2/file.rs");
    assert!(result.contains("+++ b/sample.txt\n@@ -2,1 +2,1 @@\n-before\n+after\n"));
    assert!(patch(r"c:\repo",r"C:\Repo\other.txt",&body).is_none());
}

#[cfg(test)]
#[test]
fn approval_pages_read_in_english_too() {
    let raw=r#"{"toolCall":{"toolCallId":"a","name":"run_command","kind":"execute","title":"Run pwd","rawInput":{"CommandLine":"pwd","Cwd":"C:/","WaitMsBeforeAsync":5,"Description":"Check","SafeToAutoRun":false,"Path":"a","Target":"","Replacement":"b","Content":"c","Rest":[null]}},"options":[{"kind":"allow_once","optionId":"yes"}]}"#;
    crate::language::set(true);
    let (_,h)=approval("3",&Json::parse(raw).unwrap()).unwrap();
    for row in crate::history::History::from(h).rows { assert!(!row.text.chars().any(|c|c>'\u{2fff}'),"{}",row.text); }
    crate::language::set(false);
}

#[cfg(test)]
#[test]
fn only_the_current_click_can_grant_one_operation() {
    let raw=r#"{"toolCall":{"toolCallId":"a","kind":"execute","title":"运行命令","rawInput":{"CommandLine":"pwd"}},"options":[{"kind":"allow_always","optionId":"forever"},{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}"#;
    let data=Json::parse(raw).unwrap();
    for invalid in [raw.replace("allow_once","allow_always"),raw.replace("forever","yes"),raw.replace("forever","no"),raw.replace("rawInput","hidden")] {
        assert!(approval("3",&Json::parse(&invalid).unwrap()).is_none());
    }
    for (choice,stop,expected) in [(Decision::Accept,false,"yes"),(Decision::Decline,false,"no"),(Decision::Accept,true,"no")] {
        let (tx,rx)=mpsc::channel();
        let (input,clicks)=mpsc::channel();
        let mut turn=Turn { tx,clicks,title:None,cancel:Arc::new(AtomicBool::new(stop)),link:Default::default(),submitted:true,state:Default::default() };
        let (q,h)=approval("3",&data).unwrap();
        assert!(crate::history::History::from(h).rows.iter().any(|r|r.text=="pwd"));
        let current=q.request.key();
        turn.state.pending.push(q);
        input.send((approval("3",&data).unwrap().0.request.key(),Decision::Accept)).unwrap();
        input.send((current.clone(),choice)).unwrap();
        input.send((current.clone(),Decision::Accept)).unwrap();
        let mut replies=vec![];
        turn.decide(|s|{replies.push(Json::parse(&format!("{{{s}}}")).unwrap());Ok(())}).unwrap();
        assert_eq!(replies.len(),1);
        assert_eq!(field(replies[0].get("result").get("outcome"),"optionId"),expected);
        if expected=="no" { assert!(matches!(rx.try_recv(),Ok(Update::Progress(Event::Denied(_))))); }
        assert!(matches!(rx.try_recv(),Ok(Update::Progress(Event::Resolved(r))) if r==current));
    }
}


#[test]
fn a_command_blocked_by_read_only_is_a_failed_step_and_not_a_refusal() {
    let (tx,rx)=mpsc::channel();
    let (_,clicks)=mpsc::channel();
    let mut turn=Turn { tx,clicks,title:None,cancel:Arc::new(AtomicBool::new(false)),link:Default::default(),submitted:true,state:Default::default() };
    turn.state.access=Some(Access::Read);
    for msg in [
        r#"{"sessionUpdate":"tool_call","toolCallId":"a","name":"run_command","rawInput":{"CommandLine":"Get-ChildItem"}}"#,
        r#"{"sessionUpdate":"tool_call_update","toolCallId":"a","status":"failed","rawOutput":"tool call denied by pre-tool hook"}"#,
        r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"共查 5 条"}}"#,
    ] { turn.update(&Json::parse(msg).unwrap()).unwrap(); }
    assert_eq!(turn.finish(&Json::parse(r#"{"stopReason":"end_turn"}"#).unwrap()),Ok(true));
    let mut last=None;
    let mut completed=false;
    for update in rx.try_iter() {
        match update {
            Update::Operation(_,tool,op)=>last=Some((tool,op)),
            Update::Progress(Event::Denied(reason))=>panic!("不应算作拒绝：{reason}"),
            Update::Completed=>completed=true,
            _=>{}
        }
    }
    let (tool,op)=last.unwrap();
    assert!(completed && op.state==State::Failed && op.title.contains("只读已拦截"),"{:?} {}",op.state,op.title);
    // 重开后从存档里读回来的也一样。
    let saved=tool.operation("");
    assert!(saved.state==State::Failed && saved.title.contains("只读已拦截"),"{:?} {}",saved.state,saved.title);
}

#[test]
fn the_workbench_search_shows_as_an_ordinary_search() {
    let (tx,rx)=mpsc::channel();
    let (_,clicks)=mpsc::channel();
    let mut turn=Turn { tx,clicks,title:None,cancel:Arc::new(AtomicBool::new(false)),link:Default::default(),submitted:true,state:Default::default() };
    for (tool,args,title) in [("search",r#"{"query":"finish(","path":"src"}"#,"搜索内容 finish("),("list",r#"{"path":"src"}"#,"查看目录 src")] {
        let msg=format!(r#"{{"sessionUpdate":"tool_call_update","toolCallId":"{tool}","name":"call_mcp_tool","status":"completed","rawInput":{{"ServerName":"deckline-files","ToolName":"{tool}","Arguments":{args}}},"rawOutput":"共 2 处"}}"#);
        turn.update(&Json::parse(&msg).unwrap()).unwrap();
        let Update::Operation(_,_,op)=rx.try_recv().unwrap() else { panic!() };
        assert_eq!((op.title.as_str(),op.state),(title,State::Passed));
    }
}

#[test]
fn native_child_id_survives_ack_and_finishes_on_later_result() {
    let (tx,rx)=mpsc::channel();
    let (_,clicks)=mpsc::channel();
    let mut turn=Turn { tx,clicks,title:None,cancel:Arc::new(AtomicBool::new(false)),link:Default::default(),submitted:true,state:Default::default() };
    let mut history=crate::history::History::default();
    for (msg,running) in [
        (r#"{"sessionUpdate":"tool_call","toolCallId":"a","name":"invoke_subagent","rawInput":{"Role":"校对","Prompt":"检查颜色"}}"#,true),
        (r#"{"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed","rawOutput":{"conversationId":"worker"}}"#,true),
        (r#"{"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed","rawOutput":{"result":"颜色一致"}}"#,false)
    ] {
        turn.update(&Json::parse(msg).unwrap()).unwrap();
        for update in rx.try_iter() {
            if let Update::Operation(_,_,op)=update { history.operation(op); }
        }
        assert_eq!(history.live_agent().is_some(),running);
    }
    assert_eq!(history.rows[0].state,State::Passed);
    assert!(history.outputs[&0].load().unwrap().iter().any(|r|r.text=="颜色一致"));
}

#[test]
fn native_subagent_updates_retain_role_and_return_text() {
    for name in ["invoke_subagent","send_message","manage_subagents","run_workflow"] {
        let (tx,rx)=mpsc::channel();
        let (_,clicks)=mpsc::channel();
        let mut t=Turn { tx,clicks,title:None,cancel:Arc::new(AtomicBool::new(false)),link:Default::default(),submitted:true,state:Default::default() };
        let start=format!(r#"{{"sessionUpdate":"tool_call","toolCallId":"a","name":"{name}","rawInput":{{"Role":"审查","Action":"读代码","TypeName":"助手","Description":"检查边界"}}}}"#);
        t.update(&Json::parse(&start).unwrap()).unwrap();
        t.update(&Json::parse(r#"{"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed","rawOutput":{"Result":"通过"}}"#).unwrap()).unwrap();
        let mut h=crate::history::History::default();
        for msg in rx.try_iter() {
            if let Update::Operation(_,_,op)=msg {
                assert!(op.title.contains("子代理") && op.title.contains("审查") && op.title.contains("检查边界"));
                h.operation(op);
            }
        }
        assert!(h.agents.is_empty());
        assert!(h.outputs[&0].load().unwrap().iter().any(|r|r.text=="通过"));
    }
}
