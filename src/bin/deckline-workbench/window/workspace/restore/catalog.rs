//! 会话列表里已关闭的主会话。关闭标签页只把会话收进这里，侧栏随时可重新打开续聊；
//! 归档只改标记；删除只移出这里与工作台自己的标记，绝不删除 Codex / Claude / Gemini 的原始会话文件。
//! 目录本身只是轻量索引，随工作现场保存；每条会话的完整记录单独加密写成
//! 一个固定文件，同一会话反复关闭、重开都覆盖写这一个文件，删除时一并移除，重新打开时才读取。
//! 正文不计入工作现场，但索引本身仍随工作现场保存、计入其 128 MB 上限；侧栏重画只复制索引，不读整条记录。
use super::*;

/// 关闭时为每条会话保存的图片与本轮差异额度。超出时保留文字，与工作现场的裁剪方式一致。
const ROW_BUDGET:usize=2*1024*1024;

#[derive(Clone,Debug)]
pub(in crate::window) struct Entry {
    /// 本次运行内的列表身份，只用于侧栏定位，不落盘。
    pub key:u64,
    /// 所属工作区身份。
    pub space:PathBuf,
    pub side:usize,
    pub agent:String,
    pub id:String,
    pub number:u32,
    pub title:String,
    /// 用户最近一次说的话。
    pub last:String,
    /// 权限的稳定值，显示时再翻译。
    pub mode:String,
    pub activity:u64,
    pub marks:chat::Marks,
    pub draft:bool,
    pub unread:bool,
    /// 协作成员：(栏位, 编号, AI, 任务号)，与发起会话的协作记录一致。
    pub peers:Vec<(usize,u32,String,String)>,
    /// 整条记录的加密文件名。为空时记录在内存里。
    file:String,
}

thread_local! {
    static CATALOG:RefCell<BTreeMap<String,Entry>>=const { RefCell::new(BTreeMap::new()) };
    /// 没有本机记录目录或旧存档内嵌的整条记录。按目录身份存放，随工作现场保存。
    static INLINE:RefCell<BTreeMap<String,String>>=const { RefCell::new(BTreeMap::new()) };
    /// 已关闭会话的整条记录目录：%LOCALAPPDATA%\Deckline\Workbench\closed。
    static FOLDER:RefCell<Option<PathBuf>>=const { RefCell::new(None) };
    /// 已删除会话的身份。随单独落盘的目录索引保存，重启时较新的索引据此剔除旧现场里的同一会话。
    static GONE:RefCell<Vec<String>>=const { RefCell::new(Vec::new()) };
    /// 本次运行从列表重新打开、尚未再次关闭或删除的会话。随单独落盘的目录索引一并保存：
    /// 重开 A 后又关掉 B、工作现场还没写盘就退出时，重启按较新的索引恢复，旧现场里没有 A 的页签，A 仍回到列表，不会凭空消失。
    static OPEN:RefCell<BTreeMap<String,Entry>>=const { RefCell::new(BTreeMap::new()) };
    /// 较新索引里记下的重开会话，等旧现场的页签核对完再决定是否放回列表。
    static STASH:RefCell<Vec<(String,Entry,Option<String>)>>=const { RefCell::new(Vec::new()) };
    /// 测试用：模拟目录索引写盘失败。
    #[cfg(test)]
    static FAIL:std::cell::Cell<bool>=const { std::cell::Cell::new(false) };
}

/// 目录索引单独落盘的文件名。
const INDEX:&str="index.bin";

// 快照记录已知的索引版本，只有成功落盘的目录变化才推进版本。
// 普通重画和保存不会改变它，否则同一份草稿会反复加密、写盘。
thread_local! { static REVISION:std::cell::Cell<u64>=const { std::cell::Cell::new(0) }; }
pub(super) fn observe_stamp(value:u64) { REVISION.set(REVISION.get().max(value)); }
pub(super) fn stamp()->u64 { REVISION.get() }

fn next_stamp()->u64 {
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0,|d|d.as_micros() as u64);
    now.max(stamp().saturating_add(1))
}

/// 先写临时文件并同步到磁盘，再替换目标文件。失败时清掉临时文件。
fn write_atomic(target:&Path,bytes:&[u8])->io::Result<()> {
    let name=target.file_name().and_then(|n|n.to_str()).ok_or(INVALID)?;
    let tmp=target.with_file_name(format!("{}.tmp",name.trim_end_matches(".bin")));
    let written=(||{
        use io::Write;
        let mut f=fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp,target)
    })();
    if written.is_err() { let _=fs::remove_file(&tmp); }
    written
}

