//! 本地记录的显示模型。按行读取，只保留可见消息和操作内容，不保留图片编码、系统指令或推理。
use crate::json::Json;
#[path = "pages.rs"]
mod pages;
#[path = "operation.rs"]
pub mod operation;
use operation::{Operation,State,Stream};
use std::{collections::HashMap, fs::File, hash::{DefaultHasher, Hash, Hasher}, io::{BufRead, BufReader, Read, Seek, SeekFrom}, path::{Path, PathBuf}, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User, Answer, Progress, Heading, Text, Code, Add, Remove, Table, Tool, Output, Label, Choice(usize,bool),
}

#[derive(Debug)]
pub struct Row {
    pub kind: Kind,
    pub state: State,
    pub number: Option<u32>,
    pub continued: bool,
    pub text: String,
    pub details: Option<Vec<Row>>,
}

#[derive(Default)]
pub struct History {
    pub last: crate::codex::usage::LastTurn,
    pub rows: Vec<Row>,
    pages: pages::Pages,
    pub cache_error: bool,
    pub outputs: HashMap<usize, Output>,
    active: HashMap<String,usize>,
    last_read: Option<(usize,std::collections::BTreeSet<String>)>,
    fence: Option<(&'static str,bool,u32)>,
    pub questions: Vec<(usize, String)>,
    pub calls: usize,
    pub operations: usize,
    pub paired: usize,
    pub invalid: usize,
}

// 折叠时只留操作和返回值的位置，不把整份脚本或补丁常驻内存。
#[derive(Clone,Default)]
pub struct Output(Vec<Source>);

#[derive(Clone)]
enum Source {
    Record(Segment),
    Live(Arc<Json>,Stream),
    Packed(Arc<pages::Page>,Stream),
}

#[derive(Clone)]
struct Segment {
    path: Arc<PathBuf>,
    start: u64,
    bytes: usize,
    fingerprint: u64,
    input: bool,
}

fn fingerprint(line: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    line.hash(&mut hash);
    hash.finish()
}

impl Output {
    pub fn same_version(&self, other: &Self) -> bool {
        self.0.len()==other.0.len() && match (self.0.last(),other.0.last()) {
            (Some(Source::Live(a,_)),Some(Source::Live(b,_))) => Arc::ptr_eq(a,b),
            (Some(Source::Packed(a,_)),Some(Source::Packed(b,_))) => Arc::ptr_eq(a,b),
            (Some(Source::Record(_)),Some(Source::Record(_))) => true,
            _ => false,
        }
    }

    pub fn load(&self) -> Result<Vec<Row>, String> {
        let mut rows = Vec::new();
        for source in &self.0 {
            rows.extend(match source {
                Source::Record(s) => s.load()?,
                Source::Live(j,stream) => operation::details(j,Some(stream)),
                Source::Packed(page,stream) => {
                    let raw=page.unpack().ok_or("无法解压工具输出")?;
                    let value=record(&raw).ok_or("无法解析工具输出")?;
                    operation::details(value.get("params").get("item"),Some(stream))
                }
            });
        }
        Ok(rows)
    }
}

impl Segment {
    fn load(&self) -> Result<Vec<Row>, String> {
        let mut file = File::open(&*self.path).map_err(|e| format!("无法打开原记录 · {e}"))?;
        let mut buf = vec![0; self.bytes];
        file.seek(SeekFrom::Start(self.start)).and_then(|_| file.read_exact(&mut buf)).map_err(|e| format!("读取输出失败 · {e}"))?;
        let s = std::str::from_utf8(&buf).map_err(|_| "记录编码已改变")?;
        if fingerprint(s) != self.fingerprint { return Err("原记录已改变，请重新打开".into()) }
        let obj = record(s.trim_start_matches('\u{feff}').trim()).ok_or("无法解析输出")?;
        if let Some(j) = structured(&obj) { return Ok(operation::details(j,None)) }
        let p = if obj.get("type").str() == Some("response_item") { obj.get("payload") } else { &obj };
        if self.input { return Ok(detail_rows("操作",p.get("input").str().or_else(|| p.get("arguments").str()).unwrap_or(""))) }
        Ok(detail_rows("返回内容",&content(p.get("output"),false)))
    }
}

fn detail_rows(label: &str, body: &str) -> Vec<Row> {
    let mut detail = History::default();
    detail.push(Kind::Label, label);
    for line in body.lines() { detail.line(Kind::Output, line); }
    detail.rows
}

impl History {
    pub fn patch_preview(&mut self, item: &Json) {
        self.rows.extend(operation::details(item,None));
        self.pages.seal(&mut self.rows);
    }

