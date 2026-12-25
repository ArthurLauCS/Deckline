//! 每份草稿独立保存附件快照。只有发送时才把粘贴摘要换回原文。
use super::*;
use crate::{codex::Prompt,language::tr};
use std::{io::Read,sync::atomic::{AtomicUsize,Ordering}};
pub(crate) mod picture;
pub(super) mod clipboard;
pub(super) mod drop_target;
mod preview;
#[cfg(test)]
mod tests;

type Checked<T> = std::result::Result<T,String>;
const MAX_BYTES:usize=48*1024*1024;
const MAX_TEXT:usize=1<<20;
const MAX_ITEMS:usize=32;
static NEXT:AtomicUsize=AtomicUsize::new(1);
/// 长粘贴在输入框里的占位。换过语言后，草稿里可能还留着另一种。
const PREFIXES:[&str;2]=["⟦粘贴 #","⟦Pasted #"];
pub(super) fn pasted(text:&str)->bool { PREFIXES.iter().any(|p|text.contains(p)) }
/// 占位在正文里的位置，从前往后。
fn marks(text:&str)->Vec<usize> {
    let mut all=PREFIXES.iter().flat_map(|p|text.match_indices(p)).map(|m|m.0).collect::<Vec<_>>();
    all.sort_unstable();
    all
}
/// 发给 AI 的正文里，附件前面的那一行。
#[cfg_attr(test,allow(dead_code))]
pub(super) fn attached(text:&str)->bool { ["〔请按技能 ","〔文件 · ","〔Use the skill ","〔File · "].iter().any(|p|text.contains(p)) }
fn limit()->&'static str { crate::language::tr("一条消息最多 32 项，附件合计最多 48 MB","Up to 32 items and 48 MB per message") }

enum Item {
    Skill(String,String),
    Paste(String,String),
    File(String,String),
    Image(String,picture::Picture),
}

impl Item {
    fn bytes(&self) -> usize {
        match self {
            Self::Paste(_,s)|Self::File(_,s)|Self::Skill(_,s)=>s.len(),
            Self::Image(_,p)=>(p.width*p.height*4) as usize+p.url.len(),
        }
    }

    /// 文件名在前、类型与尺寸在后，窄栏省略时先丢次要信息。
    fn parts(&self) -> (String,String) {
        use crate::language::tr;
        match self {
            Self::Paste(marker,_)=>(marker.clone(),tr("粘贴","Paste").into()),
            Self::File(name,_)=>(name.clone(),tr("文件正文","File").into()),
            Self::Skill(name,_)=>(name.clone(),tr("技能","Skill").into()),
            Self::Image(name,p)=>(name.clone(),format!("{} {}×{}",tr("图片","Image"),p.original.0,p.original.1)),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Paste(marker,_)=>marker.clone(),
            Self::File(name,_)=>format!("{} · {name}",crate::language::tr("文件正文","File")),
            Self::Skill(name,_)=>format!("{} · {name}",crate::language::tr("技能","Skill")),
            Self::Image(name,p)=>format!("{} · {}×{} · {name}",crate::language::tr("图片","Image"),p.original.0,p.original.1),
        }
    }
}

fn decode(name:String,data:Vec<u8>) -> Checked<Item> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") || data.starts_with(&[255,216,255]) || data.starts_with(b"BM") && data.get(6..10)==Some(&[0;4])
        || data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") || data.starts_with(b"RIFF") && data.get(8..12)==Some(b"WEBP") {
        return picture::load(&data).map(|p| Item::Image(name,p))
    }
    let invalid=crate::language::tr("仅支持静态图片、UTF-8 或带 BOM 的 UTF-16 文本","Use a still image, UTF-8, or UTF-16 text with a BOM");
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
    if text.chars().count()>MAX_TEXT { return Err(crate::language::tr("正文超过 1048576 字，请分段添加","Over 1,048,576 characters. Split the file.").into()) }
    Ok(Item::File(name,text))
}

