//! 逐次确认只答复当前这一个工具调用。审批期间不持有界面锁，不写入长期权限。
use super::*;
use crate::protocol::{Preview,Line as Kind};
use std::{fs,path::Path};
#[cfg(test)]
mod tests;

pub(super) struct Approval {
    pub tag:String,
    pub item:String,
    pub request:Request,
    input:Json,
    tool:String,
    before:Option<String>,
    checking:bool,
}

fn visible(s:&str)->bool {
    !s.chars().any(|c|c.is_control() && !matches!(c,'\r'|'\n'|'\t') ||
        matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'|'\u{200e}'|'\u{200f}'))
        && !s.replace("\r\n","").contains('\r')
}

pub(super) fn supported(dir:&Path,tool:&str,input:&Json)->bool {
    let Json::Obj(params)=input else { return false };
    let known=|keys:&[&str]|params.keys().all(|k|keys.contains(&k.as_str()));
    let field=|k:&str|input.get(k).str().is_some_and(visible);
    if matches!(tool,"Agent"|"Task") {
        return known(&["prompt","description","subagent_type","model","name","run_in_background"])
            && input.get("prompt").str().is_some_and(|p|!p.trim().is_empty()) && field("prompt")
            && ["description","subagent_type","model","name"].iter().all(|k|matches!(input.get(k),Json::Null) || field(k))
            && matches!(input.get("run_in_background"),Json::Null|Json::Bool(false))
    }
    if tool=="Bash" {
        return known(&["command","description","timeout","run_in_background","dangerouslyDisableSandbox"])
            && field("command") && !input.get("command").str().unwrap().trim().is_empty()
            && ["run_in_background","dangerouslyDisableSandbox"].iter().all(|k|matches!(input.get(k),Json::Null|Json::Bool(false)))
            && matches!(input.get("description"),Json::Null|Json::Str(_))
            && (matches!(input.get("timeout"),Json::Null) || input.get("timeout").num().is_some_and(|n|n>0. && n.fract()==0. && n<=u32::MAX as f64))
    }
    let Some(path)=input.get("file_path").str() else { return false };
    if !Path::new(path).is_absolute() || !visible(path) || path.contains(['\r','\n','\t']) ||
        !project::in_project(dir,"Read",input) { return false }
    match tool {
        "Write"=>known(&["file_path","content"]) && field("content"),
        "Edit"=>known(&["file_path","old_string","new_string","replace_all"]) && field("old_string") && field("new_string")
            && matches!(input.get("replace_all"),Json::Null|Json::Bool(_)),
        _=>false,
    }
}

fn snapshot(input:&Json)->std::io::Result<Option<String>> {
    let Some(name)=input.get("file_path").str() else { return Ok(None) };
    match fs::metadata(name) {
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),
        Ok(m) if m.is_file() && m.len()<=1024*1024=>fs::read_to_string(name).map(Some),
        _=>Err(std::io::ErrorKind::InvalidData.into()),
    }
}

fn matches_call(dir:&Path,tool:&str,first:&Json,actual:&Json)->bool {
    if matches!(tool,"Agent"|"Task") { return first==actual }
    if tool=="Bash" { return first.get("command")==actual.get("command") }
    let path=|input:&Json|input.get("file_path").str().map(|s|crate::projects::key(&dir.join(s)));
    path(first)==path(actual) && ["old_string","new_string","content"].iter().all(|k|first.get(k)==actual.get(k))
        && first.get("replace_all").bool()==actual.get("replace_all").bool()
}

// 只比较本次批准的快照和替换内容，不把工作区里同时发生的其他改动算进来。
pub(super) fn patch(dir:&Path,input:&Json,before:Option<&str>)->Option<String> {
    let file=Path::new(input.get("file_path").str()?);
    let name=file.strip_prefix(dir).unwrap_or(file).to_string_lossy().replace('\\',"/");
    let old=before.unwrap_or("").replace("\r\n","\n");
    let new=if let Some(content)=input.get("content").str() { content.replace("\r\n","\n") }
        else {
            let find=input.get("old_string").str()?.replace("\r\n","\n");
            let replace=input.get("new_string").str()?.replace("\r\n","\n");
            if find.is_empty() { replace }
            else {
                let n=if input.get("replace_all").bool() { old.matches(&find).count() } else { 1 };
                if n.checked_mul(replace.len())?>4*1024*1024 { return None }
                old.replacen(&find,&replace,n)
            }
        };
    crate::patch::file_patch(&name,before.map(|_|old.as_str()),&new)
}

