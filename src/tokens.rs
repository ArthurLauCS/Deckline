//! Token 用量：扫描 ~/.claude/projects 下所有对话记录（*.jsonl，含子 agent）和反重力每个对话的 transcript.jsonl，按本机日期、项目、模型汇总。
//!
//! - 同一条回复按内容块拆成好几行写入，每行带同一份 usage，按消息编号去重；反重力按对话编号加步骤号去重。
//! - 文件只读新增部分：记住每个文件读到的位置，只推进到最后一个换行（半行等下次）；一行一行流式读，手上只留一行。
//! - Claude Code 默认删掉 30 天前的对话记录，所以每天的汇总另存一份（数据目录下的 history.txt），
//!   和重新扫出来的按项取较大值合并：删记录只会让数变小，取大值不丢历史，也不会重复计数。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::clock;
use crate::json::Json;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Agent { Codex, Claude, Gemini }

pub fn agent(model:&str)->Agent {
    if model.starts_with("codex:") { Agent::Codex }
    else if is_agy(model) { Agent::Gemini }
    else { Agent::Claude }
}

#[derive(Default)]
struct CodexFile {
    cwd:String,
    model:String,
    cumulative:Tok,
}

/// 输入、输出、缓存写入、缓存读取
pub type Tok = [u64; 4];

/// 读对话记录时每次从文件读进多少字节
const READ_BUF: usize = 64 * 1024;

/// 天号 → (项目, 模型) → 用量
pub type Days = BTreeMap<i32, HashMap<(String, String), Tok>>;

/// 看哪个代理的用量：两个都看（双色），或只看一个
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mix {
    #[default]
    Both,
    Claude,
    Agy,
}

impl Mix {
    /// 按这个视角取 Claude 用量 `c`、反重力用量 `a` 里算数的
    pub fn pick(self, c: u64, a: u64) -> u64 {
        match self {
            Mix::Both => c + a,
            Mix::Claude => c,
            Mix::Agy => a,
        }
    }
}

/// 增量扫描对话记录的状态：读到哪、见过哪些消息、工作目录归哪个项目，和扫出来的每天汇总
#[derive(Default)]
pub struct Scanner {
    /// ~/.claude/projects 和反重力的数据目录
    root: PathBuf,
    agy_dir: PathBuf,
    // 主程序继续用双列缓存，工作台开启第三个来源。
    pub codex_dir: Option<PathBuf>,
    codex_files: HashMap<PathBuf,CodexFile>,
    /// 反重力对话编号 → 工作目录；对话摘要库和 history.jsonl 的修改时间变了才重读
    agy_ws: HashMap<String, String>,
    agy_sig: [Option<SystemTime>; 3],
    offsets: HashMap<PathBuf, u64>,
    seen: HashSet<u64>,
    /// 工作目录 → 项目名：找 git 根目录要碰磁盘，每个目录只找一次
    projects: HashMap<String, String>,
    /// 数到的每天用量
    pub days: Days,
}

/// 一份用量的合计：缓存读取的量是其他几项的几十倍，`cache_read` 为假时不算
fn total(t: &Tok, cache_read: bool) -> u64 {
    t[0] + t[1] + t[2] + if cache_read { t[3] } else { 0 }
}

/// 把 `b` 加到 `a` 上
fn add(a: &mut Tok, b: &Tok) {
    for i in 0..4 {
        a[i] += b[i];
    }
}

/// `dir` 下（含子目录）所有 .jsonl 文件和它们的长度
fn jsonl_files(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(md) = e.metadata() else { continue };
        let p = e.path();
        if md.is_dir() {
            jsonl_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            out.push((p, md.len()));
        }
    }
}

/// 桌面版 Claude 没选文件夹时在临时目录（scratch-workspaces）里跑，统一归成这一项
const DESKTOP_SCRATCH: &str = "Claude Desktop";