/// 关闭、删除时同步写下目录索引，写盘成功后才移除页签或正文。
/// 没有本机目录时目录随工作现场保存，这里不写。
fn persist()->io::Result<()> {
    #[cfg(test)]
    if FAIL.get() { return Err(io::Error::other("index write failed")) }
    let Some(dir)=FOLDER.with_borrow(Clone::clone) else { return Ok(()) };
    let rows=save().join(",");
    let open=OPEN.with_borrow(|m|INLINE.with_borrow(|inline|m.iter().map(|(t,e)|format_entry(t,e,inline)).collect::<Vec<_>>().join(",")));
    let gone=GONE.with_borrow(|g|g.iter().map(|s|quote(s)).collect::<Vec<_>>().join(","));
    let revision=next_stamp();
    let text=format!(r#"{{"stamp":{},"gone":[{gone}],"catalog":[{rows}],"open":[{open}]}}"#,revision);
    if text.len()>LIMIT { return Err(too_large()) }
    fs::create_dir_all(&dir)?;
    write_atomic(&dir.join(INDEX),&protect(text.as_bytes(),true)?)?;
    observe_stamp(revision);
    Ok(())
}

/// 读出单独落盘的目录索引。没有或读不出时返回 None，沿用工作现场里的目录。
pub(in crate::window) fn read_index()->Option<Json> {
    let dir=FOLDER.with_borrow(Clone::clone)?;
    let f=fs::File::open(dir.join(INDEX)).ok()?;
    let mut bytes=Vec::new();
    f.take((LIMIT+65537) as u64).read_to_end(&mut bytes).ok()?;
    let text=String::from_utf8(protect(&bytes,false).ok()?).ok()?;
    let index=Json::parse(&text).filter(|j|matches!(j,Json::Obj(_)))?;
    observe_stamp(index.get("stamp").u64());
    Some(index)
}

/// 装入较新的单独目录索引。
pub(in crate::window) fn load_index(index:&Json) {
    GONE.with_borrow_mut(|g|*g=index.get("gone").arr().iter().filter_map(|v|v.str().map(str::to_owned)).collect());
    load(index.get("catalog"));
    STASH.with_borrow_mut(|s|*s=index.get("open").arr().iter().filter_map(parse).collect());
}

/// 较新索引记下的重开会话，旧现场里没有它的页签时放回列表；页签还在的不重复列出。
pub(in crate::window) fn settle_open(present:&std::collections::BTreeSet<String>) {
    for (t,entry,inline) in STASH.with_borrow_mut(std::mem::take) {
        if present.contains(&t) || GONE.with_borrow(|g|g.contains(&t)) || CATALOG.with_borrow(|m|m.contains_key(&t)) { continue }
        if let Some(row)=inline { INLINE.with_borrow_mut(|i|i.insert(t.clone(),row)); }
        CATALOG.with_borrow_mut(|m|m.insert(t,entry));
    }
}

/// 没有服务编号的 Gemini 本地问答的固定本地编号，按问答原文算出。旧现场的页签即使还没记下本地编号，
/// 重启时也能与关闭、删除时写进索引的同一条对上，不会重复出现或把已删除的带回来。
pub(in crate::window) fn local_id<'a>(turns:impl Iterator<Item=(&'a str,&'a str)>)->String {
    let mut h=[0xcbf29ce484222325u64,0x84222325cbf29ce4u64];
    let mut n=0u32;
    for (q,a) in turns {
        n=n.wrapping_add(1);
        for (i,part) in [q,"\u{1}",a,"\u{2}"].into_iter().enumerate() {
            for b in part.bytes() {
                for (k,v) in h.iter_mut().enumerate() { *v=(*v^u64::from(b)^(k as u64*0x9e)).wrapping_mul(0x100000001b3); }
            }
            h[i%2]=h[i%2].rotate_left(7);
        }
    }
    format!("local-{:016x}{:016x}{n:08x}",h[0],h[1])
}

/// 保存的 Gemini 存档里的问答原文。
pub(in crate::window) fn local_id_of(gemini:&Json)->String {
    local_id(gemini.get("turns").arr().iter().filter_map(|t|match t.arr() { [q,a,..]=>Some((q.str()?,a.str()?)), _=>None }))
}

/// 工作现场里一条会话的目录身份。本地 Gemini 问答没记下本地编号时按问答原文算出。
pub(in crate::window) fn row_tag(space:&Path,v:&Json)->Option<String> {
    let gemini=matches!(v.get("gemini"),Json::Obj(_));
    let inner=value(v.get("gemini"),"id");
    let local;
    let id=if !gemini { value(v,"id") } else if !inner.is_empty() { inner } else if !value(v,"localId").is_empty() { value(v,"localId") }
        else if v.get("gemini").get("turns").arr().is_empty() { "" } else { local=local_id_of(v.get("gemini")); &local };
    if id.is_empty() { return None }
    let agent=if gemini { "Gemini" } else if v.get("claude").bool() { "Claude" } else { "Codex" };
    Some(tag(space,agent,id))
}

/// 旧现场里的这条会话已被较新的目录收起或删除：重启时不再按旧现场装回页签。
pub(in crate::window) fn superseded(space:&Path,v:&Json)->bool {
    let Some(t)=row_tag(space,v) else { return false };
    CATALOG.with_borrow(|m|m.contains_key(&t)) || GONE.with_borrow(|g|g.contains(&t))
}