    pub fn review() -> Self {
        let mut h=Self::default();
        h.line(Kind::Heading,"Codex   /   逐次审批");
        h.line(Kind::Text,"默认在只读沙箱中工作。申请执行沙箱外的命令或应用补丁时，先由你核对。本次允许不会自动批准下一次请求。");
        h.line(Kind::Text,"沙箱外命令可能修改其他目录或访问网络。只允许你能确认用途的命令。重新打开历史时恢复为只读。");
        h
    }

    pub fn from_rollout(path: &Path) -> Result<Self,String> {
        read(path,&std::sync::atomic::AtomicBool::new(false))
    }

    pub fn welcome(temporary: bool) -> Self {
        let mut h = Self::default();
        h.push(Kind::Heading,if temporary { "Codex   /   只读临时会话" } else { "Codex   /   新会话 · 只读" });
        h.push(Kind::Text,if temporary { "切换后临时会话仍在后台，关闭该会话或窗口时结束，不会出现在历史列表中。" }
            else { "首条消息发送后由本机 Codex 保存。点右上角「会话」可以新建或继续之前的对话。" });
        h.push(Kind::Text,"发送时使用本机中文版 Codex 的登录和额度。");
        h.push(Kind::Text,"本地预览的历史和草稿不会随消息一起发送。");
        if let Ok(path) = crate::codex::workspace() {
            h.push(Kind::Label,format!("工作目录    {}",path.display()));
        }
        h
    }

    pub fn begin(&mut self, prompt: &str, label: &str) {
        self.fence=None;
        self.message(Kind::User,prompt);
        self.push(Kind::Answer,label);
        self.push(Kind::Text,"");
    }

    // 流式更新只改尚未封存的尾行，换行后才把前面的完整块交给缓存。
    pub fn append(&mut self, chunk: &str) {
        if self.rows.last().is_none_or(|r| r.kind!=Kind::Text) { self.push(Kind::Text,""); }
        for part in chunk.split_inclusive('\n') {
            for c in part.chars() {
                if c == '\n' {
                    if self.fence.is_none() && let Some(row)=self.rows.last_mut() && !row.continued && table_rule(&row.text) {
                        row.text.clear();
                        continue
                    }
                    self.format_tail();
                    if self.rows.last().is_some_and(|r|r.kind==Kind::Label && r.text.is_empty()) {
                        self.rows.last_mut().unwrap().kind=Kind::Text;
                        continue
                    }
                    self.pages.seal(&mut self.rows);
                    self.push(Kind::Text,"");
                } else {
                    if self.rows.last().unwrap().text.len()+c.len_utf8()>4096 {
                        self.format_tail();
                        self.pages.seal(&mut self.rows);
                        let n = self.push(Kind::Text,"");
                        self.rows[n].continued = true;
                    }
                    self.rows.last_mut().unwrap().text.push(c);
                }
            }
        }
    }

    fn format_tail(&mut self) {
        let Some(row) = self.rows.last_mut() else { return };
        if row.kind!=Kind::Text { return }
        let line = row.text.trim_end_matches('\r');
        let t = line.trim();
        if let Some((mark,diff,n)) = &mut self.fence {
            if !row.continued && t==*mark {
                row.kind=Kind::Label;
                row.text.clear();
                self.fence=None;
            } else {
                if !row.continued { *n+=1; row.number=Some(*n); }
                row.kind=code_kind(*diff,line);
            }
        } else if !row.continued {
            if let Some(mark) = ["~~~","```"].into_iter().find(|m| t.starts_with(m)) {
                let lang = t[3..].trim();
                self.fence=Some((mark,matches!(lang,"diff"|"patch"),0));
                row.kind=Kind::Label;
                row.text=if lang.is_empty() { "代码".into() } else { lang.into() };
            } else if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
                row.kind=Kind::Heading;
                row.text=t.trim_start_matches('#').trim_start().into();
            } else if t.starts_with('|') && t.ends_with('|') && (2..=12).contains(&t.matches('|').count()) {
                row.kind=Kind::Table;
                row.text=t.trim_matches('|').into();
            } else if let Some(body) = t.strip_prefix("- ").or_else(||t.strip_prefix("* ")) {
                row.text=format!("•  {body}");
            }
        }
    }