/// 项目名：所在 git 仓库的目录名（在子目录里开的会话也归到仓库），不在仓库里就用目录名
fn project_of(cwd: &str) -> String {
    if cwd.contains("scratch-workspaces") {
        return DESKTOP_SCRATCH.to_string();
    }
    let p = Path::new(cwd);
    let root = p.ancestors().take(6).find(|a| a.join(".git").exists()).unwrap_or(p);
    let s = root.to_string_lossy();
    s.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(&s).to_string()
}

impl Scanner {
    /// 扫 `root`（~/.claude/projects）和反重力数据目录 `agy_dir` 的扫描器。从零数起：只数文件里现有的，
    /// 和存下的历史按项取大值合并（见 `merge_max`），所以重启后再从头扫也不会重复计数
    pub fn new(root: PathBuf, agy_dir: PathBuf) -> Scanner {
        Scanner { root, agy_dir, ..Default::default() }
    }

    /// 工作目录 `cwd` 归哪个项目（记下来，下次不碰磁盘）
    fn project(&mut self, cwd: &str) -> String {
        self.projects.entry(cwd.to_string()).or_insert_with(|| project_of(cwd)).clone()
    }

    /// 读一个文件新增的整行，每行交给 `f_line`；返回有没有读到新用量
    fn scan_file(&mut self, p: PathBuf, len: u64, mut f_line: impl FnMut(&mut Self, &[u8]) -> bool) -> bool {
        // 文件变短：被重写过，从头再读（见过的消息不重复计数）
        let off = self.offsets.get(&p).copied().filter(|&o| o <= len).unwrap_or(0);
        if len == off {
            return false;
        }
        let Ok(f) = std::fs::File::open(&p) else { return false };
        let mut r = BufReader::with_capacity(READ_BUF, f);
        if r.seek(SeekFrom::Start(off)).is_err() {
            return false;
        }
        let mut r = r.take(len - off);
        let (mut line, mut at, mut changed) = (Vec::new(), off, false);
        // 读到不带换行的半行（还在写）或读不下去为止
        while let Ok(n @ 1..) = r.read_until(b'\n', &mut line) {
            if line.last() != Some(&b'\n') {
                break;
            }
            at += n as u64;
            changed |= f_line(self, &line[..n - 1]);
            line.clear();
        }
        self.offsets.insert(p, at);
        changed
    }

    /// 读所有对话记录的新增部分（Claude 和反重力），返回有没有读到新用量
    pub fn scan(&mut self) -> bool {
        let mut files = Vec::new();
        jsonl_files(&self.root, &mut files);
        let mut changed = false;
        for (p, len) in files {
            changed |= self.scan_file(p, len, |s, line| s.claude_line(line));
        }
        if let Some(root)=&self.codex_dir {
            let mut files=Vec::new();
            for folder in ["sessions","archived_sessions"] { jsonl_files(&root.join(folder),&mut files); }
            for (p,len) in files {
                let offset=self.offsets.get(&p).copied().unwrap_or(0);
                if offset==len { continue }
                let mut file=self.codex_files.remove(&p).unwrap_or_default();
                if offset>len { file=CodexFile::default(); }
                changed|=self.scan_file(p.clone(),len,|s,line|s.codex_line(&mut file,line));
                self.codex_files.insert(p,file);
            }
        }
        let brain = self.agy_dir.join("brain");
        if brain.is_dir() {
            let mtime = |name: &str| std::fs::metadata(self.agy_dir.join(name)).and_then(|m| m.modified()).ok();
            let sig = [mtime("conversation_summaries.db"), mtime("conversation_summaries.db-wal"), mtime("history.jsonl")];
            if sig != self.agy_sig {
                self.agy_sig = sig;
                self.agy_ws = crate::agy::workspace_map(&self.agy_dir);
            }
            for e in std::fs::read_dir(&brain).into_iter().flatten().flatten() {
                let conv = e.file_name().to_string_lossy().into_owned();
                let p = e.path().join(".system_generated").join("logs").join("transcript.jsonl");
                let Ok(md) = std::fs::metadata(&p) else { continue };
                changed |= self.scan_file(p, md.len(), |s, line| s.agy_line(&conv, line));
            }
        }
        changed
    }

