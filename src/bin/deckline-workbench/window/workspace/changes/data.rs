//! 工作区先取文件清单，再按用户选中的文件取补丁。同一路径的暂存与未暂存分开。
use std::{io::Read,os::windows::process::CommandExt,path::{Path,PathBuf},process::{Command,Stdio},sync::{Arc,mpsc::Receiver}};

use crate::highlight::{self,Lang,Open};

type Load<T>=Result<T,&'static str>;
pub(super) const LIMIT:u64=8*1024*1024;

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

#[cfg_attr(test,derive(Default))]
pub(super) struct Line {
    pub old:Option<u32>,
    pub new:Option<u32>,
    pub text:String,
    pub columns:usize,
    pub width:usize,
    /// 这一行开头处在哪种没结束的注释或字符串里。
    pub open:Open,
    offsets:Vec<(usize,usize)>,
}

// 与 slice 的制表符展开及 Maple Mono 的中英文宽度一致。
fn cells(c:char)->usize {
    match c {
        '\t'=>4,
        '\u{1100}'..='\u{115f}'|'\u{2e80}'..='\u{a4cf}'|'\u{ac00}'..='\u{d7a3}'|'\u{f900}'..='\u{faff}'|'\u{fe10}'..='\u{fe6f}'|
        '\u{ff01}'..='\u{ff60}'|'\u{ffe0}'..='\u{ffe6}'|'\u{1f300}'..='\u{1faff}'|'\u{20000}'..='\u{3ffff}'=>2,
        _=>1,
    }
}

pub(super) fn display_width(s:&str)->usize { s.chars().map(cells).sum() }

impl Line {
    // 横移按显示列，着色按原文字符。落在宽字符或制表符中间时，空出剩余的格数。
    pub(super) fn start(&self,column:usize)->(usize,usize) {
        if column>=self.width { return (self.columns,0) }
        if column==0 || self.width==self.columns { return (column,0) }
        let block=self.offsets.partition_point(|&(_,x)|x<=column);
        let (byte,mut x)=if block==0 { (0,0) } else { self.offsets[block-1] };
        let mut index=block*256;
        for c in self.text[byte..].chars() {
            if x>=column { break }
            index+=1;
            x+=cells(c);
        }
        (index,x-column)
    }

    /// 改动块的标题写成「第 几 行到第 几 行」，后面跟所在的函数。返回 (行号, 函数)。
    pub(super) fn head(&self)->Option<(String,&str)> {
        let body=self.text.strip_prefix("@@ -").filter(|_|self.old.is_none() && self.new.is_none())?;
        let (range,place)=body.split_once(" @@")?;
        let (old,new)=range.split_once(" +")?;
        let span=|s:&str|{
            let (first,count)=s.split_once(',').unwrap_or((s,"1"));
            Some((first.parse::<u32>().ok()?,count.parse::<u32>().ok()?))
        };
        let (first,count)=span(new).filter(|s|s.1>0).or_else(||span(old))?;
        let last=first.saturating_add(count.saturating_sub(1));
        Some((if last==first { crate::language::tr("第 # 行","Line #").replace('#',&first.to_string()) }
            else { crate::language::tr("第 # 行","Lines #").replace('#',&format!("{first}–{last}")) },place.trim()))
    }

    /// 自动换行：按显示列折成几段 (从第几个字符开始, 几个字符)，并返回续行缩进几格。
    /// 尽量在空格和标点后断开，续行对齐原行缩进。
    pub(super) fn folds(&self,cols:usize)->(usize,Vec<(usize,usize)>) {
        if self.width<=cols || cols<8 || self.old.is_none() && self.new.is_none() { return (0,vec![(0,self.columns)]) }
        let lead=1+self.text.chars().skip(1).take_while(|c|c.is_whitespace()).map(cells).sum::<usize>();
        let indent=(lead+2).min(cols/3);
        let (mut out,mut start,mut x,mut room)=(vec![],0,0,cols);
        let mut stop:Option<(usize,usize)>=None;
        for (i,c) in self.text.chars().enumerate() {
            let w=cells(c);
            if x+w>room && i>start {
                let (cut,used)=stop.filter(|s|s.1*2>=room).unwrap_or((i,x));
                out.push((start,cut-start));
                (x,start,stop,room)=(x-used,cut,None,cols-indent);
            }
            x+=w;
            if w==2 || c.is_whitespace() || matches!(c,','|';'|'('|')'|'{'|'}'|'['|']'|'|'|'&'|'/'|'.'|'='|':') { stop=Some((i+1,x)); }
        }
        out.push((start,self.columns-start));
        (indent,out)
    }