/// 目录身份对应的轮次标记的键。标记不分工作区，只记哪一家的哪一条。
pub(super) fn note_tag(t:&str)->Option<String> {
    let mut parts=t.rsplitn(3,'|');
    let (id,agent)=(parts.next()?,parts.next()?);
    Some(session_tag(agent,id))
}

/// 较新索引里已删除的会话，旧现场带进来的工作台标记一并剔除，历史入口不再显示删除前的旧名。
pub(in crate::window) fn purge_gone() {
    for t in GONE.with_borrow(Clone::clone) {
        CLOSED.with_borrow_mut(|m|m.remove(&t));
        if let Some(note)=note_tag(&t) { NOTES.with_borrow_mut(|m|m.remove(&note)); }
    }
}

#[cfg(test)]
pub(in crate::window) fn fail_index_for_test(fail:bool) { FAIL.set(fail); }

/// 列表里这条会话的最新标记。不在列表里时为 None。
pub(in crate::window) fn marks(space:&Path,agent:&str,id:&str)->Option<chat::Marks> {
    if id.is_empty() { return None }
    CATALOG.with_borrow(|m|m.get(&tag(space,agent,id)).map(|e|e.marks.clone()))
}

pub(in crate::window) fn now()->u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0,|d|d.as_secs())
}

/// 三家会话在本机的编号：Gemini 取会话编号，Claude 取项目会话编号，Codex 取线程编号。
/// 没有服务编号的 Gemini 本地问答用工作台给的本地编号，关闭、撤销、重开与删除都认同一个编号。
pub(in crate::window) fn session_id(c:&chat::Chat)->String {
    if let Some(g)=&c.gemini { return if g.id().is_empty() { c.local_id.clone() } else { g.id().into() } }
    c.project().map_or_else(||c.id.clone(),|p|p.id.clone())
}

fn tag(space:&Path,agent:&str,id:&str)->String { identity(space,agent,id) }

pub(in crate::window) fn reset() {
    REVISION.set(0);
    CATALOG.with_borrow_mut(|m|m.clear());
    INLINE.with_borrow_mut(|m|m.clear());
    GONE.with_borrow_mut(|g|g.clear());
    OPEN.with_borrow_mut(|m|m.clear());
    STASH.with_borrow_mut(Vec::clear);
}

/// 启动时指定整条记录的保存目录。没有目录时整条记录留在内存并随工作现场保存。
pub(in crate::window) fn set_folder(dir:Option<PathBuf>) { FOLDER.set(dir.filter(|d|d.is_absolute())); }

fn new_file()->String {
    let nanos=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0,|d|d.as_nanos());
    format!("{nanos:032x}{:08x}.bin",next_key() as u32)
}

fn valid_file(name:&str)->bool { name.len()==44 && name.ends_with(".bin") && name[..40].bytes().all(|b|b.is_ascii_hexdigit()) }

/// 写下整条记录。有目录时加密写成单独文件，否则留在内存。
fn store_row(tag:&str,entry:&mut Entry,row:&str)->io::Result<()> {
    let Some(dir)=FOLDER.with_borrow(Clone::clone) else {
        entry.file.clear();
        INLINE.with_borrow_mut(|m|m.insert(tag.into(),row.into()));
        return Ok(())
    };
    if row.len()>LIMIT { return Err(too_large()) }
    if !valid_file(&entry.file) { entry.file=new_file(); }
    fs::create_dir_all(&dir)?;
    let bytes=protect(row.as_bytes(),true)?;
    write_atomic(&dir.join(&entry.file),&bytes)?;
    INLINE.with_borrow_mut(|m|m.remove(tag));
    Ok(())
}

/// 移除整条记录文件。文件本来就不在算成功；其他失败如实返回，调用方不报告「已删除」。
fn drop_file(file:&str)->io::Result<()> {
    if !valid_file(file) { return Ok(()) }
    let Some(dir)=FOLDER.with_borrow(Clone::clone) else { return Ok(()) };
    match fs::remove_file(dir.join(file)) {
        Err(e) if e.kind()!=io::ErrorKind::NotFound=>Err(e),
        _=>Ok(()),
    }
}

impl Entry {
    /// 整条记录的固定文件名。重新打开时交给页签记着，下次关闭覆盖写同一个文件。
    pub(in crate::window) fn file(&self)->&str { &self.file }
}

/// 读出整条记录，供重新打开。只在用户真正打开时读取一次。
pub(in crate::window) fn row(entry:&Entry)->io::Result<String> {
    let tag=tag(&entry.space,&entry.agent,&entry.id);
    if let Some(row)=INLINE.with_borrow(|m|m.get(&tag).cloned()) { return Ok(row) }
    if !valid_file(&entry.file) { return Err(INVALID.into()) }
    let dir=FOLDER.with_borrow(Clone::clone).ok_or(INVALID)?;
    read_row(&dir.join(&entry.file))
}

