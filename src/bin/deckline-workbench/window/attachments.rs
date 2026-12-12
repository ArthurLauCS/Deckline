//! 每份草稿独立保存附件快照。只有发送时才把粘贴摘要换回原文。
use super::*;
use crate::codex::Prompt;
use std::{io::Read,sync::atomic::{AtomicUsize,Ordering}};
mod picture;
pub(super) mod clipboard;
mod preview;
#[cfg(test)]
mod tests;

type Checked<T> = std::result::Result<T,String>;
const MAX_BYTES:usize=48*1024*1024;
const MAX_TEXT:usize=1<<20;
const MAX_ITEMS:usize=32;
const PREFIX:&str="⟦粘贴 #";
const LIMIT:&str="一条消息最多 32 项，附件合计最多 48 MB（含预览）";

enum Item {
    Paste(String,String),
    File(String,String),
    Image(String,picture::Picture),
}

impl Item {
    fn bytes(&self) -> usize {
        match self {
            Self::Paste(_,s)|Self::File(_,s)=>s.len(),
            Self::Image(_,p)=>p.pixels.len()+p.url.len(),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Paste(marker,_)=>marker.clone(),
            Self::File(name,_)=>format!("文件正文 · {name}"),
            Self::Image(name,p)=>format!("图片 · {}×{} · {name}",p.original.0,p.original.1),
        }
    }
}

fn decode(name:String,data:Vec<u8>) -> Checked<Item> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") || data.starts_with(&[255,216,255]) || data.starts_with(b"BM") && data.get(6..10)==Some(&[0;4])
        || data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") || data.starts_with(b"RIFF") && data.get(8..12)==Some(b"WEBP") {
        return picture::load(&data).map(|p| Item::Image(name,p))
    }
    let invalid="仅支持静态图片、UTF-8 或带 BOM 的 UTF-16 文本";
    if data.starts_with(b"%PDF-") { return Err(invalid.into()) }
    let text=if data.starts_with(&[255,254]) || data.starts_with(&[254,255]) {
        if data.len()%2!=0 { return Err(invalid.into()) }
        let pair=if data[0]==255 { u16::from_le_bytes } else { u16::from_be_bytes };
        String::from_utf16(&data[2..].chunks_exact(2).map(|a|pair([a[0],a[1]])).collect::<Vec<_>>()).map_err(|_|invalid)?
    } else {
        let mut s=String::from_utf8(data).map_err(|_|invalid)?;
        if s.starts_with('\u{feff}') { s.drain(..3); }
        s
    };
    if text.chars().any(|c| c.is_control() && !matches!(c,'\r'|'\n'|'\t'|'\x0c')) { return Err(invalid.into()) }
    if text.chars().count()>MAX_TEXT { return Err("正文超过 1048576 字，请分段添加".into()) }
    Ok(Item::File(name,text))
}

fn read_files(paths:Vec<PathBuf>,mut budget:usize) -> Checked<Vec<Item>> {
    let mut items=Vec::new();
    for path in paths {
        let name=path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if !path.is_file() { return Err(format!("请选择普通文件 · {name}")) }
        let mut data=Vec::new();
        std::fs::File::open(&path).and_then(|f| f.take(budget as u64+1).read_to_end(&mut data))
            .map_err(|e|format!("{name} · 读取失败 · {e}"))?;
        if data.len()>budget { return Err(LIMIT.into()) }
        let item=decode(name.clone(),data).map_err(|e|format!("{e} · {name}"))?;
        budget=budget.checked_sub(item.bytes()).ok_or(LIMIT)?;
        items.push(item);
    }
    Ok(items)
}

#[derive(Default)]
pub(super) struct Attachments {
    items:Vec<Item>,
    undo:Vec<Item>,
    current:usize,
    incoming:Option<Receiver<Checked<Vec<Item>>>>,
    pub(super) reader:Option<Box<Reader>>,
    bitmap:Option<ID2D1Bitmap1>,
}

