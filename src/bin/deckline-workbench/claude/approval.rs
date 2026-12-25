//! Claude 原生的权限询问和提问。工作台显示成待办，用户答复后按原参数交回，只管当前这一次。
use super::*;
use crate::{codex::{RequestKind,requests::Question},language::tr,protocol::{Preview,Line as Kind,next_key}};
use std::{fs,path::Path};
#[cfg(test)]
mod tests;

pub(super) struct Approval {
    tag:String,
    pub item:String,
    pub request:Request,
    input:Json,
    before:Option<String>,
}

// 显示用的原文件。太大、不是文本或还不存在时只显示要写入的内容。
fn snapshot(input:&Json)->Option<String> {
    let name=input.get("file_path").str()?;
    fs::metadata(name).ok().filter(|m|m.is_file() && m.len()<=1024*1024)?;
    fs::read_to_string(name).ok()
}

// 只比较本次批准的内容，不把工作区里同时发生的其他改动算进来。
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
    if text.is_empty() { h.line(kind,tr("〔空〕","(empty)")); return }
    for s in text.split('\n') { h.line(kind,s.trim_end_matches('\r')); }
}

fn preview(p:&Project,tool:&str,input:&Json,before:Option<&str>)->Preview {
    let mut h=Preview::default();
    let field=|k:&str|input.get(k).str().unwrap_or("");
    match tool {
        "Bash"|"PowerShell"=>{
            h.line(Kind::Heading,tr("Claude / 运行命令","Claude / Run command"));
            h.line(Kind::Text,tr("以本机权限运行，可能修改项目外文件或访问网络。请核对完整命令。","Runs with your own rights. It may change files outside the project or use the network. Check the full command."));
            h.line(Kind::Label,&format!("{} {}",tr("启动目录","Folder"),p.dir.display()));
            if let Some(ms)=input.get("timeout").num() { h.line(Kind::Label,&format!("{} {ms} {}",tr("超时","Timeout"),tr("毫秒","ms"))); }
            lines(&mut h,Kind::Code,field("command"));
        }
        "Edit"|"Write"=>{
            let edit=tool=="Edit" && !field("old_string").is_empty();
            let label=if edit { if input.get("replace_all").bool() { tr("替换全部匹配内容","Replace every match") } else { tr("替换一处内容","Replace one match") } }
                else if before.is_some() { tr("覆盖整个文件","Overwrite the file") } else { tr("新建文件","New file") };
            h.line(Kind::Heading,&format!("Claude / {label}"));
            h.line(Kind::Code,field("file_path"));
            if edit {
                h.line(Kind::Label,tr("替换前","Before"));
                lines(&mut h,Kind::Remove,field("old_string"));
            } else if let Some(old)=before {
                h.line(Kind::Label,tr("原文件","Current file"));
                lines(&mut h,Kind::Remove,old);
            }
            h.line(Kind::Label,tr("写入内容","New content"));
            lines(&mut h,Kind::Add,field(if tool=="Edit" { "new_string" } else { "content" }));
        }
        "ExitPlanMode"=>{
            h.line(Kind::Heading,tr("Claude / 按这份计划开始","Claude / Start with this plan"));
            lines(&mut h,Kind::Text,field("plan"));
        }
        _=>{
            h.line(Kind::Heading,&format!("Claude / {}",crate::operation::shown(&describe(tool,input).0)));
            let Json::Obj(fields)=input else { return h };
            let mut fields=fields.iter().collect::<Vec<_>>();
            fields.sort_by_key(|(k,_)|k.as_str());
            for (k,v) in fields {
                h.line(Kind::Label,k);
                lines(&mut h,Kind::Text,&v.str().map_or_else(||v.to_string(),str::to_owned));
            }
        }
    }
    h
}

