//! 在阅读线程按需展开已保存的回执或实时输出快照。
use super::{History,Kind,Row,content};
use crate::{json::Json,operation::*};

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

pub(super) fn details(item: &Json, stream: Option<&str>) -> Vec<Row> {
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
        h.line(Kind::Label,&format!("{action} {}{moved} +{a} −{d}",f.path));
        if f.diff.is_empty() && matches!(f.kind,"add"|"delete") { h.line(Kind::Output,"〔空文件〕"); }
        f.lines(|kind,number,line| {
            let start = h.rows.len();
            h.line(kind.into(),line);
            h.rows[start].number = number;
        });
    }
    let log = best_log(item,stream);
    for text in [log,field(item,"stdout"),field(item,"stderr"),field(item.get("error"),"message"),
        &content(item.get("result").get("content"),false),&content(item.get("contentItems"),false)] {
        if text.is_empty() { continue }
        h.push(Kind::Label,"原始输出");
        for line in text.lines() { h.line(Kind::Output,line); }
    }
    if h.rows.is_empty() { h.line(Kind::Label,"没有文字输出"); }
    h.rows
}