    pub fn text(&mut self, n: usize) -> &str {
        if let Some(text) = self.pages.text(&self.rows,n) { return text }
        self.cache_error = true;
        ""
    }

    fn push(&mut self, kind: Kind, text: impl Into<String>) -> usize {
        let index = self.rows.len();
        self.rows.push(Row { kind, state:State::Unknown, number:None, continued: false, text: text.into(), details: None });
        index
    }

    pub fn operation(&mut self, op: Operation) -> usize {
        let mut slot = None;
        if !self.active.contains_key(&op.id) {
            self.format_tail();
            self.fence=None;
            if self.rows.last().is_some_and(|r| r.kind==Kind::Text && r.text.is_empty() && !r.continued) {
                slot=Some(self.rows.len()-1);
            }
        }
        self.tool(op,None,slot)
    }

    fn tool(&mut self, op: Operation, record: Option<Segment>, wrapper: Option<usize>) -> usize {
        let pending = self.active.remove(&op.id);
        if pending.is_none() { self.operations+=1; }
        let merge = self.last_read.as_ref().filter(|(i,_)| {
            !op.reads.is_empty() && i+1==self.rows.len() && self.rows[*i].state==State::Passed
                && self.rows[*i].details.as_ref().is_some_and(Vec::is_empty)
        }).map(|v|v.0);
        let index = pending.or(wrapper).or(merge).unwrap_or_else(|| self.push(Kind::Tool,""));
        if op.state==State::Running { self.active.insert(op.id,index); }
        let row = &mut self.rows[index];
        row.kind=Kind::Tool;
        row.state=op.state;
        row.text=op.title;
        if !op.reads.is_empty() {
            if let Some((i,files)) = &mut self.last_read && *i==index {
                files.extend(op.reads);
                if self.outputs.get(&index).is_some_and(|o|o.0.len()>1) || merge.is_some() {
                    row.text = if op.state==State::Passed { format!("完成    {}",operation::read_title(files.len(),files.first().unwrap())) }
                        else { format!("{}    ·    本组 {} 个文件",row.text,files.len()) };
                }
            } else { self.last_read=Some((index,op.reads.into_iter().collect())); }
        }
        row.details.get_or_insert_with(Vec::new);
        let output = self.outputs.entry(index).or_default();
        if pending.is_some() { output.0.pop(); }
        if let Some(s) = record { output.0.push(Source::Record(s)); }
        else {
            output.0.push(match op.body {
                operation::Body::Item(j) => Source::Live(j,op.stream),
                operation::Body::Packed(p) => Source::Packed(p,op.stream),
            });
        }
        index
    }

    pub fn finish(&mut self, stopped: bool) -> Vec<usize> {
        self.format_tail();
        self.fence=None;
        self.active.drain().map(|(_,i)| {
            let row = &mut self.rows[i];
            row.state = if stopped { State::Stopped } else { State::Unknown };
            let label = if stopped { "已停止" } else { "结果未知" };
            row.text = row.text.replacen("运行中",label,1);
            i
        }).collect()
    }