// Claude 的提问可以自己写答案，也可以多选。多选时把选中的几项写在自定义回答里。
fn questions(input:&Json)->Option<RequestKind> {
    let questions=input.get("questions").arr().iter().map(|q|{
        let text=q.get("question").str().filter(|s|!s.trim().is_empty())?;
        let options=q.get("options").arr().iter().filter_map(|o|Some((o.get("label").str()?.to_owned(),o.get("description").str().unwrap_or("").to_owned()))).collect();
        let more=if q.get("multiSelect").bool() { tr(" · 可多选，写在下方"," · choose several by typing below") } else { "" };
        Some(Question { id:text.into(),title:q.get("header").str().unwrap_or("").into(),text:format!("{text}{more}"),options,custom:true })
    }).collect::<Option<Vec<_>>>()?;
    (!questions.is_empty()).then_some(RequestKind::Ask { questions,blocking:true })
}

fn response(tag:&str,body:&str)->String {
    format!(r#"{{"type":"control_response","response":{{"subtype":"success","request_id":{},"response":{body}}}}}"#,quote(tag))
}
fn deny(tag:&str,message:&str)->String { response(tag,&format!(r#"{{"behavior":"deny","message":{}}}"#,quote(message))) }
fn allow(tag:&str,input:&Json)->String { response(tag,&format!(r#"{{"behavior":"allow","updatedInput":{input}}}"#)) }

impl Turn {
    pub(super) fn ask(&mut self,j:&Json,write:&Sender<String>,out:&Publisher)->Result<(),&'static str> {
        let tag=j.get("request_id").str().filter(|s|!s.is_empty()).ok_or(tr("Claude 审批缺少编号","Claude sent an approval without an ID"))?;
        let r=j.get("request");
        let send=|line:String|write.send(line).map_err(|_|tr("无法答复 Claude 的询问","Could not answer Claude"));
        if r.get("subtype").str()!=Some("can_use_tool") {
            return send(format!(r#"{{"type":"control_response","response":{{"subtype":"error","request_id":{},"error":"Not supported by Deckline"}}}}"#,quote(tag)))
        }
        let Some(p)=self.project.as_ref().filter(|p|p.access!=Access::Read && self.busy) else { return send(deny(tag,tr("当前会话不能授权","This chat can't approve actions"))) };
        if self.interrupted.is_some() { return send(deny(tag,tr("本轮已停止","This turn was stopped"))) }
        let (item,tool,input)=(r.get("tool_use_id").str().unwrap_or(""),r.get("tool_name").str().unwrap_or(""),r.get("input"));
        let before=snapshot(input);
        let request=match if tool=="AskUserQuestion" { questions(input) } else { None } {
            Some(kind)=>Request { id:next_key(),tag:tag.into(),item:item.into(),kind },
            None=>Request::local_approval(tag,item,matches!(tool,"Edit"|"Write"|"NotebookEdit")),
        };
        let history=preview(p,tool,input,before.as_deref());
        self.pending.push(Approval { tag:tag.into(),item:item.into(),request:request.clone(),input:input.clone(),before });
        out.send(Event::Request(request,history)).map_err(|_|tr("审批窗口已关闭","The approval window is closed"))
    }

    pub(super) fn answer(&mut self,request:&RequestKey,reply:Reply,write:&Sender<String>,out:&Publisher)->Result<(),&'static str> {
        let Some(i)=self.pending.iter().position(|a|a.request.matches(request)) else { return Ok(()) };
        let mut a=self.pending.remove(i);
        let granted=self.interrupted.is_none() && match (&a.request.kind,reply) {
            (RequestKind::Ask { questions,.. },Reply::Answer(values)) if questions.len()==values.len()=>{
                let answers=questions.iter().zip(values).map(|(q,v)|(q.id.clone(),Json::Str(v))).collect();
                if let Json::Obj(fields)=&mut a.input { fields.insert("answers".into(),Json::Obj(answers)); }
                true
            }
            (RequestKind::Approval {..},Reply::Accept)=>true,
            _=>false,
        };
        if let Some(op)=self.tools.get_mut(&a.item) {
            op.approved=Some(granted);
            if granted && let Some(p)=&self.project { op.patch=patch(&p.dir,&a.input,a.before.as_deref()); }
        }
        write.send(if granted { allow(&a.tag,&a.input) } else { deny(&a.tag,tr("用户拒绝了这次操作，不要重复请求或换工具重试","The user declined this. Do not ask again or retry with another tool")) }).map_err(|_|tr("未能提交本次审批","Could not submit this approval"))?;
        let _=out.send(Event::Resolved(a.request.key()));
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