pub(in crate::window) fn search_source(entry:&Entry)->impl FnOnce()->Option<String>+Send+use<> {
    let inline=INLINE.with_borrow(|m|m.get(&tag(&entry.space,&entry.agent,&entry.id)).cloned());
    let file=FOLDER.with_borrow(|d|d.as_ref().filter(|_|valid_file(&entry.file)).map(|p|p.join(&entry.file)));
    move ||inline.or_else(||read_row(&file?).ok())
}

fn read_row(path:&Path)->io::Result<String> {
    let f=fs::File::open(path)?;
    if f.metadata()?.len()>(LIMIT+65536) as u64 { return Err(too_large()) }
    let mut bytes=Vec::new();
    f.take((LIMIT+65537) as u64).read_to_end(&mut bytes)?;
    let text=String::from_utf8(protect(&bytes,false)?).map_err(|_|io::Error::from(INVALID))?;
    if !text.starts_with('{') { return Err(INVALID.into()) }
    Ok(text)
}

/// 目录索引里这一条，最近一次关闭时写下的整条记录。
pub(super) fn body(listed:&Json)->Option<Json> {
    let (_,entry,inline)=parse(listed)?;
    Json::parse(&inline.map_or_else(||row(&entry).ok(),Some)?)
}

/// 关闭标签页：已发生实际对话、关闭后能按工作台记录完整重开的主会话收进目录，返回目录里的会话编号。
/// 临时会话、协作专用会话、空白页签，以及没有服务编号或原始记录不可读的 Codex/Claude 会话不收（返回 None）。
/// 记录暂时无法保存时返回错误，调用方保留页签，不丢会话。
pub(in crate::window) fn remember(a:&App,c:&chat::Chat)->io::Result<Option<String>> {
    if c.temporary || c.relay.background() || !a.conversed(c) || !a.recoverable(c) { return Ok(None) }
    let mut id=session_id(c);
    // Gemini 导入的本地问答还没有服务端编号，正文就在记录里，给它一个工作台本地编号以便找回。
    if id.is_empty() && let Some(g)=&c.gemini { id=local_id(g.texts()); }
    if id.is_empty() { return Ok(None) }
    let mut images=[ROW_BUDGET;2];
    let mut patches=ROW_BUDGET;
    let row=capture(a,c,false,&mut images,&mut patches)?;
    let reader=if c.active { &a.reader } else { &c.parked };
    // 目录记原名；改过的名字只记在标记里，清空名称即恢复原名。
    let title=c.relay.title().or_else(||reader.history.questions.first().map(|(_,s)|s.as_str())).unwrap_or(c.saved_title.as_str());
    let tag=tag(&a.space,c.agent(),&id);
    // 同一会话固定一个正文文件：目录里已有的、或重开时页签记下的，覆盖写同一个文件，不再生成新文件。
    let file=CATALOG.with_borrow(|m|m.get(&tag).map(|e|e.file.clone())).filter(|f|valid_file(f))
        .or_else(||valid_file(&c.closed_file).then(||c.closed_file.clone())).unwrap_or_default();
    let mut entry=Entry {
        key:next_key(),space:a.space.clone(),side:a.side,agent:c.agent().into(),id,number:c.number,
        title:title.chars().take(200).collect(),last:a.last_words(c).chars().take(80).collect(),mode:c.mode_key().into(),activity:if c.activity.get()==0 { now() } else { c.activity.get() },
        marks:c.marks.clone(),draft:a.has_unsent(c),unread:c.unread,peers:c.relay.recorded_peers(),file,
    };
    let id=entry.id.clone();
    let fresh=entry.file.is_empty();
    store_row(&tag,&mut entry,&row)?;
    let file=entry.file.clone();
    let previous=CATALOG.with_borrow_mut(|m|m.insert(tag.clone(),entry));
    let opened=OPEN.with_borrow_mut(|m|m.remove(&tag));
    // 正文与目录索引都写盘成功才算收进列表。索引写失败时撤回这一条，
    // 调用方保留页签并如实说明，重启后不会出现「提示已关闭却找不到」。
    if let Err(e)=persist() {
        CATALOG.with_borrow_mut(|m|match previous { Some(p)=>{ m.insert(tag.clone(),p); } None=>{ m.remove(&tag); } });
        if let Some(o)=opened { OPEN.with_borrow_mut(|m|m.insert(tag.clone(),o)); }
        if fresh && file!=c.closed_file { let _=drop_file(&file); }
        return Err(e)
    }
    GONE.with_borrow_mut(|g|g.retain(|x|*x!=tag));
    changed();
    Ok(Some(id))
}