    fn message(&mut self, kind: Kind, text: &str) {
        if text.trim().is_empty() { return }
        match kind {
            Kind::User => {
                self.questions.push((self.rows.len(), text.split_whitespace().take(12).map(|s| s.chars().take(50).collect::<String>()).collect::<Vec<_>>().join(" ")));
                self.push(kind, format!("你    #{}", self.questions.len()));
            }
            Kind::Answer => { self.push(kind, "Codex    /    回复"); }
            Kind::Progress => { self.push(kind, "Codex    /    进度"); }
            _ => {}
        }
        let mut fence = None;
        let mut table = false;
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let trim = line.trim();
            if let Some((mark, diff, n)) = fence {
                if trim==mark { fence = None; continue }
                let first=self.rows.len();
                self.line(code_kind(diff,line),line);
                self.rows[first].number=Some(n);
                fence=Some((mark,diff,n+1));
                continue
            }
            if let Some(mark) = ["```", "~~~"].into_iter().find(|m| trim.starts_with(m)) {
                let lang = trim[3..].trim();
                fence = Some((mark, matches!(lang, "diff" | "patch"),1));
                self.line(Kind::Label, if lang.is_empty() { "代码" } else { lang });
                continue
            }
            if !trim.contains('|') { table = false }
            if trim.is_empty() { continue }
            if trim.contains('|') && lines.peek().is_some_and(|s|table_rule(s)) {
                table = true;
                lines.next();
            }
            if table && trim.matches('|').count() <= 12 {
                self.line(Kind::Table, trim.trim_matches('|'));
            } else if trim.starts_with('#') && trim.trim_start_matches('#').starts_with(' ') {
                self.line(Kind::Heading, trim.trim_start_matches('#').trim_start());
            } else if kind == Kind::User {
                self.line(Kind::User, line);
            } else if let Some(body) = trim.strip_prefix("- ").or_else(||trim.strip_prefix("* ")) {
                self.line(Kind::Text,&format!("•  {body}"));
            } else {
                self.line(Kind::Text, line);
            }
        }
        self.pages.seal(&mut self.rows);
    }

    // 避免整段超长输出交给一个 DirectWrite 布局。分界处不切断 UTF-8 字符。
    pub fn line(&mut self, kind: Kind, mut line: &str) {
        let first = self.rows.len();
        while line.len() > 4096 {
            let end = line.floor_char_boundary(4096);
            self.push(kind, &line[..end]);
            line = &line[end..];
        }
        self.push(kind, line);
        for part in &mut self.rows[first+1..] { part.continued = true; }
    }

    fn detail(&mut self, index: usize, label: &str, body: &str) {
        self.rows[index].details.get_or_insert_with(Vec::new).extend(detail_rows(label, body));
    }

    pub fn demo(rounds: usize) -> Self {
        let mut h = Self::default();
        let topics = ["增量刷新", "缓存回收", "输入延迟", "多窗口滚动", "日志折叠", "断线恢复"];
        for i in 0..rounds {
            let topic = topics[i % topics.len()];
            h.message(Kind::User, &format!("第 {} 轮 · {topic}，帮我检查这次改动，列出验证结果。", i + 1));
            h.message(Kind::Progress, "正在检查消息列表和可见区域，核对滚动前后的显示位置。");
            let at = h.push(Kind::Tool, "读取文件    reader.rs    ·    已返回");
            h.detail(at, "操作", "读取 reader.rs");
            h.detail(at, "返回内容", "fn paint(view: &View) {\n    draw(view.visible_rows());\n}");
            h.calls += 1;
            h.paired += 1;
            h.message(Kind::Answer, &format!("## {topic} · 验证记录\n只绘制屏幕内的消息。向上翻阅时保留阅读位置，回到底部后跟随新消息。\n\n| 场景 | 操作 | 预期 |\n| --- | --- | --- |\n| 查看历史 | 向上滚动 | 保留当前位置 |\n| 持续输出 | 回到末尾 | 跟随最新内容 |\n\n```diff\n- draw(history);\n+ draw(view.visible_rows());\n```\n```rust\nfn paint(view: &View) {{\n    draw(view.visible_rows());\n}}\n```\n示例结束。以上内容只用于检查排版。"));
        }
        h
    }
}

fn table_rule(line: &str) -> bool {
    line.contains('|') && line.contains("---") && line.trim().chars().all(|c| "|-: \t".contains(c))
}

fn code_kind(diff: bool,line: &str) -> Kind {
    match (diff,line.as_bytes().first()) {
        (true,Some(b'+')) => Kind::Add,
        (true,Some(b'-')) => Kind::Remove,
        _ => Kind::Code,
    }
}

fn content(value: &Json, user: bool) -> String {
    if let Some(s) = value.str() { return s.to_owned() }
    let mut parts = Vec::new();
    for p in value.arr() {
        let t = p.get("type").str().unwrap_or("");
        if matches!(t, "input_image" | "image" | "output_image") { parts.push("〔图片〕"); continue }
        if !matches!(t, "input_text" | "output_text" | "text" | "") { continue }
        let s = p.get("text").str().or_else(|| p.str()).unwrap_or("");
        if user && (s.starts_with("# AGENTS.md instructions") || s.starts_with("<environment_context>") || s.starts_with("<image name=") || s == "</image>") { continue }
        if !s.is_empty() { parts.push(s) }
    }
    parts.join("\n")
}

