//! 一次用户发送和随后的接力共用一份起点。工作区差异只能证明文件发生过变化，不能单凭时间推断作者。
use super::data::{filename,git,split};
use crate::language::tr;
use std::{cell::RefCell,collections::{BTreeMap,BTreeSet},path::{Path,PathBuf},rc::{Rc,Weak},sync::{Arc,OnceLock,mpsc},time::{Duration,Instant},io::Read};

#[derive(Default,Clone)]
pub(in crate::window) struct Task {
    state:Rc<RefCell<Track>>,
    pub report:crate::window::meter::task::Report,
}

#[derive(Default)]
struct Track {
    start:Option<Capture>,
    tools:Vec<(String,Arc<str>)>,
    others:BTreeSet<String>,
    overlap:bool,
    done:bool,
    partial:bool,
    used:bool,
    result:Option<Arc<str>>,
}

thread_local! {
    static RUNNING:RefCell<Vec<Weak<RefCell<Track>>>>=const { RefCell::new(Vec::new()) };
}

// 只有发出前已经完成的快照才可以作为基准。超时后丢弃迟到结果，保留工具记录。
const SNAPSHOT_WAIT:Duration=Duration::from_secs(2);
type Delta=Option<BTreeMap<String,String>>;

struct Capture {
    root:PathBuf,
    initial:Arc<OnceLock<Start>>,
    ending:Option<(Instant,std::thread::JoinHandle<(Delta,bool)>)>,
}

const MAX_PATHS:usize=512;

struct Start {
    root:PathBuf,
    dir:PathBuf,
    partial:bool,
    untracked:BTreeSet<String>,
    remaining:u64,
    head:String,
    dirty:BTreeMap<String,Content>,
}

#[derive(PartialEq)]
enum Content { Missing, Text(String), Unknown }

fn read(root:&Path,name:&str,left:&mut u64)->Content {
    use std::os::windows::fs::MetadataExt;
    let mut path=root.to_owned();
    // 只读仓库中的普通文件，不穿过目录联接、符号链接或其他重解析点。
    for part in Path::new(name).components() {
        let std::path::Component::Normal(part)=part else { return Content::Unknown };
        path.push(part);
        match path.symlink_metadata() {
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Content::Missing,
            Ok(m) if m.file_attributes()&0x400==0 && (m.is_dir() || m.is_file() && m.len()<=*left)=>{}
            _=>return Content::Unknown,
        }
    }
    let mut bytes=vec![];
    let Ok(file)=std::fs::File::open(path) else { return Content::Unknown };
    if file.take(*left+1).read_to_end(&mut bytes).is_err() || bytes.len() as u64>*left { return Content::Unknown }
    *left-=bytes.len() as u64;
    if bytes.contains(&0) { return Content::Unknown }
    String::from_utf8(bytes).map_or(Content::Unknown,Content::Text)
}

impl Start {
    // 一次只读状态查询同时取基准版本与已改路径。限制到会话打开的目录。
    fn capture(dir:&Path)->Option<Self> {
        let root=dir.ancestors().find(|p|p.join(".git").exists())?.to_owned();
        let raw=git(dir,&["status","--porcelain=v2","--branch","--no-ahead-behind","-z","--no-renames","--untracked-files=all","--","."],false).ok()?;
        let mut head=None;
        let mut names=BTreeSet::new();
        let mut partial=false;
        let mut untracked=BTreeSet::new();
        for record in std::str::from_utf8(&raw).ok()?.split_terminator('\0') {
            if let Some(id)=record.strip_prefix("# branch.oid ") { head=Some(id.to_owned()); continue }
            if record.starts_with("# ") { continue }
            let name=match record.as_bytes().first()? {
                b'1'=>record.splitn(9,' ').nth(8)?,
                b'u'=>record.splitn(11,' ').nth(10)?,
                b'?'=>record.strip_prefix("? ")?,
                _=>return None,
            };
            let name=Path::new(name).strip_prefix(dir.strip_prefix(&root).ok()?).ok()?.to_str()?;
            // 未跟踪列表也必须受同一上限约束，否则结尾比较会再打开所有超额文件。
            if names.len()==MAX_PATHS && !names.contains(name) { partial=true; break }
            if record.starts_with("? ") { untracked.insert(name.to_string()); }
            names.insert(name.to_string());
        }
        let mut left=super::data::LIMIT;
        let mut dirty=BTreeMap::new();
        for name in names {
            let body=read(dir,&name,&mut left);
            dirty.insert(name,body);
        }
        Some(Self { root,dir:dir.to_owned(),head:head?,dirty,untracked,partial,remaining:left })
    }

