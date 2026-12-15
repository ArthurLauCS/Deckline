//! 正常退出时保存本机工作现场。磁盘只放当前用户加密后的数据，不保存临时对话、审批对象或自动执行指令。
use super::*;
use crate::json::{Json,quote};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher,Hasher};
use std::{fs,io::{self,BufRead,Read}};
use crate::protected::{protect,LIMIT};
const INVALID:io::ErrorKind=io::ErrorKind::InvalidData;
#[cfg(test)]
pub(super) mod tests;

// 关闭单条记录只丢弃草稿。以后从历史打开时仍可识别自定义名称和归档标记。
thread_local! {
    static CLOSED:RefCell<BTreeMap<String,chat::Marks>>=const {RefCell::new(BTreeMap::new())};
}

pub(super) fn reset() {
    let _=finish_write();
    AUTO.set(Auto::default());
    CLOSED.with_borrow_mut(|m|m.clear());
    STORE.set(None);
}

fn identity(dir:&Path,agent:&str,id:&str)->String { format!("{}|{agent}|{id}",key(dir)) }

pub(in crate::window) fn remember_closed(dir:&Path,c:&chat::Chat) {
    let id=c.project().map_or(c.id.as_str(),|p|&p.id);
    if c.temporary || id.is_empty() { return }
    let tag=identity(dir,c.agent(),id);
    CLOSED.with_borrow_mut(|map|{
        if c.marks.name.is_empty() && !c.marks.pinned && !c.marks.archived { map.remove(&tag); }
        else { map.insert(tag,c.marks.clone()); }
    });
}

pub(in crate::window) fn marks(dir:&Path,agent:&str,id:&str)->chat::Marks {
    CLOSED.with_borrow(|m|m.get(&identity(dir,agent,id)).cloned().unwrap_or_default())
}

pub(in crate::window) fn title(dir:&Path,agent:&str,id:&str,original:&str)->String {
    let saved=marks(dir,agent,id);
    let name=if saved.name.is_empty() { original } else { &saved.name };
    if saved.archived { format!("已归档 · {name}") } else if saved.pinned { format!("★ {name}") } else { name.into() }
}

fn value<'a>(v:&'a Json,key:&str)->&'a str { v.get(key).str().unwrap_or("") }

// 仅打开由工作台创建、目录和会话编号都匹配的记录。发送时服务端会再核对一次。
pub(in crate::window) fn codex_record(dir:&Path,id:&str,file:&Path)->Option<()> {
    if id.is_empty() || !file.is_absolute() || file.extension()? !="jsonl" { return None }
    let mut line=String::new();
    let mut input=io::BufReader::new(fs::File::open(file).ok()?.take(4*1024*1024));
    input.read_line(&mut line).ok()?;
    if input.fill_buf().ok()?.is_empty() { return None }
    let j=Json::parse(&line)?;
    let meta=j.get("payload");
    if value(&j,"type")!="session_meta" || value(meta,"id")!=id || value(meta,"originator")!="deckline_workbench"
        || key(Path::new(value(meta,"cwd")))!=key(dir) { return None }
    Some(())
}

fn codex_history(dir:&Path,id:&str,file:&Path)->Option<History> {
    codex_record(dir,id,file)?;
    History::from_rollout(file).ok()
}

pub(super) fn local_history(c:&chat::Chat,dir:&Path,hwnd:Option<HWND>)->Receiver<Option<History>> {
    let (tx,rx)=mpsc::channel();
    let project=c.project().cloned();
    let (file,id,dir)=(c.path.clone(),c.id.clone(),dir.to_owned());
    let target=hwnd.map(|h|h.0 as usize);
    std::thread::spawn(move || {
        let history=if let Some(p)=project { p.history().ok() } else { codex_history(&dir,&id,&file) };
        if tx.send(history).is_ok() && let Some(hwnd)=target {
            unsafe { let _=PostMessageW(Some(HWND(hwnd as _)),REOPENED,WPARAM(0),LPARAM(0)); }
        }
    });
    rx
}

impl App {
    pub(in crate::window) fn reopen_if_needed(&mut self) {
        if !self.chat.active || !self.chat.cold || self.chat.loading || self.chat.disconnected || !foreground(self.hwnd) { return }
        self.chat.loading=true;
        self.chat.status="正在恢复本地记录…".into();
        self.reopening=Some(local_history(&self.chat,&self.directory,Some(self.hwnd)));
    }