fn read_files(paths:Vec<PathBuf>,mut budget:usize) -> Checked<Vec<Item>> {
    let mut items=Vec::new();
    for path in paths {
        let name=path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if !path.is_file() { return Err(format!("{} · {name}",crate::language::tr("请选择普通文件","Select a regular file"))) }
        let mut data=Vec::new();
        std::fs::File::open(&path).and_then(|f| f.take(budget as u64+1).read_to_end(&mut data))
            .map_err(|e|format!("{name} · {} · {e}",crate::language::tr("读取失败","Read failed")))?;
        if data.len()>budget { return Err(limit().into()) }
        let item=decode(name.clone(),data).map_err(|e|format!("{e} · {name}"))?;
        budget=budget.checked_sub(item.bytes()).ok_or(limit())?;
        items.push(item);
    }
    Ok(items)
}

struct PendingSkill {
    path:PathBuf,
    manual_dir:Option<PathBuf>,
}

#[derive(Default)]
pub(super) struct Attachments {
    items:Vec<Item>,
    undo:Vec<Item>,
    current:usize,
    incoming:Option<Receiver<Checked<Vec<Item>>>>,
    pending_skill:Option<PendingSkill>,
    skipped:Option<Receiver<usize>>,
    pub(super) reader:Option<Box<Reader>>,
    bitmap:Option<ID2D1Bitmap1>,
    thumbnail:Option<(usize,Option<ID2D1Bitmap1>)>,
    decoding:Option<(usize,picture::Preview)>,
    image_open:bool,
    pub(super) queue_preview:bool,
}

impl Attachments {
    /// 测试用：模拟附件仍在读取。返回的发送端存活期间，草稿快照暂时无法保存。
    #[cfg(test)]
    pub(super) fn loading_for_test(&mut self)->Box<dyn std::any::Any> {
        let (tx,rx)=std::sync::mpsc::channel::<Checked<Vec<Item>>>();
        self.incoming=Some(rx);
        Box::new(tx)
    }

    // 只保存已经读进这份草稿的内容，恢复时不根据旧路径重新读文件。
    pub(super) fn snapshot(&self)->Option<String> {
        use crate::json::quote;
        if self.incoming.is_some() { return None }
        let items=self.items.iter().map(|item| {
            let (kind,name,value)=match item {
                Item::Paste(m,text)=>(0,m,text.as_str()),
                Item::File(name,text)=>(1,name,text.as_str()),
                Item::Skill(name,text)=>(3,name,text.as_str()),
                Item::Image(name,p)=>return format!("[2,{},{},{},{}]",quote(name),quote(&p.url),p.original.0,p.original.1),
            };
            format!("[{kind},{},{}]",quote(name),quote(value))
        }).collect::<Vec<_>>();
        Some(format!("[{}]",items.join(",")))
    }

    pub(super) fn restore(data:&crate::json::Json)->Option<Self> {
        let mut files=Self::default();
        for v in data.arr() { files.restore_item(v)?; }
        Some(files)
    }

    pub(super) fn restore_item(&mut self,v:&crate::json::Json)->Option<()> {
            if let [kind,name,url,w,h]=v.arr() && kind.u64()==2 {
                let pic=picture::saved(url.str()?,w.u64().try_into().ok()?,h.u64().try_into().ok()?)?;
                return self.add(vec![Item::Image(name.str()?.into(),pic)]).ok()
            }
            let [kind,k,t]=v.arr() else { return None };
            let (name,value)=(k.str()?,t.str()?);
            let item=match kind.u64() {
                0=>{
                    let n=PREFIXES.iter().find_map(|p|name.strip_prefix(p))?.split_whitespace().next()?.parse::<usize>().ok()?;
                    NEXT.fetch_max(n.checked_add(1)?,Ordering::Relaxed);
                    Item::Paste(name.into(),value.into())
                }
                1=>Item::File(name.into(),value.into()),
                3=>Item::Skill(name.into(),value.into()),
                _=>return None,
            };
            self.add(vec![item]).ok()
    }
    pub(super) fn count(&self)->usize { self.items.len() }
    pub fn empty(&self) -> bool { self.items.is_empty() && self.incoming.is_none() }

    /// 还有文件在后台读。
    pub(super) fn reading(&self)->bool { self.incoming.is_some() }

    pub(super) fn relay_text_only(&self)->bool {
        self.incoming.is_none() && self.items.iter().all(|i|matches!(i,Item::Skill(..)|Item::Paste(..)))
            && self.items.iter().map(Item::bytes).sum::<usize>()<=chat::MAX_HANDOFF
    }

    fn budget(&self) -> usize { MAX_BYTES-self.items.iter().map(Item::bytes).sum::<usize>() }

