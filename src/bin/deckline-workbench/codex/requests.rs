//! 服务端请求独立于客户端的序号。只能回答当前这一次请求，不能把上轮的点击用在新请求上。
use super::{Event,Turn,field};
use crate::{protocol::{Preview,Line as Kind,RequestId,next_key},json::{Json,quote},language::tr};
use std::collections::HashSet;

// tag 只能在原服务内解释，同一 tag 可在撤回、换轮或换会话后重用。
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct RequestKey {
    pub id:RequestId,
    pub(crate) tag:String,
}

#[derive(Clone,Debug)]
pub struct Question {
    pub(crate) id: String,
    pub title: String,
    pub text: String,
    pub options: Vec<(String,String)>,
    pub custom: bool,
}

#[derive(Clone,Debug)]
pub enum RequestKind {
    Relay { text:String },
    RelayEdit { path:String },
    Ask { questions: Vec<Question>, blocking: bool },
    Approval { once: bool, file: bool },
    Permissions,
}

#[derive(Clone,Debug)]
pub struct Request {
    pub id:RequestId,
    pub(crate) tag: String,
    pub(crate) item: String,
    pub kind: RequestKind,
}

pub enum Reply {
    Answer(Vec<String>),
    Accept,
    Decline,
}

pub struct Plan {
    pub steps: Vec<(String,String)>,
    pub explanation: String,
}

impl Plan {
    pub(super) fn parse(p: &Json) -> Self {
        let steps=p.get("plan").arr().iter().map(|step| (field(step,"step").into(),field(step,"status").into())).collect();
        Self { steps,explanation:field(p,"explanation").into() }
    }
}

pub(crate) fn tag(id: &Json) -> Option<String> {
    match id {
        Json::Str(s) => Some(quote(s)),
        Json::Num(n) if n.fract()==0. && n.abs()<9_007_199_254_740_992. => Some((*n as i64).to_string()),
        _ => None,
    }
}

impl Request {
    pub fn key(&self)->RequestKey { RequestKey { id:self.id,tag:self.tag.clone() } }
    pub fn matches(&self,key:&RequestKey)->bool { self.id==key.id && self.tag==key.tag }

    // 工作台内部提问只在本地解除，不能作为权限或命令回执发给服务。
    pub(crate) fn relay(text:String)->Self {
        Self { id:next_key(),tag:String::new(),item:String::new(),kind:RequestKind::Relay { text } }
    }

    pub(crate) fn relay_edit(path:String)->Self {
        Self { id:next_key(),tag:String::new(),item:String::new(),kind:RequestKind::RelayEdit {path} }
    }

    pub(crate) fn local_approval(tag:&str,item:&str,file:bool)->Self {
        Self { id:next_key(),tag:tag.into(),item:item.into(),kind:RequestKind::Approval { once:true,file } }
    }

