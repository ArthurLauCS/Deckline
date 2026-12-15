//! 本地记录的显示模型。图片单独存放，编码不进入正文、复制和搜索。
use crate::json::Json;
#[path = "pages.rs"]
mod pages;
#[path = "operation.rs"]
pub mod operation;
#[path = "patch.rs"]
mod patch;
pub(crate) use patch::file_patch;
use operation::{Operation,State,Stream};
use std::{collections::HashMap, fs::File, hash::{DefaultHasher, Hash, Hasher}, io::{BufRead, BufReader, Read, Seek, SeekFrom}, path::{Path, PathBuf}, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User, Answer, Progress, Heading, Markdown(u8), Text, Code, Add, Remove, Table, Tool, Output, Label, Choice(usize,bool),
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
    pub claude_stats:crate::claude::usage::Stats,
    pub welcome:bool,
    pub last: crate::codex::usage::LastTurn,
    pub rows: Vec<Row>,
    pub images: HashMap<usize, Arc<str>>,
    image_bytes: usize,
    pages: pages::Pages,
    pub cache_error: bool,
    pub outputs: HashMap<usize, Output>,
    pub tools:HashMap<usize,operation::Edits>,
    active: HashMap<String,usize>,
    pub agents:HashMap<String,(usize,String,std::time::Instant)>,
    pub agent_rows:HashMap<usize,(String,Option<u64>)>,
    pub agent_controls:std::collections::HashSet<usize>,
    fence: Option<(&'static str,bool,u32)>,
    pub questions: Vec<(usize, String)>,
    input_ends:Vec<usize>,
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
    Text(Arc<str>),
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
    pub fn original(&self)->Option<&str> {
        if let [Source::Text(s)]=self.0.as_slice() { Some(s) } else { None }
    }

    pub fn same_version(&self, other: &Self) -> bool {
        self.0.len()==other.0.len() && match (self.0.last(),other.0.last()) {
            (Some(Source::Live(a,_)),Some(Source::Live(b,_))) => Arc::ptr_eq(a,b),
            (Some(Source::Text(a)),Some(Source::Text(b))) => Arc::ptr_eq(a,b),
            (Some(Source::Packed(a,_)),Some(Source::Packed(b,_))) => Arc::ptr_eq(a,b),
            (Some(Source::Record(_)),Some(Source::Record(_))) => true,
            _ => false,
        }
    }

    pub fn load(&self) -> Result<Vec<Row>, String> {
        let mut rows = Vec::new();
        for source in &self.0 {
            rows.extend(match source {
                Source::Text(s)=>{
                    let mut h=History::default();
                    for line in s.split('\n') { h.line(Kind::Output,line.trim_end_matches('\r')); }
                    h.rows
                }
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

    pub fn full() -> Self {
        let mut h=Self::default();
        h.line(Kind::Heading,"Codex   /   完整权限");
        h.line(Kind::Text,"仅此会话可直接运行命令、联网和修改项目内外的文件。点顶部权限可切回只读或改动前询问。");
        h.welcome=true;
        h
    }

    pub fn review() -> Self {
        let mut h=Self::default();
        h.line(Kind::Heading,"Codex   /   改动前询问");
        h.line(Kind::Text,"默认在只读沙箱中工作。申请执行沙箱外的命令或应用补丁时，先由你核对。本次允许不会自动批准下一次请求。");
        h.line(Kind::Text,"沙箱外命令可能修改其他目录或访问网络。只允许你能确认用途的命令。重新打开历史时恢复为只读。");
        h.welcome=true;
        h
    }

    pub fn from_rollout(path: &Path) -> Result<Self,String> {
        read(path,&std::sync::atomic::AtomicBool::new(false))
    }

    #[cfg(test)]
    pub fn welcome(temporary: bool) -> Self { Self::welcome_at(temporary,&crate::codex::workspace().unwrap(),0) }

    pub fn claude_project(dir:&Path,access:crate::codex::Access)->Self {
        let mut h=Self::default();
        if access==crate::codex::Access::Full {
            h.push(Kind::Heading,"Claude   /   完整权限");
            h.push(Kind::Text,"仅此会话可直接执行命令、联网和修改项目内外文件。手动从历史打开时恢复只读。");
        } else if access==crate::codex::Access::Review {
            h.push(Kind::Heading,"Claude   /   改动前询问");
            h.push(Kind::Text,"可直接读取项目。写入文件和运行命令前会逐次询问，确认后仅允许这一次。");
            h.push(Kind::Text,"命令以本机权限运行，可能访问项目外文件和网络。请先核对完整命令。");
        } else {
            h.push(Kind::Heading,"Claude   /   项目只读");
            h.push(Kind::Text,"可读取文件、查找文件和搜索内容。不会执行命令或修改项目。");
        }
        h.push(Kind::Label,format!("保存到本机    ·    {}",dir.display()));
        h.welcome=true;
        h
    }

    pub fn claude()->Self {
        let mut h=Self::default();
        h.push(Kind::Heading,"Claude   /   临时对话");
        h.push(Kind::Label,"仅文字和文本附件 · 不保存");
        h.welcome=true;
        h
    }

    pub fn welcome_at(temporary:bool,path:&std::path::Path,side:usize) -> Self {
        let mut h = Self::default();
        let role=if side==0 { "左栏" } else { "右栏" };
        h.push(Kind::Heading,format!("{role}   /   {}",if temporary { "临时会话 · 只读" } else { "新会话 · 只读" }));
        if temporary { h.push(Kind::Label,"临时会话不保存"); }
        h.push(Kind::Label,format!("工作目录    {}",path.display()));
        h.welcome=true;
        h
    }

    pub fn begin(&mut self, prompt: &str, label: &str) {
        self.begin_with_images(prompt,label,Vec::new());
    }

    pub fn begin_with_images(&mut self,prompt:&str,label:&str,images:Vec<Arc<str>>) {
        self.format_tail();
        self.fence=None;
        let start=self.rows.len();
        self.message(Kind::User,prompt);
        // 文件名和尺寸已经写入提问摘要，直接把缩略图挂到对应的一行。
        let mut before=self.rows.len();
        for image in images.into_iter().rev() {
            let Some(i)=(start..before).rev().find(|&i|self.text(i).starts_with("〔图片 · ")) else { break };
            self.picture(i,image);
            before=i;
        }
        self.push(Kind::Answer,label);
        self.push(Kind::Text,"");
    }

    // 回传是同一个问题的后续，复用可展开的明细，不增加提问或工具调用次数。
    pub fn received(&mut self,task:Option<&str>,agent:&str,answers:&[(String,String)]) {
        self.format_tail();
        self.fence=None;
        if let Some(text)=task {
            self.push(Kind::Progress,"协作任务");
            self.message(Kind::Text,text);
        }
        let state=if task.is_some() { "收到回复" } else { "已回传" };
        for (source,reply) in answers {
            let i=self.push(Kind::Tool,format!("{source}   ·   {state}"));
            self.rows[i].state=State::Passed;
            self.detail(i,source,reply);
        }
        self.push(Kind::Answer,agent);
        self.push(Kind::Text,"");
    }

    fn picture(&mut self,row:usize,url:Arc<str>) {
        if !embedded(&url) || self.image_bytes+url.len()>IMAGE_LIMIT { return }
        self.image_bytes+=url.len();
        self.images.insert(row,url);
    }

    pub fn generated_image(&mut self,data:&str) {
        self.format_tail();
        let row=self.push(Kind::Label,"〔生成的图片〕");
        if data.is_empty() || data.len()>IMAGE_LIMIT { return }
        let url=if data.starts_with("data:") { Arc::from(data) }
            else if data.starts_with("iVBOR") { format!("data:image/png;base64,{data}").into() }
            else if data.starts_with("/9j/") { format!("data:image/jpeg;base64,{data}").into() }
            else { return };
        self.picture(row,url);
    }

    pub fn inputs(&mut self)->Self {
        let mut inputs=Self::default();
        for n in 0..self.questions.len() {
            let (start,title)=&self.questions[n];
            let end=self.input_ends[n];
            inputs.questions.push((inputs.rows.len(),title.clone()));
            for i in *start..end {
                if let Some(text)=self.outputs.get(&i).and_then(Output::original) {
                    for line in text.split('\n') { inputs.line(Kind::User,line.trim_end_matches('\r')); }
                    continue
                }
                let row=inputs.push(Kind::User,self.text(i));
                inputs.rows[row].continued=self.rows[i].continued;
                if let Some(url)=self.images.get(&i) { inputs.images.insert(row,url.clone()); }
            }
            inputs.input_ends.push(inputs.rows.len());
            inputs.pages.seal(&mut inputs.rows);
        }
        inputs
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
                row.kind=Kind::Markdown((t.len()-t.trim_start_matches('#').len()).min(6) as u8);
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
        self.welcome=false;
        let index = self.rows.len();
        self.rows.push(Row { kind, state:State::Unknown, number:None, continued: false, text: text.into(), details: None });
        index
    }

    pub fn live_agent(&self)->Option<String> {
        let (_,role,start)=self.agents.values().min_by_key(|v|v.0)?;
        let name=role.split(" · ").next().unwrap_or(role).chars().take(18).collect::<String>();
        let more=if self.agents.len()>1 { format!(" +{}",self.agents.len()-1) } else { String::new() };
        Some(format!("{name} ({}s){more}",start.elapsed().as_secs()))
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
        let index = pending.or(wrapper).unwrap_or_else(|| self.push(Kind::Tool,""));
        let mut state=op.state;
        if let Some(call)=op.agent {
            let start=self.agents.remove(&op.id).map_or_else(std::time::Instant::now,|v|v.2);
            let linked=call.control && (!self.agents.is_empty() || !self.agent_rows.is_empty());
            if linked { self.agent_controls.insert(index); }
            if op.state==State::Running {
                if self.agents.is_empty() || !linked { self.agents.insert(op.id.clone(),(index,call.role.clone(),start)); }
            } else {
                for (id,result,message) in call.workers {
                    if result==State::Running {
                        if op.state==State::Passed && !call.control {
                            self.agents.entry(id).or_insert_with(||(index,call.role.clone(),start));
                        }
                    } else if let Some((row,_,since))=self.agents.remove(&id) {
                        self.agent_controls.insert(index);
                        if !message.is_empty() {
                            self.outputs.entry(row).or_default().0.push(Source::Text(message.into()));
                        }
                        if !self.agents.values().any(|(r,..)|*r==row) {
                            self.rows[row].state=result;
                            if let Some(v)=self.agent_rows.get_mut(&row) { v.1=Some(since.elapsed().as_secs()); }
                        }
                    } else if result==State::Failed { state=result; }
                }
                if self.agents.values().any(|(r,..)|*r==index) { state=State::Running; }
            }
            self.agent_rows.insert(index,(call.role,(state!=State::Running).then(||start.elapsed().as_secs())));
        }
        self.tools.insert(index,op.edits);
        if op.state==State::Running { self.active.insert(op.id,index); }
        let row = &mut self.rows[index];
        row.kind=Kind::Tool;
        row.state=state;
        row.text=op.title;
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
        // 没有末尾换行时也消费结束围栏，原行留作下一段文字的插入点。
        if let Some(r)=self.rows.last_mut() && r.kind==Kind::Label && r.text.is_empty() { r.kind=Kind::Text; }
        for (_,(row,_,start)) in self.agents.drain() {
            self.rows[row].state=if stopped { State::Stopped } else { State::Unknown };
            if let Some(v)=self.agent_rows.get_mut(&row) { v.1=Some(start.elapsed().as_secs()); }
        }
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
                // 正文只保留一份，沿用原来的展开、收起与复制。图片行仍需单独挂缩略图。
                let (body,images)=text.split_at(text.find("\n〔图片 · ").unwrap_or(text.len()));
                let lines=body.lines().count();
                if lines>5 || body.chars().count()>1000 {
                    let preview=body.lines().find(|line|!line.trim().is_empty()).unwrap_or("").trim().chars().take(64).collect::<String>();
                    let i=self.push(Kind::Tool,format!("原文 · {lines} 行 · {} 字    {preview}",body.chars().count()));
                    self.rows[i].details=Some(Vec::new());
                    self.outputs.insert(i,Output(vec![Source::Text(Arc::from(body))]));
                    for line in images.lines().skip(1) { self.line(kind,line); }
                    self.input_ends.push(self.rows.len());
                    self.pages.seal(&mut self.rows);
                    return
                }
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
                self.line(Kind::Markdown((trim.len()-trim.trim_start_matches('#').len()).min(6) as u8), trim.trim_start_matches('#').trim_start());
            } else if kind == Kind::User {
                self.line(Kind::User, line);
            } else if let Some(body) = trim.strip_prefix("- ").or_else(||trim.strip_prefix("* ")) {
                self.line(Kind::Text,&format!("•  {body}"));
            } else {
                self.line(Kind::Text, line);
            }
        }
        // 明确记下输入范围，工具或生成图片可能直接接在提问后面，没有回复标题。
        if kind==Kind::User { self.input_ends.push(self.rows.len()); }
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

// 仅接受消息本身携带的图片。绝不根据消息中的网址、文件名或网络共享路径取图。
const IMAGE_LIMIT:usize=48*1024*1024;
fn embedded(url:&str)->bool {
    url.len()<=IMAGE_LIMIT && (url.starts_with("data:image/png;base64,") || url.starts_with("data:image/jpeg;base64,"))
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
            if matches!(j.get("type").str(),Some("imageGeneration"|"ImageGeneration")) {
                if let Some(result)=j.get("result").str() { h.generated_image(result); }
                continue
            }
            if let Some(op) = Operation::new(Arc::new(j.clone()),Stream::default(),true) {
                let wrapper = pending.get(&op.id).or_else(|| {
                    if pending.len()!=1 { return None }
                    pending.values().find(|(i,exec)| *exec && i+1==h.rows.len())
                }).map(|v|v.0).filter(|&i|h.rows[i].text.ends_with("未见返回"));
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
            Some("image_generation_call") => {
                if let Some(result)=p.get("result").str() { h.generated_image(result); }
            }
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
                h.tools.entry(idx).or_default();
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
                h.tools.entry(idx).or_default();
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
                let text=content(p.get("content"),kind==Kind::User);
                let summary=if kind==Kind::User { crate::relay_text::from_history(&text) } else { None };
                let mut from=h.rows.len();
                h.message(kind,summary.as_deref().unwrap_or(&text));
                for part in p.get("content").arr() {
                    if !matches!(part.get("type").str(),Some("input_image"|"output_image"|"image")) { continue }
                    let Some(i)=(from..h.rows.len()).find(|&i|h.text(i)=="〔图片〕") else { break };
                    from=i+1;
                    let image=part.get("image_url");
                    if let Some(url)=image.str().or_else(||image.get("url").str()).or_else(||part.get("url").str()).filter(|url|embedded(url)) {
                        h.picture(i,url.into());
                    }
                }
            }
            _ => {}
        }
    }
    if !h.agents.is_empty() { h.finish(false); }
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
        assert_eq!(h.rows.len(),5);
        assert!(h.rows[0].text.contains("读取 2 个文件"));
        assert!(h.outputs[&1].load().unwrap().iter().any(|r|r.text=="cat b.rs"));
        assert!(h.rows[2].text.contains("搜索  hello  foo.rs"));
        assert!(h.rows[3..].iter().all(|r|!r.text.contains("测试通过")));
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


#[test]
fn streamed_fence_without_a_newline_has_no_empty_label_and_heading_levels_survive() {
    let mut h=History::default();
    for chunk in ["# 标题\n## 子标题\n~~","~rust\nlet n=1;\n~","~~"] { h.append(chunk); }
    h.finish(false);
    assert_eq!(h.rows[0].kind,Kind::Markdown(1));
    assert_eq!(h.rows[1].kind,Kind::Markdown(2));
    assert!(!h.rows.iter().any(|r|r.kind==Kind::Label && r.text.is_empty()));
    assert_eq!(h.rows.iter().filter(|r|r.kind==Kind::Code).count(),1);
}