/// 会话重新出现在页签里时移出目录，列表不会出现两条。
/// 整条记录文件名交给页签记着，下次关闭覆盖写同一个文件；异常退出时上一份工作现场仍能找回。
pub(in crate::window) fn forget_open(space:&Path,c:&mut chat::Chat) {
    let id=session_id(c);
    if id.is_empty() { return }
    let t=tag(space,c.agent(),&id);
    let Some(entry)=CATALOG.with_borrow_mut(|m|m.remove(&t)) else { return };
    if c.closed_file.is_empty() { c.closed_file=entry.file.clone(); }
    opened(t,entry);
    changed();
}

/// 会话从列表回到页签。记进「已重开」，下次写索引时一并保存；关闭时记下的旧标记换成列表最新的名称与归档状态，
/// 历史入口显示的名称与列表改名一致。
fn opened(t:String,entry:Entry) {
    CLOSED.with_borrow_mut(|m|{
        let k=&entry.marks;
        if k.name.is_empty() && !k.pinned && !k.archived { m.remove(&t); } else { m.insert(t.clone(),k.clone()); }
    });
    OPEN.with_borrow_mut(|m|m.insert(t,entry));
}

/// 侧栏列表逐条查看索引，只读显示所需的字段，不复制也不读取整条记录。
pub(in crate::window) fn each(mut f:impl FnMut(&Entry)) { CATALOG.with_borrow(|m|m.values().for_each(&mut f)); }

/// 索引副本。
#[cfg(test)]
pub(in crate::window) fn entries()->Vec<Entry> { CATALOG.with_borrow(|m|m.values().cloned().collect()) }

pub(in crate::window) fn find(key:u64)->Option<Entry> {
    CATALOG.with_borrow(|m|m.values().find(|e|e.key==key).cloned())
}

/// 从目录取出一条。打开失败时用 put_back 原样放回。
pub(in crate::window) fn take(key:u64)->Option<Entry> {
    let (t,entry)=CATALOG.with_borrow_mut(|m|{
        let tag=m.iter().find(|(_,e)|e.key==key).map(|(t,_)|t.clone())?;
        m.remove(&tag).map(|e|(tag,e))
    })?;
    opened(t,entry.clone());
    changed();
    Some(entry)
}

/// 按会话身份取出一条：从历史菜单、Ctrl+Shift+T 等其他入口重开同一会话时，与列表走同一份记录。
pub(in crate::window) fn take_session(space:&Path,agent:&str,id:&str)->Option<Entry> {
    if id.is_empty() { return None }
    let t=tag(space,agent,id);
    let entry=CATALOG.with_borrow_mut(|m|m.remove(&t))?;
    opened(t,entry.clone());
    changed();
    Some(entry)
}

/// 重新打开失败时原样放回。
pub(in crate::window) fn put_back(entry:Entry) {
    let t=tag(&entry.space,&entry.agent,&entry.id);
    OPEN.with_borrow_mut(|m|m.remove(&t));
    CATALOG.with_borrow_mut(|m|m.insert(t,entry));
    changed();
}

/// 改名、置顶、归档：只改目录里的标记。
pub(in crate::window) fn update(key:u64,f:impl FnOnce(&mut chat::Marks))->bool {
    let done=CATALOG.with_borrow_mut(|m|m.values_mut().find(|e|e.key==key).map(|e|f(&mut e.marks)).is_some());
    if done { changed(); }
    done
}

/// 删除会话：只移出工作台目录、整条记录文件与工作台自己的标记，不碰三家原始会话文件。
/// 归属登记保留：通用对话里的会话删除后仍属于通用对话，原始记录不会因此出现在主工作树的历史里。
/// extra 是页签记着、目录里已不在的固定正文文件。正文文件移除失败时目录原样保留并返回错误，不报告已删除。
/// 先把「已删除」写进单独落盘的目录索引，成功后才移除正文文件；索引写失败时目录与正文原样保留并返回错误，
/// 重启后不会冒出点开读不到正文的死条目。正文文件移除失败时把这条放回目录并重写索引，同样不报告已删除。
pub(in crate::window) fn delete(space:&Path,agent:&str,id:&str,extra:&str)->io::Result<()> {
    let t=tag(space,agent,id);
    let removed=CATALOG.with_borrow_mut(|m|m.remove(&t));
    let opened=OPEN.with_borrow_mut(|m|m.remove(&t));
    let file=removed.as_ref().map(|e|e.file.clone()).unwrap_or_default();
    let undo=|removed:Option<Entry>|{
        if let Some(e)=removed { CATALOG.with_borrow_mut(|m|m.insert(t.clone(),e)); }
        if let Some(o)=opened.clone() { OPEN.with_borrow_mut(|m|m.insert(t.clone(),o)); }
        GONE.with_borrow_mut(|g|g.retain(|x|*x!=t));
    };
    GONE.with_borrow_mut(|g|{ g.retain(|x|*x!=t); g.push(t.clone()); if g.len()>256 { g.remove(0); } });
    if let Err(e)=persist() { undo(removed); return Err(e) }
    if let Err(e)=drop_file(&file).and_then(|_|if extra!=file { drop_file(extra) } else { Ok(()) }) {
        undo(removed);
        let _=persist();
        changed();
        return Err(e)
    }
    INLINE.with_borrow_mut(|m|m.remove(&t));
    CLOSED.with_borrow_mut(|m|m.remove(&identity(space,agent,id)));
    NOTES.with_borrow_mut(|m|m.remove(&session_tag(agent,id)));
    changed();
    Ok(())
}