impl Attachments {
    pub fn empty(&self) -> bool { self.items.is_empty() && self.incoming.is_none() }

    fn budget(&self) -> usize { MAX_BYTES-self.items.iter().map(Item::bytes).sum::<usize>() }

    fn add(&mut self,items:Vec<Item>) -> Checked<()> {
        if items.is_empty() { return Err("未读取到附件".into()) }
        if self.items.len()+items.len()>MAX_ITEMS || items.iter().map(Item::bytes).sum::<usize>()>self.budget() { return Err(LIMIT.into()) }
        self.close();
        self.current=self.items.len();
        self.items.extend(items);
        Ok(())
    }

    fn load(&mut self,hwnd:HWND,count:usize,read:impl FnOnce(usize)->Checked<Vec<Item>>+Send+'static) -> Checked<()> {
        if self.incoming.is_some() { return Err("正在读取上一批附件".into()) }
        if count+self.items.len()>MAX_ITEMS { return Err(LIMIT.into()) }
        let handle=hwnd.0 as usize;
        let budget=self.budget();
        let (tx,rx)=mpsc::channel();
        std::thread::spawn(move || {
            if tx.send(read(budget)).is_ok() {
                unsafe { let _=PostMessageW(Some(HWND(handle as _)),ATTACHED,WPARAM(0),LPARAM(0)); }
            }
        });
        self.incoming=Some(rx);
        Ok(())
    }

    pub fn prepare(&self,draft:&str) -> Checked<(Prompt,String)> {
        if self.incoming.is_some() { return Err("正在读取附件，请稍后发送".into()) }
        let mut prompt=Prompt::from("");
        let mut summary=draft.to_string();
        let mut rest=draft;
        let mut used=vec![false;self.items.len()];
        // 只扫描输入框里的标记，不再次解释粘贴内容里的标记。
        while let Some(at)=rest.find(PREFIX) {
            prompt.text.push_str(&rest[..at]);
            rest=&rest[at..];
            let Some((index,Item::Paste(marker,text)))=self.items.iter().enumerate().find(|(_,item)|
                matches!(item,Item::Paste(m,_) if rest.starts_with(m))) else { return Err("粘贴摘要无效，请删除后重新粘贴".into()) };
            if used[index] { return Err("粘贴摘要重复，请删除多余的摘要".into()) }
            used[index]=true;
            prompt.text.push_str(text);
            rest=&rest[marker.len()..];
        }
        prompt.text.push_str(rest);
        for (i,item) in self.items.iter().enumerate() {
            match item {
                Item::Paste(_,_) if !used[i]=>return Err("摘要已被改动，请撤销或移除对应粘贴项".into()),
                Item::Paste(..)=>continue,
                Item::File(name,text)=>{
                    prompt.text.push_str(&format!("\n\n〔文件 · {name}〕\n"));
                    prompt.text.push_str(text);
                }
                Item::Image(_,p)=>prompt.images.push(p.url.clone()),
            }
            if !summary.is_empty() { summary.push('\n'); }
            summary.push_str(&format!("〔{}〕",item.label()));
        }
        if prompt.text.chars().count()>MAX_TEXT { return Err("合计超过 1048576 字，请分次发送".into()) }
        if prompt.text.trim().is_empty() && prompt.images.is_empty() { return Err("请输入内容或添加附件".into()) }
        Ok((prompt,summary))
    }
}