    fn delta(&self,partial:&mut bool)->Option<BTreeMap<String,String>> {
        let end=Self::capture(&self.dir)?;
        if end.root!=self.root || self.partial { return None }
        *partial|=end.partial;
        let mut patches=BTreeMap::new();
        let mut extra=self.dirty.keys().cloned().collect::<BTreeSet<_>>();
        if self.head=="(initial)" {
            extra.extend(end.dirty.keys().cloned());
            if end.head!=self.head { *partial=true; }
        } else if end.head!=self.head || end.dirty.keys().any(|k|!extra.contains(k) && !end.untracked.contains(k)) {
            let bytes=git(&self.dir,&["diff","--no-renames","--no-ext-diff","--no-textconv","--no-color","--relative","--default-prefix",&self.head,"--","."],false).ok()?;
            for part in split(std::str::from_utf8(&bytes).ok()?) {
                let name=filename(part);
                if !extra.contains(&name) { patches.insert(name,part.to_string()); }
            }
        }
        extra.extend(end.untracked);
        let mut left=end.remaining;
        let mut available=MAX_PATHS-end.dirty.len();
        for name in extra {
            let before=self.dirty.get(&name).unwrap_or(&Content::Missing);
            let restored;
            let after=if let Some(value)=end.dirty.get(&name) { value } else {
                // 起点已修改、终点被还原的文件也共用终点的数量和字节预算。
                if available==0 { *partial=true; continue }
                available-=1;
                restored=read(&self.dir,&name,&mut left);
                &restored
            };
            if matches!(before,Content::Unknown) || matches!(after,Content::Unknown) {
                *partial=true;
                if self.dirty.contains_key(&name) { continue }
                patches.insert(name.clone(),format!("diff --git a/{name} b/{name}\n--- /dev/null\n+++ b/{name}\n{}",tr("内容过大或无法读取，请在工作区核对","Large or unreadable file. Check workspace.")));
                continue
            }
            if before==after { continue }
            let old=match before { Content::Text(s)=>Some(s.as_str()),_=>None };
            let part=match after {
                Content::Text(s)=>crate::patch::file_patch(&name,old,s)?,
                Content::Missing=>{
                    let patch=crate::patch::file_patch(&name,old,"").unwrap_or_else(||format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n"));
                    patch.replacen(&format!("+++ b/{name}\n"),"+++ /dev/null\n",1)
                }
                Content::Unknown=>unreachable!(),
            };
            patches.insert(name,part);
        }
        Some(patches)
    }
}

impl Task {
    pub(in crate::window) fn prepare(&self,dir:&Path,git:bool)->Option<crate::bridge::BeforeSend> {
        let mut s=self.state.borrow_mut();
        if s.done { return None }
        if let Some(c)=&mut s.start {
            // 接力中途又发出一轮，沿用首次基准，废弃上一轮预取的终点。
            c.ending=None;
            return None
        }
        if s.partial || !git { return None }
        let root=dir.ancestors().find(|p|p.join(".git").exists())?;
        let dir=dir.to_owned();
        let initial=Arc::new(OnceLock::new());
        let (tx,rx)=mpsc::channel();
        let deadline=Instant::now()+SNAPSHOT_WAIT;
        if std::thread::Builder::new().spawn(move ||{ let _=tx.send(Start::capture(&dir)); }).is_err() { s.partial=true; return None }
        s.start=Some(Capture { root:root.to_owned(),initial:initial.clone(),ending:None });
        drop(s);
        self.peers(|s,other|{
            s.overlap=true;
            other.overlap=true;
        });
        RUNNING.with_borrow_mut(|list|list.push(Rc::downgrade(&self.state)));
        Some(Box::new(move ||{
            if let Ok(Some(start))=rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) { let _=initial.set(start); }
        }))
    }

    pub(in crate::window) fn poll_end(&self)->bool {
        let mut s=self.state.borrow_mut();
        let Some(c)=&mut s.start else { return true };
        if let Some((deadline,job))=&c.ending { return job.is_finished() || Instant::now()>=*deadline }
        if c.initial.get().is_none() { return true }
        let initial=c.initial.clone();
        let Ok(job)=std::thread::Builder::new().spawn(move ||{
            let mut partial=false;
            let delta=initial.get().and_then(|start|start.delta(&mut partial));
            (delta,partial)
        }) else { s.partial=true; s.start=None; return true };
        c.ending=Some((Instant::now()+SNAPSHOT_WAIT,job));
        false
    }

    #[cfg(test)]
    fn begin(&self,dir:&Path,git:bool) {
        if let Some(prepare)=self.prepare(dir,git) { prepare(); }
    }

    fn peers(&self,mut f:impl FnMut(&mut Track,&mut Track)) {
        RUNNING.with_borrow_mut(|list|list.retain(|weak|{
            let Some(other)=weak.upgrade() else { return false };
            if Rc::ptr_eq(&other,&self.state) { return true }
            let mut other=other.borrow_mut();
            if other.done { return false }
            let mut s=self.state.borrow_mut();
            if s.start.as_ref().zip(other.start.as_ref()).is_some_and(|(a,b)|a.root==b.root) { f(&mut s,&mut other); }
            true
        }));
    }