/// 手动移出归档：同时把最近活动记为此刻，下一次定时检查不会立刻又把它收回已归档。
pub(in crate::window) fn unarchive(key:u64)->bool {
    let done=CATALOG.with_borrow_mut(|m|m.values_mut().find(|e|e.key==key).map(|e|{ e.marks.archived=false; e.activity=now(); }).is_some());
    if done { changed(); }
    done
}

/// 旧存档内嵌的整条记录里是否还有没发出的内容。
/// 旧版目录记下的「有草稿」只看输入框与附件，升级时按整条记录重新核对，避免被自动归档误收。
fn row_unsent(row:&str)->bool {
    let Some(v)=Json::parse(row) else { return false };
    let draft=v.get("draft");
    !value(draft,"text").is_empty() || !draft.get("files").arr().is_empty() || !v.get("spare").arr().is_empty()
        || !value(&v,"btw").trim().is_empty() || v.get("unsent").get("text").str().is_some()
}

/// 自动归档期限：关闭/ 1 / 3 / 7 / 15 / 30 天。
pub(in crate::window) const PERIODS:[u8;6]=[0,1,3,7,15,30];

/// 按最近活动时刻判断是否超期。0 表示关闭；活动时刻未知（0）时不归档。
pub(in crate::window) fn expired(activity:u64,days:u8,now:u64)->bool {
    days>0 && activity>0 && now.saturating_sub(activity)>=u64::from(days)*86_400
}

/// 目录里超期的已关闭主会话自动归档。置顶和带任何未发草稿的不收；已关闭的会话不会处于运行或待审批状态。
pub(in crate::window) fn sweep(days:u8,now:u64)->usize {
    if days==0 { return 0 }
    let n=CATALOG.with_borrow_mut(|m|{
        let mut n=0;
        for e in m.values_mut() {
            if e.marks.archived || e.marks.pinned || e.draft || !expired(e.activity,days,now) { continue }
            e.marks.archived=true;
            n+=1;
        }
        n
    });
    if n>0 { changed(); }
    n
}

/// 目录索引随工作现场保存。整条记录已写成文件的只记文件名；内存里的仍内嵌。
pub(super) fn save()->Vec<String> {
    CATALOG.with_borrow(|m|INLINE.with_borrow(|inline|m.iter().map(|(t,e)|format_entry(t,e,inline)).collect()))
}