    pub(super) fn slice(&self,column:usize,limit:usize)->String {
        self.chars_from(column).take(limit).collect::<String>().replace('\t',"    ")
    }

    pub(super) fn chars_from(&self,column:usize)->std::iter::Skip<std::str::Chars<'_>> {
        let offset=if column>=self.columns { self.text.len() } else if column<256 { 0 } else { self.offsets[column/256-1].0 };
        self.text[offset..].chars().skip(column%256)
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Change {
    pub code:char,
    pub from:Option<String>,
    pub origin:String,
}

pub(super) const ORIGIN:&str="Deckline-Origin: ";

fn patch_change(patch:&str)->Change {
    let mut code='M';
    for line in patch.lines().take_while(|s|!s.starts_with("@@")) {
        if line.starts_with("new file mode ") || line=="--- /dev/null" { code='A'; break }
        if line.starts_with("deleted file mode ") || line=="+++ /dev/null" { code='D'; break }
        if line.starts_with("rename ") { code='R'; break }
    }
    let origin=patch.lines().nth(1).and_then(|s|s.strip_prefix(ORIGIN)).unwrap_or_default().to_owned();
    Change { code,from:None,origin }
}

pub(super) enum Request { List, Read(usize), Index(File,Change,Vec<String>) }
pub(super) enum Reply { Index(Load<()>), Files(Load<Arc<[File]>>,Vec<Change>,Vec<Option<(usize,usize)>>,PathBuf), Lines(Load<Vec<Line>>) }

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
        if f.take(remaining+1).read_to_end(&mut data).is_err() || data.len() as u64>remaining { continue }
        remaining-=data.len() as u64;
        if !data.contains(&0) && let Ok(text)=std::str::from_utf8(&data) { result[i]=Some((text.lines().count(),0)); }
    }
    for kind in ["已暂存","未暂存"] {
        let indices=files.iter().enumerate().filter(|(_,f)|f.kind==kind).map(|(i,f)|(f.path.as_str(),i)).collect::<std::collections::HashMap<_,_>>();
        if indices.is_empty() { continue }
        let mut args=vec!["diff","--no-ext-diff","--no-textconv","--find-renames","--numstat","-z"];
        if kind=="已暂存" { args.push("--cached"); }
        let Ok(bytes)=git(root,&args,false) else { continue };
        let mut rows=bytes.split(|b|*b==0);
        while let Some(row)=rows.next() {
            let Ok(s)=std::str::from_utf8(row) else { continue };
            let mut cols=s.splitn(3,'\t');
            if let (Some(a),Some(d),Some(path))=(cols.next(),cols.next(),cols.next()) {
                let path=if path.is_empty() {
                    rows.next();
                    let Some(new)=rows.next().and_then(|p|std::str::from_utf8(p).ok()) else { break };
                    new
                } else { path };
                let Some(&i)=indices.get(path) else { continue };
                result[i]=a.parse().ok().zip(d.parse().ok());
            }
        }
    }
    result
}

