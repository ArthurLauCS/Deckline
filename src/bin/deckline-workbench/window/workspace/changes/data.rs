//! 工作区先取文件清单，再按用户选中的文件取补丁。同一路径的暂存与未暂存分开。
use std::{io::Read,os::windows::process::CommandExt,path::{Path,PathBuf},process::{Command,Stdio},sync::{Arc,mpsc::Receiver}};

type Load<T>=Result<T,&'static str>;
const LIMIT:u64=8*1024*1024;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct File {
    pub path:String,
    pub kind:&'static str,
}

impl File {
    pub fn label(&self)->&str {
        if !crate::language::is_en() { return self.kind }
        match self.kind { "本轮"=>"Turn","已暂存"=>"Staged","未跟踪"=>"New","未暂存"=>"Edited","冲突"=>"Conflict",s=>s }
    }
}

pub(super) struct Line {
    pub old:Option<u32>,
    pub new:Option<u32>,
    pub text:String,
    pub columns:usize,
    offsets:Vec<usize>,
}

impl Line {
    pub(super) fn slice(&self,column:usize,limit:usize)->String {
        if column>=self.columns { return String::new() }
        let offset=if column<256 { 0 } else { self.offsets[column/256-1] };
        self.text[offset..].chars().skip(column%256).take(limit).collect::<String>().replace('\t',"    ")
    }
}

pub(super) enum Request { List, Read(usize) }
pub(super) enum Reply { Files(Load<Arc<[File]>>,Vec<Option<(usize,usize)>>), Lines(Load<Vec<Line>>) }

fn counts(root:&Path,files:&[File],parts:&[&str])->Vec<Option<(usize,usize)>> {
    if !parts.is_empty() {
        return parts.iter().map(|s|{
            let mut lines=s.lines().skip_while(|s|!s.starts_with("@@ "));
            lines.next()?;
            Some(lines.fold((0,0),|(a,d),s|(a+usize::from(s.starts_with('+')),d+usize::from(s.starts_with('-')))))
        }).collect()
    }
    let mut result=vec![None;files.len()];
    // 新文件不在 git diff --numstat 里。只在后台读取有限量的普通文本，其余在查看该文件时再统计。
    let mut remaining=LIMIT;
    for (i,file) in files.iter().enumerate().filter(|(_,f)|f.kind=="未跟踪").take(512) {
        let path=root.join(&file.path);
        let Ok(meta)=path.symlink_metadata() else { continue };
        if !meta.is_file() || meta.len()>remaining { continue }
        let Ok(f)=std::fs::File::open(&path) else { continue };
        let mut data=Vec::new();
        if f.take(remaining+1).read_to_end(&mut data).is_err() || data.len() as u64>remaining { break }
        remaining-=data.len() as u64;
        if !data.contains(&0) && let Ok(text)=std::str::from_utf8(&data) { result[i]=Some((text.lines().count(),0)); }
    }
    for kind in ["已暂存","未暂存"] {
        let indices=files.iter().enumerate().filter(|(_,f)|f.kind==kind).map(|(i,f)|(f.path.as_str(),i)).collect::<std::collections::HashMap<_,_>>();
        if indices.is_empty() { continue }
        let mut args=vec!["diff","--no-ext-diff","--no-textconv","--no-renames","--numstat","-z"];
        if kind=="已暂存" { args.push("--cached"); }
        let Ok(bytes)=git(root,&args,false) else { continue };
        for row in bytes.split(|b|*b==0) {
            let Ok(s)=std::str::from_utf8(row) else { continue };
            let mut cols=s.splitn(3,'\t');
            if let (Some(a),Some(d),Some(path))=(cols.next(),cols.next(),cols.next()) && let Some(&i)=indices.get(path) {
                result[i]=a.parse().ok().zip(d.parse().ok());
            }
        }
    }
    result
}

fn git(dir:&Path,args:&[&str],untracked:bool)->Load<Vec<u8>> {
    let mut child=Command::new("git").args(["--no-optional-locks","--literal-pathspecs","-c","core.quotePath=false","-C"]).arg(dir)
        .args(args).creation_flags(0x08000000).env("GIT_TERMINAL_PROMPT","0").env("GIT_NO_LAZY_FETCH","1")
        .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(|_|"无法启动 Git，请检查安装")?;
    let mut bytes=Vec::new();
    let result=child.stdout.take().unwrap().take(LIMIT+1).read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64>LIMIT {
        let _=child.kill();
        let _=child.wait();
        return Err(if result.is_err() { "读取 Git 输出失败" } else { "改动超过 8 MB，请在编辑器查看" })
    }
    let status=child.wait().map_err(|_|"读取 Git 结果失败")?;
    if !status.success() && !(untracked && status.code()==Some(1)) { return Err("无法读取改动，请检查 Git 工作区") }
    Ok(bytes)
}