fn format_entry(t:&str,e:&Entry,inline:&BTreeMap<String,String>)->String {
    let peers=e.peers.iter().map(|(side,number,agent,id)|format!("[{side},{number},{},{}]",quote(agent),quote(id))).collect::<Vec<_>>().join(",");
    let body=match inline.get(t) { Some(row)=>format!(r#""row":{}"#,quote(row)),None=>format!(r#""file":{}"#,quote(&e.file)) };
    format!(r#"{{"space":{},"side":{},"agent":{},"id":{},"number":{},"title":{},"last":{},"mode":{},"activity":{},"name":{},"pin":{},"archive":{},"draft":{},"unread":{},"peers":[{peers}],{body}}}"#,
        path(&e.space),e.side,quote(&e.agent),quote(&e.id),e.number,quote(&e.title),quote(&e.last),quote(&e.mode),e.activity,quote(&e.marks.name),e.marks.pinned,e.marks.archived,e.draft,e.unread)
}

/// 读出一条目录记录：(目录身份, 记录, 内嵌的整条记录)。损坏或不合规的返回 None。
fn parse(v:&Json)->Option<(String,Entry,Option<String>)> {
    // 损坏的单条在解密时已换成 null，跳过即可，其余照常恢复。
    let file=value(v,"file");
    let inline=v.get("row").str().filter(|r|r.starts_with('{'));
    if !valid_file(file) && inline.is_none() { return None }
    let space=PathBuf::from(value(v,"space"));
    let agent=value(v,"agent");
    let id=value(v,"id");
    if !space.is_absolute() || id.is_empty() || !matches!(agent,"Codex"|"Claude"|"Gemini") { return None }
    let peers=v.get("peers").arr().iter().filter_map(|p|{
        let [side,number,agent,id]=p.arr() else { return None };
        Some((side.u64().min(1) as usize,number.u64() as u32,agent.str()?.to_owned(),id.str()?.to_owned()))
    }).collect();
    let entry=Entry {
        key:next_key(),space:space.clone(),side:v.get("side").u64().min(1) as usize,agent:agent.into(),id:id.into(),
        number:(v.get("number").u64().clamp(1,100_000_000)) as u32,title:value(v,"title").into(),last:value(v,"last").into(),mode:value(v,"mode").into(),
        activity:v.get("activity").u64(),
        marks:chat::Marks { name:value(v,"name").into(),pinned:v.get("pin").bool(),archived:v.get("archive").bool() },
        draft:v.get("draft").bool() || inline.is_some_and(row_unsent),unread:v.get("unread").bool(),peers,file:if valid_file(file) { file.into() } else { String::new() },
    };
    Some((tag(&space,agent,id),entry,inline.map(str::to_owned)))
}

pub(super) fn load(list:&Json) {
    let mut migrate=Vec::new();
    CATALOG.with_borrow_mut(|m|for (tag,entry,inline) in list.arr().iter().filter_map(parse) {
        if let Some(row)=inline {
            INLINE.with_borrow_mut(|i|i.insert(tag.clone(),row));
            migrate.push(tag.clone());
        }
        m.insert(tag,entry);
    });
    // 旧存档内嵌的整条记录：有目录时迁出成单独文件，工作现场随之变小；迁移失败的留在内存，下次再试。
    if FOLDER.with_borrow(Option::is_none) { return }
    for tag in migrate {
        let Some(row)=INLINE.with_borrow(|m|m.get(&tag).cloned()) else { continue };
        let Some(mut entry)=CATALOG.with_borrow_mut(|m|m.remove(&tag)) else { continue };
        // 迁移失败的留在内存，随工作现场继续内嵌，下次启动再试。
        let _=store_row(&tag,&mut entry,&row);
        CATALOG.with_borrow_mut(|m|m.insert(tag,entry));
    }
}

#[cfg(test)]
pub(in crate::window) fn insert_for_test(space:&Path,side:usize,agent:&str,id:&str,title:&str,activity:u64,row:&str)->u64 {
    let mut entry=Entry { key:next_key(),space:space.into(),side,agent:agent.into(),id:id.into(),number:90,title:title.into(),last:String::new(),mode:"完整权限".into(),
        activity,marks:Default::default(),draft:false,unread:false,peers:Vec::new(),file:String::new() };
    let key=entry.key;
    let t=tag(space,agent,id);
    store_row(&t,&mut entry,row).unwrap();
    CATALOG.with_borrow_mut(|m|m.insert(t,entry));
    key
}

#[cfg(test)]
pub(in crate::window) fn set_draft_for_test(key:u64,draft:bool) {
    CATALOG.with_borrow_mut(|m|if let Some(e)=m.values_mut().find(|e|e.key==key) { e.draft=draft; });
}

#[cfg(test)]
pub(in crate::window) fn file_for_test(key:u64)->Option<PathBuf> {
    let e=find(key)?;
    valid_file(&e.file).then(||FOLDER.with_borrow(Clone::clone)).flatten().map(|d|d.join(e.file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_round_trip_and_damaged_rows_are_skipped() {
        reset();
        let space=PathBuf::from(r"C:\repo\tree");
        let key=insert_for_test(&space,1,"Claude","id-1","标题 \"引号\"\n第二行",123,r#"{"id":"id-1","title":"a\"b\nc"}"#);
        assert!(update(key,|m|{ m.name="改名".into(); m.pinned=true; }));
        let saved=save();
        assert_eq!(saved.len(),1);
        assert!(!saved[0].contains('\n'),"每条单独加密，不能含换行");
        let list=format!(r#"[{},null,{{"space":"relative","agent":"Codex","id":"x","row":"{{}}"}},{{"space":"C:\\x","agent":"Other","id":"y","row":"{{}}"}}]"#,saved[0]);
        reset();
        load(&Json::parse(&list).unwrap());
        let all=entries();
        assert_eq!(all.len(),1,"损坏、相对路径和未知 AI 的条目跳过");
        let e=&all[0];
        assert_eq!((e.agent.as_str(),e.id.as_str(),e.side,e.title.as_str(),e.activity),("Claude","id-1",1,"标题 \"引号\"\n第二行",123));
        assert!(e.marks.pinned && e.marks.name=="改名");
        let entry=take(e.key).unwrap();
        assert_eq!(Json::parse(&row(&entry).unwrap()).unwrap().get("title").str(),Some("a\"b\nc"));
        assert!(entries().is_empty());
    }

    #[test]
    fn delete_drops_workbench_records_but_keeps_ownership() {
        reset();
        let space=PathBuf::from(r"C:\repo\tree");
        insert_for_test(&space,0,"Codex","thread-x","会话",1,"{}");
        insert_for_test(&space,0,"Codex","thread-keep","另一条",1,"{}");
        CLOSED.with_borrow_mut(|m|m.insert(identity(&space,"Codex","thread-x"),chat::Marks { name:"名".into(),..Default::default() }));
        OWNERS.with_borrow_mut(|m|m.insert(session_tag("Codex","thread-x"),key(&space)));
        NOTES.with_borrow_mut(|m|m.insert(session_tag("Codex","thread-x"),vec![(1,1,"完成".into(),String::new())]));
        delete(&space,"Codex","thread-x","").unwrap();
        assert_eq!(entries().iter().map(|e|e.id.as_str()).collect::<Vec<_>>(),["thread-keep"]);
        assert!(CLOSED.with_borrow(|m|m.is_empty()) && NOTES.with_borrow(|m|m.is_empty()));
        // 归属登记不随删除清掉，原始记录仍归原工作区，不会改归主工作树。
        assert_eq!(OWNERS.with_borrow(|m|m.get(&session_tag("Codex","thread-x")).cloned()),Some(key(&space)));
        OWNERS.with_borrow_mut(|m|m.clear());
        reset();
    }

    /// 旧版存档只按输入框记「有草稿」；切换发送方式留下的草稿在升级读入时按整条记录补记，自动归档不收。
    #[test]
    fn legacy_rows_with_drafts_in_other_send_modes_are_protected_from_auto_archive() {
        reset();
        let list=r#"[{"space":"C:\\repo\\tree","agent":"Codex","id":"t-spare","activity":1,"draft":false,"row":"{\"spare\":[[\"立即调整的草稿\"]]}"},{"space":"C:\\repo\\tree","agent":"Codex","id":"t-btw","activity":1,"draft":false,"row":"{\"btw\":\"顺便问\"}"},{"space":"C:\\repo\\tree","agent":"Codex","id":"t-plain","activity":1,"draft":false,"row":"{\"id\":\"t-plain\"}"}]"#;
        load(&Json::parse(list).unwrap());
        let drafted=|id:&str|entries().into_iter().find(|e|e.id==id).unwrap().draft;
        assert!(drafted("t-spare") && drafted("t-btw") && !drafted("t-plain"));
        assert_eq!(sweep(1,now()),1,"只收没有草稿的那条");
        assert!(entries().iter().all(|e|e.marks.archived==(e.id=="t-plain")));
        reset();
    }

    #[test]
    fn sweep_only_archives_expired_unpinned_entries_without_drafts() {
        reset();
        let now=1_800_000_000;
        let space=PathBuf::from(r"C:\repo\tree");
        let old=insert_for_test(&space,0,"Codex","old","旧",now-3*86_400,"{}");
        let pinned=insert_for_test(&space,0,"Codex","pin","置顶",now-30*86_400,"{}");
        update(pinned,|m|m.pinned=true);
        insert_for_test(&space,0,"Codex","new","新",now-60,"{}");
        let unknown=insert_for_test(&space,0,"Codex","unknown","未知",0,"{}");
        let drafted=insert_for_test(&space,0,"Codex","drafted","有草稿",now-30*86_400,"{}");
        set_draft_for_test(drafted,true);
        assert_eq!(sweep(0,now),0);
        assert_eq!(sweep(3,now),1);
        assert_eq!(sweep(3,now),0);
        let archived=entries().into_iter().filter(|e|e.marks.archived).map(|e|e.key).collect::<Vec<_>>();
        assert_eq!(archived,[old]);
        assert!(find(unknown).is_some_and(|e|!e.marks.archived));
        reset();
    }

    /// 整条记录写成单独的加密文件，目录索引与工作现场里不含正文；按需读取，删除时一并移除文件。
    #[test]
    fn rows_live_in_their_own_files_and_the_index_stays_small() {
        reset();
        let root=crate::config::TempDir(crate::config::temp_path());
        set_folder(Some(root.0.join("closed")));
        let space=PathBuf::from(r"C:\repo\tree");
        let body=format!(r#"{{"id":"big","title":"{}"}}"#,"正文".repeat(200_000));
        let key=insert_for_test(&space,0,"Codex","big","大会话",1,&body);
        let file=file_for_test(key).expect("写成单独文件");
        assert!(file.is_file());
        assert!(!fs::read(&file).unwrap().windows(6).any(|w|w=="正文".as_bytes()),"文件已加密");
        let saved=save().join(",");
        assert!(saved.len()<1024 && !saved.contains("正文正文"),"索引里不含正文：{}",saved.len());
        // 重启：只读索引；打开时才读文件。
        reset();
        load(&Json::parse(&format!("[{saved}]")).unwrap());
        let entry=take(entries()[0].key).unwrap();
        assert_eq!(row(&entry).unwrap(),body);
        put_back(entry);
        // 旧存档内嵌的记录迁出成文件。
        load(&Json::parse(r#"[{"space":"C:\\repo\\tree","agent":"Claude","id":"legacy","title":"旧","row":"{\"id\":\"legacy\"}"}]"#).unwrap());
        let legacy=entries().into_iter().find(|e|e.id=="legacy").unwrap();
        assert!(file_for_test(legacy.key).is_some_and(|f|f.is_file()));
        assert!(!save().join(",").contains(r#""row""#));
        // 删除只移除工作台自己的文件。
        delete(&space,"Codex","big","").unwrap();
        assert!(!file.exists());
        assert_eq!(entries().len(),1);
        set_folder(None);
        reset();
    }
}