pub(super) fn git(dir:&Path,args:&[&str],untracked:bool)->Load<Vec<u8>> {
    let mut child=Command::new("git").args(["--no-optional-locks","--literal-pathspecs","-c","core.quotePath=false","-C"]).arg(dir)
        .args(args).creation_flags(0x08000000).env("GIT_TERMINAL_PROMPT","0").env("GIT_NO_LAZY_FETCH","1")
        .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(|_|crate::language::tr("无法启动 Git，请检查安装","Cannot start Git. Check installation."))?;
    let mut bytes=Vec::new();
    let result=child.stdout.take().unwrap().take(LIMIT+1).read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64>LIMIT {
        let _=child.kill();
        let _=child.wait();
        return Err(if result.is_err() { crate::language::tr("读取 Git 输出失败","Could not read Git output") } else { crate::language::tr("改动超过 8 MB，请在编辑器查看","Diff over 8 MB. Open in editor.") })
    }
    let status=child.wait().map_err(|_|crate::language::tr("读取 Git 结果失败","Could not read Git status"))?;
    if !status.success() && !(untracked && status.code()==Some(1)) { return Err(crate::language::tr("无法读取改动，请检查 Git 工作区","Cannot read changes. Check Git worktree.")) }
    Ok(bytes)
}

pub(super) fn status(raw:&[u8])->Load<(Vec<File>,Vec<Change>)> {
    let (mut files,mut changes)=(Vec::new(),Vec::new());
    let bad=crate::language::tr("Git 文件列表格式错误","Invalid Git file list");
    let decode=|s|std::str::from_utf8(s).map_err(|_|crate::language::tr("文件名编码不支持","Unsupported filename encoding"));
    let mut rows=raw.split(|b|*b==0).filter(|r|!r.is_empty());
    while let Some(record)=rows.next() {
        let path=decode(record.get(3..).ok_or(bad)?)?;
        let mut add=|kind,code:u8|->Load<()> {
            let from=if matches!(code,b'R'|b'C') { Some(decode(rows.next().ok_or(bad)?)?.to_owned()) } else { None };
            changes.push(Change { code:match code { b'T'=> 'M',b'C'=>'A',_=>code as char },from,origin:String::new() });
            files.push(File { path:path.into(),kind });
            Ok(())
        };
        match &record[..2] {
            b"??"=>add("未跟踪",b'?')?,
            b"DD"|b"AA"|b"UU"|b"AU"|b"UA"|b"DU"|b"UD"=>add("冲突",b'U')?,
            xy=>{
                if xy[0]!=b' ' { add("已暂存",xy[0])?; }
                if xy[1]!=b' ' { add("未暂存",xy[1])?; }
            }
        }
    }
    Ok((files,changes))
}

pub(super) fn read(root:&Path,file:&File,from:Option<&str>)->Load<Vec<Line>> {
    let mut args=vec!["diff","--no-ext-diff","--no-textconv","--no-color","--find-renames","--unified=3","--default-prefix"];
    let untracked=file.kind=="未跟踪";
    match file.kind {
        "未跟踪"=>{
            let path=root.join(&file.path);
            let meta=path.symlink_metadata().map_err(|_|crate::language::tr("文件已移动或无法访问，请刷新","File moved or inaccessible. Refresh to retry."))?;
            if !meta.is_file() { return Err(crate::language::tr("目录或链接不提供内容预览","No preview for folders or links")) }
            if meta.len()==0 { return lines(crate::language::tr("空文件（0 字节）","Empty file (0 bytes)")) }
            if meta.len()>LIMIT { return Err(crate::language::tr("文件超过 8 MB，请在编辑器查看","File over 8 MB. Open in editor.")) }
            args.extend(["--no-index","--","NUL"]);
        }
        "已暂存"=>args.extend(["--cached","--"]),
        "冲突"=>args.extend(["--ours","--"]),
        _=>args.push("--"),
    }
    args.push(&file.path);
    args.extend(from);
    let patch=git(root,&args,untracked)?;
    if patch.is_empty() { return Err(crate::language::tr("当前没有可显示的改动，请刷新列表","No changes to display. Refresh the list.")) }
    lines(&String::from_utf8_lossy(&patch))
}