    fn codex_line(&mut self,file:&mut CodexFile,line:&[u8])->bool {
        let Ok(s)=std::str::from_utf8(line) else { return false };
        if !s.contains("\"token_count\"") {
            if !s.contains("\"turn_context\"") && !s.contains("\"session_meta\"") { return false }
            let Some(j)=Json::parse(s) else { return false };
            if matches!(j.get("type").str(),Some("turn_context"|"session_meta")) {
                let p=j.get("payload");
                if let Some(cwd)=p.get("cwd").str() { file.cwd=cwd.into(); }
                if let Some(model)=p.get("model").str() { file.model=model.into(); }
            }
            return false
        }
        let Some(j)=Json::parse(s) else { return false };
        let p=j.get("payload");
        if p.get("type").str()!=Some("token_count") { return false }
        let Some(stamp)=j.get("timestamp").str() else { return false };
        let Some(at)=clock::parse_iso(stamp) else { return false };
        let usage=p.get("info").get("total_token_usage");
        let input=usage.get("input_tokens").u64();
        let cached=usage.get("cached_input_tokens").u64().min(input);
        let total=[input-cached,usage.get("output_tokens").u64(),0,cached];
        // 归档和分支重放前缀时也要推进各自的文件基线。
        let delta=std::array::from_fn(|i|total[i].saturating_sub(file.cumulative[i]));
        if delta==[0;4] { return false }
        for (value,next) in file.cumulative.iter_mut().zip(total) { *value=(*value).max(next); }
        let mut h=DefaultHasher::new();
        ("codex",stamp,total).hash(&mut h);
        if !self.seen.insert(h.finish()) { return false }
        let project=if file.cwd.is_empty() { "Codex".into() } else { self.project(&file.cwd) };
        let model=format!("codex:{}",file.model.replace(['|','\r','\n'],"_"));
        add(self.days.entry(clock::local_day(at)).or_default().entry((project,model)).or_default(),&delta);
        true
    }

    /// 反重力对话 `conv` 里的一行：只算完成了的模型回复
    fn agy_line(&mut self, conv: &str, line: &[u8]) -> bool {
        let Ok(s) = std::str::from_utf8(line) else { return false };
        if !s.contains("\"PLANNER_RESPONSE\"") {
            return false;
        }
        let Some(j) = Json::parse(s) else { return false };
        if j.get("type").str() != Some("PLANNER_RESPONSE") || j.get("status").str() != Some("DONE") {
            return false;
        }
        let Some(ts) = j.get("created_at").str().and_then(clock::parse_iso) else { return false };
        let tok = [j.get("input_tokens").u64(), j.get("output_tokens").u64(), 0, j.get("cache_read_tokens").u64()];
        let mut h = DefaultHasher::new();
        ("agy", conv, j.get("step_index").u64()).hash(&mut h);
        if tok == [0; 4] || !self.seen.insert(h.finish()) {
            return false;
        }
        let model = format!("agy:{}", j.get("model").str().unwrap_or("antigravity"));
        let project = match self.agy_ws.get(conv).cloned() {
            Some(ws) if !ws.is_empty() => self.project(&ws),
            _ => "Antigravity".to_string(),
        };
        add(self.days.entry(clock::local_day(ts)).or_default().entry((project, model)).or_default(), &tok);
        true
    }