    pub fn label(&self) -> &'static str {
        match self.kind {
            RequestKind::Relay {..} => "接力等回答",
            RequestKind::RelayEdit {..} => "修改待审批",
            RequestKind::Ask { blocking:true,.. } => "等待回答",
            RequestKind::Ask { blocking:false,.. } => "有问题待答",
            RequestKind::Approval { file:true,.. } => "文件待审批",
            RequestKind::Approval { file:false,.. } => "命令待审批",
            RequestKind::Permissions => "额外权限请求",
        }
    }

    fn response(&self, reply: Reply) -> Option<String> {
        let body=match (&self.kind,reply) {
            (RequestKind::Ask { questions,.. },Reply::Answer(values)) if questions.len()==values.len() => {
                let mut fields=Vec::new();
                for (q,value) in questions.iter().zip(values) {
                    if value.trim().is_empty() || !q.custom && !q.options.iter().any(|(s,_)|s==&value) { return None }
                    fields.push(format!(r#"{}:{{"answers":[{}]}}"#,quote(&q.id),quote(&value)));
                }
                format!(r#"{{"answers":{{{}}}}}"#,fields.join(","))
            }
            (RequestKind::Approval { once:true,.. },Reply::Accept) => r#"{"decision":"accept"}"#.into(),
            (RequestKind::Approval { .. },Reply::Decline) => r#"{"decision":"decline"}"#.into(),
            (RequestKind::Permissions,Reply::Decline) => r#"{"permissions":{},"scope":"turn"}"#.into(),
            _ => return None,
        };
        Some(format!(r#"{{"id":{},"result":{body}}}"#,self.tag))
    }
}

fn questions(p: &Json) -> Option<RequestKind> {
    let mut seen=HashSet::new();
    let mut questions=Vec::new();
    for q in p.get("questions").arr() {
        let id=field(q,"id");
        let text=field(q,"question");
        if q.get("isSecret").bool() || id.is_empty() || text.trim().is_empty() || !seen.insert(id) { return None }
        let options: Vec<_>=q.get("options").arr().iter().filter(|o|!field(o,"label").trim().is_empty())
            .map(|o|(field(o,"label").to_owned(),field(o,"description").to_owned())).collect();
        let custom=q.get("isOther").bool() || options.is_empty();
        questions.push(Question { id:id.into(),title:field(q,"header").into(),text:text.into(),options,custom });
    }
    if questions.is_empty() { return None }
    Some(RequestKind::Ask { questions,blocking:p.get("isBlocking").bool() })
}

fn command_review(p: &Json,h: &mut Preview) -> bool {
    let cmd=field(p,"command");
    let cwd=field(p,"cwd");
    h.line(Kind::Heading,tr("执行命令 / 仅本次","Run command / this time only"));
    h.line(Kind::Text,tr("允许后，命令可能在只读沙箱外运行，能够修改文件或访问网络。请核对完整命令。","Once allowed, it may run outside the read-only sandbox, change files or use the network. Check the full command."));
    h.line(Kind::Label,cwd);
    for line in cmd.lines() { h.line(Kind::Code,line); }
    let host=field(p.get("networkApprovalContext"),"host");
    if !host.is_empty() { h.line(Kind::Text,&format!("{} · {host}",tr("网络访问","Network"))); }
    let choices=p.get("availableDecisions");
    let local=matches!(p.get("environmentId"),Json::Null) || p.get("environmentId").str()==Some("local");
    let command=matches!(p.get("kind"),Json::Null) || p.get("kind").str()==Some("command");
    local && command && !cmd.trim().is_empty() && !cwd.trim().is_empty()
        && ["networkApprovalContext","additionalPermissions"].iter().all(|k|matches!(p.get(k),Json::Null))
        && (matches!(choices,Json::Null) || choices.arr().iter().any(|d|d.str()==Some("accept")))
}

fn file_review(p: &Json,patch: Option<&Json>,h: &mut Preview) -> bool {
    h.line(Kind::Heading,tr("修改文件 / 仅本次","Edit files / this time only"));
    h.line(Kind::Text,tr("请核对下方所有路径和改动。本次允许后，Codex 会尝试应用整份补丁。","Check every path and change below. Once allowed, Codex applies the whole patch."));
    let root=field(p,"grantRoot");
    if !root.is_empty() { h.line(Kind::Label,&format!("{} · {root}",tr("请求持续写入目录","Asks to keep writing to"))); }
    let Some(patch)=patch else { return false };
    let changes=patch.get("changes").arr();
    h.patch_preview(patch);
    matches!(p.get("grantRoot"),Json::Null) && !changes.is_empty() && changes.iter().all(|f| {
        !field(f,"path").trim().is_empty() && f.get("diff").str().is_some()
            && matches!(field(f.get("kind"),"type"),"add"|"delete"|"update")
    })
}

impl Turn {
    pub(super) fn receive(&mut self, method: &str, tag: String, p: &Json, review: bool) -> Option<Event> {
        let item=field(p,"itemId");
        if self.id.is_empty() || field(p,"turnId")!=self.id || item.is_empty() || self.requests.contains_key(&tag) || self.submitted.contains_key(&tag) { return None }
        let mut h=Preview::default();
        let kind=match method {
            "item/tool/requestUserInput" => questions(p)?,
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                let file=method=="item/fileChange/requestApproval";
                let supported=if file { file_review(p,self.patches.get(item),&mut h) } else { command_review(p,&mut h) };
                if !review { h.line(Kind::Remove,tr("当前会话为只读，不能授权。","This chat is read-only. Nothing can be allowed here.")); }
                else if !supported { h.line(Kind::Remove,tr("操作信息不完整或涉及额外权限，本次只能拒绝。","Details are missing or extra permissions are involved. It can only be denied.")); }
                RequestKind::Approval { once:review && supported,file }
            }
            "item/permissions/requestApproval" => {
                h.line(Kind::Heading,tr("额外权限","Extra permissions"));
                h.line(Kind::Text,tr("当前工作台不授予整轮或整个会话的额外权限。可以拒绝并让 Codex 继续。","The workbench never grants extra permissions for a whole turn or chat. Deny it and Codex carries on."));
                h.line(Kind::Label,field(p,"cwd"));
                let permissions=p.get("permissions");
                if permissions.get("network").get("enabled").bool() { h.line(Kind::Text,tr("申请访问网络","Wants to use the network")); }
                for (key,label) in [("read",tr("读取","Read")),("write",tr("写入","Write"))] {
                    for path in permissions.get("fileSystem").get(key).arr().iter().filter_map(Json::str) {
                        h.line(Kind::Code,&format!("{label}    {path}"));
                    }
                }
                RequestKind::Permissions
            }
            _ => return None,
        };
        if let Some(reason)=p.get("reason").str() { h.line(Kind::Text,&format!("{}    {reason}",tr("申请理由","Reason"))); }
        let request=Request { id:next_key(),tag:tag.clone(),item:item.into(),kind };
        self.requests.insert(tag,request.clone());
        Some(Event::Request(request,h))
    }

    pub(super) fn answer(&mut self, key: &RequestKey, reply: Reply) -> Option<String> {
        let request=self.requests.get(&key.tag)?;
        if self.id.is_empty() || !request.matches(key) { return None }
        // 权限、问题和选项只取后端仍在等待的原件。
        let line=request.response(reply)?;
        self.requests.remove(&key.tag);
        self.submitted.insert(key.tag.clone(),key.clone());
        Some(line)
    }

    pub(super) fn resolved(&mut self, p: &Json) -> Option<Event> {
        let id=tag(p.get("requestId"))?;
        self.requests.remove(&id).map(|r|r.key()).or_else(||self.submitted.remove(&id)).map(Event::Resolved)
    }

    // 如果审批期间补丁内容变了，旧的确认按钮必须失效。等服务重新发出请求。
    pub(super) fn replace_patch(&mut self, id: &str, item: &Json) -> Vec<Request> {
        let mut stale=Vec::new();
        if self.patches.get(id).is_some_and(|j|j.get("changes")!=item.get("changes")) {
            self.requests.retain(|_,r| {
                if r.item==id && matches!(r.kind,RequestKind::Approval { file:true,.. }) { stale.push(r.clone()); false }
                else { true }
            });
        }
        self.patches.insert(id.into(),item.clone());
        stale
    }

    pub(super) fn cancel_request(r: &Request) -> String {
        format!(r#"{{"id":{},"result":{{"decision":"decline"}}}}"#,r.tag)
    }
}