pub(super) fn serve(dir:PathBuf,patch:Option<Arc<str>>,rx:Receiver<(u64,Request)>,deliver:impl Fn((u64,Reply))->bool) {
    let mut root=dir.clone();
    let mut files=Arc::<[File]>::default();
    let mut changes=Vec::<Change>::new();
    let parts=patch.as_deref().map(split).unwrap_or_default();
    while let Ok(mut job)=rx.recv() {
        // 快速滚动、切换或刷新时，只读取仍选中的文件。
        while !matches!(job.1,Request::Index(..)) && let Ok(newer)=rx.try_recv() { job=newer; }
        let (id,request)=job;
        let reply=match request {
            Request::Index(file,change,expected)=>{
                let result=if patch.is_none() && files.iter().zip(&changes).any(|(f,c)|f==&file && c==&change) { super::index::apply(&root,&file,&change,&expected) }
                    else { Err(crate::language::tr("文件已变，请刷新","File changed. Refresh.")) };
                Reply::Index(result)
            }
            Request::List=>{
                let list=if patch.is_some() {
                    Ok(parts.iter().map(|s|(File { path:filename(s),kind:"本轮" },patch_change(s))).unzip())
                } else {
                    git(&dir,&["rev-parse","--show-toplevel"],false).and_then(|bytes|{
                        root=PathBuf::from(std::str::from_utf8(&bytes).map_err(|_|crate::language::tr("目录名编码不支持","Unsupported folder name encoding"))?.trim_end_matches(['\r','\n']));
                        status(&git(&dir,&["status","--porcelain=v1","-z","--find-renames","--untracked-files=all","--","."],false)?)
                    })
                };
                let list=list.map(|(files,states)|{ changes=states; Arc::from(files) });
                files=list.clone().unwrap_or_default();
                Reply::Files(list,changes.clone(),counts(&root,&files,&parts),root.clone())
            }
            Request::Read(i)=>{
                let result=if let Some(s)=parts.get(i) { lines(s) }
                    else if let Some(file)=files.get(i) { read(&root,file,changes[i].from.as_deref()) } else { Err(crate::language::tr("找不到文件，请刷新列表","File not found. Refresh the list.")) };
                Reply::Lines(result.map(|mut rows|{ mark(&mut rows,Lang::of_path(files.get(i).map_or("",|f|f.path.as_str()))); rows }))
            }
        };
        if !deliver((id,reply)) { break }
    }
}