    pub(in crate::window) fn record(&self,seat:String,patch:&Arc<str>) {
        if patch.is_empty() || self.state.borrow().done { return }
        self.peers(|_,other|other.others.extend(split(patch).into_iter().map(filename)));
        let mut s=self.state.borrow_mut();
        if s.tools.iter().map(|(_,p)|p.len()).sum::<usize>()+patch.len()>super::data::LIMIT as usize { s.partial=true; return }
        s.tools.push((seat,patch.clone()));
    }

    pub(in crate::window) fn finish(&self) {
        let mut s=self.state.borrow_mut();
        if s.done { return }
        s.done=true;
        self.report.finish();
        let mut capture=s.start.take();
        let mut tools:BTreeMap<String,Vec<(&str,&str)>>=BTreeMap::new();
        for (seat,p) in &s.tools {
            for part in split(p) { tools.entry(filename(part)).or_default().push((seat,part)); }
        }
        let mut partial=s.partial;
        let ending=capture.as_mut().and_then(|c|c.ending.take());
        let initial=capture.as_ref().and_then(|c|c.initial.get());
        let delta=match ending {
            Some((_,job)) if job.is_finished()=>job.join().ok().and_then(|(d,p)|{ partial|=p; d }),
            Some(_)=>None,
            // 手动中止接力时可能没有终帧，仍按原来的方式核对。
            None=>initial.and_then(|start|start.delta(&mut partial)),
        };
        partial|=capture.is_some() && delta.is_none();
        let mut result=String::new();
        let mut add=|part:&str,label:&str|{
            if result.len()+part.len()+label.len()+super::data::ORIGIN.len()+3>super::data::LIMIT as usize { partial=true; return }
            if let Some((head,body))=part.split_once('\n').filter(|(h,_)|h.starts_with("diff --git ")) {
                result.push_str(head);
                result.push('\n');
                result.push_str(super::data::ORIGIN);
                result.push_str(label);
                result.push('\n');
                result.push_str(body);
            } else { result.push_str(part); }
            if !result.ends_with('\n') { result.push('\n'); }
        };
        for (name,part) in delta.unwrap_or_default() {
            let receipts=tools.remove(&name).unwrap_or_default();
            let mut label=receipts.iter().map(|(seat,_)|*seat).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" + ");
            if label.is_empty() {
                label=if s.others.contains(&name) { tr("其他任务也改过此文件","Also edited by another task") }
                    else { tr("任务期间 · 来源未确认","During task · source unknown") }.into();
            }
            if initial.is_some_and(|v|v.dirty.contains_key(&name)) { label+=tr(" · 已扣除原有改动"," · Previous edits excluded"); }
            if s.others.contains(&name) && !receipts.is_empty() { label+=tr(" · 含其他任务改动"," · Other task edits"); }
            else if s.overlap { label+=tr(" · 可能含并发改动"," · May include concurrent edits"); }
            add(&part,&label);
        }
        for edits in tools.values() {
            for &(seat,part) in edits { add(part,&format!("{seat} · {}",tr("工具记录，未核对净改动","Tool record, net change unverified"))); }
        }
        if partial && let Some(at)=result.find(super::data::ORIGIN) {
            result.insert_str(at+super::data::ORIGIN.len(),tr("对比不完整 · ","Partial comparison · "));
        }
        s.partial=partial;
        s.result=(!result.is_empty()).then(||result.into());
        s.tools.clear();
        s.others.clear();
    }

    /// AI 动用了工具。只聊天的一轮没对比全，不必提示。
    pub(in crate::window) fn used_tool(&self) { self.state.borrow_mut().used=true; }
    pub(in crate::window) fn incomplete(&self)->bool { let s=self.state.borrow(); s.partial && (s.used || s.result.is_some()) }
    pub(in crate::window) fn done(&self)->bool { self.state.borrow().done }
    pub(in crate::window) fn patch(&self)->Option<Arc<str>> { self.state.borrow().result.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_untracked_files_after_start_respect_the_capture_limit() {
        let scratch=crate::config::TempDir(crate::config::temp_path());
        let dir=&scratch.0;
        std::fs::create_dir_all(dir).unwrap();
        git(dir,&["init","-q"],false).unwrap();
        let start=Start::capture(dir).unwrap();
        for n in 0..520 { std::fs::write(dir.join(format!("f{n:04}")),"data").unwrap(); }
        let mut partial=false;
        let changes=start.delta(&mut partial).unwrap();
        assert!(partial);
        assert_eq!(changes.len(),512,"超出快照上限的文件不能再逐个读取");
    }

    #[test]
    fn stage4_missing_baseline_never_credits_existing_changes() {
        let scratch=crate::config::TempDir(crate::config::temp_path());
        let dir=&scratch.0;
        std::fs::create_dir_all(dir).unwrap();
        git(dir,&["init","-q"],false).unwrap();
        std::fs::write(dir.join("existing"),"unrelated").unwrap();
        let task=Task::default();
        // 发送前的等待被中断，不能把稍后读到的状态当成任务开始时的文件。
        let wait=task.prepare(dir,true).unwrap();
        task.record("Codex #1".into(),&crate::patch::file_patch("from-tool",None,"new").unwrap().into());
        assert!(task.poll_end());
        task.finish();
        wait();
        let patch=task.patch().unwrap();
        assert!(task.incomplete() && patch.contains("from-tool") && !patch.contains("existing"),"{patch}");
    }

    #[test]
    fn stage4_background_snapshot_preserves_first_baseline_across_handoffs() {
        let scratch=crate::config::TempDir(crate::config::temp_path());
        let dir=&scratch.0;
        std::fs::create_dir_all(dir).unwrap();
        git(dir,&["init","-q"],false).unwrap();
        let task=Task::default();
        let write=|s:&str|std::fs::write(dir.join("draft"),s).unwrap();
        write("before");
        let before=task.prepare(dir,true).unwrap();
        std::thread::spawn(before).join().unwrap();
        let drain=||{
            let deadline=Instant::now()+Duration::from_secs(5);
            assert!(!task.poll_end());
            while !task.poll_end() {
                assert!(Instant::now()<deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        write("intermediate");
        drain();
        assert!(task.prepare(dir,true).is_none());
        write("final");
        drain();
        write("later");
        task.finish();
        let patch=task.patch().unwrap();
        assert!(patch.contains("-before") && patch.contains("+final") && !patch.contains("intermediate") && !patch.contains("later"),"{patch}");
        assert!(!task.incomplete());
    }

    #[test]
    fn task_scope_leaves_neighbouring_directories_out_of_the_result() {
        use std::fs;
        let scratch=crate::config::TempDir(crate::config::temp_path());
        let dir=scratch.0.join("子目录");
        fs::create_dir_all(&dir).unwrap();
        git(&scratch.0,&["init","-q"],false).unwrap();
        fs::write(dir.join("before"),"v1").unwrap();
        let a=Task::default();
        a.begin(&dir,true);
        fs::write(dir.join("before"),"v2").unwrap();
        fs::write(scratch.0.join("outside"),"not mine").unwrap();
        a.finish();
        let p=a.patch().unwrap();
        assert!(p.contains("-v1") && p.contains("+v2") && !p.contains("outside"),"{p}");
    }

    #[test]
    fn task_delta_includes_shell_writes_and_excludes_the_starting_tree() {
        use std::fs;
        let scratch=crate::config::TempDir(crate::config::temp_path());
        let dir=&scratch.0;
        fs::create_dir_all(dir).unwrap();
        git(dir,&["init","-q"],false).unwrap();
        let write=|n:&str,s:&str|fs::write(dir.join(n),s).unwrap();
        write("旧文件.txt","start\n");
        write("remove","deleted");
        git(dir,&["add","--","."],false).unwrap();
        // 只给空白临时仓库构造一个可比较的起点，不接触项目的索引与历史。
        git(dir,&["-c","user.name=Test","-c","user.email=test@example.invalid","-c","commit.gpgsign=false","-c","core.hooksPath=NUL","commit","-qm","sample"],false).unwrap();
        write("旧文件.txt","already here\n");
        write("untouched","private");
        write("pending","before\n");
        let a=Task::default();
        a.begin(dir,true);
        let b=Task::default();
        b.begin(dir,true);
        write("旧文件.txt","now\n");
        write("new file","shell write");
        write("pending","after\n");
        fs::remove_file(dir.join("remove")).unwrap();
        let edit=crate::patch::file_patch("pending",Some("before\n"),"after\n").unwrap();
        b.record("Claude #2".into(),&edit.into());
        a.record("Codex #1".into(),&crate::patch::file_patch("旧文件.txt",Some("already here\n"),"now\n").unwrap().into());
        a.finish();
        let result=a.patch().unwrap();
        assert_eq!(split(&result).len(),4,"{result}");
        assert!(result.contains("-already here") && result.contains("+now") && result.contains("Codex #1"));
        assert!(!result.contains("untouched") && !result.contains("-start"));
        assert!(result.contains("+++ /dev/null") && result.contains("-deleted") && result.contains("+shell write"));
        assert!(result.contains("并发") && result.contains("其他任务"));
        assert!(!result.contains("Claude #2"));
        b.finish();
        assert!(b.patch().unwrap().contains("Claude #2"));
        a.finish();
        assert_eq!(a.patch().unwrap(),result);
    }
}