impl App {
    pub(super) fn poll_files(&mut self) {
        let Some(rx)=&self.files.incoming else { return };
        let result=match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty)=>return,
            Err(_)=>Err("读取附件失败".into()),
            Ok(r)=>r,
        };
        self.files.incoming=None;
        self.info=result.and_then(|items|self.files.add(items)).err().unwrap_or_default();
    }

    fn can_attach(&self) -> Checked<()> {
        if self.chat.menu || self.chat.tasks.answering() || self.chat.loading { return Err("请先返回对话再添加附件".into()) }
        Ok(())
    }

    pub(super) fn attach(&mut self,hwnd:HWND,paths:Vec<PathBuf>) -> Checked<()> {
        self.can_attach()?;
        self.files.load(hwnd,paths.len(),move |budget|read_files(paths,budget))
    }

    pub(super) fn paste_text(&mut self,text:String) -> Checked<()> {
        static NEXT:AtomicUsize=AtomicUsize::new(1);
        self.can_attach()?;
        let replacing=self.draft.selection();
        let chars=text.chars().count();
        if chars>MAX_TEXT { return Err("粘贴内容超过 1048576 字，请分段粘贴".into()) }
        let lines=text.lines().count();
        if chars<=1000 && lines<=5 {
            self.draft.insert(&text.replace("\r\n","\n").replace('\n',"\r\n"));
        } else {
            let marker=format!("{PREFIX}{} · {lines} 行 · {chars} 字⟧",NEXT.fetch_add(1,Ordering::Relaxed));
            self.files.add(vec![Item::Paste(marker.clone(),text)])?;
            self.draft.insert(&marker);
        }
        if replacing.0!=replacing.1 { self.sync_blocks(); }
        Ok(())
    }

    pub(super) fn delete_marker(&mut self,back:bool) -> bool {
        if !self.files.items.iter().any(|v|matches!(v,Item::Paste(..))) { return false }
        let (a,b)=self.draft.selection();
        let draft=self.draft.text();
        let (mut left,mut right)=(a,b);
        let (mut last,mut units)=(0,0);
        let mut matched=false;
        for (at,_) in draft.match_indices(PREFIX) {
            units+=draft[last..at].encode_utf16().count() as u32;
            last=at;
            if units>b { break }
            let Some(Item::Paste(marker,_))=self.files.items.iter().find(|item|
                matches!(item,Item::Paste(m,_) if draft[at..].starts_with(m))) else { continue };
            let end=units+marker.encode_utf16().count() as u32;
            if a<b && b>units && a<end || a==b && (if back { units<a && a<=end } else { units<=a && a<end }) {
                left=left.min(units);
                right=right.max(end);
                matched=true;
            }
        }
        if matched {
            self.draft.select(left,right);
            self.draft.insert("");
            self.sync_blocks();
        }
        matched
    }

    // 系统 EDIT 只有一级撤销。整块删除时暂存被移走的原文，撤销/重做时按标记同步。
    pub(super) fn sync_blocks(&mut self) {
        let files=&mut self.files;
        if files.undo.is_empty() && !files.items.iter().any(|v|matches!(v,Item::Paste(..))) { return }
        let draft=self.draft.text();
        let present=|item:&Item|match item { Item::Paste(m,_)=>draft.contains(m),_=>true };
        let mut removed=Vec::new();
        let mut i=0;
        while i<files.items.len() {
            if present(&files.items[i]) { i+=1; }
            else { removed.push(files.items.remove(i)); }
        }
        let mut changed=!removed.is_empty();
        for item in std::mem::take(&mut files.undo).into_iter().filter(present) {
            changed=true;
            let _=files.add(vec![item]);
        }
        files.undo=removed;
        if changed {
            files.close();
            files.current=files.current.min(files.items.len().saturating_sub(1));
        }
    }

    fn remove_file(&mut self,i:usize) {
        self.files.close();
        let item=self.files.items.remove(i);
        if let Item::Paste(marker,_)=&item {
            let draft=self.draft.text();
            if let Some(pos)=draft.find(marker) {
                let start=draft[..pos].encode_utf16().count() as u32;
                self.draft.select(start,start+marker.encode_utf16().count() as u32);
                self.draft.insert("");
                self.files.undo=vec![item];
            }
        }
        self.files.current=i.min(self.files.items.len().saturating_sub(1));
    }
}