pub(super) fn split(patch:&str)->Vec<&str> {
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

pub(super) fn filename(patch:&str)->String {
    let mut fallback=crate::language::tr("本轮改动","Turn changes").to_string();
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

/// 记下每行开头的状态，画到那一行时直接接着染。旧行和新行各算各的，换一块重新开始。
fn mark(rows:&mut [Line],lang:Lang) {
    let mut at=0;
    while at<rows.len() {
        let end=(at+1..rows.len()).find(|&i|rows[i].old.is_none() && rows[i].new.is_none()).unwrap_or(rows.len());
        let block=&mut rows[at..end];
        at=end;
        let code=|l:&Line|l.text.get(1..).unwrap_or("").to_owned();
        let mut open=[lang.starts_inside(block.iter().filter(|l|l.new.is_some()).map(|l|l.text.get(1..).unwrap_or("")));2];
        for row in block.iter_mut().filter(|l|l.old.is_some() || l.new.is_some()) {
            let side=usize::from(row.new.is_some());
            let text=code(row);
            let mut now=open[side];
            row.open=now;
            // 看不到注释开头和结尾时，以星号起头的行按注释算，只管这一行。
            let trimmed=text.trim_start();
            if now==Open::None && matches!(lang,Lang::Rust|Lang::Script|Lang::C|Lang::Css) && (trimmed.starts_with("* ") || trimmed=="*") { row.open=Open::Block(1); continue }
            if now!=Open::None || lang.opens(&text) { highlight::scan(&text,lang,&mut now); }
            open[side]=now;
            if row.old.is_some() && row.new.is_some() { open=[now;2]; }
        }
    }
}

fn lines(text:&str)->Load<Vec<Line>> {
    let mut rows=vec![];
    let mut counters=None;
    // 只改名、只改权限或空文件没有代码可看，用一句话说清。
    let (mut renamed,mut mode,mut empty)=(None::<&str>,false,false);
    let take=|n:&mut u32|{ let value=*n; *n=n.saturating_add(1); Some(value) };
    for line in text.lines() {
        let line=if line.starts_with("Binary files ") && line.ends_with(" differ") { crate::language::tr("二进制文件有改动，请在外部查看","Binary file changed. Open externally.") } else { line };
        if rows.len()>=120_000 { return Err(crate::language::tr("改动超过 12 万行，请在编辑器查看","Over 120,000 lines. Open in editor.")) }
        let mut row=Line { old:None,new:None,text:line.into(),columns:0,width:0,open:Open::None,offsets:vec![] };
        for (offset,c) in line.char_indices() {
            if row.columns>0 && row.columns%256==0 { row.offsets.push((offset,row.width)); }
            row.width+=cells(c);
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
        } else if [ORIGIN,"diff --git ","index ","--- ","+++ ","similarity index ","dissimilarity index ","copy ","rename to ","new file mode ","deleted file mode ","old mode ","new mode ","rename from "].iter().any(|s|line.starts_with(s)) {
            if let Some(old)=line.strip_prefix("rename from ") { renamed=Some(old); }
            mode|=line.starts_with("old mode ");
            empty|=line.starts_with("new file mode ") || line.starts_with("deleted file mode ");
            continue
        }
        rows.push(row);
    }
    if rows.is_empty() && (renamed.is_some() || mode || empty) {
        let text=match renamed {
            Some(old)=>format!("{} {}",crate::language::tr("只改了文件名，内容没有变。原来叫","Renamed only, same content. It was"),unquote(old)),
            None if mode=>crate::language::tr("只改了文件权限，内容没有变","Only the file mode changed").into(),
            None=>crate::language::tr("空文件（0 字节）","Empty file (0 bytes)").into(),
        };
        rows.push(Line { old:None,new:None,columns:text.chars().count(),width:display_width(&text),text,open:Open::None,offsets:vec![] });
    }
    if rows.is_empty() { Err(crate::language::tr("没有可显示的改动","No changes to display")) } else { Ok(rows) }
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
    fn horizontal_starts_use_display_cells_across_index_blocks() {
        let rows=lines(&"中\tA".repeat(300)).unwrap();
        let row=&rows[0];
        assert_eq!(row.width,2100);
        for i in [0,85,170,299] {
            for (x,expected) in [(0,(0,0)),(1,(1,1)),(2,(1,0)),(3,(2,3)),(6,(2,0))] {
                assert_eq!(row.start(7*i+x),(3*i+expected.0,expected.1));
            }
        }
        assert_eq!(row.start(2100),(900,0));
    }

    #[test]
    fn horizontal_windows_match_unicode_across_boundaries() {
        let text="目录🍀a".repeat(500);
        let rows=lines(&text).unwrap();
        for column in [0,255,256,257,1024,1999,2000,2048,usize::MAX] {
            assert_eq!(rows[0].slice(column,32),text.chars().skip(column).take(32).collect::<String>());
        }
    }

    #[test]
    fn long_lines_fold_at_words_and_keep_every_character() {
        let text="@@ -1,2 +1,2 @@ fn demo()\n+    let total = first_value + second_value + third_value;\n+\t中文说明很长很长很长很长很长很长很长很长很长很长\n+short";
        let rows=lines(text).unwrap();
        for cols in [8,17,24,40] {
            for row in &rows {
                let (indent,parts)=row.folds(cols);
                assert!(indent<=cols/3);
                assert_eq!(parts.iter().map(|p|p.1).sum::<usize>(),row.columns);
                if row.new.is_none() { assert_eq!(parts.len(),1); continue }
                for (n,&(first,count)) in parts.iter().enumerate() {
                    let piece:String=row.text.chars().skip(first).take(count).collect();
                    assert!(display_width(&piece)+if n>0 { indent } else { 0 }<=cols.max(4),"{cols} {piece:?}");
                }
            }
        }
        let (indent,parts)=rows[1].folds(30);
        assert_eq!(indent,7);
        assert_eq!(rows[1].text.chars().take(parts[0].1).collect::<String>(),"+    let total = first_value ");
        assert_eq!(rows[0].head(),Some(("第 1–2 行".into(),"fn demo()")));
        assert_eq!(rows[3].folds(24).1.len(),1);
    }

    #[test]
    fn metadata_becomes_one_plain_sentence_or_disappears() {
        let rows=lines("diff --git a/a b/a\nnew file mode 100644\nindex 0..1\n--- /dev/null\n+++ b/a\n@@ -0,0 +1 @@\n+x").unwrap();
        assert_eq!(rows.iter().map(|r|r.text.as_str()).collect::<Vec<_>>(),["@@ -0,0 +1 @@","+x"]);
        assert_eq!(rows[0].head().unwrap().0,"第 1 行");
        let only=|s:&str|{ let rows=lines(s).unwrap(); assert_eq!(rows.len(),1); assert!(rows[0].head().is_none()); rows[0].text.clone() };
        assert!(only("diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b").contains("原来叫 a"));
        assert!(only("diff --git a/a b/a\nold mode 100644\nnew mode 100755").contains("权限"));
        assert!(only("diff --git a/a b/a\nnew file mode 100644\nindex 0..0").contains("空文件"));
        assert!(lines("diff --git a/a b/a").is_err());
        assert_eq!(lines("@@ -3 +2,0 @@\n-x").unwrap()[0].head().unwrap().0,"第 3 行");
    }

    #[test]
    fn comment_state_follows_each_side_of_a_hunk() {
        let mut rows=lines("@@ -1,4 +1,4 @@\n note\n-still\n+*/ let a;\n let b;\n@@ -9 +9 @@\n fn c() {").unwrap();
        mark(&mut rows,Lang::Rust);
        assert_eq!(rows.iter().map(|r|r.open!=Open::None).collect::<Vec<_>>(),[false,true,true,true,false,false,false]);
        let mut rows=lines("@@ -1,2 +1,2 @@\n  * middle of a note\n  let x = 1;").unwrap();
        mark(&mut rows,Lang::Rust);
        assert!(rows[1].open!=Open::None && rows[2].open==Open::None);
    }

    #[test]
    fn git_status_keeps_worktree_and_index_separate() {
        let (files,codes)=status("MM 目录/a b.rs\0?? 新文件.txt\0 D gone\0UU conflict\0".as_bytes()).unwrap();
        assert_eq!(files.iter().map(|f|f.kind).collect::<Vec<_>>(),["已暂存","未暂存","未跟踪","未暂存","冲突"]);
        assert_eq!(files[0].path,"目录/a b.rs");
        assert_eq!(files[1].path,files[0].path);
        assert_eq!(codes.iter().map(|c|c.code).collect::<String>(),"MM?DU");
        let (list,codes)=status(b"RM new name\0old name\0A  added\0 D removed\0").unwrap();
        assert_eq!(codes.iter().map(|c|c.code).collect::<String>(),"RMAD");
        assert_eq!(codes[0].from.as_deref(),Some("old name"));
        assert_eq!(list[2].path,"added");
        assert!(status(b"x").is_err());
        assert!(status(b"R  incomplete\0").is_err());
        for (s,c) in [("new file mode 100644",'A'),("deleted file mode 100644",'D'),("rename from a\nrename to b",'R'),("@@ -1 +1 @@\n+rename to foo",'M')] {
            assert_eq!(patch_change(s).code,c);
        }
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
        let rows=read(root,&File { kind:"未跟踪",path:"Cargo.toml".into() },None).unwrap();
        assert!(rows.iter().any(|r|r.new.is_some() && r.text=="+[package]"));
    }
}