    /// Claude 对话记录里的一行：只算带用量的回复
    fn claude_line(&mut self, line: &[u8]) -> bool {
        let Ok(s) = std::str::from_utf8(line) else { return false };
        // 先按字面筛掉绝大多数行，只解析回复行；同一条回复的后几行在解析之前按字面的消息编号认出来跳过
        if !s.contains("\"usage\"") || !s.contains("\"assistant\"") {
            return false;
        }
        if let Some(id) = s.find("\"id\":\"msg_").and_then(|i| s[i + 6..].split('"').next())
            && self.seen.contains(&id_hash(id))
        {
            return false;
        }
        let Some(j) = Json::parse(s) else { return false };
        let m = j.get("message");
        let model = m.get("model").str().unwrap_or("");
        let (Some("assistant"), Some(id), Some(ts)) = (j.get("type").str(), m.get("id").str(), j.get("timestamp").str().and_then(clock::parse_iso)) else { return false };
        // 「<synthetic>」这类不是真的模型调用
        if model.starts_with('<') || !self.seen.insert(id_hash(id)) {
            return false;
        }
        let u = m.get("usage");
        let tok = [u.get("input_tokens").u64(), u.get("output_tokens").u64(), u.get("cache_creation_input_tokens").u64(), u.get("cache_read_input_tokens").u64()];
        let project = self.project(j.get("cwd").str().unwrap_or("?"));
        add(self.days.entry(clock::local_day(ts)).or_default().entry((project, model.to_string())).or_default(), &tok);
        true
    }
}

/// Claude 消息编号去重用的哈希
fn id_hash(id: &str) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// 两份汇总按项取较大值，合进 `into`
pub fn merge_max(into: &mut Days, from: &Days) {
    for (d, m) in from {
        let e = into.entry(*d).or_default();
        for (k, t) in m {
            let v = e.entry(k.clone()).or_default();
            for i in 0..4 {
                v[i] = v[i].max(t[i]);
            }
        }
    }
}

/// history.txt 的写法：每行 天号|项目|模型|输入|输出|缓存写|缓存读
pub fn to_text(days: &Days) -> String {
    let mut s = String::new();
    for (d, m) in days {
        let mut rows: Vec<_> = m.iter().collect();
        rows.sort_by(|a, b| a.0.cmp(b.0));
        for ((p, md), t) in rows {
            s += &format!("{d}|{}|{md}|{}|{}|{}|{}\n", p.replace('|', "_"), t[0], t[1], t[2], t[3]);
        }
    }
    s
}

/// 读回 history.txt；认不出的行跳过
pub fn from_text(s: &str) -> Days {
    let mut days = Days::new();
    for l in s.lines() {
        let f: Vec<&str> = l.split('|').collect();
        let [d, p, md, a, b, c, e] = f[..] else { continue };
        let (Ok(d), Ok(a), Ok(b), Ok(c), Ok(e)) = (d.parse(), a.parse(), b.parse(), c.parse(), e.parse()) else { continue };
        days.entry(d).or_default().insert((p.to_string(), md.to_string()), [a, b, c, e]);
    }
    days
}

/// 模型来自反重力：带 agy: 前缀；从 ClaudeTile 迁来的历史里是 gemini-* 或 antigravity
fn is_agy(model: &str) -> bool {
    model.starts_with("agy:") || model.starts_with("gemini") || model == "antigravity"
}

/// [from, to] 这几天的 (Claude 用量, 反重力用量)
pub fn split(days: &Days, from: i32, to: i32, cache_read: bool) -> (u64, u64) {
    let (mut c, mut a) = (0, 0);
    for ((_, md), t) in days.range(from..=to).flat_map(|(_, m)| m) {
        match agent(md) { Agent::Gemini=>a+=total(t,cache_read), Agent::Claude=>c+=total(t,cache_read), Agent::Codex=>{} }
    }
    (c, a)
}

/// [from, to] 这几天按项目的 (项目, Claude, 反重力)，按视角 `mix` 下的合计从大到小排，合计为 0 的不要
pub fn projects(days: &Days, from: i32, to: i32, cache_read: bool, mix: Mix) -> Vec<(String, u64, u64)> {
    let mut by: HashMap<&str, (u64, u64)> = HashMap::new();
    for ((p, md), t) in days.range(from..=to).flat_map(|(_, m)| m) {
        let e = by.entry(p).or_default();
        match agent(md) { Agent::Gemini=>e.1+=total(t,cache_read), Agent::Claude=>e.0+=total(t,cache_read), Agent::Codex=>{} }
    }
    let mut v: Vec<(String, u64, u64)> = by.into_iter().filter(|(_, (c, a))| mix.pick(*c, *a) > 0).map(|(k, (c, a))| (k.to_string(), c, a)).collect();
    v.sort_by(|x, y| mix.pick(y.1, y.2).cmp(&mix.pick(x.1, x.2)).then_with(|| x.0.cmp(&y.0)));
    v
}