fn lines(h:&mut Preview,kind:Kind,text:&str) {
    if text.is_empty() { h.line(kind,"〔空〕"); return }
    for s in text.split('\n') { h.line(kind,s.trim_end_matches('\r')); }
}

fn preview(p:&Project,tool:&str,input:&Json,before:Option<&str>)->Preview {
    let mut h=Preview::default();
    let field=|k:&str|input.get(k).str().unwrap_or("");
    if matches!(tool,"Agent"|"Task") {
        h.line(Kind::Heading,"Claude / 调用子代理");
        for k in ["subagent_type","name","model","description","prompt"] {
            if !field(k).is_empty() { h.line(Kind::Label,k); lines(&mut h,Kind::Text,field(k)); }
        }
    } else if tool=="Bash" {
        h.line(Kind::Heading,"Claude / 运行命令");
        h.line(Kind::Text,"以本机权限运行，可能修改项目外文件或访问网络。请核对完整命令。");
        h.line(Kind::Label,&format!("启动目录 {}",p.dir.display()));
        if let Some(ms)=input.get("timeout").num() { h.line(Kind::Label,&format!("超时 {ms} 毫秒")); }
        lines(&mut h,Kind::Code,field("command"));
    } else {
        let edit=tool=="Edit";
        let label=if edit && !field("old_string").is_empty() { if input.get("replace_all").bool() { "替换全部匹配内容" } else { "替换一处内容" } }
            else if before.is_some() { "覆盖整个文件" } else { "新建文件" };
        h.line(Kind::Heading,&format!("Claude / {label}"));
        h.line(Kind::Code,field("file_path"));
        if edit && !field("old_string").is_empty() {
            h.line(Kind::Label,"替换前");
            lines(&mut h,Kind::Remove,field("old_string"));
        } else if let Some(old)=before {
            h.line(Kind::Label,"原文件");
            lines(&mut h,Kind::Remove,old);
        }
        h.line(Kind::Label,"写入内容");
        lines(&mut h,Kind::Add,field(if edit { "new_string" } else { "content" }));
    }
    h
}