    fn add(&mut self,items:Vec<Item>) -> Checked<()> {
        if items.is_empty() { return Err(crate::language::tr("未读取到附件","No attachments read").into()) }
        if self.items.len()+items.len()>MAX_ITEMS || items.iter().map(Item::bytes).sum::<usize>()>self.budget() { return Err(limit().into()) }
        self.close();
        self.current=self.items.len();
        self.items.extend(items);
        Ok(())
    }

    fn load(&mut self,hwnd:HWND,count:usize,read:impl FnOnce(usize)->Checked<Vec<Item>>+Send+'static) -> Checked<()> {
        if self.incoming.is_some() { return Err(crate::language::tr("正在读取上一批附件","Still loading the previous files").into()) }
        if count+self.items.len()>MAX_ITEMS { return Err(limit().into()) }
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
        if self.incoming.is_some() { return Err(crate::language::tr("正在读取附件，请稍后发送","Wait for attachments before sending").into()) }
        let mut prompt=Prompt::from("");
        let mut rest=draft;
        let mut used=vec![false;self.items.len()];
        // 只扫描输入框里的标记，不再次解释粘贴内容里的标记。
        while let Some(&at)=marks(rest).first() {
            prompt.text.push_str(&rest[..at]);
            rest=&rest[at..];
            let Some((index,Item::Paste(marker,text)))=self.items.iter().enumerate().find(|(_,item)|
                matches!(item,Item::Paste(m,_) if rest.starts_with(m))) else { return Err(crate::language::tr("粘贴摘要无效，请删除后重新粘贴","Invalid marker. Remove and paste again.").into()) };
            if used[index] { return Err(crate::language::tr("粘贴摘要重复，请删除多余的摘要","Remove duplicate paste markers").into()) }
            used[index]=true;
            prompt.text.push_str(text);
            rest=&rest[marker.len()..];
        }
        prompt.text.push_str(rest);
        // 已发送的提问保留粘贴原文，文件和技能仍只显示名称。
        let mut summary=prompt.text.clone();
        for (i,item) in self.items.iter().enumerate() {
            match item {
                Item::Paste(_,_) if !used[i]=>return Err(crate::language::tr("摘要已被改动，请撤销或移除对应粘贴项","Marker changed. Undo or remove the pasted item.").into()),
                Item::Paste(..)=>continue,
                Item::Skill(name,text)=>{
                    prompt.text.push_str(&format!("\n\n{}{name}{}\n",tr("〔请按技能 ","〔Use the skill "),tr(" 处理本次请求〕"," for this request〕")));
                    prompt.text.push_str(text);
                }
                Item::File(name,text)=>{
                    prompt.text.push_str(&format!("\n\n{}{name}〕\n",tr("〔文件 · ","〔File · ")));
                    prompt.text.push_str(text);
                }
                Item::Image(_,p)=>prompt.images.push(p.url.clone()),
            }
            if !summary.is_empty() { summary.push('\n'); }
            summary.push_str(&format!("〔{}〕",item.label()));
        }
        if prompt.text.chars().count()>MAX_TEXT { return Err(crate::language::tr("合计超过 1048576 字，请分次发送","Over 1,048,576 characters. Send in parts.").into()) }
        if prompt.text.trim().is_empty() && prompt.images.is_empty() { return Err(crate::language::tr("请输入内容或添加附件","Enter a message or add an attachment").into()) }
        Ok((prompt,summary))
    }
}

impl Attachments {
    pub(super) fn collect_ready(&mut self)->Option<String> {
        let rx=self.incoming.as_ref()?;
        let result=match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty)=>return None,
            Err(_)=>Err(crate::language::tr("读取附件失败","Could not read attachment").into()),
            Ok(r)=>r,
        };
        self.incoming=None;
        let added=result.and_then(|items|self.add(items));
        if let Some(skill)=self.pending_skill.take() && added.is_ok() {
            workspace::skills::used(&skill.path,skill.manual_dir.as_deref());
        }
        let skipped=self.skipped.take().and_then(|rx|rx.try_recv().ok()).unwrap_or(0);
        Some(added.err().unwrap_or_else(||if skipped>0 {
            format!("{} · {skipped}",crate::language::tr("已跳过不支持或超限的附件","Unsupported or oversized files skipped"))
        } else { String::new() }))
    }
}