fn status(raw:&[u8])->Load<Vec<File>> {
    let mut files=Vec::new();
    for record in raw.split(|b|*b==0).filter(|r|!r.is_empty()) {
        let path=std::str::from_utf8(record.get(3..).ok_or("Git 文件列表格式错误")?).map_err(|_|"文件名编码不支持")?;
        let mut add=|kind|files.push(File { path:path.into(),kind });
        match &record[..2] {
            b"??"=>add("未跟踪"),
            b"DD"|b"AA"|b"UU"|b"AU"|b"UA"|b"DU"|b"UD"=>add("冲突"),
            xy=>{
                if xy[0]!=b' ' { add("已暂存"); }
                if xy[1]!=b' ' { add("未暂存"); }
            }
        }
    }
    Ok(files)
}

fn read(root:&Path,file:&File)->Load<Vec<Line>> {
    let mut args=vec!["diff","--no-ext-diff","--no-textconv","--no-color","--no-renames","--unified=3","--default-prefix"];
    let untracked=file.kind=="未跟踪";
    match file.kind {
        "未跟踪"=>{
            let path=root.join(&file.path);
            let meta=path.symlink_metadata().map_err(|_|"文件已移动或无法访问，请刷新")?;
            if !meta.is_file() { return Err("目录或链接不提供内容预览") }
            if meta.len()>LIMIT { return Err("文件超过 8 MB，请在编辑器查看") }
            args.extend(["--no-index","--","NUL"]);
        }
        "已暂存"=>args.extend(["--cached","--"]),
        "冲突"=>args.extend(["--ours","--"]),
        _=>args.push("--"),
    }
    args.push(&file.path);
    let patch=git(root,&args,untracked)?;
    if patch.is_empty() { return Err("当前没有可显示的改动，请刷新列表") }
    lines(&String::from_utf8_lossy(&patch))
}

pub(super) fn serve(dir:PathBuf,patch:Option<String>,rx:Receiver<(u64,Request)>,deliver:impl Fn((u64,Reply))->bool) {
    let mut root=dir.clone();
    let mut files=Arc::<[File]>::default();
    let parts=patch.as_deref().map(split).unwrap_or_default();
    while let Ok(mut job)=rx.recv() {
        // 快速滚动、切换或刷新时，只读取仍选中的文件。
        while let Ok(newer)=rx.try_recv() { job=newer; }
        let (id,request)=job;
        let reply=match request {
            Request::List=>{
                let list=if patch.is_some() {
                    Ok(parts.iter().map(|s|File { path:filename(s),kind:"本轮" }).collect())
                } else {
                    git(&dir,&["rev-parse","--show-toplevel"],false).and_then(|bytes|{
                        root=PathBuf::from(std::str::from_utf8(&bytes).map_err(|_|"目录名编码不支持")?.trim_end_matches(['\r','\n']));
                        status(&git(&dir,&["status","--porcelain=v1","-z","--no-renames","--untracked-files=all","--","."],false)?)
                    })
                };
                let list=list.map(Arc::from);
                files=list.clone().unwrap_or_default();
                Reply::Files(list,counts(&root,&files,&parts))
            }
            Request::Read(i)=>Reply::Lines(if let Some(s)=parts.get(i) { lines(s) }
                else if let Some(file)=files.get(i) { read(&root,file) } else { Err("找不到文件，请刷新列表") }),
        };
        if !deliver((id,reply)) { break }
    }
}

fn split(patch:&str)->Vec<&str> {
    let mut chunks=vec![];
    let mut offset=0;
    for (i,_) in patch.match_indices("\ndiff --git ") {
        if !patch[offset..i].trim().is_empty() { chunks.push(&patch[offset..i]); }
        offset=i+1;
    }
    if !patch[offset..].trim().is_empty() { chunks.push(&patch[offset..]); }
    chunks
}