/// Token 数的写法：999、1.2K、12.3M、1.25B
pub fn fmt(n: u64) -> String {
    let f = n as f64;
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", f / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1}M", f / 1e6),
        _ => format!("{:.2}B", f / 1e9),
    }
}

/// 非零的几个值的四分位线（第 25、50、75 百分位）；分档：0 是 0 档，其余是 1 加超过了几条线
pub fn quartiles(values: impl Iterator<Item = u64>) -> [u64; 3] {
    let mut v: Vec<u64> = values.filter(|&n| n > 0).collect();
    if v.is_empty() {
        return [0; 3];
    }
    v.sort_unstable();
    [1, 2, 3].map(|q| v[(v.len() - 1) * q / 4])
}

/// 值 `n` 在四分位线 `q` 下是第几档（0 到 4）
pub fn level(n: u64, q: &[u64; 3]) -> usize {
    if n == 0 { 0 } else { 1 + q.iter().filter(|&&t| n > t).count() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_cumulative_replay_and_fork_share_prefix_without_cache_inflation() {
        let dir=crate::config::temp_path();
        let _cleanup=crate::config::TempDir(dir.clone());
        for f in ["sessions","archived_sessions"] { std::fs::create_dir_all(dir.join(f)).unwrap(); }
        let event=|sec,input,cached,out|format!(r#"{{"timestamp":"2026-12-01T12:00:0{sec}Z","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{out}}}}}}}}}"#);
        let prefix=format!("{}\n{}\n{}\n",r#"{"type":"turn_context","payload":{"cwd":"C:/tools/sample","model":"model"}}"#,event(1,100,80,5),event(2,100,80,5));
        for f in ["sessions/a","archived_sessions/a","sessions/fork"] { std::fs::write(dir.join(f).with_extension("jsonl"),&prefix).unwrap(); }
        let mut scanner=Scanner::new(dir.join("empty"),dir.join("missing"));
        scanner.codex_dir=Some(dir.clone());
        assert!(scanner.scan());
        assert!(!scanner.scan());
        std::fs::write(dir.join("sessions/fork.jsonl"),format!("{prefix}{}\n",event(3,160,110,15))).unwrap();
        assert!(scanner.scan());
        let day=*scanner.days.keys().next().unwrap();
        assert_eq!(scanner.days[&day][&("sample".into(),"codex:model".into())],[50,15,0,110]);
        assert_eq!(split(&scanner.days,day,day,true),(0,0));
        assert_eq!(from_text(&to_text(&scanner.days)),scanner.days);
    }

    fn reply(id: &str, ts: &str, out: u64) -> String {
        format!(
            r#"{{"type":"assistant","sessionId":"s1","cwd":"C:\\W\\Proj","timestamp":"{ts}","message":{{"id":"{id}","model":"claude-opus-5-5","content":[],"usage":{{"input_tokens":10,"output_tokens":{out},"cache_creation_input_tokens":100,"cache_read_input_tokens":1000}}}}}}"#
        )
    }

    #[test]
    fn a_reply_written_on_several_lines_counts_once_and_a_half_written_line_waits() {
        let dir = crate::config::temp_path();
        let sub = dir.join("p").join("s1").join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        let f = dir.join("p").join("s1.jsonl");
        let first = format!("{}\n{}\n{}", reply("m1", "2026-10-17T12:00:00Z", 5), reply("m1", "2026-10-17T12:00:00Z", 5), reply("m2", "2026-10-17T12:01:00Z", 7));
        std::fs::write(&f, &first).unwrap();
        std::fs::write(sub.join("a.jsonl"), reply("m3", "2026-10-17T12:02:00Z", 1) + "\n").unwrap();
        let mut s = Scanner::new(dir.clone(), dir.join("no-agy"));
        assert!(s.scan());
        let d = clock::local_day(clock::parse_iso("2026-10-17T12:00:00Z").unwrap());
        let key = ("Proj".to_string(), "claude-opus-5-5".to_string());
        assert_eq!(s.days[&d][&key], [20, 6, 200, 2000]);
        // 补上换行：m2 读进来；再扫没有新的
        std::fs::write(&f, first + "\n").unwrap();
        assert!(s.scan());
        assert_eq!(s.days[&d][&key], [30, 13, 300, 3000]);
        assert!(!s.scan());
        // 存盘再读回来一样；取大值合并不重复计数
        let back = from_text(&to_text(&s.days));
        assert_eq!(back, s.days);
        let mut merged = back.clone();
        merge_max(&mut merged, &s.days);
        assert_eq!(merged, s.days);
        // 重启：新的扫描器从头扫同样的文件，数出来一样，合进读回的历史也不翻倍
        let mut again = Scanner::new(dir.clone(), dir.join("no-agy"));
        assert!(again.scan());
        merge_max(&mut merged, &again.days);
        assert_eq!(merged, s.days);
        assert_eq!(split(&s.days, d, d, false), (343, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn antigravity_replies_count_when_done_and_go_to_their_conversation_folder() {
        let dir = crate::config::temp_path();
        let (claude, agy) = (dir.join("projects"), dir.join("agy"));
        let logs = agy.join("brain").join("conv-1").join(".system_generated").join("logs");
        std::fs::create_dir_all(claude.join("p")).unwrap();
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(claude.join("p").join("s1.jsonl"), reply("m1", "2026-10-17T12:00:00Z", 5) + "\n").unwrap();
        std::fs::write(agy.join("history.jsonl"), "{\"conversationId\":\"conv-1\",\"workspace\":\"C:\\\\W\\\\Proj\"}\n").unwrap();
        let step = |i: u32, status: &str, input: u32| {
            format!(r#"{{"step_index":{i},"type":"PLANNER_RESPONSE","status":"{status}","created_at":"2026-10-17T12:05:00Z","model":"gemini-4-neon-high","input_tokens":{input},"cache_read_tokens":500,"output_tokens":20}}"#)
        };
        std::fs::write(logs.join("transcript.jsonl"), format!("{}\n{}\n", step(1, "DONE", 100), step(2, "RUNNING", 999))).unwrap();
        let mut s = Scanner::new(claude, agy);
        assert!(s.scan());
        let d = clock::local_day(clock::parse_iso("2026-10-17T12:00:00Z").unwrap());
        assert_eq!(split(&s.days, d, d, false), (115, 120));
        assert_eq!(split(&s.days, d, d, true), (1115, 620));
        assert_eq!(projects(&s.days, d, d, false, Mix::Both), [("Proj".to_string(), 115, 120)]);
        assert!(projects(&s.days, d, d, false, Mix::Agy).iter().all(|p| p.2 > 0));
        assert!(!s.scan());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn counts_are_written_short_and_levels_follow_the_quartiles_of_non_zero_days() {
        assert_eq!(fmt(999), "999");
        assert_eq!(fmt(1234), "1.2K");
        assert_eq!(fmt(12_345_678), "12.3M");
        let q = quartiles([0, 10, 20, 30, 40, 50].into_iter());
        assert_eq!(q, [20, 30, 40]);
        assert_eq!([0, 10, 20, 25, 35, 50].map(|n| level(n, &q)), [0, 1, 1, 2, 3, 4]);
        assert_eq!(quartiles([0, 0].into_iter()), [0; 3]);
        assert_eq!(level(5, &[0; 3]), 4);
    }
}