// 仓库里的 JSON 解析器使用递归。先拦下异常嵌套的外部输入，忽略字符串内的括号。
fn record(s: &str) -> Option<Json> {
    let (mut depth, mut quoted, mut escape) = (0u32, false, false);
    for b in s.bytes() {
        if escape { escape = false; continue }
        match b {
            b'\\' if quoted => escape = true,
            b'"' => quoted = !quoted,
            b'[' | b'{' if !quoted => { depth += 1; if depth > 96 { return None } }
            b']' | b'}' if !quoted => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    Json::parse(s)
}

pub fn read(path: &Path, cancelled: &std::sync::atomic::AtomicBool) -> Result<History, String> {
    let file = File::open(path).map_err(|e| format!("无法打开文件 · {e}"))?;
    parse(BufReader::new(file),Some((Arc::new(path.to_owned()),cancelled))).map_err(|e| format!("读取失败 · {e}"))
}

fn structured(obj: &Json) -> Option<&Json> {
    let payload = obj.get("payload");
    match obj.get("type").str()? {
        "event_msg" if payload.get("type").str()==Some("item_completed") => Some(payload.get("item")),
        "item/completed" => Some(obj.get("params").get("item")),
        "commandExecution" | "fileChange" | "CommandExecution" | "FileChange" => Some(obj),
        _ => None,
    }
}

pub(super) fn parse(mut input: impl BufRead, source: Option<(Arc<PathBuf>, &std::sync::atomic::AtomicBool)>) -> std::io::Result<History> {
    let mut h = History::default();
    let mut pending: HashMap<String,(usize,bool)> = HashMap::new();
    let mut raw = Vec::new();
    let mut offset = 0;
    loop {
        if source.as_ref().is_some_and(|(_,stop)| stop.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(std::io::ErrorKind::Interrupted.into())
        }
        raw.clear();
        let start = offset;
        let bytes = input.read_until(b'\n',&mut raw)?;
        if bytes == 0 { break }
        offset += bytes as u64;
        let Ok(line) = std::str::from_utf8(&raw) else { h.invalid += 1; continue };
        let s = line.trim_start_matches('\u{feff}').trim();
        if s.is_empty() { continue }
        let Some(obj) = record(s) else { h.invalid += 1; continue };
        h.last.record(&obj);
        let segment = |input| source.as_ref().map(|(path,_)| Segment { path:path.clone(),start,bytes,fingerprint:fingerprint(line),input });
        // 本地记录把执行细节放在 item_completed，外层 exec 的返回只证明调用结束。
        if let Some(j) = structured(&obj) {
            if let Some(op) = Operation::new(Arc::new(j.clone()),Stream::default(),true) {
                let mut wrapper = pending.get(&op.id).or_else(|| {
                    if pending.len()!=1 { return None }
                    pending.values().find(|(i,exec)| *exec && i+1==h.rows.len())
                }).map(|v|v.0).filter(|&i|h.rows[i].text.ends_with("未见返回"));
                // 连续读文件时，合并只有调用头、还没有独立正文的外层记录。
                if let Some(i)=wrapper && i+1==h.rows.len() && !op.reads.is_empty()
                    && h.last_read.as_ref().is_some_and(|(prev,_)|*prev+1==i && h.rows[*prev].state==State::Passed)
                    && let Some(input)=h.outputs.remove(&i) {
                    h.rows.pop();
                    h.outputs.entry(i-1).or_default().0.extend(input.0);
                    for (index,_) in pending.values_mut() { if *index==i { *index=i-1; } }
                    wrapper=Some(i-1);
                }
                h.tool(op,segment(false),wrapper);
            }
            continue
        }
        let p = match obj.get("type").str() {
            Some("response_item") => obj.get("payload"),
            Some("event_msg" | "session_meta" | "turn_context") => continue,
            _ => &obj,
        };
        let id = p.get("call_id").str().unwrap_or("");
        match p.get("type").str() {
            Some("function_call" | "custom_tool_call") => {
                let name = p.get("name").str().unwrap_or("工具");
                let data = p.get("input").str().or_else(|| p.get("arguments").str()).unwrap_or("");
                let title = match name {
                    "exec" if data.contains("tools.apply_patch(") => "修改文件",
                    "exec" if data.contains("tools.exec_command(") => "执行命令",
                    "exec" if data.contains("tools.view_image(") => "查看图片",
                    "exec" if data.contains("tools.web__run(") => "网页查询",
                    "exec" => "执行工具",
                    "wait" => "等待运行结果",
                    _ => name,
                };
                let idx = h.push(Kind::Tool, format!("{title}    ·    未见返回"));
                if let Some(part) = segment(true) {
                    h.rows[idx].details = Some(Vec::new());
                    h.outputs.entry(idx).or_default().0.push(Source::Record(part));
                } else { h.detail(idx, "操作", data); }
                if !id.is_empty() { pending.insert(id.to_owned(),(idx,name=="exec")); }
                h.calls += 1;
            }
            Some("function_call_output" | "custom_tool_call_output") => {
                let idx = if let Some((idx,_)) = pending.remove(id) {
                    h.paired += 1;
                    if let Some(name) = h.rows[idx].text.strip_suffix("未见返回") {
                        h.rows[idx].text = format!("{name}已返回 · 结果未知");
                    }
                    idx
                } else { h.push(Kind::Tool, "工具输出    ·    未见对应操作") };
                if let Some(part) = segment(false) {
                    h.rows[idx].details.get_or_insert_with(Vec::new);
                    h.outputs.entry(idx).or_default().0.push(Source::Record(part));
                } else {
                    h.detail(idx, "返回内容", &content(p.get("output"), false));
                }
            }
            Some("message") | None => {
                let kind = match p.get("role").str() {
                    Some("user") => Kind::User,
                    Some("assistant") if p.get("phase").str() == Some("commentary") => Kind::Progress,
                    Some("assistant") => Kind::Answer,
                    _ => continue,
                };
                h.message(kind, &content(p.get("content"), kind == Kind::User));
            }
            _ => {}
        }
    }
    if h.rows.is_empty() { return Err(std::io::Error::other("没有找到 Codex 消息，请选择对话记录 JSONL 文件")) }
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovered_operations_pair_by_id_and_do_not_promote_unconfirmed_results() {
        let data=r#"{"type":"function_call","name":"exec_command","call_id":"x","arguments":"x"}
{"type":"function_call","name":"exec_command","call_id":"y","arguments":"y"}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","command":["pwsh","-Command","cargo test"],"id":"x","duration":{"secs":1,"nanos":300000000},"status":"failed","exit_code":1,"aggregated_output":"src/main.rs:78:2\n"}}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","command":["pwsh","-Command","cargo test"],"id":"y","status":"completed","exit_code":null}}}
{"type":"function_call_output","call_id":"y","output":"done"}
{"type":"function_call_output","call_id":"x","output":"done"}"#;
        let h=parse(data.as_bytes(),None).unwrap();
        assert_eq!((h.rows.len(),h.calls,h.paired),(2,2,2));
        assert_eq!(h.rows[0].state,State::Failed);
        assert!(h.rows[0].text.contains("1.30 秒") && h.rows[0].text.contains(":78"));
        assert_eq!(h.rows[1].state,State::Unknown);
    }

    #[test]
    fn archived_and_live_patches_share_line_numbers_and_counts() {
        let data=r#"{"type":"fileChange","id":"a","status":"completed","changes":[{"path":"a.rs","kind":{"type":"update"},"diff":"@@ -41,2 +42,3 @@\n same\n-old\n+new\n+next\n@@ -76 +81 @@\n--- before\n+++ after"}]}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"FileChange","id":"b","status":"failed","changes":{"a.rs":{"type":"update","unified_diff":"@@ -41,2 +42,3 @@\n same\n-old\n+new\n+next\n@@ -76 +81 @@\n--- before\n+++ after"}}}}}
{"type":"fileChange","id":"c","status":"declined","changes":[{"path":"b.rs","kind":{"type":"add"},"diff":"-x\ny\n"},{"path":"c.rs","kind":{"type":"delete"},"diff":"+z\n"}]}"#;
        let h=parse(data.as_bytes(),None).unwrap();
        assert_eq!(h.rows[0].state,State::Passed);
        assert_eq!(h.rows[1].state,State::Failed);
        assert_eq!(h.rows[2].state,State::Declined);
        for i in 0..2 {
            assert!(h.rows[i].text.contains("+3  −2"));
            let rows=h.outputs[&i].load().unwrap();
            assert_eq!(rows.iter().filter_map(|r|r.number).collect::<Vec<_>>(),vec![42,42,43,44,76,81]);
        }
        assert!(h.rows[2].text.contains("+2  −1"));
    }

    #[test]
    fn read_group_search_and_build_only_commands() {
        let data=r#"{"type":"commandExecution","id":"1","command":"Get-Content -LiteralPath 'a b.rs',foo.rs -TotalCount 2","exitCode":0,"status":"completed"}
{"type":"commandExecution","id":"2","command":"cat b.rs","commandActions":[{"type":"read","path":"b.rs"}],"exitCode":0,"status":"completed"}
{"type":"commandExecution","id":"3","command":"rg ...","commandActions":[{"type":"search","query":"hello","path":"foo.rs"}],"exitCode":0,"status":"completed"}
{"type":"commandExecution","id":"4","command":"cargo test --no-run","exitCode":0,"status":"completed"}
{"type":"commandExecution","id":"5","command":"cargo build --profile test","exitCode":0,"status":"completed"}"#;
        let h=parse(data.as_bytes(),None).unwrap();
        assert_eq!(h.rows.len(),4);
        assert!(h.rows[0].text.contains("读取 3 个文件"));
        assert!(h.outputs[&0].load().unwrap().iter().any(|r|r.text=="cat b.rs"));
        assert!(h.rows[1].text.contains("搜索  hello  foo.rs"));
        assert!(h.rows[2..].iter().all(|r|!r.text.contains("测试通过")));
    }

    #[test]
    fn live_markdown_matches_saved_headings_tables_and_numbered_code() {
        let body="## 标题\n| 列 | 列 |\n| --- | --- |\n| 1 | 2 |\n~~~diff\n-old\n+new\n~~~\n- 结论";
        let mut live=History::default();
        live.begin("问题","Codex");
        for c in body.chars() { live.append(&c.to_string()); }
        live.finish(false);
        let mut saved=History::default();
        saved.message(Kind::Answer,body);
        let rows=|h:&History,skip| h.rows.iter().skip(skip).map(|r|(r.kind,r.number,r.text.clone())).collect::<Vec<_>>();
        assert_eq!(rows(&live,3),rows(&saved,1));
    }

    #[test]
    fn damaged_encoding_does_not_hide_other_messages() {
        let data = b"{\"role\":\"user\",\"content\":\"one\"}\n\xff\n{\"role\":\"user\",\"content\":\"two\"}";
        let h = parse(&data[..],None).unwrap();
        assert_eq!((h.questions.len(),h.invalid),(2,1));
    }

    #[test]
    fn pairs_interleaved_calls_and_discards_context() {
        let data = r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"# AGENTS.md instructions\nrules"},{"type":"input_image"},{"text":"看这里"}]}}
{"type":"event_msg","payload":{"type":"user_message","message":"看这里"}}
{"type":"custom_tool_call","call_id":"a","name":"exec","input":"first"}
{"type":"function_call","call_id":"b","name":"wait","arguments":"second"}
{"type":"function_call_output","call_id":"b","output":"B"}
{"type":"custom_tool_call_output","call_id":"a","output":[{"type":"input_text","text":"A"},{"type":"input_image"}]}
{"type":"reasoning","content":"skip"}
{"type":"message","role":"assistant","phase":"commentary","content":[{"text":"过程"}]}
{"role":"assistant","content":"结束"}
{"broken"##;
        let h = parse(data.as_bytes(),None).unwrap();
        assert_eq!((h.calls,h.paired,h.questions.len(),h.invalid), (2,2,1,1));
        assert_eq!(h.rows.len(), 9);
        assert_eq!(h.rows[3].details.as_ref().unwrap().last().unwrap().text, "〔图片〕");
        assert_eq!(h.rows[4].details.as_ref().unwrap().last().unwrap().text, "B");
        assert_eq!(h.rows[5].kind, Kind::Progress);
    }

    #[test]
    fn unicode_and_fences() {
        let mut h = History::default();
        let s = "输入😀".repeat(5000);
        h.line(Kind::Text, &s);
        assert_eq!(h.rows.iter().map(|r| r.text.as_str()).collect::<String>(), s);
        h.message(Kind::Answer, "```diff\n+增加\n-删除\n```");
        assert_eq!(h.rows.last().unwrap().kind, Kind::Remove);
        assert!(record(&"[".repeat(200)).is_none());
    }
}
