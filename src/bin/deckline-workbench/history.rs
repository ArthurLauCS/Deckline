//! 本地记录的显示模型。图片单独存放，编码不进入正文、复制和搜索。
use crate::json::Json;
#[path = "pages.rs"]
mod pages;
#[path = "details.rs"]
mod details;
#[path = "stream.rs"]
mod stream;
pub(crate) use crate::operation;
use operation::{Operation,State};
use std::{collections::HashMap, fs::File, hash::{DefaultHasher, Hash, Hasher}, io::{BufRead, BufReader, Read, Seek, SeekFrom}, path::{Path, PathBuf}, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User, Answer, Progress, Heading, Markdown(u8), Text, Code, Add, Remove, Table, Tool, Output, Label, Choice(usize,bool),
}

impl From<crate::protocol::Line> for Kind {
    fn from(line:crate::protocol::Line)->Self {
        use crate::protocol::Line::*;
        match line { Heading=>Self::Heading,Text=>Self::Text,Label=>Self::Label,Code=>Self::Code,Add=>Self::Add,Remove=>Self::Remove }
    }
}

impl From<crate::protocol::Preview> for History {
    fn from(preview:crate::protocol::Preview)->Self {
        use crate::protocol::Part;
        let mut h=Self::default();
        for part in preview.0 {
            match part {
                Part::Line(kind,text)=>h.line(kind.into(),&text),
                Part::Patch(item)=>h.patch_preview(&item),
            }
        }
        h
    }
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
    // 每张表只保存一份列宽，已压缩的行和屏幕外的行不用重复解压测量。
    tables:Vec<Table>,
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
    /// 规则 18：运行中工具行的真实类别与对象，由服务的条目类型或工具名决定。
    activity: HashMap<usize,(operation::Activity,String)>,
    pub agents:HashMap<String,(usize,String,std::time::Instant)>,
    pub agent_rows:HashMap<usize,(String,Option<u64>)>,
    pub agent_controls:std::collections::HashSet<usize>,
    fence: Option<(char,usize,bool,u32)>,
    /// 流式正文当前行与执行端候选行同一判断的逐字状态，不在每个字上重扫整行。
    scan: LineScan,
    pub questions: Vec<(usize, String)>,
    input_ends:Vec<usize>,
    pub calls: usize,
    pub operations: usize,
    pub paired: usize,
    pub invalid: usize,
    protocol: Option<Protocol>,
    /// 内容在展开后又有变化的派单折叠块（主题收齐或结束定稿），阅读器据此刷新已展开的明细。
    pub stale: Vec<usize>,
    /// 文字或类型发生变化的旧行（折叠续行、流式表头），阅读器需重排。
    pub reflow: Vec<usize>,
    /// 07：已开始的收到任务轮数（含汇总回传）。现场与重开同样计数，用来把成员的交接标记放回原轮次。
    pub received_turns: usize,
    /// 07：重开时要补回的成员轮次标记（收到任务轮的序号 → 标记文字），在该轮结束、下一轮开始前写入。
    notes: std::collections::BTreeMap<usize,String>,
    /// 07：补回或现场写下的成员轮次标记所在行（收到任务轮的序号 → 行号），改写交接结果时按轮次定位。
    pub note_rows: HashMap<usize,usize>,
    noted: Option<usize>,
    /// 07：收到任务轮所属的手动协作编号（序号 → 编号）。现场在接收时记下，重开时从成员约束里读出，两边一致；
    /// 补回保存的标记前核对编号，对不上的不放（不改另一轮）。
    pub received_jobs: HashMap<usize,String>,
}

/// 07：保存的轮次标记文字后可附「所属协作编号」，用这个分隔符隔开（标记文字本身不含控制字符）。
pub const NOTE_JOB:char='\u{1f}';

/// 发起回复里的派单协议（含一次性编号）在阅读区折叠成一行「协作任务」。
/// 只改显示：实际派单仍解析会话收到的完整原文，展开只给出任务正文。
/// 同一条回复里有多条独立指令时与执行一致以最后一条为准：前面的各自折叠并标明已被替换，摘要和原文只取实际生效的那条。
struct Protocol {
    row:usize,
    header:String,
    body:String,
    header_done:bool,
    /// 主题只取第一条非空行，算一次后不再随每行重扫整段正文。
    topic:Option<String>,
    /// 当前未完成行在 body 中的起点。围栏与候选行状态由 History::scan 逐字维护。
    line:usize,
    superseded:bool,
    /// 原文已同步给展开或复制过，之后主题收齐或结束时要再同步并通知刷新明细。
    flushed:bool,
}

impl Protocol {
    fn new(row:usize,header:String,body:String,header_done:bool,superseded:bool)->Self {
        Self { row,header,body,header_done,topic:None,line:0,superseded,flushed:false }
    }

    /// 主题首行还没收完时用已到的半行临时预览，收齐整行或结束时才定稿。
    fn title(&self)->String {
        use crate::language::tr;
        let topic=self.topic.clone().or_else(||topic_of(&self.body)).map_or(String::new(),|t|format!(" · {t}"));
        let label=if self.superseded { tr("协作任务（已被后续指令替换）","Team task (replaced by a later one)") } else { tr("协作任务","Team task") };
        format!("{label} · {}{topic}",dispatch_route(&self.header))
    }
}

fn topic_of(body:&str)->Option<String> {
    body.lines().map(str::trim).find(|l|!l.is_empty()).map(|l|l.chars().take(48).collect())
}

const TOKEN:&[u8]=b"DECKLINE_DISPATCH";

/// 逐字判断当前行能否构成派单指令头，与 dispatch::candidate_line 逐行结果一致（测试逐条对照）：
/// 去掉任意 Unicode 前导空白后以指令名开头并紧跟空白或行尾；四个空格或制表符开头、执行端围栏内的不算；
/// 围栏按符号种类与长度匹配（三个及以上反引号或波浪号开启，同种且不短于开头、其后只有空白才结束）。
/// 每个字只做常数次工作，长空白行不会被反复扫描。
#[derive(Clone,Copy,Default)]
struct LineScan {
    fence:Option<(char,usize)>,
    any:bool,
    tab:bool,
    spaces:u8,
    broken:bool,
    started:bool,
    marker:char,
    run:usize,
    in_run:bool,
    rest:bool,
    token:usize,
    dead:bool,
}

impl LineScan {
    /// 读入一个字；读到指令名后的第一个空白（含换行）时返回 true，表示当前行正是执行端认可的指令头。
    fn push(&mut self,c:char)->bool {
        let hit=!self.dead && self.token==TOKEN.len() && c.is_whitespace() && self.fence.is_none() && !self.tab && self.spaces<4;
        if c=='\n' { self.end_line(); return hit }
        if !self.any && c=='\t' { self.tab=true; }
        self.any=true;
        if !self.broken { if c==' ' { self.spaces=self.spaces.saturating_add(1).min(4); } else { self.broken=true; } }
        if !self.started {
            if c.is_whitespace() { return false }
            (self.started,self.marker,self.run,self.in_run)=(true,c,1,true);
            (self.token,self.dead)=if c=='D' { (1,false) } else { (0,true) };
            return false
        }
        if self.in_run && c==self.marker { self.run+=1; } else { self.in_run=false; if !c.is_whitespace() { self.rest=true; } }
        if !self.dead {
            if self.token<TOKEN.len() && c as u32==u32::from(TOKEN[self.token]) { self.token+=1; } else { self.dead=true; }
        }
        hit
    }

    fn end_line(&mut self) {
        let started=self.started && matches!(self.marker,'`'|'~');
        self.fence=match self.fence {
            Some((ch,n)) if started && self.marker==ch && self.run>=n && !self.rest=>None,
            Some(open)=>Some(open),
            None if started && self.run>=3=>Some((self.marker,self.run)),
            None=>None,
        };
        *self=Self { fence:self.fence,..Default::default() };
    }
}

/// 代码围栏开头：三个及以上同种反引号或波浪号，返回符号、长度与语言名。
fn fence_open(t:&str)->Option<(char,usize,&str)> {
    let ch=t.chars().next().filter(|c|matches!(c,'`'|'~'))?;
    let n=t.chars().take_while(|&c|c==ch).count();
    (n>=3).then(||(ch,n,t[n..].trim()))
}

/// 代码围栏结尾：同种符号、长度不短于开头，其后只有空白。
fn fence_close(t:&str,ch:char,n:usize)->bool {
    t.chars().take_while(|&c|c==ch).count()>=n && t.trim_start_matches(ch).trim().is_empty()
}

// 协议头的模式与对象，去掉随机编号，只留可读路线。
fn dispatch_route(header:&str)->String {
    use crate::language::tr;
    let words=header.split_whitespace().skip(1).collect::<Vec<_>>();
    let start=usize::from(!matches!(words.first(),Some(&("one"|"parallel"|"chain"|"debate"))));
    let names=words.get(start+1).map_or(Vec::new(),|s|s.split(',').collect::<Vec<_>>());
    let (mode,join)=match words.get(start) {
        Some(&"parallel")=>(tr("并行","Parallel")," + "),
        Some(&"chain")=>(tr("依次","In order")," → "),
        Some(&"debate")=>(tr("拉群讨论","Debate")," + "),
        _=>(tr("单独","Solo"),", "),
    };
    let follow=if words.get(start+2)==Some(&"follow") { tr(" · 续问"," · Follow-up") } else { "" };
    format!("{mode} · {}{follow}",names.join(join))
}

// 折叠时只留操作和返回值的位置，不把整份脚本或补丁常驻内存。
#[derive(Clone,Default)]
pub struct Output {
    sources:Vec<Source>,
    // 只在前端追加，异步展开和复制读取不可变快照。
    live:Option<Arc<String>>,
    sealed:Option<stream::Sealed>,
    revision:u64,
}

#[derive(Clone)]
enum Source {
    Text(Arc<str>),
    Record(Segment),
    Live(Arc<Json>),
    Packed(Arc<crate::block::Block>),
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
    fn seal(&mut self) {
        if self.live.as_ref().is_some_and(|s|s.len()>=8192) {
            self.sealed=self.live.take().map(stream::Sealed::new);
        }
    }

    pub fn original(&self)->Option<&str> {
        if let [Source::Text(s)]=self.sources.as_slice() { Some(s) } else { None }
    }

    pub(crate) fn large(&self)->bool {
        const LIMIT:usize=128*1024;
        self.sealed.is_some() || self.live.as_ref().is_some_and(|text|text.len()>=LIMIT)
            || self.sources.iter().any(|s|match s {
                Source::Packed(p)=>p.offsets.last().copied().unwrap_or_default() as usize>=LIMIT,
                Source::Record(segment)=>segment.bytes>=LIMIT,
                Source::Text(text)=>text.len()>=LIMIT,
                Source::Live(_)=>false,
            })
    }