    pub(in crate::window) fn reopened(&mut self) {
        let Some(history)=self.reopening.as_ref().and_then(|r|r.try_recv().ok()) else { return };
        self.reopening=None;
        let c=&mut self.chat;
        c.loading=false;
        notify();
        let Some(history)=history else {
            c.disconnected=true;
            c.status="找不到匹配的记录，草稿已保留，请从历史恢复".into();
            self.info=c.status.clone();
            return
        };
        self.reader=restored_reader(c,history);
    }
}

pub(super) fn restored_reader(c:&mut chat::Chat,mut history:History)->Reader {
    c.cold=false;
    if c.claude.is_some() {
        c.meter.claude=Some(std::mem::take(&mut history.claude_stats));
        c.status="已休眠，发送时恢复".into();
    } else {
        c.meter.reset(std::mem::take(&mut history.last),String::new(),None);
        c.status="已恢复本地记录，发送时连接".into();
    }
    let mut reader=Reader::new(history);
    c.relay.markers(&mut reader,false);
    if c.outcome==Some(Change::Interrupted) { c.status="退出时任务未结束，请先核对记录和草稿，未自动重发".into(); }
    if let Some(i)=c.question.take().filter(|&n|n<reader.history.questions.len()) {
        reader.jump(reader.history.questions[i].0);
        reader.nav_top=i.saturating_sub(2);
    } else { reader.tail(); }
    reader
}
fn path(dir:&Path)->String { quote(&dir.to_string_lossy()) }