impl App {
    pub(super) fn poll_files(&mut self) {
        if let Some(info)=self.files.collect_ready() { self.info=info; }
        for chat in std::iter::once(&mut self.chat).chain(&mut self.sessions.others) {
            if let Some(error)=chat.files.collect_ready().filter(|s|!s.is_empty()) { chat.status=error; }
            for (_,files) in &mut chat.spare {
                if let Some(error)=files.collect_ready().filter(|s|!s.is_empty()) { chat.status=error; }
            }
        }
    }

    fn can_attach(&self) -> Checked<()> {
        if self.cli_visible() || self.chat.menu || self.chat.tasks.answering() || self.chat.loading { return Err(crate::language::tr("请先返回对话再添加附件","Return to the chat to add files").into()) }
        Ok(())
    }

    pub(super) fn attach(&mut self,hwnd:HWND,paths:Vec<PathBuf>) -> Checked<()> {
        self.can_attach()?;
        let (tx,rx)=mpsc::channel();
        let available=MAX_ITEMS-self.files.items.len();
        self.files.load(hwnd,1,move |mut budget|{
            let count=paths.len();
            if count==1 { return read_files(paths,budget) }
            let mut items=Vec::new();
            for path in paths {
                if items.len()==available { break }
                if let Ok(mut part)=read_files(vec![path],budget) && let Some(item)=part.pop() {
                    budget-=item.bytes();
                    items.push(item);
                }
            }
            let _=tx.send(count-items.len());
            if items.is_empty() { return Err(crate::language::tr("没有可用的附件，请检查格式和大小","No usable files. Check formats and sizes.").into()) }
            Ok(items)
        })?;
        self.files.skipped=Some(rx);
        Ok(())
    }

    pub(super) fn attach_skill(&mut self,hwnd:HWND,paths:Vec<PathBuf>,manual:bool)->Checked<()> {
        self.can_attach()?;
        let [path]=paths.as_slice() else { return Err(crate::language::tr("请一次选择一份技能说明","Select one skill at a time").into()) };
        if !path.file_name().is_some_and(|s|s.eq_ignore_ascii_case("SKILL.md")) {
            return Err(crate::language::tr("请打开技能目录，选择其中的 SKILL.md","Select SKILL.md in the skill folder").into())
        }
        let name=path.parent().and_then(|p|p.file_name()).unwrap_or_default().to_string_lossy().into_owned();
        let record=(!self.chat.temporary).then(||PendingSkill {
            path:path.clone(),manual_dir:manual.then(||self.directory.clone()),
        });
        self.files.load(hwnd,1,move |budget|{
            match read_files(paths,budget)?.pop() {
                Some(Item::File(_,text)) if !text.trim().is_empty()=>Ok(vec![Item::Skill(name,text)]),
                _=>Err(crate::language::tr("技能文件为空或不是文本","Skill file is empty or not text").into()),
            }
        })?;
        self.files.pending_skill=record;
        Ok(())
    }

    pub(super) fn paste_text(&mut self,text:String) -> Checked<()> {
        self.can_attach()?;
        let replacing=self.draft.selection();
        let chars=text.chars().count();
        if chars>MAX_TEXT { return Err(crate::language::tr("粘贴内容超过 1048576 字，请分段粘贴","Over 1,048,576 characters. Paste in parts.").into()) }
        let lines=text.lines().count();
        if chars<=1000 && lines<=5 {
            self.draft.insert(&text.replace("\r\n","\n").replace('\n',"\r\n"));
        } else {
            let marker=format!("{}{} · {lines} {} · {chars} {}⟧",tr(PREFIXES[0],PREFIXES[1]),NEXT.fetch_add(1,Ordering::Relaxed),crate::language::many(lines,"行","line","lines"),tr("字","chars"));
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
        for at in marks(&draft) {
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

    // 大段粘贴的撤销只记录标记，附件区保留原文。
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
        for item in std::mem::take(&mut files.undo) {
            if present(&item) {
                changed=true;
                let _=files.add(vec![item]);
            } else { removed.push(item); }
        }
        removed.truncate(MAX_ITEMS);
        let mut remaining=MAX_BYTES;
        removed.retain(|item|remaining.checked_sub(item.bytes()).is_some_and(|n|{ remaining=n; true }));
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
                self.files.undo.insert(0,item);
            }
        }
        self.files.current=i.min(self.files.items.len().saturating_sub(1));
    }
}