fn unquote(path:&str)->String {
    let Some(quoted)=path.strip_prefix('"').and_then(|s|s.strip_suffix('"')) else { return path.into() };
    let mut out=Vec::new();
    let mut bytes=quoted.bytes();
    while let Some(b)=bytes.next() {
        if b!=b'\\' { out.push(b); continue }
        match bytes.next() {
            Some(d @ b'0'..=b'3')=>{
                let (Some(e @ b'0'..=b'7'),Some(f @ b'0'..=b'7'))=(bytes.next(),bytes.next()) else { return path.into() };
                out.push((d-b'0')*64+(e-b'0')*8+(f-b'0'));
            }
            Some(c)=>out.push(match c { b't'=>b'\t',b'n'=>b'\n',other=>other }),
            None=>return path.into(),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn filename(patch:&str)->String {
    let mut fallback="本轮改动".to_string();
    for line in patch.lines().take_while(|s|!s.starts_with("@@")) {
        if let Some(path)=line.strip_prefix("+++ ").or_else(||line.strip_prefix("--- ")) {
            let path=unquote(path.split('\t').next().unwrap_or(path));
            if path!="/dev/null" {
                fallback=path.strip_prefix("b/").or_else(||path.strip_prefix("a/")).unwrap_or(&path).to_string();
            }
        } else if let Some((_,b))=line.strip_prefix("diff --git ").and_then(|s|s.split_once(" b/")) {
            fallback=b.to_string();
        } else if let Some(path)=line.strip_prefix("rename to ") {
            fallback=unquote(path);
        }
    }
    fallback
}

fn lines(text:&str)->Load<Vec<Line>> {
    let mut rows=vec![];
    let mut counters=None;
    let take=|n:&mut u32|{ let value=*n; *n=n.saturating_add(1); Some(value) };
    for line in text.lines() {
        if rows.len()>=120_000 { return Err("改动超过 12 万行，请在编辑器查看") }
        let mut row=Line { old:None,new:None,text:line.into(),columns:0,offsets:vec![] };
        for (offset,_) in line.char_indices() {
            if row.columns>0 && row.columns%256==0 { row.offsets.push(offset); }
            row.columns+=1;
        }
        if let Some(header)=line.strip_prefix("@@ -") {
            let parse=|s:&str|s.split([',',' ']).next()?.parse::<u32>().ok();
            counters=header.split_once(" +").and_then(|(a,b)|Some((parse(a)?,parse(b)?)));
        } else if let Some((old,new))=&mut counters {
            match line.as_bytes().first() {
                Some(b'+')=>row.new=take(new),
                Some(b'-')=>row.old=take(old),
                Some(b' ')=>{ row.old=take(old); row.new=take(new); }
                _=>{}
            }
        } else if ["diff --git ","index ","--- ","+++ "].iter().any(|s|line.starts_with(s)) { continue }
        rows.push(row);
    }
    if rows.is_empty() { Err("没有可显示的改动") } else { Ok(rows) }
}

// 并排视图只存原始行下标。每一段连续删除和紧随的新增配对，不跨上下文行或 @@。
pub(super) fn paired(lines:&[Line])->Vec<[Option<usize>;2]> {
    let mut out=Vec::new();
    let mut i=0;
    while i<lines.len() {
        if lines[i].old.is_some()==lines[i].new.is_some() {
            out.push([Some(i),Some(i)]);
            i+=1;
            continue
        }
        let old=i;
        while i<lines.len() && lines[i].old.is_some() && lines[i].new.is_none() { i+=1; }
        let new=i;
        while i<lines.len() && lines[i].old.is_none() && lines[i].new.is_some() { i+=1; }
        for n in 0..(new-old).max(i-new) {
            out.push([ (old+n<new).then_some(old+n), (new+n<i).then_some(new+n) ]);
        }
    }
    out
}

#[derive(Clone,Copy,Default,PartialEq,Eq,Debug)]
pub(super) enum Lane { #[default] Both, Old, New }

impl Lane {
    pub fn accepts(self,row:&Line)->bool {
        match self {
            Self::Old=>row.old.is_some(),
            Self::New=>row.new.is_some(),
            Self::Both=>row.old.is_some() || row.new.is_some(),
        }
    }
}

pub(super) fn location(rows:&[Line],lane:Lane)->String {
    let mut result=Vec::new();
    for (side,label) in [(Lane::Old,crate::language::tr("旧行","Old")),(Lane::New,crate::language::tr("新行","New"))] {
        if lane!=Lane::Both && lane!=side { continue }
        let mut numbers=rows.iter().filter_map(|r|if side==Lane::Old { r.old } else { r.new }).peekable();
        let mut spans=vec![];
        while let Some(first)=numbers.next() {
            let mut end=first;
            while let Some(n)=numbers.next_if(|n|Some(*n)==end.checked_add(1)) { end=n; }
            spans.push(if end==first { first.to_string() } else { format!("{first}–{end}") });
        }
        if !spans.is_empty() { result.push(format!("{label} {}",spans.join("、"))); }
    }
    result.join(" ")
}

#[cfg(test)]
fn comment(file:&File,rows:&[Line],lane:Lane,text:&str)->Load<String> {
    super::Note::new(file.clone(),rows,lane,text.into()).render()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn horizontal_windows_match_unicode_across_boundaries() {
        let text="目录🍀a".repeat(500);
        let rows=lines(&text).unwrap();
        for column in [0,255,256,257,1024,1999,2000] {
            assert_eq!(rows[0].slice(column,32),text.chars().skip(column).take(32).collect::<String>());
        }
    }

    #[test]
    fn git_status_keeps_worktree_and_index_separate() {
        let files=status("MM 目录/a b.rs\0?? 新文件.txt\0 D gone\0UU conflict\0".as_bytes()).unwrap();
        assert_eq!(files.iter().map(|f|f.kind).collect::<Vec<_>>(),["已暂存","未暂存","未跟踪","未暂存","冲突"]);
        assert_eq!(files[0].path,"目录/a b.rs");
        assert_eq!(files[1].path,files[0].path);
        assert!(status(b"x").is_err());
    }

    #[test]
    fn ranges_are_inclusive_and_reset_at_each_hunk() {
        let rows=lines("@@ -3,3 +5,3 @@\n same\n--- content\n+++ content\n after\n@@ -20 +31 @@\n-x\n+y").unwrap();
        assert_eq!(location(&rows[1..5],Lane::Both),"旧行 3–5 新行 5–7");
        assert_eq!(location(&rows[6..7],Lane::Both),"旧行 20");
        assert_eq!(location(&rows[7..],Lane::Both),"新行 31");
        assert!(comment(&File { path:"a".into(),kind:"本轮" },&rows[1..2],Lane::Both,"  ").is_err());
    }

    #[test]
    fn side_indices_ignore_gaps_and_keep_hunks_distinct() {
        let lines=lines("@@ -2,3 +9,2 @@\n-old1\n-old2\n+new1\n same\n@@ -22,0 +33 @@\n+more").unwrap();
        assert_eq!(paired(&lines),[[Some(0),Some(0)],[Some(1),Some(3)],[Some(2),None],[Some(4),Some(4)],[Some(5),Some(5)],[None,Some(6)]]);
        let file=File {path:"demo.rs".into(),kind:"本轮"};
        let old=comment(&file,&lines,Lane::Old,"请改").unwrap();
        let new=comment(&file,&lines,Lane::New,"请改").unwrap();
        assert!(old.contains("旧行 2–4") && old.contains("-old2") && !old.contains("+new1") && !old.contains("新行"));
        assert!(new.contains("新行 9–10、33") && new.contains("+more") && !new.contains("-old1") && !new.contains("旧行"));
        assert!(comment(&file,&lines[..1],Lane::Both,"标题").is_err());
    }

    #[test]
    fn quoted_deletions_and_renames_have_usable_paths() {
        assert_eq!(filename("--- \"a/\\344\\270\\255.txt\"\n+++ /dev/null\n@@ -1 +0 @@\n-x"),"中.txt");
        assert_eq!(filename("diff --git a/foo b/bar\nrename from foo\nrename to 中文 空格.txt"),"中文 空格.txt");
        assert_eq!(filename("--- a/foo\n+++ b/a b.rs\t\n@@ -1 +2 @@\n+++ value"),"a b.rs");
    }

    #[test]
    fn no_index_reads_a_new_file_without_staging_it() {
        let root=Path::new(env!("CARGO_MANIFEST_DIR"));
        let rows=read(root,&File { kind:"未跟踪",path:"Cargo.toml".into() }).unwrap();
        assert!(rows.iter().any(|r|r.new.is_some() && r.text=="+[package]"));
    }
}