fn draft(text:&str,files:&attachments::Attachments)->io::Result<String> {
    let files=files.snapshot().ok_or(io::ErrorKind::WouldBlock)?;
    Ok(format!(r#"{{"text":{},"files":{files}}}"#,quote(text)))
}

fn capture(a:&App,c:&chat::Chat,current:bool,images:&mut usize)->io::Result<String> {
    let (reader,text,files,selection)=if c.active {
        (&a.reader,a.draft.text(),&a.files,a.draft.selection())
    } else { (&c.parked,c.draft.clone(),&c.files,c.selection) };
    let mut body=draft(&text,files)?;
    let mut spare=Vec::new();
    let mut empty=text.is_empty() && files.empty();
    for (text,files) in c.backup_drafts() {
        let data=draft(text,files)?;
        if empty { body=data; empty=false; } else { spare.push(data); }
    }
    let title=reader.history.questions.first().map_or(c.saved_title.as_str(),|(_,s)|s.as_str());
    let question=if c.cold || c.loading { c.question } else { reader.reading_question() };
    let id=if let Some(p)=c.project() { if p.resume || c.cold || c.turn!=0 { &p.id } else { "" } } else { c.id.as_str() };
    let (origin,excerpt)=c.draft_origin.as_ref().map_or(("",""),|d|(d.title.as_str(),d.excerpt.as_str()));
    let outcome=if c.busy { 5 } else { match c.outcome {
        Some(Change::Failed)=>1,Some(Change::Partial)=>2,Some(Change::Stopped)=>3,
        Some(Change::Closed)=>4,Some(Change::Interrupted)=>5,_=>0
    }};
    let gemini=c.gemini.as_ref().map_or_else(||"null".into(),|s|s.save_with_budget(images));
    Ok(format!(concat!(r#"{{"number":{},"highest":{},"waiting":{},"relay":{},"gemini":{},"claude":{},"id":{},"path":{},"review":{},"full":{},"current":{},"question":{},"title":{},"name":{},"pin":{},"archive":{},"#,
        r#""explicit":{},"unread":{},"outcome":{},"origin":{},"excerpt":{},"draft":{},"start":{},"end":{},"spare":[{}],"reviews":{}}}"#),
        c.number,a.sessions.highest,relay::waiting(a,c),c.relay.snapshot(),gemini,c.claude.is_some(),quote(id),path(&c.path),c.access==Permission::Review,c.access==Permission::Full,current,question.map_or(0,|q|q+1),quote(title),quote(&c.marks.name),
        c.marks.pinned,c.marks.archived,c.explicit,c.unread,outcome,quote(origin),quote(excerpt),body,selection.0,selection.1,spare.join(","),c.reviews.snapshot()))
}

// v2 增加会话 reviews、relay 的派单历史和后台标记。v1 缺失字段均按空值读取，不恢复执行权。
pub(super) fn snapshot()->io::Result<String> {
    let v=panes::view();
    let focus=panes::focus().map_or(0,|(pane,_)|usize::from(panes::visible().unwrap()[1].hwnd==pane.hwnd));
    DESKS.with_borrow(|ds|{
        let mut data=format!(r#"{{"format":2,"left":{},"right":{},"selected":{},"pinL":{},"pinR":{},"focus":{},"tab":{},"desks":["#,
            path(&ds[v].dir),path(&ds[v].dir),path(&ds[v].dir),false,false,focus,sidebar::page());
        let mut first=true;
        let mut images=12*1024*1024;
        for (index,d) in ds.iter().enumerate() {
            let mut panes=[Vec::new(),Vec::new()];
            for (side,cell) in d.apps.iter().enumerate() {
                let mut a=cell.try_borrow_mut().map_err(|_|io::ErrorKind::WouldBlock)?;
                a.poll_files();
                for slot in 0..=a.sessions.others.len() {
                    let c=a.slot(slot);
                    if c.temporary || !a.listed(c) && slot!=a.sessions.active { continue }
                    if !a.listed(c) && a.sessions.others.is_empty() { continue }
                    panes[side].push(capture(&a,c,slot==a.sessions.active,&mut images)?);
                }
            }
            if index!=v && panes.iter().all(Vec::is_empty) { continue }
            if !first { data.push(','); }
            first=false;
            data.push_str(&format!(r#"{{"dir":{},"panes":[[{}],[{}]]}}"#,path(&d.dir),panes[0].join(","),panes[1].join(",")));
            if data.len()>LIMIT { return Err(INVALID.into()) }
        }
        let closed=CLOSED.with_borrow(|map|map.iter().map(|(k,v)|format!("[{},{},{},{}]",quote(k),quote(&v.name),v.pinned,v.archived)).collect::<Vec<_>>());
        data.push_str(&format!("],\"closed\":[{}]}}",closed.join(",")));
        Ok(data)
    })
}

#[derive(Clone)]
struct Store {
    file:PathBuf,
    previous:Option<u64>,
}
thread_local! { static STORE:RefCell<Option<Store>>=const {RefCell::new(None)}; }

impl Store {
    fn stamp(bytes:&[u8])->u64 {
        let mut h=DefaultHasher::new();
        h.write(bytes);
        h.finish()
    }
    fn read(file:&Path)->io::Result<Option<Vec<u8>>> {
        match fs::File::open(file) {
            Ok(f)=>{
                if f.metadata()?.len()>(LIMIT+65536) as u64 { return Err(INVALID.into()) }
                let mut bytes=Vec::new();
                f.take((LIMIT+65537) as u64).read_to_end(&mut bytes)?;
                Ok(Some(bytes))
            }
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e),
        }
    }

    fn load(file:PathBuf)->io::Result<(Self,Option<Json>)> {
        let previous=Self::read(&file)?;
        let state=if let Some(data)=&previous {
            let bytes=protect(data,false)?;
            let j=std::str::from_utf8(&bytes).ok().and_then(Json::parse).ok_or(INVALID)?;
            if !matches!(j.get("format").u64(),1|2) || j.get("desks").arr().is_empty() { return Err(INVALID.into()) }
            Some(j)
        } else { None };
        Ok((Self { file,previous:previous.as_deref().map(Self::stamp) },state))
    }

    fn save(&mut self,data:&str)->io::Result<()> {
        if data.len()>LIMIT { return Err(INVALID.into()) }
        let file=&self.file;
        fs::create_dir_all(file.parent().ok_or(INVALID)?)?;
        let lock=fs::OpenOptions::new().create(true).truncate(false).write(true).open(file.with_extension("lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        if Self::read(file)?.as_deref().map(Self::stamp)!=self.previous { return Err(io::ErrorKind::AlreadyExists.into()) }
        let bytes=protect(data.as_bytes(),true)?;
        let tmp=file.with_extension(format!("{}.tmp",std::process::id()));
        fs::write(&tmp,&bytes).and_then(|_|fs::rename(&tmp,file)).inspect_err(|_|{ let _=fs::remove_file(tmp); })?;
        self.previous=Some(Self::stamp(&bytes));
        Ok(())
    }
}

pub(super) fn save()->io::Result<()> {
    // 关窗前先等旧快照落盘，再用此刻的输入框做最后一次保存。
    let _=finish_write();
    let text=snapshot()?;
    STORE.with_borrow_mut(|slot|slot.as_mut().ok_or(INVALID)?.save(&text))?;
    AUTO.with_borrow_mut(|a|{ a.since=None; a.previous=Some(Store::stamp(text.as_bytes())); });
    Ok(())
}

pub(super) const CHECKPOINT:usize=82;
type WriteTask=std::thread::JoinHandle<io::Result<(Store,u64)>>;

#[derive(Default)]
struct Auto {
    window:HWND,
    writes:u64,
    saved:u64,
    since:Option<(Instant,Instant)>,
    task:Option<WriteTask>,
    previous:Option<u64>,
    warned:bool,
}
thread_local! { static AUTO:RefCell<Auto>=RefCell::new(Auto::default()); }

pub(in crate::window) fn changed() {
    AUTO.with_borrow_mut(|a|{
        if a.window.is_invalid() { return }
        let now=Instant::now();
        if let Some((_,last))=&mut a.since { *last=now; return }
        a.since=Some((now,now));
        unsafe { SetTimer(Some(a.window),CHECKPOINT,400,None); }
    });
}

fn due(first:Instant,last:Instant,now:Instant)->bool {
    now.saturating_duration_since(last).as_millis()>=1400 || now.saturating_duration_since(first).as_secs()>=10
}

fn finish_write()->io::Result<()> {
    let Some(task)=AUTO.with_borrow_mut(|a|a.task.take()) else { return Ok(()) };
    let (store,hash)=task.join().map_err(|_|INVALID)??;
    STORE.set(Some(store));
    AUTO.with_borrow_mut(|a|{ a.saved=a.writes; a.previous=Some(hash); a.warned=false; });
    Ok(())
}

fn checkpoint()->io::Result<()> {
    if AUTO.with_borrow(|a|a.task.as_ref().is_some_and(|t|!t.is_finished())) { return Ok(()) }
    finish_write()?;
    let ready=AUTO.with_borrow_mut(|a|{
        let Some((first,last))=a.since else {
            unsafe { let _=KillTimer(Some(a.window),CHECKPOINT); }
            return false
        };
        if !due(first,last,Instant::now()) { return false }
        a.since=None;
        true
    });
    if !ready { return Ok(()) }
    start_write(false)
}

fn start_write(force:bool)->io::Result<()> {
    let text=snapshot()?;
    let hash=Store::stamp(text.as_bytes());
    if !force && AUTO.with_borrow(|a|a.previous==Some(hash)) { return Ok(()) }
    let mut store=STORE.with_borrow(Clone::clone).ok_or(INVALID)?;
    let job=std::thread::Builder::new().spawn(move ||{
        store.save(&text)?;
        Ok((store,hash))
    })?;
    AUTO.with_borrow_mut(|a|{ a.writes+=1; a.task=Some(job); });
    Ok(())
}

// 同时确认的多项接力可以共用下一次落盘。确认前已经在写的旧现场不计入。
pub(super) fn next_write()->u64 {
    AUTO.with_borrow(|a|a.writes+1)
}

pub(super) fn answer_saved(required:u64)->io::Result<bool> {
    if AUTO.with_borrow(|a|a.saved>=required) { return Ok(true) }
    if AUTO.with_borrow(|a|a.task.as_ref().is_some_and(|t|!t.is_finished())) { return Ok(false) }
    finish_write()?;
    if AUTO.with_borrow(|a|a.saved>=required) { return Ok(true) }
    match start_write(true) {
        Ok(())=>Ok(false),
        Err(e) if e.kind()==io::ErrorKind::WouldBlock=>Ok(false),
        Err(e)=>Err(e),
    }
}

pub(super) fn tick() {
    if let Err(e)=checkpoint() {
        if e.kind()==io::ErrorKind::WouldBlock { changed(); return }
        if !AUTO.with_borrow_mut(|a|std::mem::replace(&mut a.warned,true)) {
            sidebar::error(if e.kind()==io::ErrorKind::AlreadyExists { "另一窗口已保存，未覆盖它的记录" } else { "自动保存失败，请先备份草稿" });
        }
    }
}

fn load_draft(v:&Json)->io::Result<(String,attachments::Attachments)> {
    Ok((value(v,"text").into(),attachments::Attachments::restore(v.get("files")).ok_or(INVALID)?))
}

fn install(a:&mut App,rows:&[Json])->io::Result<()> {
    let mut current=None;
    let mut unread=Vec::new();
    let mut numbers=std::collections::HashSet::new();
    let mut highest=0;
    for (n,v) in rows.iter().enumerate() {
        if n>0 && !a.create_slot() { return Err(INVALID.into()) }
        let id=value(v,"id");
        let review=v.get("review").bool();
        let full=v.get("full")==&Json::Bool(true);
        if review && full { return Err(INVALID.into()) }
        let access=if full { Permission::Full } else if review { Permission::Review } else { Permission::Read };
        if !matches!(v.get("gemini"),Json::Null) {
            let data=v.get("gemini");
            if data.get("transport")==&Json::Null || value(data,"transport")=="acp" && (data.get("access")==&Json::Null || value(data,"access")=="local") {
                let mut local=crate::gemini::Session::direct();
                local.load_turns(data).ok_or(INVALID)?;
                local.stamp("已导入历史问答，后续消息将新建本机会话。");
                a.init_gemini(local);
            } else { a.init_gemini(crate::gemini::Session::load(data).ok_or(INVALID)?); }
            if full!=(a.chat.access==Permission::Full) { return Err(INVALID.into()) }
        } else if v.get("claude").bool() {
            use crate::claude::project::Project;
            let project=if id.is_empty() { Project::new(&a.directory).map(|mut p|{p.access=access;p}) }
                else { Project::reopen(&a.directory,id,access) }.ok_or(INVALID)?;
            a.init_claude(Some(project),History::claude_project(&a.directory,access));
        } else {
            a.chat.id=id.into();
            a.chat.path=value(v,"path").into();
            // 仅加密现场保留这条会话明确选择的权限。从历史列表手动打开仍为只读。
            if !id.is_empty() { a.chat.access=access; }
            else if full { a.full_thread(); }
            else if review { a.review_thread(); }
        }
        let c=&mut a.chat;
        // 早期记录按打开时的顺序编号。先还原所有号码，再恢复协作关系。
        let number=v.get("number").u64().max(1);
        let number=if v.get("number").num().is_none() { n as u64+1 } else { number };
        highest=highest.max(number).max(v.get("highest").u64());
        if highest>100_000_000 || !numbers.insert(number) { return Err(INVALID.into()) }
        c.number=number as u32;
        c.relay=relay::Ticket::load(v.get("relay"));
        c.reviews=changes::Reviews::load(v.get("reviews"));
        if let Some(patch)=c.reviews.turn() { c.patch_seen=patch.len(); c.patch=patch; }
        c.explicit=v.get("explicit").bool();
        c.cold=!id.is_empty();
        if !c.cold { c.relay.markers(&mut a.reader,false); }
        c.question=(v.get("question").u64() as usize).checked_sub(1);
        if c.gemini.is_some() && let Some(i)=c.question.take().filter(|&n|n<a.reader.history.questions.len()) {
            a.reader.jump(a.reader.history.questions[i].0);
            a.reader.nav_top=i.saturating_sub(2);
        }
        c.saved_title=value(v,"title").into();
        c.marks=chat::Marks { name:value(v,"name").into(),pinned:v.get("pin").bool(),archived:v.get("archive").bool() };
        c.outcome=match v.get("outcome").u64() { 1=>Some(Change::Failed),2=>Some(Change::Partial),3=>Some(Change::Stopped),4=>Some(Change::Closed),5=>Some(Change::Interrupted),6=>Some(Change::Interrupted),_=>None };
        if c.outcome==Some(Change::Interrupted) { c.status="退出时任务未结束，请先核对记录和草稿，未自动重发".into(); }
        if v.get("current").bool() { current=Some(n); }
        if v.get("unread").bool() { unread.push(n); }
        let (text,files)=load_draft(v.get("draft"))?;
        a.files=files;
        a.draft.replace(&text);
        a.draft.select(v.get("start").u64() as u32,v.get("end").u64() as u32);
        if !value(v,"origin").is_empty() && !text.is_empty() {
            c.draft_origin=Some(chat::DraftOrigin { title:value(v,"origin").into(),excerpt:value(v,"excerpt").into() });
        }
        for saved in v.get("spare").arr() { c.spare.push_back(load_draft(saved)?); }
        c.draft_present=!text.is_empty() || !a.files.empty();
    }
    a.sessions.highest=highest as u32;
    if let Some(n)=current { a.select_slot(n); }
    else if !rows.is_empty() && a.create_slot() { a.full_thread(); }
    for n in unread { a.slot_mut(n).unread=true; }
    Ok(())
}

fn needs_recovery(d:&Json)->bool {
    d.get("panes").arr().iter().flat_map(Json::arr).any(|v|{
        let draft=v.get("draft");
        !value(draft,"text").is_empty() || !draft.get("files").arr().is_empty() || !v.get("spare").arr().is_empty()
            || !v.get("gemini").get("turns").arr().is_empty() || matches!(v.get("waiting"),Json::Obj(_)|Json::Bool(true)) || v.get("outcome").u64()>0
            || !matches!(v.get("relay"),Json::Null) || v.get("reviews").arr().iter().any(|p|!p.get("notes").arr().is_empty())
            || v.get("claude").bool() && !value(v,"id").is_empty() || Path::new(value(v,"path")).is_file()
    })
}

pub(super) fn restore(j:&Json)->io::Result<usize> {
    CLOSED.with_borrow_mut(|map|for item in j.get("closed").arr() {
        if let [tag,name,pin,archived]=item.arr() && let (Some(tag),Some(name))=(tag.str(),name.str()) {
            map.insert(tag.into(),chat::Marks { name:name.into(),pinned:pin.bool(),archived:archived.bool() });
        }
    });
    let gfx=current().ok_or(INVALID)?.apps[0].borrow().gfx.clone();
    for d in j.get("desks").arr() {
        let dir=PathBuf::from(value(d,"dir"));
        if !dir.is_absolute() { return Err(INVALID.into()) }
        if !dir.is_dir() && !needs_recovery(d) { continue }
        let index=open_desk(&dir,gfx.clone()).map_err(|_|INVALID)?;
        let desk=DESKS.with_borrow(|ds|ds[index].clone());
        for (app,rows) in desk.apps.iter().zip(d.get("panes").arr()) {
            install(&mut app.borrow_mut(),rows.arr())?;
        }
        relay::recover(&desk,d.get("panes").arr());
    }
    let index=|field|DESKS.with_borrow(|ds|ds.iter().position(|d|d.dir.is_dir() && key(&d.dir)==key(Path::new(value(j,field)))).unwrap_or(0));
    // 旧现场的左右栏可能属于两棵树，按当时侧栏选中的目录恢复整对，其余会话留在后台。
    panes::display(index("selected"),[false;2]).map_err(|_|INVALID)?;
    sidebar::reopen(j.get("tab").u64());
    Ok(usize::from(j.get("focus").u64()==1))
}

pub(super) fn start(frame:HWND)->usize {
    let init=||->io::Result<usize>{
        let folder=PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(INVALID)?);
        if !folder.is_absolute() { return Err(INVALID.into()) }
        let (store,data)=Store::load(folder.join("Deckline/Workbench/desk.bin"))?;
        let initial=current().ok_or(INVALID)?;
        let restored=data.as_ref().is_some_and(|j|j.get("desks").arr().iter().any(|d|key(Path::new(value(d,"dir")))==key(&initial.dir)));
        let side=if let Some(j)=data { restore(&j)? } else { 0 };
        if !restored { for app in &initial.apps { app.borrow_mut().preset(); } }
        STORE.set(Some(store));
        AUTO.with_borrow_mut(|a|a.window=frame);
        Ok(side)
    };
    init().unwrap_or_else(|_|{ sidebar::error("工作现场未能完整恢复，原记录已保留"); 0 })
}