    pub fn same_version(&self, other: &Self) -> bool {
        self.revision==other.revision && self.sources.len()==other.sources.len()
    }

    pub fn load(&self) -> Result<Vec<Row>, String> {
        let sealed=self.sealed.as_ref().map(stream::Sealed::read).transpose()?;
        let stream=self.live.as_ref().or(sealed.as_ref()).map(|s|s.as_str());
        let mut rows = Vec::new();
        for source in &self.sources {
            rows.extend(match source {
                Source::Text(s)=>{
                    let mut h=History::default();
                    for line in s.split('\n') { h.line(Kind::Output,line.trim_end_matches('\r')); }
                    h.rows
                }
                Source::Record(s) => s.load()?,
                Source::Live(j) => details::details(j,stream),
                Source::Packed(page) => {
                    let raw=page.unpack().ok_or("无法解压工具输出")?;
                    let value=record(&raw).ok_or("无法解析工具输出")?;
                    details::details(value.get("params").get("item"),stream)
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
        if let Some(j) = structured(&obj) { return Ok(details::details(j,None)) }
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
    // 本地日志可能已经写入正在回放的那一轮。只保留提交前的记录，避免拼出两份正文。
    #[cfg(not(test))]
    pub fn before_turn(&mut self,count:usize) {
        let Some(&(end,_))=self.questions.get(count) else { return };
        for i in 0..end {
            if self.rows[i].kind!=Kind::Tool { self.rows[i].text=self.text(i).to_owned(); }
        }
        self.pages=Default::default();
        self.rows.truncate(end);
        self.tables.retain(|t|t.first<end);
        self.questions.truncate(count);
        self.input_ends.truncate(count);
        self.outputs.retain(|i,_|*i<end);
        self.images.retain(|i,_|*i<end);
        self.image_bytes=self.images.values().map(|s|s.len()).sum();
        self.tools.retain(|i,_|*i<end);
        self.agent_rows.retain(|i,_|*i<end);
        self.agent_controls.retain(|i|*i<end);
        self.note_rows.retain(|_,i|*i<end);
        self.active.clear();
        self.agents.clear();
        self.fence=None;
        self.scan=LineScan::default();
        self.protocol=None;
        self.pages.seal(&mut self.rows);
    }
    fn replay(&mut self,record:crate::protocol::Record) {
        use crate::protocol::Record;
        match record {
            Record::Claude { question,usage }=>{
                // 只认工作台固定附在末尾的接力约束：下游收到的任务与上游答复照样折叠，用户手写的引用不动。
                if let Some(relay)=crate::relay_text::relay_prompt(&question) {
                    self.received(relay.task.as_deref(),"Claude",&relay.replies);
                    if let Some(job)=&relay.job { self.tag_received(job); }
                }
                else { self.begin(&question,"Claude"); }
                self.claude_stats.add(usage);
            }
            Record::Gemini { question,images } if images.is_empty() && crate::relay_text::relay_prompt(&question).is_some()=>{
                let relay=crate::relay_text::relay_prompt(&question).unwrap();
                self.received(relay.task.as_deref(),"Gemini",&relay.replies);
                if let Some(job)=&relay.job { self.tag_received(job); }
            }
            Record::Gemini { question,images }=>self.begin_with_images(&question,"Gemini",images.into_iter().map(Arc::from).collect()),
            Record::Receipt { prompt,returning,followup,answers }=>{
                if returning && followup && let Some((label,_))=answers.first() { self.begin(&prompt,&format!("{} · {label}",crate::language::tr("追问","Follow-up"))); }
                self.received((!returning).then_some(prompt.as_str()),"Gemini",&answers);
            }
            Record::Tool(op)=>{ self.operation(op); }
            Record::Text(text)=>self.append(&text),
            Record::Note(note)=>self.line(Kind::Label,&note),
            Record::End=>{ self.finish(false); }
        }
    }

    #[cfg(test)]
    pub fn project(project:&crate::claude::project::Project)->std::io::Result<Self> {
        Self::project_noted(project,Default::default())
    }

    /// 07：重开 Claude 记录时把保存的成员交接标记放回各自轮次。
    pub fn project_noted(project:&crate::claude::project::Project,notes:std::collections::BTreeMap<usize,String>)->std::io::Result<Self> {
        let mut h=Self::claude_project(&project.dir,project.access);
        h.notes=notes;
        project.replay(|record|h.replay(record))?;
        h.close_notes();
        Ok(h)
    }

    pub fn gemini(session:&crate::gemini::Session,dir:&Path)->History {
        use crate::gemini::Access;
        let mut h=History::default();
        let access=session.access();
        h.line(Kind::Heading,&format!("Gemini / {}",access.label()));
        // 阶段 1 #16：正文与欢迎页搜索看到的权限说明随界面语言显示。
        use crate::language::tr;
        h.line(Kind::Text,match access {
            Access::Read=>tr("允许 Gemini 读取项目文件。工具钩子会阻止写入和命令。点底栏权限可切换为改动前询问。","Gemini can read project files. Tool hooks block writes and commands. Use the access button below to switch to ask-first."),
            Access::Review=>tr("读取项目文件沿用本机检查。修改文件或运行命令前逐次确认，命令可能访问项目外的文件和网络。","Reading project files follows local checks. Each file change or command asks first; commands may reach files outside the project or the network."),
            Access::Full=>tr("仅此会话可直接执行命令、联网和修改项目内外文件。点底栏权限可切回只读或改动前询问。","This chat can run commands, use the network and change files inside and outside the project. Use the access button below to switch back to read-only or ask-first."),
        });
        h.line(Kind::Label,&format!("{} · {}",crate::language::tr("工作目录","Folder"),dir.display()));
        h.welcome=session.usage().0==0 && session.id().is_empty();
        session.replay(|record|h.replay(record));
        h
    }

    pub fn patch_preview(&mut self, item: &Json) {
        self.rows.extend(details::details(item,None));
        self.pages.seal(&mut self.rows);
    }

    pub fn full() -> Self {
        let mut h=Self::default();
        // 阶段 1 #16：开始页文字随界面语言显示，英文界面不残留中文。
        h.line(Kind::Heading,crate::language::tr("Codex / 完整权限","Codex / Full access"));
        h.line(Kind::Text,crate::language::tr("仅此会话可直接运行命令、联网和修改项目内外的文件。点底栏权限可切回只读或改动前询问。","This chat can run commands, use the network and change files inside and outside the project. Use the access button below to switch back to read-only or ask-first."));
        h.welcome=true;
        h
    }

    pub fn review() -> Self {
        let mut h=Self::default();
        h.line(Kind::Heading,crate::language::tr("Codex / 改动前询问","Codex / Ask first"));
        h.line(Kind::Text,crate::language::tr("默认在只读沙箱中工作。申请执行沙箱外的命令或应用补丁时，先由你核对。本次允许不会自动批准下一次请求。","Works in a read-only sandbox. Commands outside the sandbox and patches wait for your review. Allowing one request doesn't approve the next."));
        h.line(Kind::Text,crate::language::tr("沙箱外命令可能修改其他目录或访问网络。只允许你能确认用途的命令。重新打开历史时恢复为只读。","Commands outside the sandbox may change other folders or use the network. Only allow commands you understand. Reopening from history restores read-only."));
        h.welcome=true;
        h
    }

    #[cfg(test)]
    pub fn from_rollout(path: &Path) -> Result<Self,String> {
        read(path,&std::sync::atomic::AtomicBool::new(false))
    }

    /// 07：重开 Codex 记录时把保存的成员交接标记放回各自轮次。
    pub fn from_rollout_noted(path: &Path,notes:std::collections::BTreeMap<usize,String>) -> Result<Self,String> {
        let file = File::open(path).map_err(|e| format!("无法打开文件 · {e}"))?;
        let stop=std::sync::atomic::AtomicBool::new(false);
        let mut h=parse_noted(BufReader::new(file),Some((Arc::new(path.to_owned()),&stop)),notes).map_err(|e| format!("读取失败 · {e}"))?;
        h.close_notes();
        Ok(h)
    }

    #[cfg(test)]
    pub fn welcome(temporary: bool) -> Self { Self::welcome_at(temporary,&crate::codex::workspace().unwrap()) }

    pub fn claude_project(dir:&Path,access:crate::codex::Access)->Self {
        let mut h=Self::default();
        if access==crate::codex::Access::Full {
            h.push(Kind::Heading,crate::language::tr("Claude / 完整权限","Claude / Full access"));
            h.push(Kind::Text,crate::language::tr("仅此会话可直接执行命令、联网和修改项目内外文件。手动从历史打开时恢复只读。","This chat can run commands, use the network and change files inside and outside the project. Opening it from history restores read-only."));
        } else if access==crate::codex::Access::Review {
            h.push(Kind::Heading,crate::language::tr("Claude / 改动前询问","Claude / Ask first"));
            h.push(Kind::Text,crate::language::tr("可直接读取项目。写入文件和运行命令前会逐次询问，确认后仅允许这一次。","Reads the project directly. Asks before each file write or command; each approval covers that one action."));
            h.push(Kind::Text,crate::language::tr("命令以本机权限运行，可能访问项目外文件和网络。请先核对完整命令。","Commands run with your local permissions and may reach files outside the project or the network. Check the full command first."));
        } else {
            h.push(Kind::Heading,crate::language::tr("Claude / 项目只读","Claude / Read-only"));
            h.push(Kind::Text,crate::language::tr("可读取文件、查找文件和搜索内容。不会执行命令或修改项目。","Can read, find and search files. Won't run commands or change the project."));
        }
        h.push(Kind::Label,format!("{} · {}",crate::language::tr("保存到本机","Saved locally"),dir.display()));
        h.welcome=true;
        h
    }

    pub fn claude()->Self {
        let mut h=Self::default();
        h.push(Kind::Heading,crate::language::tr("Claude / 临时对话","Claude / Temporary chat"));
        h.push(Kind::Label,crate::language::tr("仅文字和文本附件 · 不保存","Text and text attachments only · not saved"));
        h.welcome=true;
        h
    }

    pub fn welcome_at(temporary:bool,path:&std::path::Path) -> Self {
        let mut h = Self::default();
        use crate::language::tr;
        h.push(Kind::Heading,if temporary { tr("临时会话 · 只读","Temporary chat · Read-only") } else { tr("新会话 · 只读","New chat · Read-only") });
        if temporary { h.push(Kind::Label,tr("临时会话不保存","Temporary chats aren't saved")); }
        h.push(Kind::Label,format!("{} · {}",crate::language::tr("工作目录","Folder"),path.display()));
        h.welcome=true;
        h
    }

    pub fn begin(&mut self, prompt: &str, label: &str) {
        self.begin_with_images(prompt,label,Vec::new());
    }

    pub fn begin_with_images(&mut self,prompt:&str,label:&str,images:Vec<Arc<str>>) {
        self.flush_note();
        self.noted=None;
        self.open_question(prompt,label,images);
    }

    /// 07：运行中追加仍属于原任务轮。保留原任务的待标记序号，本轮结束时交接结果仍写在原任务名下。
    pub fn steered_with_images(&mut self,prompt:&str,label:&str,images:Vec<Arc<str>>) {
        self.open_question(prompt,label,images);
    }

    fn open_question(&mut self,prompt:&str,label:&str,images:Vec<Arc<str>>) {
        self.close_protocol();
        self.format_tail();
        self.fence=None;
        self.scan=LineScan::default();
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
    // 下游收到的任务只留一行摘要，完整原文在展开或协作详情里，不在每一步重复铺开。
    pub fn received(&mut self,task:Option<&str>,agent:&str,answers:&[(String,String)]) {
        self.received_rows(task,answers);
        self.push(Kind::Answer,agent);
        self.push(Kind::Text,"");
    }

    /// 收到的任务和上游答复各折成一行，短任务同样折叠；重开历史时回答标题由后面的回复自己写。
    pub fn received_rows(&mut self,task:Option<&str>,answers:&[(String,String)]) {
        self.close_protocol();
        self.format_tail();
        self.fence=None;
        self.scan=LineScan::default();
        self.flush_note();
        self.noted=Some(self.received_turns);
        self.received_turns+=1;
        if let Some(text)=task.filter(|t|!t.trim().is_empty()) {
            use crate::language::tr;
            let topic=text.lines().map(str::trim).find(|l|!l.is_empty()).unwrap_or("").chars().take(48).collect::<String>();
            let i=self.push(Kind::Tool,format!("{} · {topic} · {} {} {}",tr("协作任务","Team task"),tr("原文","Full text"),text.lines().count(),tr("行","lines")));
            self.rows[i].details=Some(Vec::new());
            self.outputs.insert(i,Output { sources:vec![Source::Text(Arc::from(text))],revision:crate::protocol::next_key(),..Default::default() });
        }
        let state=if task.is_some() { crate::language::tr("收到回复","Reply received") } else { crate::language::tr("已回传","Returned") };
        for (source,reply) in answers {
            let i=self.push(Kind::Tool,format!("{source} · {state}"));
            self.rows[i].state=State::Passed;
            self.detail(i,source,reply);
        }
    }

    /// 07：重开前交给构建过程的成员轮次标记。只在重建 Claude/Codex 原始记录时使用。
    pub fn with_notes(notes:std::collections::BTreeMap<usize,String>)->Self { Self { notes,..Default::default() } }

    /// 07：刚开始的这一轮收到任务属于哪个手动协作。
    pub fn tag_received(&mut self,job:&str) {
        if let Some(n)=self.received_turns.checked_sub(1) { self.received_jobs.insert(n,job.into()); }
    }

    /// 上一个收到任务轮结束：把它保存的交接标记补在原位置（下一轮开始前）。
    /// 标记带了所属协作编号、这一轮也读得到编号时，两者必须一致；对不上说明序号已错位，不放，免得改到另一轮。
    fn flush_note(&mut self) {
        let Some(n)=self.noted.take() else { return };
        let Some(saved)=self.notes.remove(&n) else { return };
        let (note,job)=saved.split_once(NOTE_JOB).map_or((saved.as_str(),None),|(t,j)|(t,Some(j)));
        if let (Some(job),Some(here))=(job,self.received_jobs.get(&n)) && job!=here { return }
        let row=self.rows.len();
        let note=note.to_owned();
        self.line(Kind::Label,&note);
        self.note_rows.insert(n,row);
    }

    /// 记录构建完毕：补上最后一轮的标记。
    pub fn close_notes(&mut self) {
        self.close_protocol();
        self.format_tail();
        self.flush_note();
        self.notes.clear();
    }

    /// 07：改写一行标记文字；已封存的行记在页内改写表里，读取时以新文字为准。
    pub fn rewrite(&mut self,row:usize,text:String) {
        if row<self.pages.sealed() { self.pages.rewrite(row,text); } else { self.rows[row].text=text; }
    }

    /// 现场即将写下本轮的结束标记：本轮是收到任务轮时返回它的序号，并记住标记所在行，供之后按轮次改写交接结果。
    pub fn note_turn(&mut self)->Option<usize> {
        let n=self.noted.take()?;
        self.note_rows.insert(n,self.rows.len());
        Some(n)
    }

    pub(crate) fn picture(&mut self,row:usize,url:Arc<str>) {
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
        if self.protocol.is_none() && self.rows.last().is_none_or(|r| r.kind!=Kind::Text) { self.push(Kind::Text,""); }
        for part in chunk.split_inclusive('\n') {
            for c in part.chars() {
                if self.protocol.is_some() { self.protocol_char(c); continue }
                if self.scan.push(c) {
                    let row=self.command_row();
                    self.open_protocol(row,String::from_utf8_lossy(TOKEN).into(),c);
                    continue
                }
                if c == '\n' {
                    if self.table_header() { continue }
                    self.format_tail();
                    if self.rows.last().is_some_and(|r|r.kind==Kind::Label && r.text.is_empty()) {
                        self.rows.last_mut().unwrap().kind=Kind::Text;
                        continue
                    }
                    // 下一行可能是分隔线。跨压缩页的表头也要留到下一行才能定稿。
                    let end=self.rows.len()-usize::from(self.rows.last().is_some_and(|r|r.kind==Kind::Text && r.text.contains('|')));
                    self.pages.seal(&mut self.rows[..end]);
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

    /// 流式协议块逐字处理。每个字只做常数次工作：不在每次换行时重扫或复制整段正文（原文在展开或结束时才同步）。
    fn protocol_char(&mut self,c:char) {
        let hit=self.scan.push(c);
        let p=self.protocol.as_mut().unwrap();
        if !p.header_done {
            if c=='\n' {
                p.header_done=true;
                let (row,title)=(p.row,p.title());
                self.rows[row].text=title;
            } else { p.header.push(c); }
            return
        }
        // 正文里又出现一条独立指令（执行端以最后一条为准）：前一块定稿为已替换，从这里另起一块。
        if hit {
            let header=p.body.split_off(p.line).trim_start().to_owned();
            p.superseded=true;
            self.close_protocol();
            let row=self.push(Kind::Tool,"");
            self.open_protocol(row,header,c);
            return
        }
        p.body.push(c);
        if c=='\n' {
            let line=&p.body[p.line..];
            let fresh=p.topic.is_none() && !line.trim().is_empty();
            if fresh { p.topic=Some(line.trim().chars().take(48).collect()); }
            p.line=p.body.len();
            if fresh {
                let (row,title,flushed)=(p.row,p.title(),p.flushed);
                self.rows[row].text=title;
                // 半行时已展开或复制过：主题收齐后同步原文，并让已展开的明细刷新到整行。
                if flushed { self.flush_protocol(); self.stale.push(row); }
            }
        }
    }

    /// 当前逻辑行刚好构成指令头（前导空白 + 指令名）：并入一行折叠块。
    /// 超长空白会按 4,096 字节拆成续行，指令名可能跨在拆分处：把这些续行一并收掉，不留半截指令名。
    /// 已封存进压缩块的续行不能改写，读取时当作空行。返回用作折叠块的行。
    fn command_row(&mut self)->usize {
        let last=self.rows.len()-1;
        let mut first=last;
        while first>0 && self.rows[first].continued && self.rows[first-1].kind==Kind::Text { first-=1; }
        let sealed=self.pages.sealed();
        for i in first..sealed.min(last+1) { self.pages.clear(i); self.reflow.push(i); }
        let row=first.max(sealed).min(last);
        self.rows.truncate(row+1);
        let r=&mut self.rows[row];
        r.text.clear();
        r.continued=false;
        row
    }

    fn open_protocol(&mut self,row:usize,header:String,first:char) {
        self.rows[row].kind=Kind::Tool;
        self.rows[row].details=Some(Vec::new());
        let mut p=Protocol::new(row,header,String::new(),false,false);
        if first=='\n' { p.header_done=true; } else { p.header.push(first); }
        self.rows[row].text=p.title();
        self.outputs.insert(row,Output { sources:vec![Source::Text(Arc::from(""))],revision:crate::protocol::next_key(),..Default::default() });
        self.protocol=Some(p);
    }

    /// 把流式中的协议块原文同步到可展开的输出。展开、复制和结束时调用，一次复制一份。
    /// 展开时主题首行可能还没收完，只作临时预览；收齐整行或结束时再定稿，不会卡在半句。
    /// 原文与执行端同一边界：去掉首尾空白（执行端 Proposal::parse 对正文 trim）。
    pub fn flush_protocol(&mut self) {
        let Some(p)=&mut self.protocol else { return };
        let (row,title)=(p.row,p.title());
        let body=Arc::from(p.body.trim());
        self.rows[row].text=title;
        p.flushed=true;
        self.outputs.insert(row,Output { sources:vec![Source::Text(body)],revision:crate::protocol::next_key(),..Default::default() });
    }

    fn close_protocol(&mut self) {
        let Some(p)=&mut self.protocol else { return };
        if p.topic.is_none() { p.topic=topic_of(&p.body); }
        let (row,flushed)=(p.row,p.flushed);
        self.flush_protocol();
        // 定稿前已展开过：明细按最终原文刷新。
        if flushed { self.stale.push(row); }
        self.protocol=None;
    }

    pub(crate) fn table(&self,row:usize)->Option<(&[usize],usize)> {
        let n=self.tables.partition_point(|t|t.first<=row);
        let table=self.tables.get(n.checked_sub(1)?)?;
        (row<table.end).then_some((&table.widths,table.end))
    }

    fn table_row(&mut self,i:usize,live:bool) {
        let cells=columns(&self.rows[i].text);
        let first=self.tables.last().is_none_or(|t|t.end!=i);
        if first { self.tables.push(Table { first:i,end:i,widths:vec![4;cells.len()] }); }
        let table=self.tables.last_mut().unwrap();
        table.end=i+1;
        let mut changed=first;
        for (part,width) in cells.into_iter().zip(&mut table.widths) {
            if *width>=48 { continue }
            let units=part.chars().take(48).map(|c|if c.is_ascii() {1} else {2}).sum::<usize>().min(48);
            if units>*width { *width=units; changed=true; }
        }
        if live && changed && self.reflow.last()!=Some(&table.first) { self.reflow.push(table.first); }
    }

    fn table_header(&mut self)->bool {
        let Some(i)=self.rows.len().checked_sub(2) else { return false };
        if self.fence.is_some() || self.rows[i+1].kind!=Kind::Text || self.rows[i+1].continued || !table_rule(&self.rows[i].text,&self.rows[i+1].text) { return false }
        let head=&mut self.rows[i];
        if head.kind!=Kind::Text || head.continued { return false }
        let text=table_body(&head.text);
        head.kind=Kind::Table;
        head.text=text.into();
        self.rows[i+1].text.clear();
        self.table_row(i,true);
        true
    }

    fn format_tail(&mut self) {
        let in_table=self.rows.iter().rev().nth(1).is_some_and(|r|r.kind==Kind::Table);
        let Some(row) = self.rows.last_mut() else { return };
        if row.kind!=Kind::Text { return }
        let line = row.text.trim_end_matches('\r');
        let t = line.trim();
        if let Some((ch,len,diff,n)) = &mut self.fence {
            if !row.continued && fence_close(t,*ch,*len) {
                row.kind=Kind::Label;
                row.text.clear();
                self.fence=None;
            } else {
                if !row.continued { *n+=1; row.number=Some(*n); }
                row.kind=code_kind(*diff,line);
            }
        } else if !row.continued {
            if let Some((ch,len,lang)) = fence_open(t) {
                self.fence=Some((ch,len,matches!(lang,"diff"|"patch"),0));
                row.kind=Kind::Label;
                row.text=if lang.is_empty() { crate::language::tr("代码","Code").into() } else { lang.into() };
            } else if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
                row.kind=Kind::Markdown((t.len()-t.trim_start_matches('#').len()).min(6) as u8);
                row.text=t.trim_start_matches('#').trim_start().into();
            } else if in_table && t.contains('|') && columns(table_body(t)).len()<=12 {
                row.kind=Kind::Table;
                row.text=table_body(t).into();
                self.table_row(self.rows.len()-1,true);
            } else if let Some(body) = t.strip_prefix("- ").or_else(||t.strip_prefix("* ")) {
                row.text=format!("{}•  {body}",&line[..line.len()-line.trim_start().len()]);
            }
        }
    }

    pub(crate) fn text_bytes(&self)->usize { if self.welcome { 0 } else { self.pages.text_bytes(&self.rows) } }

    pub fn text(&mut self, n: usize) -> &str {
        if let Some(text) = self.pages.text(&self.rows,n) { return text }
        self.cache_error = true;
        ""
    }

    fn push(&mut self, kind: Kind, text: impl Into<String>) -> usize {
        self.welcome=false;
        let index = self.rows.len();
        self.rows.push(Row { kind, state:State::Unknown, number:None, continued: false, text: text.into(), details: None });
        if kind==Kind::Table { self.table_row(index,false); }
        index
    }

    pub fn active_edits(&self)->impl Iterator<Item=&str> {
        self.active.values().filter_map(|row|self.tools.get(row)).flat_map(|edit|edit.paths.iter().map(String::as_str))
    }

    /// 最近开始、仍在运行的工具行（不含子代理，子代理有自己的状态胶囊）。供运行中工作提示使用。
    /// 返回行号、真实类别和对象（文件名、查询词等）。
    pub fn running_tool(&self)->Option<(usize,operation::Activity,&str)> {
        let i=self.active.values().copied().filter(|i|!self.agent_rows.contains_key(i)).max()?;
        let (kind,target)=self.activity.get(&i).map_or((operation::Activity::Command,""),|(k,t)|(*k,t.as_str()));
        Some((i,kind,target))
    }

    pub fn live_agent(&self)->Option<String> {
        let (_,role,start)=self.agents.values().min_by_key(|v|v.0)?;
        let name=role.split(" · ").next().unwrap_or(role).chars().take(18).collect::<String>();
        let more=if self.agents.len()>1 { format!(" +{}",self.agents.len()-1) } else { String::new() };
        Some(format!("{name} ({}s){more}",start.elapsed().as_secs()))
    }

    pub fn tool_output(&mut self,item:&str,delta:&str)->Option<usize> {
        let index=*self.active.get(item)?;
        let output=self.outputs.get_mut(&index)?;
        Arc::make_mut(output.live.get_or_insert_with(Default::default)).push_str(delta);
        output.revision=crate::protocol::next_key();
        Some(index)
    }

    pub fn operation(&mut self, mut op: Operation) -> usize {
        self.close_protocol();
        if let Some(index)=self.active.get(&op.id) && let Some(output)=self.outputs.get_mut(index)
            && let Some(log)=&output.live && op.state!=State::Running {
            if op.use_output(log) { output.seal(); } else { output.live=None; }
        }
        let mut slot = None;
        if !self.active.contains_key(&op.id) {
            self.format_tail();
            self.fence=None;
            self.scan=LineScan::default();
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
                            self.outputs.entry(row).or_default().sources.push(Source::Text(message.into()));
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
        if op.state==State::Running { self.activity.insert(index,op.activity.clone()); self.active.insert(op.id,index); }
        else { self.activity.remove(&index); }
        let row = &mut self.rows[index];
        row.kind=Kind::Tool;
        row.state=state;
        row.text=op.title;
        row.details.get_or_insert_with(Vec::new);
        let output = self.outputs.entry(index).or_default();
        if pending.is_some() { output.sources.pop(); }
        output.revision=crate::protocol::next_key();
        if let Some(s) = record { output.sources.push(Source::Record(s)); }
        else {
            output.sources.push(match op.body {
                operation::Body::Item(j) => Source::Live(Arc::new(j)),
                operation::Body::Packed(p) => Source::Packed(Arc::new(p)),
            });
        }
        index
    }

    pub fn finish(&mut self, stopped: bool) -> Vec<usize> {
        // 末行刚好写完指令名就结束：执行端把行尾也算作指令名后的边界，现场与重开一样折叠。
        if self.protocol.is_some() { self.protocol_char('\n'); }
        else if self.rows.last().is_some_and(|r|r.kind==Kind::Text) && self.scan.push('\n') {
            let row=self.command_row();
            self.open_protocol(row,String::from_utf8_lossy(TOKEN).into(),'\n');
        }
        self.close_protocol();
        if !self.table_header() { self.format_tail(); }
        self.fence=None;
        self.scan=LineScan::default();
        // 没有末尾换行时也消费结束围栏，原行留作下一段文字的插入点。
        if let Some(r)=self.rows.last_mut() && r.kind==Kind::Label && r.text.is_empty() { r.kind=Kind::Text; }
        for (_,(row,_,start)) in self.agents.drain() {
            self.rows[row].state=if stopped { State::Stopped } else { State::Unknown };
            if let Some(v)=self.agent_rows.get_mut(&row) { v.1=Some(start.elapsed().as_secs()); }
        }
        self.active.drain().map(|(_,i)| {
            self.activity.remove(&i);
            if let Some(output)=self.outputs.get_mut(&i) { output.seal(); }
            let row = &mut self.rows[i];
            row.state = if stopped { State::Stopped } else { State::Unknown };
            let label = if stopped { "已停止" } else { "结果未知" };
            row.text = row.text.replacen("运行中",label,1);
            i
        }).collect()
    }

    fn message(&mut self, kind: Kind, text: &str) {
        if text.trim().is_empty() { return }
        let found=if kind==Kind::User { Vec::new() } else { crate::dispatch::candidates(text) };
        if let Some(&first)=found.first() {
            let head=&text[..first];
            if head.trim().is_empty() {
                match kind {
                    Kind::Answer=>{ self.push(kind,format!("Codex / {}",crate::language::tr("回复","Reply"))); }
                    Kind::Progress=>{ self.push(kind,format!("Codex / {}",crate::language::tr("进度","Progress"))); }
                    _=>{}
                }
            } else { self.message(kind,head); }
            // 每条独立指令各折叠一块，最后一条是实际生效的派单，前面的标明已被替换。
            for (n,&at) in found.iter().enumerate() {
                let chunk=&text[at..found.get(n+1).copied().unwrap_or(text.len())];
                let (header,body)=chunk.split_once('\n').unwrap_or((chunk,""));
                let row=self.push(Kind::Tool,"");
                self.rows[row].details=Some(Vec::new());
                self.protocol=Some(Protocol::new(row,header.trim_end_matches('\r').into(),body.into(),true,n+1<found.len()));
                self.close_protocol();
            }
            self.pages.seal(&mut self.rows);
            return
        }
        match kind {
            Kind::User => {
                self.questions.push((self.rows.len(), text.split_whitespace().take(12).map(|s| s.chars().take(50).collect::<String>()).collect::<Vec<_>>().join(" ")));
                self.push(kind, format!("{} #{}", crate::language::tr("你","You"), self.questions.len()));
                // 正文只保留一份，沿用原来的展开、收起与复制。图片行仍需单独挂缩略图。
                let (body,images)=text.split_at(text.find("\n〔图片 · ").unwrap_or(text.len()));
                let lines=body.lines().count();
                if lines>5 || body.chars().count()>1000 {
                    let preview=body.lines().find(|line|!line.trim().is_empty()).unwrap_or("").trim().chars().take(64).collect::<String>();
                    let i=self.push(Kind::Tool,format!("{} · {lines} {} · {} {} · {preview}",crate::language::tr("原文","Full text"),crate::language::tr("行","lines"),body.chars().count(),crate::language::tr("字","chars")));
                    self.rows[i].details=Some(Vec::new());
                    self.outputs.insert(i,Output { sources:vec![Source::Text(Arc::from(body))],revision:crate::protocol::next_key(),..Default::default() });
                    for line in images.lines().skip(1) { self.line(kind,line); }
                    self.input_ends.push(self.rows.len());
                    self.pages.seal(&mut self.rows);
                    return
                }
            }
            Kind::Answer => { self.push(kind, format!("Codex / {}",crate::language::tr("回复","Reply"))); }
            Kind::Progress => { self.push(kind, format!("Codex / {}",crate::language::tr("进度","Progress"))); }
            _ => {}
        }
        let mut fence = None;
        let mut table = false;
        // 段落之间留一行空白，和流式输出遇到空行时新开的空行一致。
        let (start,mut blank)=(self.rows.len(),false);
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let trim = line.trim();
            if let Some((ch, len, diff, n)) = fence {
                if fence_close(trim,ch,len) { fence = None; continue }
                let first=self.rows.len();
                self.line(code_kind(diff,line),line);
                self.rows[first].number=Some(n);
                fence=Some((ch,len,diff,n+1));
                continue
            }
            if trim.is_empty() { table=false; blank=kind!=Kind::User && self.rows.len()>start; continue }
            if std::mem::take(&mut blank) { self.push(Kind::Text,""); }
            if let Some((ch, len, lang)) = fence_open(trim) {
                fence = Some((ch, len, matches!(lang, "diff" | "patch"),1));
                self.line(Kind::Label, if lang.is_empty() { crate::language::tr("代码","Code") } else { lang });
                continue
            }
            if !trim.contains('|') { table = false }
            if !table && lines.peek().is_some_and(|s|table_rule(trim,s)) {
                table = true;
                lines.next();
            }
            if table && columns(table_body(trim)).len()<=12 {
                self.line(Kind::Table,table_body(trim));
            } else if trim.starts_with('#') && trim.trim_start_matches('#').starts_with(' ') {
                self.line(Kind::Markdown((trim.len()-trim.trim_start_matches('#').len()).min(6) as u8), trim.trim_start_matches('#').trim_start());
            } else if kind == Kind::User {
                self.line(Kind::User, line);
            } else if let Some(body) = trim.strip_prefix("- ").or_else(||trim.strip_prefix("* ")) {
                self.line(Kind::Text,&format!("{}•  {body}",&line[..line.len()-line.trim_start().len()]));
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
            let at = h.push(Kind::Tool, "读取文件 · reader.rs · 已返回");
            h.detail(at, "操作", "读取 reader.rs");
            h.detail(at, "返回内容", "fn paint(view: &View) {\n    draw(view.visible_rows());\n}");
            h.calls += 1;
            h.paired += 1;
            h.message(Kind::Answer, &format!("## {topic} · 验证记录\n只绘制屏幕内的消息。向上翻阅时保留阅读位置，回到底部后跟随新消息。\n\n| 场景 | 操作 | 预期 |\n| --- | --- | --- |\n| 查看历史 | 向上滚动 | 保留当前位置 |\n| 持续输出 | 回到末尾 | 跟随最新内容 |\n\n```diff\n- draw(history);\n+ draw(view.visible_rows());\n```\n```rust\nfn paint(view: &View) {{\n    draw(view.visible_rows());\n}}\n```\n示例结束。以上内容只用于检查排版。"));
        }
        h
    }
}

struct Table { first:usize,end:usize,widths:Vec<usize> }

fn escaped(s:&[u8])->bool { s.iter().rev().take_while(|&&c|c==b'\\').count()%2==1 }

// 外框各剥一根竖线。连续两根中间是空单元格，行末的转义竖线仍是正文。
fn table_body(line:&str)->&str {
    let t=line.trim();
    let t=t.strip_prefix('|').unwrap_or(t);
    t.strip_suffix('|').filter(|s|!escaped(s.as_bytes())).unwrap_or(t)
}

pub(crate) fn columns(s:&str)->Vec<&str> {
    let (mut start,mut ticks,mut i)=(0,0,0);
    let mut parts=Vec::new();
    let b=s.as_bytes();
    while i<b.len() {
        if b[i]==96 {
            let n=b[i..].iter().take_while(|&&v|v==96).count();
            if ticks==0 { ticks=n; } else if ticks==n { ticks=0; }
            i+=n;
            continue
        }
        if b[i]==124 && ticks==0 && !escaped(&b[..i]) { parts.push(&s[start..i]); start=i+1; }
        i+=1;
    }
    parts.push(&s[start..]);
    parts
}

#[test]
fn pipes_in_code_and_escaped_pipes_stay_in_cells() {
    assert_eq!(columns(r"a|\| b|`x|y`"),["a",r"\| b","`x|y`"]);
}

fn table_rule(header:&str,line:&str)->bool {
    if !line.contains('-') || !line.contains('|') || !header.contains('|') { return false }
    let n=columns(table_body(header)).len();
    let rule=table_body(line);
    n<=12 && rule.split('|').count()==n && rule.split('|').all(|cell|{
        let s=cell.trim();
        let s=s.strip_prefix(':').unwrap_or(s);
        let s=s.strip_suffix(':').unwrap_or(s);
        !s.is_empty() && s.bytes().all(|b|b==b'-')
    })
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

/// 阶段 1 规则 5（#5）：这条 Codex 用户消息去掉环境说明、AGENTS 说明和空内容后仍有可读内容（重开时会显示成一条提问）。
pub fn readable_user(message: &Json) -> bool { !user_text(message).trim().is_empty() }
pub fn user_text(message: &Json) -> String { content(message.get("content"), true) }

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

pub(super) fn parse(input: impl BufRead, source: Option<(Arc<PathBuf>, &std::sync::atomic::AtomicBool)>) -> std::io::Result<History> {
    parse_noted(input,source,Default::default())
}

pub(super) fn parse_noted(mut input: impl BufRead, source: Option<(Arc<PathBuf>, &std::sync::atomic::AtomicBool)>,notes:std::collections::BTreeMap<usize,String>) -> std::io::Result<History> {
    let mut h = History::with_notes(notes);
    let mut pending: HashMap<String,(usize,bool)> = HashMap::new();
    let mut raw = Vec::new();
    let mut offset = 0;
    loop {
        if source.as_ref().is_some_and(|(_,stop)| stop.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(std::io::ErrorKind::Interrupted.into())
        }
        let start = offset;
        let bytes = crate::process::read_record(&mut input,&mut raw,crate::process::RECORD_BYTES)?;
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
            if let Some(op) = Operation::new(j.clone(),true) {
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
                let idx = h.push(Kind::Tool, format!("{title} · 未见返回"));
                h.tools.entry(idx).or_default();
                if let Some(part) = segment(true) {
                    h.rows[idx].details = Some(Vec::new());
                    h.outputs.entry(idx).or_default().sources.push(Source::Record(part));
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
                } else { h.push(Kind::Tool, "工具输出 · 未见对应操作") };
                h.tools.entry(idx).or_default();
                if let Some(part) = segment(false) {
                    h.rows[idx].details.get_or_insert_with(Vec::new);
                    h.outputs.entry(idx).or_default().sources.push(Source::Record(part));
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
                // 工作台派给下游的任务（末尾带固定接力约束）：任务与上游答复各折成一行，与现场一致。
                if kind==Kind::User && let Some(relay)=crate::relay_text::relay_prompt(&text) {
                    h.received_rows(relay.task.as_deref(),&relay.replies);
                    if let Some(job)=&relay.job { h.tag_received(job); }
                    continue
                }
                let summary=if kind==Kind::User { crate::relay_text::from_history(&text).or_else(||crate::relay_text::strip_rules(&text)) } else { None };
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
    fn deep_finished_streams_release_the_plain_buffer_and_keep_exact_text() {
        let mut h=History::default();
        let line="中文 😀 temporary | 0123456789";
        for (i,end) in [Some(State::Passed),Some(State::Failed),None].into_iter().enumerate() {
            let op=|state|Operation::local("same","Bash","cmd".into(),state,"sample","");
            let row=h.operation(op(State::Running));
            h.tool_output("same","first\n");
            let open=h.outputs[&row].clone();
            let body=format!("{}last-{i}",format!("{line}\n").repeat(5000));
            h.tool_output("same",&body);
            let old=Arc::downgrade(h.outputs[&row].live.as_ref().unwrap());
            if let Some(s)=end { h.operation(op(s)); } else { h.finish(true); }
            assert!(open.load().unwrap().last().unwrap().text=="first");
            let copy=h.outputs[&row].clone();
            assert_eq!(copy.load().unwrap().last().unwrap().text,format!("last-{i}"));
            let start=std::time::Instant::now();
            while old.strong_count()!=0 && start.elapsed().as_secs()<2 { std::thread::sleep(std::time::Duration::from_millis(5)); }
            assert_eq!(old.strong_count(),0,"完成后仍长期持有可压缩的大段原文");
            assert!(copy.same_version(&h.outputs[&row]));
            let lines=copy.load().unwrap().into_iter().filter(|r|r.kind==Kind::Output).map(|r|r.text).collect::<Vec<_>>();
            assert_eq!(lines.join("\n"),format!("first\n{body}"));
        }
    }

    #[test]
    fn a_running_steer_keeps_the_received_task_ordinal_for_its_handoff_note() {
        let mut h=History::default();
        h.received_rows(Some("核对接口"),&[]);
        h.steered_with_images("顺便看看错误码","Codex",Vec::new());
        assert_eq!(h.note_turn(),Some(0),"运行中追加后本轮结束标记仍归原任务");
        h.received_rows(Some("第二个任务"),&[]);
        h.begin("普通新问题","Codex");
        assert_eq!(h.note_turn(),None,"新开一轮的普通提问不继承上一任务的序号");
    }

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
            assert!(h.rows[i].text.contains("文件改动 1 个 +3 −2 a.rs"));
            let rows=h.outputs[&i].load().unwrap();
            assert!(rows.iter().any(|r|r.text=="修改 a.rs +3 −2"));
            assert_eq!(rows.iter().filter_map(|r|r.number).collect::<Vec<_>>(),vec![42,42,43,44,76,81]);
        }
        assert!(h.rows[2].text.contains("+2 −1"));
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
        assert!(h.rows[2].text.contains("搜索 hello foo.rs"));
        assert!(h.rows[3..].iter().all(|r|!r.text.contains("测试通过")));
    }

    #[test]
    fn table_delimiters_and_outer_empty_cells_match_on_reopen() {
        for rule in ["|:-|-:|:-:|","|--|--|--|","---|---|---"] {
            let body=format!("|a|b|c|\r\n{rule}\r\n||内容||\r\n|x|y|末尾\\|\r\n");
            let mut live=History::default();
            for c in body.chars() { live.append(&c.to_string()); }
            live.finish(false);
            let mut saved=History::default();
            saved.message(Kind::Answer,&body);
            for (i,expected) in ["a|b|c","|内容|",r"x|y|末尾\|"].iter().enumerate() {
                assert_eq!(live.rows[i].kind,Kind::Table,"{rule}: {i}");
                assert_eq!(live.text(i),*expected);
                assert_eq!(saved.rows[i+1].kind,Kind::Table);
                assert_eq!(saved.text(i+1),*expected);
            }
        }
        for rule in ["|---|","|---|::|","|---||","|---|:--::|","|---|:-- --|"] {
            let body=format!("名称|结果\n{rule}\n");
            let mut live=History::default();
            live.append(&body);
            assert_eq!(live.rows[0].kind,Kind::Text,"{rule}");
            assert_eq!(live.text(1),rule);
            let mut saved=History::default();
            saved.message(Kind::Answer,&body);
            assert_eq!(saved.text(2),rule);
        }
        assert_eq!(columns(r"路径\\|结果"),[r"路径\\","结果"]);
    }

    #[test]
    fn table_across_compressed_page_keeps_header_and_escaped_cells() {
        let mut live=History::default();
        live.append(&"正文\n".repeat(255));
        let body="| **列** | `x|y` |\r\n|:---|---:|\r\n| a | b |\n";
        for c in body.chars() { live.append(&c.to_string()); }
        let mut saved=History::default();
        saved.message(Kind::Answer,body);
        for i in 0..2 {
            assert_eq!(live.rows[255+i].kind,Kind::Table);
            assert_eq!(live.text(255+i),saved.text(1+i));
        }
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
    fn dispatch_protocol_is_folded_while_streaming_saved_and_reopened() {
        let nonce="{6B3A9F10-0000-4000-8000-1234567890AB}";
        let reply=format!("先说明分工。\nDECKLINE_DISPATCH {nonce} parallel Codex,Claude\n检查 tabs.rs 的批量关闭\n- 保留用户限制\n");
        let check=|h:&mut History,skip:usize|{
            let texts=(skip..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
            assert!(texts.iter().all(|t|!t.contains("DECKLINE_DISPATCH") && !t.contains(nonce)),"{texts:?}");
            assert!(texts.iter().any(|t|t=="先说明分工。"));
            let row=(skip..h.rows.len()).find(|&i|h.rows[i].kind==Kind::Tool).unwrap();
            assert_eq!(h.rows[row].text,"协作任务 · 并行 · Codex + Claude · 检查 tabs.rs 的批量关闭");
            assert_eq!(h.outputs[&row].original(),Some("检查 tabs.rs 的批量关闭\n- 保留用户限制"));
        };
        for size in [1,3,7,64] {
            let mut live=History::default();
            live.begin("请 Codex 和 Claude 复核","Claude");
            let chars=reply.chars().collect::<Vec<_>>();
            for part in chars.chunks(size) { live.append(&part.iter().collect::<String>()); }
            live.finish(false);
            check(&mut live,0);
        }
        let mut saved=History::default();
        saved.message(Kind::Answer,&reply);
        check(&mut saved,0);
        // 只有协议行、没有前文时也保留回复标题。
        let mut bare=History::default();
        bare.message(Kind::Answer,&format!("DECKLINE_DISPATCH {nonce} chain Gemini,Codex follow\n续问"));
        assert_eq!(bare.rows[0].kind,Kind::Answer);
        assert_eq!(bare.rows[1].text,"协作任务 · 依次 · Gemini → Codex · 续问 · 续问");
        // 代码块和缩进里的示例保持原样，不折叠。
        for example in [format!("```\nDECKLINE_DISPATCH {nonce} one Codex\n```\n"),format!("    DECKLINE_DISPATCH {nonce} one Codex\n")] {
            let mut h=History::default();
            for c in example.chars() { h.append(&c.to_string()); }
            h.finish(false);
            assert!(h.rows.iter().all(|r|r.kind!=Kind::Tool),"{example}");
            let mut h=History::default();
            h.message(Kind::Answer,&example);
            assert!(h.rows.iter().all(|r|r.kind!=Kind::Tool),"{example}");
        }
    }

    #[test]
    fn reopened_codex_history_hides_workbench_rules_and_keeps_user_text() {
        let mut prompt="请 Claude 复核 main.rs".to_owned();
        crate::dispatch::Turn::begin(&mut prompt,Path::new("."),None,"").unwrap();
        let downstream=format!("检查接口\n\n〔来自 右栏 Gemini #3 的回复〕\n第一步完成{}",crate::relay_text::chain_first("Codex",7));
        let lines=[prompt,downstream,"用户自己写〔工作台 · 单跳派单〕也照常显示".into()].iter()
            .map(|t|format!("{{\"role\":\"user\",\"content\":{}}}",crate::json::quote(t))).collect::<Vec<_>>().join("\n");
        let mut h=parse(std::io::Cursor::new(lines),None).unwrap();
        let texts=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>().join("\n");
        assert!(!texts.contains("本轮派单约定") && !texts.contains("DECKLINE_DISPATCH") && !texts.contains("链式协作"),"{texts}");
        assert!(texts.contains("请 Claude 复核 main.rs") && texts.contains("也照常显示"),"{texts}");
        // 重开后短任务和上游答复照样折叠，与现场一致；展开能看到原任务和答复原文。
        assert!(texts.contains("协作任务 · 检查接口 · 原文 1 行") && texts.contains("右栏 Gemini #3 · 收到回复"),"{texts}");
        assert!(!texts.lines().any(|l|l=="第一步完成" || l=="检查接口"),"{texts}");
        let task=(0..h.rows.len()).find(|&i|h.rows[i].text.starts_with("协作任务 · 检查接口")).unwrap();
        assert_eq!(h.outputs[&task].original(),Some("检查接口"));
        let reply=(0..h.rows.len()).find(|&i|h.rows[i].text.starts_with("右栏 Gemini #3")).unwrap();
        assert!(h.rows[reply].details.as_ref().unwrap().iter().any(|r|r.text=="第一步完成"));
    }

    #[test]
    fn replayed_claude_and_gemini_relay_prompts_fold_like_the_live_view() {
        use crate::protocol::Record;
        let downstream=format!("复核接口\n\n〔来自 左栏 Codex #2 的回复〕\n第一步完成{}",crate::relay_text::CHAIN_LAST);
        for agent in ["Claude","Gemini"] {
            let mut h=History::default();
            h.replay(if agent=="Claude" { Record::Claude { question:downstream.clone(),usage:Default::default() } } else { Record::Gemini { question:downstream.clone(),images:Vec::new() } });
            h.replay(Record::Text("看过了".into()));
            h.replay(Record::End);
            let texts=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
            assert!(texts.iter().any(|t|t=="协作任务 · 复核接口 · 原文 1 行") && texts.iter().any(|t|t=="左栏 Codex #2 · 收到回复"),"{agent} {texts:?}");
            assert!(texts.iter().all(|t|t!="第一步完成" && !t.contains("链式协作")),"{agent} {texts:?}");
            assert!(texts.iter().any(|t|t=="看过了"));
        }
        // 用户自己写的提问照常显示。
        let mut h=History::default();
        h.replay(Record::Claude { question:"用户问：〔来自 左栏 Codex #2 的回复〕是什么".into(),usage:Default::default() });
        assert!((0..h.rows.len()).any(|i|h.text(i).contains("用户问")));
    }

    #[test]
    fn retried_directives_show_the_last_one_that_actually_runs() {
        let nonce="A1B2C3D4E5F6";
        let reply=format!("先这样派：\nDECKLINE_DISPATCH {nonce} one Codex\n旧题：检查 A\n更正，重新派：\nDECKLINE_DISPATCH {nonce} one Claude\n新题：检查 B\n第二行");
        let parsed=crate::dispatch::Turn::parse_reply(&reply,0,Ok(nonce));
        let crate::dispatch::Reply::Accepted(p)=parsed else { panic!("{parsed:?}") };
        assert!(p.body.starts_with("新题：检查 B"));
        let check=|h:&mut History|{
            let tools=(0..h.rows.len()).filter(|&i|h.rows[i].kind==Kind::Tool).collect::<Vec<_>>();
            assert_eq!(tools.len(),2,"每条指令各折一块");
            assert_eq!(h.rows[tools[0]].text,"协作任务（已被后续指令替换） · 单独 · Codex · 旧题：检查 A");
            assert_eq!(h.rows[tools[1]].text,"协作任务 · 单独 · Claude · 新题：检查 B");
            // 展示与实际派单一致：生效那块的原文就是实际收件内容，重试头不混进前一块。
            assert_eq!(h.outputs[&tools[1]].original(),Some(p.body.trim_end()));
            assert_eq!(h.outputs[&tools[0]].original(),Some("旧题：检查 A\n更正，重新派："));
            let all=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>().join("\n");
            assert!(!all.contains(nonce) && !all.contains("DECKLINE_DISPATCH"),"{all}");
        };
        for size in [1,3,7,64,reply.len()] {
            let mut h=History::default();
            let chars=reply.chars().collect::<Vec<_>>();
            for part in chars.chunks(size) { h.append(&part.iter().collect::<String>()); }
            h.finish(false);
            check(&mut h);
        }
        let mut saved=History::default();
        saved.message(Kind::Answer,&reply);
        check(&mut saved);
    }

    #[test]
    fn streaming_a_long_dispatch_does_not_recopy_the_body_on_every_line() {
        let body=(0..22_000).map(|i|format!("第 {i} 行")).collect::<Vec<_>>().join("\n");
        let mut h=History::default();
        h.append("DECKLINE_DISPATCH A1B2C3D4 one Codex\n");
        let row=h.rows.len()-1;
        h.append("主题\n");
        let revision=h.outputs[&row].revision;
        for line in body.lines() { h.append(line); h.append("\n"); }
        // 流式期间不再为每一行复制整段正文；展开或结束时才同步一次。
        assert_eq!(h.outputs[&row].revision,revision);
        assert_eq!(h.rows[row].text,"协作任务 · 单独 · Codex · 主题");
        h.flush_protocol();
        assert!(h.outputs[&row].original().unwrap().ends_with("第 21999 行"));
        h.finish(false);
        assert!(h.outputs[&row].original().unwrap().starts_with("主题\n第 0 行"));
    }

    /// 正式优化构建下复测：cargo test --release --locked --bin deckline-workbench -- --ignored --nocapture dispatch_stream_timing
    #[test]
    #[ignore="耗时测量，手动在 release 下运行"]
    fn dispatch_stream_timing() {
        let lines=(0..22_000).map(|i|format!("第 {i} 行 abc")).collect::<Vec<_>>();
        let total=lines.iter().map(|l|l.len()+1).sum::<usize>();
        let run=|dispatch:bool|{
            let mut best=f64::MAX;
            for _ in 0..5 {
                let mut h=History::default();
                let t=std::time::Instant::now();
                if dispatch { h.append("DECKLINE_DISPATCH A1B2C3D4 one Codex\n"); }
                for l in &lines { h.append(l); h.append("\n"); }
                h.finish(false);
                best=best.min(t.elapsed().as_secs_f64()*1000.);
            }
            best
        };
        let (plain,folded)=(run(false),run(true));
        eprintln!("dispatch_stream_timing: {} 行 {} 字节 · 普通正文 {plain:.2} ms · 派单折叠 {folded:.2} ms",lines.len(),total);
    }

    #[test]
    fn received_task_is_one_folded_row_with_the_original_inside() {
        let mut h=History::default();
        let task="检查 tabs.rs 的批量关闭\n第二行\n第三行";
        h.received(Some(task),"Codex",&[("右栏 Claude #4".into(),"已核对".into())]);
        assert_eq!(h.rows[0].kind,Kind::Tool);
        assert_eq!(h.rows[0].text,"协作任务 · 检查 tabs.rs 的批量关闭 · 原文 3 行");
        assert_eq!(h.outputs[&0].original(),Some(task));
        assert!(h.rows.iter().all(|r|r.text!="第二行"),"完整任务不在正文里铺开");
        assert!(h.rows[1].text.contains("收到回复"));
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

#[test]
fn streamed_and_saved_answers_share_paragraph_breaks() {
    let body="第一段\n\n\n第二段\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n~~~diff\n-x\n+y\n~~~\n\n结尾";
    let mut live=History::default();
    live.begin("问题","Codex");
    for c in body.chars() { live.append(&c.to_string()); }
    live.finish(false);
    let mut saved=History::default();
    saved.message(Kind::Answer,body);
    let rows=|h:&History,skip| h.rows.iter().skip(skip).map(|r|(r.kind,r.number,r.text.clone())).collect::<Vec<_>>();
    let (live,saved)=(rows(&live,3),rows(&saved,1));
    let blanks=|rows:&[(Kind,Option<u32>,String)]|rows.iter().filter(|r|r.0==Kind::Text && r.2.is_empty()).count();
    assert_eq!(saved.iter().filter(|r|!r.2.is_empty()).collect::<Vec<_>>(),live.iter().filter(|r|!r.2.is_empty()).collect::<Vec<_>>());
    assert!(blanks(&saved)>=3 && blanks(&live)>=blanks(&saved));
}

#[cfg(test)]
mod dispatch_display {
    use super::*;
    use crate::dispatch::{Turn,Reply};

    fn stream(text:&str,size:usize)->History {
        let mut h=History::default();
        h.begin("请 Codex 复核","Claude");
        let chars=text.chars().collect::<Vec<_>>();
        for part in chars.chunks(size.max(1)) { h.append(&part.iter().collect::<String>()); }
        h.finish(false);
        h
    }

    fn saved(text:&str)->History {
        let mut h=History::default();
        h.message(Kind::Answer,text);
        h
    }

    /// 折叠块（标题, 原文）。
    fn folds(h:&mut History)->Vec<(String,String)> {
        (0..h.rows.len()).filter(|&i|h.rows[i].kind==Kind::Tool && h.rows[i].text.starts_with("协作任务"))
            .map(|i|(h.rows[i].text.clone(),h.outputs[&i].original().unwrap_or_default().to_owned())).collect()
    }

    #[test]
    fn line_scan_matches_the_executing_candidate_rule_line_by_line() {
        // 小字母表穷举组合：前导各种空白、围栏长度、指令名与尾随字符，逐条与执行端候选行对照。
        let parts=[""," ","  ","    ","\t","\u{3000}"," \t","\r","```","````","~~~","~~~~","~~","`` ","x","DECKLINE_DISPATCH","DECKLINE_DISPATCHX","DECKLINE_DISPATC"," a"," ","\u{3000}b"];
        let mut lines=Vec::new();
        for a in parts { for b in parts { lines.push(format!("{a}{b}")); for c in ["","rust"," ","~","`"] { lines.push(format!("{a}{b}{c}")); } } }
        let mut seed=0x9E37_79B9u32;
        for round in 0..400 {
            let mut text=String::new();
            for _ in 0..(3+round%9) {
                seed=seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text.push_str(&lines[(seed>>8) as usize%lines.len()]);
                text.push('\n');
            }
            let expected=crate::dispatch::candidates(&text);
            let mut scan=LineScan::default();
            let mut found=Vec::new();
            let mut line_start=0;
            for (at,c) in text.char_indices() {
                if scan.push(c) { found.push(line_start+text[line_start..].len()-text[line_start..].trim_start().len()); }
                if c=='\n' { line_start=at+1; }
            }
            assert_eq!(found,expected,"{text:?}");
        }
    }

    #[test]
    fn long_fences_full_width_spaces_and_body_edges_fold_like_the_executor() {
        let nonce="A1B2C3D4E5F6";
        let cases=[
            format!("先看示例：\n~~~~rust\nlet n=1;\n~~~~\nDECKLINE_DISPATCH {nonce} one Codex\n检查 A\n第二行"),
            format!("```text\n示例\n````\nDECKLINE_DISPATCH {nonce} one Codex\n检查 B"),
            format!("说明\n\u{3000}DECKLINE_DISPATCH {nonce} one Codex\n检查 C"),
            format!("DECKLINE_DISPATCH {nonce} one Codex\n  缩进首行\n  第二行保留缩进\n\n"),
            format!(" \tDECKLINE_DISPATCH {nonce} one Codex\n检查 D"),
        ];
        for reply in &cases {
            let Reply::Accepted(p)=Turn::parse_reply(reply,0,Ok(nonce)) else { panic!("执行端接受 {reply:?}") };
            for size in [1,2,3,7,64,reply.len()] {
                let mut live=stream(reply,size);
                let mut reopened=saved(reply);
                for h in [&mut live,&mut reopened] {
                    let folds=folds(h);
                    assert_eq!(folds.len(),1,"{size} {reply:?} {folds:?}");
                    // 原文与实际派单正文逐字一致，包括首行空白的裁剪边界。
                    assert_eq!(folds[0].1,p.body,"{size} {reply:?}");
                    let all=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>().join("\n");
                    assert!(!all.contains(nonce) && !all.contains("DECKLINE_DISPATCH"),"{size} {all}");
                }
                assert_eq!(folds(&mut live),folds(&mut reopened),"{size} {reply:?}");
            }
        }
        // 围栏没有正确结束时，执行端不接受，展示也不折叠。
        for example in [format!("~~~~\n~~~\nDECKLINE_DISPATCH {nonce} one Codex\n示例"),format!("````\n```\nDECKLINE_DISPATCH {nonce} one Codex\n示例")] {
            assert!(matches!(Turn::parse_reply(&example,0,Ok(nonce)),Reply::None));
            assert!(folds(&mut stream(&example,1)).is_empty() && folds(&mut saved(&example)).is_empty(),"{example}");
        }
    }

    #[test]
    fn expanding_before_the_topic_line_arrives_still_ends_with_the_full_topic() {
        let mut h=History::default();
        h.append("DECKLINE_DISPATCH A1B2 one Codex\n核对");
        let row=h.rows.len()-1;
        // 主题首行只到一半时展开或复制：临时显示半行，原文同步到当前为止。
        h.flush_protocol();
        assert_eq!(h.rows[row].text,"协作任务 · 单独 · Codex · 核对");
        assert_eq!(h.outputs[&row].original(),Some("核对"));
        h.append("任务和交接资料\n第二行");
        assert_eq!(h.rows[row].text,"协作任务 · 单独 · Codex · 核对任务和交接资料","收齐首行后更新");
        h.finish(false);
        assert_eq!(h.rows[row].text,"协作任务 · 单独 · Codex · 核对任务和交接资料");
        assert_eq!(h.outputs[&row].original(),Some("核对任务和交接资料\n第二行"));
        // 整条回复只有半行主题就结束：结束时定稿。
        let mut h=History::default();
        h.append("DECKLINE_DISPATCH A1B2 one Codex\n核");
        h.flush_protocol();
        h.append("对接口");
        h.finish(false);
        assert_eq!(h.rows[h.rows.len()-1].text,"协作任务 · 单独 · Codex · 核对接口");
    }

    /// 正文行里不应残留指令名或它的半截（不论是否已封存进压缩块）。
    fn no_command_text(h:&mut History)->bool {
        let rows=(0..h.rows.len()).filter(|&i|h.rows[i].kind!=Kind::Tool).collect::<Vec<_>>();
        rows.into_iter().all(|i|{
            let t=h.text(i).trim();
            !t.contains("DECK") && (t.is_empty() || !"DECKLINE_DISPATCH".starts_with(t))
        })
    }

    #[test]
    fn stream_end_and_long_blank_splits_fold_exactly_like_the_reopened_reply() {
        let nonce="A1B2C3D4E5F6";
        // 末行刚好写完指令名就结束（没有换行）：执行端认作候选，现场与重开一样折叠，前一条标为已替换。
        for text in [format!("说明\nDECKLINE_DISPATCH {nonce} one Codex\n检查\nDECKLINE_DISPATCH"),"前言\nDECKLINE_DISPATCH".to_owned(),format!("\u{3000}DECKLINE_DISPATCH")] {
            assert_eq!(crate::dispatch::candidates(&text).len(),text.matches("DECKLINE_DISPATCH").count(),"{text:?}");
            for size in [1,2,5,17,text.len()] {
                let (mut live,mut reopened)=(stream(&text,size),saved(&text));
                let live_folds=folds(&mut live);
                assert_eq!(live_folds,folds(&mut reopened),"{size} {text:?}");
                assert_eq!(live_folds.len(),text.matches("DECKLINE_DISPATCH").count());
                assert!(no_command_text(&mut live),"{size} {text:?}");
            }
        }
        // 超长非缩进空白把指令名推过 4,096 字节分段边界：前段不留半截指令名；
        // 前面垫若干行，让前段有时恰好落进已封存的压缩块。
        for pad in [0usize,247,248,249,250,251,252,253,254,255] {
            for n in [1362usize,1363,1364,1365,1366,1367,2730,2731] {
                let text=format!("{}{}DECKLINE_DISPATCH {nonce} one Codex\n检查 E\n第二行","行\n".repeat(pad),"\u{3000}".repeat(n));
                assert_eq!(crate::dispatch::candidates(&text).len(),1);
                for size in [1,4093,text.len()] {
                    let (mut live,mut reopened)=(stream(&text,size),saved(&text));
                    assert_eq!(folds(&mut live),folds(&mut reopened),"{pad} {n} {size}");
                    assert_eq!(folds(&mut live).len(),1);
                    assert!(no_command_text(&mut live),"{pad} {n} {size}");
                }
            }
        }
    }

    // 04：指令名被超长空白推过 4,096 字节分段，前段续行已封存且已进入阅读顺序（可能已绘制）：
    // 收拢时这些行读作空行，阅读器同步丢掉它们的排版，屏幕上不留半截指令名。
    #[test]
    fn sealed_front_rows_cleared_by_a_fold_drop_their_painted_layout() {
        use crate::reader::Reader;
        let nonce="A1B2C3D4E5F6";
        let mut hit=false;
        for pad in [247usize,248,249,250,251,252,253,254,255] {
            for n in [1362usize,1365,1366,2730,2731] {
                let mut r=Reader::new(History::default());
                r.append(&"行\n".repeat(pad),true);
                // 空白先到：前段续行进入阅读顺序，相当于已经画过一次。
                let mut left=n;
                while left>0 { let k=left.min(1000); r.append(&"\u{3000}".repeat(k),true); left-=k; }
                r.append(&format!("DECKLINE_DISPATCH {nonce} one Codex\n检查 E\n"),true);
                r.finish(false);
                assert!(r.history.reflow.is_empty(),"已交给阅读器处理");
                for &row in &r.dropped {
                    assert_eq!(r.history.text(row),"","{pad} {n} 被清的续行读作空行");
                    hit=true;
                }
                assert!((0..r.history.rows.len()).all(|i|!r.history.text(i).contains("DECKLINE")),"{pad} {n}");
            }
        }
        assert!(hit,"至少一种排布让前段落进已封存的压缩块");
    }

    #[test]
    fn rows_expanded_on_a_half_topic_refresh_when_the_line_completes_and_at_the_end() {
        use crate::reader::Reader;
        let mut r=Reader::new(History::default());
        r.append("DECKLINE_DISPATCH A1B2 one Codex\n核对",true);
        let row=r.history.rows.len()-1;
        // 半行时展开：明细取到当时为止的原文。
        r.history.flush_protocol();
        let rows=r.history.outputs[&row].load().unwrap();
        r.expand(row,rows);
        assert!(r.refresh.is_empty());
        r.append("接口",true);
        assert!(r.refresh.is_empty(),"同一行还没收齐，不必刷新");
        r.append("\n第二行",true);
        assert!(r.refresh.contains(&row),"主题收齐：已展开的明细要刷新");
        assert_eq!(r.history.outputs[&row].original(),Some("核对接口"),"原文同步到整行");
        r.refresh.clear();
        r.append("\n第三行",true);
        assert!(r.refresh.is_empty(),"普通追加不反复刷新");
        r.finish(false);
        assert!(r.refresh.contains(&row),"结束定稿：再刷新一次");
        assert_eq!(r.history.outputs[&row].load().unwrap().iter().map(|x|x.text.clone()).collect::<Vec<_>>(),["核对接口","第二行","第三行"]);
        // 从未展开过的派单块不触发刷新。
        let mut r=Reader::new(History::default());
        r.append("DECKLINE_DISPATCH A1B2 one Codex\n核对\n第二行",true);
        r.finish(false);
        assert!(r.refresh.is_empty() && r.history.stale.is_empty());
        // 跨分段收掉续行后，阅读顺序不再指向已删的行。
        let mut r=Reader::new(History::default());
        r.append(&"\u{3000}".repeat(1365),true);
        r.append("DECKLINE_DISPATCH A1B2 one Codex\n检查",true);
        r.finish(false);
        assert!(r.order_valid(),"阅读顺序与正文行一致");
    }

    #[test]
    fn a_single_line_of_leading_spaces_is_scanned_once() {
        // 极端输入：一行 44,000 个前导空格。原来每读一个空白都重新去前导空白，长度翻倍耗时约四倍。
        let mut best=[f64::MAX;2];
        for (k,n) in [11_000usize,44_000].into_iter().enumerate() {
            let line=format!("{}x\n",' '.to_string().repeat(n));
            for _ in 0..3 {
                for folded in [false,true] {
                    let mut h=History::default();
                    if folded { h.append("DECKLINE_DISPATCH A1B2 one Codex\n主题\n"); }
                    let t=std::time::Instant::now();
                    h.append(&line);
                    h.finish(false);
                    best[k]=best[k].min(t.elapsed().as_secs_f64()*1000.);
                }
            }
        }
        // 调试构建下也应线性：44,000 空格远低于原来的秒级，且与 11,000 的比值接近 4 而不是 16。
        assert!(best[1]<400.,"{best:?}");
        assert!(best[1]<best[0]*10.+5.,"{best:?}");
    }

    /// 正式优化构建下复测：cargo test --release --locked --bin deckline-workbench -- --ignored --nocapture leading_space_timing
    #[test]
    #[ignore="耗时测量，手动在 release 下运行"]
    fn leading_space_timing() {
        for n in [11_000usize,22_000,44_000] {
            let line=format!("{}x\n"," ".repeat(n));
            let run=|folded:bool|{
                let mut times=Vec::new();
                for _ in 0..5 {
                    let mut h=History::default();
                    if folded { h.append("DECKLINE_DISPATCH A1B2 one Codex\n主题\n"); }
                    let t=std::time::Instant::now();
                    h.append(&line);
                    h.finish(false);
                    times.push(t.elapsed().as_secs_f64()*1000.);
                }
                times.sort_by(f64::total_cmp);
                times[2]
            };
            eprintln!("leading_space_timing: {n} 个前导空格 · 普通正文中位数 {:.3} ms · 派单正文中位数 {:.3} ms",run(false),run(true));
        }
    }
}

#[cfg(test)]
mod note_tests {
    use super::*;

    /// 07：重开 Codex 原始记录时，保存的成员交接标记按「收到任务轮」的序号回到各自那一轮的末尾。
    #[test]
    fn saved_member_marks_return_to_their_own_received_turns_on_reopen() {
        let relay=|task:&str|format!("{task}{}",crate::relay_text::SINGLE_HOP);
        let line=|role:&str,text:&str|format!(r#"{{"role":"{role}","content":{}}}"#,crate::json::quote(text));
        let data=[line("user","普通提问"),line("assistant","普通回答"),line("user",&relay("任务甲")),line("assistant","甲完成"),
            line("user",&relay("任务乙")),line("assistant","乙完成")].join("\n");
        let notes=std::collections::BTreeMap::from([(0,"第 1/2 步已交接 · 用时 1.0s".to_owned()),(1,"第 1/2 步已收到回复 · 未交接 · 用时 2.0s".to_owned())]);
        let mut h=parse_noted(data.as_bytes(),None,notes).unwrap();
        h.close_notes();
        let texts=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
        let at=|s:&str|texts.iter().position(|t|t.contains(s)).unwrap_or_else(||panic!("{s} {texts:?}"));
        assert!(at("甲完成")<at("已交接 · 用时 1.0s") && at("已交接 · 用时 1.0s")<at("任务乙"),"{texts:?}");
        assert!(at("乙完成")<at("未交接 · 用时 2.0s"),"{texts:?}");
        assert_eq!(h.rows[at("已交接 · 用时 1.0s")].kind,Kind::Label);
        assert_eq!(h.note_rows.get(&0),Some(&at("已交接 · 用时 1.0s")));
        assert_eq!(h.note_rows.get(&1),Some(&at("未交接 · 用时 2.0s")));
        // 没有保存标记时与原来一样，不多出任何行。
        let plain=parse(data.as_bytes(),None).unwrap();
        assert_eq!(plain.rows.len()+2,h.rows.len());
    }

    /// 07：手动协作成员轮带协作编号，重开时按「收到任务」计数，不当作普通提问展开；与正文派单轮混在一起、
    /// 同一会话反复参与相同步号时，标记仍回到各自那一轮。编号对不上（序号错位）时不放，不改另一轮。
    #[test]
    fn manual_member_turns_align_with_live_ordinals_and_never_borrow_another_rounds_mark() {
        use crate::relay_text::{member_task,SINGLE_HOP};
        let line=|role:&str,text:&str|format!(r#"{{"role":"{role}","content":{}}}"#,crate::json::quote(text));
        let data=[line("user",&format!("手动任务甲{}",member_task("A1"))),line("assistant","甲完成"),
            line("user",&format!("派单任务{SINGLE_HOP}")),line("assistant","派单完成"),
            line("user",&format!("手动任务乙{}",member_task("B2"))),line("assistant","乙完成")].join("\n");
        let job=|t:&str,j:&str|format!("{t}{NOTE_JOB}{j}");
        let notes=std::collections::BTreeMap::from([(0,job("第 1/2 步已交接 · 用时 1.0s","A1")),(1,"第 1/1 步已交接 · 用时 2.0s".to_owned()),
            (2,job("第 1/2 步已收到回复 · 未选中 · 用时 3.0s","B2"))]);
        let mut h=parse_noted(data.as_bytes(),None,notes).unwrap();
        h.close_notes();
        let texts=(0..h.rows.len()).map(|i|h.text(i).to_owned()).collect::<Vec<_>>();
        let at=|s:&str|texts.iter().position(|t|t.contains(s)).unwrap_or_else(||panic!("{s} {texts:?}"));
        // 手动成员轮按收到任务折叠，约束不显示。
        assert!(texts.iter().all(|t|!t.contains("成员任务〕")),"{texts:?}");
        assert_eq!(h.received_turns,3,"三轮都算收到任务，与现场计数一致");
        assert_eq!((h.received_jobs.get(&0).map(String::as_str),h.received_jobs.get(&1),h.received_jobs.get(&2).map(String::as_str)),(Some("A1"),None,Some("B2")));
        assert!(at("甲完成")<at("用时 1.0s") && at("用时 1.0s")<at("派单完成"),"{texts:?}");
        assert!(at("派单完成")<at("用时 2.0s") && at("用时 2.0s")<at("乙完成"),"{texts:?}");
        assert!(at("乙完成")<at("用时 3.0s"),"{texts:?}");
        assert!(texts.iter().all(|t|!t.contains(NOTE_JOB)),"编号不进正文");
        // 保存的标记与这一轮读到的协作编号对不上：不放进这一轮。
        let wrong=std::collections::BTreeMap::from([(0,job("第 1/2 步已交接 · 用时 9.0s","B2"))]);
        let mut h=parse_noted(data.as_bytes(),None,wrong).unwrap();
        h.close_notes();
        assert!((0..h.rows.len()).all(|i|!h.text(i).contains("用时 9.0s")) && h.note_rows.is_empty());
    }

    /// 07：没有轮次定位的旧现场只在恰好一条候选时改写；同一会话反复参与相同步号、有多条候选时不猜。
    #[test]
    fn without_a_turn_position_only_a_single_unambiguous_mark_is_rewritten() {
        let change=|t:&str|t.contains("第 1/2 步已收到回复 · 尚未交接").then(||t.replace("尚未交接","已交接"));
        let mut one=crate::reader::Reader::new({ let mut h=History::default(); h.line(Kind::Label,"第 1/2 步已收到回复 · 尚未交接"); h });
        assert!(one.retag_unique(change).is_some());
        let mut two=crate::reader::Reader::new({
            let mut h=History::default();
            h.line(Kind::Label,"第 1/2 步已收到回复 · 尚未交接 · 用时 1s");
            h.line(Kind::Text,"中间");
            h.line(Kind::Label,"第 1/2 步已收到回复 · 尚未交接 · 用时 2s");
            h
        });
        assert!(two.retag_unique(change).is_none());
        let labels=(0..two.history.rows.len()).map(|i|two.history.text(i).to_owned()).filter(|t|t.starts_with("第 1/2")).collect::<Vec<_>>();
        assert!(labels.len()==2 && labels.iter().all(|t|t.contains("尚未交接")),"两轮都不改：{labels:?}");
        let mut g=crate::gemini::Session::stamped("第 1/2 步已收到回复 · 尚未交接 · 用时 1s");
        assert!(g.retouch(change));
        let mut g=crate::gemini::Session::stamped("第 1/2 步已收到回复 · 尚未交接 · 用时 1s");
        g.stamp_another("第 1/2 步已收到回复 · 尚未交接 · 用时 2s");
        assert!(!g.retouch(change),"两条候选不猜");
        assert!(g.notes().iter().all(|n|n.contains("尚未交接")),"两轮都不改");
    }

    /// 07：已封存进压缩页的标记行也能改写，读取以新文字为准。
    #[test]
    fn sealed_label_rows_can_still_be_rewritten() {
        let mut h=History::default();
        h.received_rows(Some("任务"),&[]);
        h.line(Kind::Label,"第 1/2 步已收到回复 · 尚未交接");
        let row=h.rows.len()-1;
        for i in 0..600 { h.line(Kind::Text,&format!("后续第 {i} 行")); }
        h.pages.seal(&mut h.rows);
        assert!(row<h.pages.sealed());
        h.rewrite(row,"第 1/2 步已交接".into());
        assert_eq!(h.text(row),"第 1/2 步已交接");
        assert_eq!(h.text(row+1),"后续第 0 行");
    }
}