fn response(tag:&str,body:&str)->String {
    format!(r#"{{"type":"control_response","response":{{"subtype":"success","request_id":{},"response":{body}}}}}"#,quote(tag))
}

fn deny(tag:&str,message:&str)->String {
    response(tag,&format!(r#"{{"behavior":"deny","message":{}}}"#,quote(message)))
}

// 只回传已展示并校验过的参数，不接受权限范围扩展。
fn allow(tag:&str,input:&Json)->String {
    let Json::Obj(fields)=input else { return deny(tag,"参数无效") };
    let mut pairs=Vec::new();
    for (k,v) in fields {
        let value=match v {
            Json::Null=>continue,
            Json::Str(s)=>quote(s), Json::Bool(b)=>b.to_string(), Json::Num(n)=>n.to_string(),
            _=>return deny(tag,"不支持此参数"),
        };
        pairs.push(format!("{}:{value}",quote(k)));
    }
    response(tag,&format!(r#"{{"behavior":"allow","updatedInput":{{{}}}}}"#,pairs.join(",")))
}

impl Turn {
    pub(super) fn ask(&mut self,j:&Json,write:&Sender<String>,out:&Publisher)->Result<(),&'static str> {
        let tag=j.get("request_id").str().filter(|s|!s.is_empty()).ok_or("Claude 审批缺少编号")?;
        if self.interrupted.is_some() {
            return write.send(deny(tag,"本轮已停止")).map_err(|_|"无法取消审批")
        }
        let r=j.get("request");
        let Some(p)=self.project.as_ref().filter(|p|p.access==Access::Review && self.busy) else { return Err("当前会话不允许授权") };
        let item=r.get("tool_use_id").str().unwrap_or("");
        let tool=r.get("tool_name").str().unwrap_or("");
        let input=r.get("input");
        if r.get("subtype").str()!=Some("can_use_tool") || !self.request_ids.insert(tag.into())
            || self.pending.iter().any(|a|a.item==item) ||
            !self.tools.get(item).is_some_and(|op|op.name==tool && op.approved.is_none()) {
            return Err("Claude 审批与当前操作不一致，已断开")
        }
        let op=self.tools.get_mut(item).unwrap();
        let matched=op.original.take().is_some_and(|v|matches_call(&p.dir,tool,&v,input));
        let before=matched.then(||snapshot_if_allowed(p,tool,input).ok()).flatten();
        let Some(before)=before else {
            op.approved=Some(false);
            let why=if !matched { "审批内容与原操作不一致" }
                else if tool=="Bash" { "命令或参数超出可审批范围" }
                else if !supported(&p.dir,tool,input) { "工具或目标路径不在允许的项目范围内" }
                else { "无法读取原文件，请检查文件大小、编码和读取权限" };
            op.reason=Some(why);
            write.send(deny(tag,why)).map_err(|_|"发送拒绝失败")?;
            let _=out.send(Event::Activity(why.into()));
            return Ok(())
        };
        if let Some(path)=input.get("file_path").str() { op.path=path.into(); }
        let history=preview(p,tool,input,before.as_deref());
        let request=Request::local_approval(tag,item,matches!(tool,"Edit"|"Write"));
        self.pending.push(Approval { tag:tag.into(),item:item.into(),request:request.clone(),tool:tool.into(),input:input.clone(),before,checking:false });
        out.send(Event::Request(request,history)).map_err(|_|"审批窗口已关闭")
    }

    pub(super) fn command_to_check(&mut self,request:&RequestKey)->Option<String> {
        let a=self.pending.iter_mut().find(|a|a.request.matches(request) && a.tool=="Bash" && !a.checking)?;
        let cmd=a.input.get("command").str()?.to_owned();
        a.checking=true;
        Some(cmd)
    }

    pub(super) fn checked(&mut self,request:&RequestKey,result:Result<(),&'static str>,write:&Sender<String>,out:&Publisher)->Result<(),&'static str> {
        let Some(i)=self.pending.iter().position(|a|a.request.matches(request) && a.checking) else { return Ok(()) };
        self.decide(i,true,result.err(),write,out)
    }

    pub(super) fn answer(&mut self,request:&RequestKey,reply:Reply,write:&Sender<String>,out:&Publisher)->Result<(),&'static str> {
        let Some(i)=self.pending.iter().position(|a|a.request.matches(request) && !a.checking) else { return Ok(()) };
        let accept=matches!(reply,Reply::Accept);
        if accept && self.pending[i].tool=="Bash" { return Ok(()) }
        self.decide(i,accept,None,write,out)
    }

    fn decide(&mut self,i:usize,accept:bool,guard:Option<&'static str>,write:&Sender<String>,out:&Publisher)->Result<(),&'static str> {
        let a=self.pending.remove(i);
        let accept=accept && self.interrupted.is_none();
        let unchanged=accept && self.project.as_ref().is_some_and(|p|snapshot_if_allowed(p,&a.tool,&a.input).is_ok_and(|now|now==a.before));
        let reason=if accept && !unchanged { Some("文件或路径已变化，请重新核对") } else { guard };
        let granted=unchanged && reason.is_none();
        let message=if granted { allow(&a.tag,&a.input) }
            else { deny(&a.tag,reason.unwrap_or("用户拒绝了这次操作，不要重复请求或换工具重试")) };
        let Some(op)=self.tools.get_mut(&a.item) else { return Err("审批已失效") };
        op.approved=Some(granted);
        op.reason=reason;
        if granted && a.tool!="Bash" && let Some(p)=&self.project {
            op.patch=patch(&p.dir,&a.input,a.before.as_deref());
        }
        write.send(message).map_err(|_|"未能提交本次审批")?;
        let _=out.send(Event::Resolved(a.request.key()));
        if let Some(s)=op.reason { let _=out.send(Event::Activity(s.into())); }
        Ok(())
    }

    pub(super) fn cancel(&mut self,tag:Option<&str>,out:&Publisher) {
        self.pending.retain(|a|{
            if tag.is_some_and(|s|s!=a.tag) { return true }
            if let Some(op)=self.tools.get_mut(&a.item) { op.approved=Some(false); }
            let _=out.send(Event::Resolved(a.request.key()));
            false
        });
    }
}

fn snapshot_if_allowed(p:&Project,tool:&str,input:&Json)->std::io::Result<Option<String>> {
    if !supported(&p.dir,tool,input) { return Err(std::io::ErrorKind::PermissionDenied.into()) }
    snapshot(input)
}
