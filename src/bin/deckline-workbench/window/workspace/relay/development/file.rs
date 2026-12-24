//! 唯一能写的路径来自用户的文件选择框。建议里只有原文和替换文字。
use super::*;
use std::{fs::{self,File,OpenOptions},io::{Read,Write},os::windows::fs::{OpenOptionsExt,MetadataExt}};
use windows::{core::PCWSTR,Win32::Storage::FileSystem::{ReplaceFileW,REPLACE_FILE_FLAGS}};

const LIMIT:usize=1024*1024;
const CHANGED:&str="目标文件已变化，已停止接力，请重新核对";
const INVALID:&str="请选择工作树内已有的普通 UTF-8 文件，最大 1 MB";
const BLOCK:&str="修改格式或编号不符，未写入，请核对执行结果";

#[derive(Clone)]
pub(in crate::window::workspace::relay) struct Target {
    pub path:PathBuf,
    root:PathBuf,
    canonical:PathBuf,
    before:String,
}

pub(in crate::window::workspace::relay) struct Edit {
    pub line:usize,
    pub old:String,
    pub new:String,
    after:String,
}

fn visible(text:&str)->bool {
    !text.chars().any(|c|c.is_control() && !matches!(c,'\n'|'\t') ||
        matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'|'\u{200e}'|'\u{200f}'|'\u{feff}'|'\u{2028}'|'\u{2029}'))
}

fn open(path:&Path)->Check<(File,String)> {
    let file=OpenOptions::new().read(true).share_mode(1|4).open(path).map_err(|_|INVALID)?;
    let m=file.metadata().map_err(|_|INVALID)?;
    if m.permissions().readonly() { return Err("文件为只读，请选择可写文件") }
    if !m.is_file() || m.len()>LIMIT as u64 { return Err(INVALID) }
    let mut text=String::new();
    (&file).take(LIMIT as u64+1).read_to_string(&mut text).map_err(|_|INVALID)?;
    if text.len()>LIMIT || text.contains('\0') { return Err(INVALID) }
    Ok((file,text))
}

fn checked(root:&Path,path:&Path)->Check<PathBuf> {
    let relative=path.strip_prefix(root).map_err(|_|INVALID)?;
    if !root.is_absolute() || !path.to_str().is_some_and(|p|visible(p) && !p.contains(['\t','\n'])) { return Err(INVALID) }
    let mut item=root.to_owned();
    for part in relative.components() {
        let std::path::Component::Normal(s)=part else { return Err(INVALID) };
        let name=s.to_str().ok_or(INVALID)?;
        if name.eq_ignore_ascii_case(".git") || name.contains(':') || name.ends_with(['.',' ']) { return Err(INVALID) }
        item.push(s);
        if fs::symlink_metadata(&item).map_err(|_|INVALID)?.file_attributes()&0x400!=0 { return Err(INVALID) }
    }
    let canonical=path.canonicalize().map_err(|_|INVALID)?;
    let base=root.canonicalize().map_err(|_|INVALID)?;
    let tail=canonical.strip_prefix(base).map_err(|_|INVALID)?;
    if tail!=relative || tail.as_os_str().is_empty() { return Err(INVALID) }
    Ok(canonical)
}

impl Target {
    pub fn select(root:&Path,path:PathBuf)->Check<Self> {
        let canonical=checked(root,&path)?;
        let (_,before)=open(&canonical)?;
        Ok(Self {path,root:root.into(),canonical,before})
    }

    pub fn name(&self)->&str { self.path.strip_prefix(&self.root).unwrap().to_str().unwrap() }

    fn unchanged(&self)->Check<File> {
        if checked(&self.root,&self.path)?!=self.canonical { return Err(CHANGED) }
        let (file,text)=open(&self.canonical)?;
        if text!=self.before { return Err(CHANGED) }
        Ok(file)
    }

    pub(super) fn same(&self,path:&Path,text:&str)->bool { self.canonical==path && self.before==text }
    pub(super) fn checkpoint(&self)->String {
        format!("[{},{},{}]",quote(self.path.to_str().unwrap_or_default()),quote(self.canonical.to_str().unwrap_or_default()),quote(&self.before))
    }
    pub fn verify(&self)->Check<()> { self.unchanged().map(drop) }

    pub fn parse(&self,reply:&str,token:&str)->Check<Edit> {
        let normalized=reply.replace("\r\n","\n");
        let data=normalized.trim_end_matches('\n').strip_prefix(&format!("EDIT {token}\n<<<\n"))
            .and_then(|s|s.strip_suffix("\n>>>")).ok_or(BLOCK)?;
        let (old,new)=data.split_once("\n===\n").ok_or(BLOCK)?;
        if old.trim().is_empty() || old==new || !visible(data) || data.len()>12000 ||
            [old,new].iter().any(|s|s.split('\n').any(|l|matches!(l,"<<<"|"==="|">>>"))) { return Err(BLOCK) }
        let before=self.before.strip_prefix('\u{feff}').unwrap_or(&self.before);
        let plain=before.replace("\r\n","\n");
        if plain.contains('\r') || before.contains("\r\n") && before.replace("\r\n","").contains('\n') {
            return Err("文件换行格式不一致，已停止接力")
        }
        let mut found=std::iter::once(0).chain(plain.match_indices('\n').map(|(i,_)|i+1))
            .filter(|&i|plain[i..].strip_prefix(old).is_some_and(|tail|tail.is_empty() || tail.starts_with('\n')));
        let Some(start)=found.next() else { return Err("没有匹配的完整原文，未写入") };
        if found.next().is_some() {
            return Err("原文有多处匹配，未写入")
        }
        let line=plain[..start].bytes().filter(|&b|b==b'\n').count()+1;
        let mut after=format!("{}{}{}{}",&self.before[..self.before.len()-before.len()],&plain[..start],new,&plain[start+old.len()..]);
        if before.contains("\r\n") { after=after.replace('\n',"\r\n"); }
        if after.len()>LIMIT { return Err("修改后超过 1 MB，本次未写入") }
        self.verify()?;
        Ok(Edit {line,old:old.into(),new:new.into(),after})
    }

    pub fn apply(&mut self,edit:Edit)->Check<()> {
        const FAILED:&str="未能替换文件，请核对原文件及占用情况";
        let _original=self.unchanged()?;
        let temp=self.canonical.with_file_name(format!(".deckline-{:?}.tmp",unsafe { CoCreateGuid() }.map_err(|_|FAILED)?));
        let mut out=File::create_new(&temp).map_err(|_|FAILED)?;
        let result=(||{
            out.write_all(edit.after.as_bytes()).and_then(|_|out.sync_all()).map_err(|_|FAILED)?;
            drop(out);
            let _guard=self.unchanged()?;
            let target=windows::core::HSTRING::from(self.canonical.as_os_str());
            let replacement=windows::core::HSTRING::from(temp.as_os_str());
            unsafe { ReplaceFileW(&target,&replacement,PCWSTR::null(),REPLACE_FILE_FLAGS(0),None,None) }.map_err(|_|FAILED)
        })();
        if result.is_err() { let _=fs::remove_file(&temp); }
        result?;
        self.before=edit.after;
        self.verify().map_err(|_|"已替换文件，但回读未通过，请核对磁盘内容")
    }
}
