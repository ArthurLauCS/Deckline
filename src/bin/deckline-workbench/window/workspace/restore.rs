//! 正常退出时保存本机工作现场。派单状态随现场加密，不保存临时对话、审批对象或本地写入权限。
use super::*;
use crate::json::{Json,quote};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher,Hasher};
use std::{fs,io::{self,BufRead,Read}};
use crate::protected::{protect,LIMIT};
use crate::profile::Flow;
const INVALID:io::ErrorKind=io::ErrorKind::InvalidData;
#[cfg(test)]
pub(super) mod tests;
mod records;
mod rejoin;
mod preferences;
pub(in crate::window) mod catalog;
fn too_large()->io::Error { io::Error::new(io::ErrorKind::FileTooLarge,crate::language::tr("工作现场超过 128 MB，请减少附件或历史记录","Workspace exceeds 128 MB. Remove attachments or history.")) }

// 关闭单条记录只丢弃草稿。以后从历史打开时仍可识别自定义名称和归档标记。
thread_local! {
    static CLOSED:RefCell<BTreeMap<String,chat::Marks>>=const {RefCell::new(BTreeMap::new())};
    /// 在通用对话里建立或使用过的会话 → 所属工作区身份。没有登记的会话归主工作树。
    static OWNERS:RefCell<BTreeMap<String,String>>=const {RefCell::new(BTreeMap::new())};
    /// Claude/Codex 会话里收到任务轮的结束标记。
    /// 原始记录里没有这些标记，重开时据此补回成员交接结果，与底栏、回执、抽屉一致。
    /// 第四项是这一轮所属的手动协作编号（没有时为空），重开时与原始记录里读到的编号核对。
    static NOTES:RefCell<BTreeMap<String,Vec<(u64,usize,String,String)>>>=const {RefCell::new(BTreeMap::new())};
}

/// 每条会话最多保留的轮次标记。只影响很早以前的标记能否在重开时补回，不影响交接事实本身。
pub(in crate::window) const NOTES_PER_SESSION:usize=256;

/// 只有 Claude 项目会话和 Codex 会话从原始记录重建正文，需要保存标记。临时对话与 Gemini除外。
fn note_tag(c:&chat::Chat)->Option<String> {
    if c.temporary || c.gemini.is_some() { return None }
    let id=c.project().map_or(c.id.as_str(),|p|p.id.as_str());
    (!id.is_empty()).then(||session_tag(c.agent(),id))
}

/// 记下本轮的结束标记，重开时补回原位置。
pub(in crate::window) fn note_turn(c:&chat::Chat,turn:u64,ordinal:usize,text:&str,job:&str) {
    let Some(tag)=note_tag(c) else { return };
    NOTES.with_borrow_mut(|m|{
        let list=m.entry(tag).or_default();
        list.retain(|&(t,n,..)|t!=turn && n!=ordinal);
        list.push((turn,ordinal,text.into(),job.into()));
        if list.len()>NOTES_PER_SESSION { list.remove(0); }
    });
    changed();
}

/// 会话保存的轮次标记，交给重建过程放回原位。
pub(in crate::window) fn turn_notes(agent:&str,id:&str)->BTreeMap<usize,String> {
    NOTES.with_borrow(|m|m.get(&session_tag(agent,id)).map(|l|l.iter().map(|(_,n,t,job)|(*n,if job.is_empty() { t.clone() } else { format!("{t}{}{job}",crate::history::NOTE_JOB) })).collect()).unwrap_or_default())
}

/// 按轮次改写保存的标记。返回该轮的收到任务轮序号、是否改动与改后的文字；没有这一轮的标记时返回 None。
pub(in crate::window) fn retouch_note(c:&chat::Chat,turn:u64,change:impl Fn(&str)->Option<String>)->Option<(usize,bool,String)> {
    let tag=note_tag(c)?;
    let found=NOTES.with_borrow_mut(|m|{
        let (_,n,text,_)=m.get_mut(&tag)?.iter_mut().find(|(t,..)|*t==turn)?;
        let new=change(text);
        let hit=new.is_some();
        if let Some(new)=new { *text=new; }
        Some((*n,hit,text.clone()))
    });
    if found.as_ref().is_some_and(|f|f.1) { changed(); }
    found
}

fn session_tag(agent:&str,id:&str)->String { format!("{agent}|{id}") }

/// 把会话登记到当前工作区。只有通用对话需要登记；主工作树是默认归属。
pub(in crate::window) fn claim(space:&Path,agent:&str,id:&str) {
    if id.is_empty() || !crate::projects::is_general(space) { return }
    let fresh=OWNERS.with_borrow_mut(|m|m.insert(session_tag(agent,id),key(space)).is_none_or(|old|old!=key(space)));
    if fresh { changed(); }
}

/// 这条会话是否属于当前工作区。通用对话只列登记给它的会话，主工作树不列通用对话的会话。
/// 两个槽位共用实际目录，三家服务按目录列出的历史由这里分开。
pub(in crate::window) fn owns(space:&Path,agent:&str,id:&str)->bool {
    OWNERS.with_borrow(|m|match m.get(&session_tag(agent,id)) {
        Some(owner)=>*owner==key(space),
        None=>!crate::projects::is_general(space),
    })
}

pub(super) fn reset() {
    let _=finish_write();
    AUTO.set(Auto::default());
    relay::remember("");
    CLOSED.with_borrow_mut(|m|m.clear());
    OWNERS.with_borrow_mut(|m|m.clear());
    NOTES.with_borrow_mut(|m|m.clear());
    catalog::reset();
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

/// 会话的名称、置顶与归档标记。仍在会话列表里的以列表为准——关闭后在列表里改名、
/// 移出归档的，历史入口同步显示最新名称；不在列表里的才用关闭时记下的标记。
pub(in crate::window) fn marks(dir:&Path,agent:&str,id:&str)->chat::Marks {
    catalog::marks(dir,agent,id).unwrap_or_else(||CLOSED.with_borrow(|m|m.get(&identity(dir,agent,id)).cloned().unwrap_or_default()))
}

pub(in crate::window) fn title(dir:&Path,agent:&str,id:&str,original:&str)->String {
    let saved=marks(dir,agent,id);
    let name=if saved.name.is_empty() { original } else { &saved.name };
    if saved.archived { format!("{}{name}",crate::language::tr("已归档 · ","Archived · ")) } else if saved.pinned { format!("★ {name}") } else { name.into() }
}

fn value<'a>(v:&'a Json,key:&str)->&'a str { v.get(key).str().unwrap_or("") }

// 仅打开由工作台创建、目录和会话编号都匹配的记录。发送时服务端会再核对一次。
pub(in crate::window) fn codex_record(dir:&Path,id:&str,file:&Path)->Option<()> {
    if id.is_empty() || !file.is_absolute() || file.extension()? !="jsonl" { return None }
    let mut line=String::new();
    let mut input=io::BufReader::new(fs::File::open(file).ok()?.take(64*1024*1024));
    input.read_line(&mut line).ok()?;
    if input.fill_buf().ok()?.is_empty() { return None }
    let j=Json::parse(&line)?;
    let meta=j.get("payload");
    if value(&j,"type")!="session_meta" || value(meta,"id")!=id || value(meta,"originator")!="deckline_workbench"
        || key(Path::new(value(meta,"cwd")))!=key(dir) { return None }
    // 文件头匹配、后面还有字节都不足以证明能完整重开。至少要读到一条去掉环境说明、空内容后
    // 仍可读的用户提问，否则按不可恢复处理，不收进列表。
    loop {
        line.clear();
        if input.read_line(&mut line).ok()?==0 { return None }
        if !line.contains("\"user\"") { continue }
        let Some(v)=Json::parse(line.trim_end()) else { continue };
        let p=match value(&v,"type") { "response_item"=>v.get("payload"), "event_msg"|"session_meta"|"turn_context"=>continue, _=>&v };
        if !matches!(p.get("type").str(),Some("message")|None) || p.get("role").str()!=Some("user") { continue }
        if crate::history::readable_user(p) { return Some(()) }
    }
}

pub(super) fn codex_history(dir:&Path,id:&str,file:&Path,notes:BTreeMap<usize,String>)->Option<History> {
    codex_record(dir,id,file)?;
    History::from_rollout_noted(file,notes).ok()
}

pub(in crate::window) fn local_history(c:&chat::Chat,dir:&Path,hwnd:Option<HWND>)->Receiver<Option<History>> {
    let (tx,rx)=mpsc::channel();
    let project=c.project().cloned();
    let (file,id,dir)=(c.path.clone(),c.id.clone(),dir.to_owned());
    let target=hwnd.map(|h|h.0 as usize);
    // 原始记录里没有成员交接标记，按保存的标记在重建时放回原轮次。
    let notes=if c.temporary { BTreeMap::new() } else { turn_notes(c.agent(),project.as_ref().map_or(id.as_str(),|p|p.id.as_str())) };
    std::thread::spawn(move || {
        let history=if let Some(p)=project { History::project_noted(&p,notes).ok() } else { codex_history(&dir,&id,&file,notes) };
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
        self.chat.status=crate::language::tr("正在恢复本地记录…","Restoring the local record…").into();
        self.reopening=Some(local_history(&self.chat,&self.directory,Some(self.hwnd)));
    }

    /// 记录还没读完就换到别的会话：这次读取作废，回来时重新读。
    pub(in crate::window) fn stop_reopening(&mut self) {
        if self.reopening.take().is_some() { self.chat.loading=false; }
    }

    pub(in crate::window) fn reopened(&mut self) {
        let Some(history)=self.reopening.as_ref().and_then(|r|r.try_recv().ok()) else { return };
        self.reopening=None;
        let c=&mut self.chat;
        c.loading=false;
        notify();
        // 协作原文保存在工作台里，主会话原始记录缺失时仍能打开搜索结果。
        if history.is_none() && let Some((query,true))=c.locate_text.take() {
            self.locate_body((query,true));
        }
        let c=&mut self.chat;
        if history.is_none() && c.outcome==Some(Change::Interrupted) && c.project().is_some_and(|p|!p.saved()) {
            c.cold=false;
            c.disconnected=false;
            c.status=crate::language::tr("上轮中断，未找到本地回复。下次发送时尝试恢复原会话","Interrupted before local save. Next send will resume the original session.").into();
            return
        }
        // 第一轮没答完就退出，或 /clear 以后还没说过话：工作台没有它的问答，但会话是好的，CLI 照样接得上。
        let waiting=c.cli_wait;
        if history.is_none() && let Some(p)=c.claude.as_mut().and_then(|s|s.project.as_mut()).filter(|p|!p.saved() && (waiting || crate::window::terminal::kept(p))) {
            p.resume=crate::window::terminal::kept(p);
            c.cold=false;
            c.status=if p.resume { crate::language::tr("之前的问答在 CLI 里","Earlier turns are in the CLI").into() } else { String::new() };
            self.cli_pending();
            return
        }
        let Some(history)=history else {
            c.disconnected=true;
            c.status=crate::language::tr("找不到匹配的记录，草稿已保留，请从历史恢复","No matching record found. Draft kept; restore from history.").into();
            self.info=c.status.clone();
            return
        };
        self.reader=restored_reader(c,history);
        // 放回了上翻位置或未读起点时不再跟随底部，新回复不会把用户从原处拉走。
        self.follow=self.reader.following();
        if let Some(query)=self.chat.locate_text.take() { self.locate_body(query); }
        // 离开时停在 CLI 的，记录读好就接着开。
        self.cli_pending();
    }
}

pub(super) fn restored_reader(c:&mut chat::Chat,mut history:History)->Reader {
    c.cold=false;
    if c.claude.is_some() {
        c.meter.claude=Some(std::mem::take(&mut history.claude_stats));
        c.status=crate::language::tr("已休眠，发送时恢复","Asleep. Send a message to resume.").into();
    } else {
        let next=c.meter.next.take();
        if history.last.settings.model.is_empty() { history.last.settings=c.meter.last.settings.clone(); }
        c.meter.reset(std::mem::take(&mut history.last),String::new(),next);
        c.status=crate::language::tr("已恢复本地记录，发送时连接","Local record restored. Connects when you send.").into();
    }
    let mut reader=Reader::new(history);
    c.relay.markers(&mut reader,false);
    if c.outcome==Some(Change::Interrupted) { c.status=crate::language::tr("上次执行结果待核对，未自动重发","Check the last result. Nothing was resent.").into(); }
    if !settle(c,&mut reader) {
        if let Some(i)=c.question.take().filter(|&n|n<reader.history.questions.len()) {
            reader.jump(reader.history.questions[i].0);
            reader.nav_top=i.saturating_sub(2);
        } else { reader.tail(); }
    }
    reader
}

/// 正文行号换成「第几问之后第几行」。正文按原始记录重建后行号可能整体平移，按提问换算仍落在同一段。
pub(in crate::window) fn anchor(reader:&Reader,row:usize)->(usize,usize) {
    let q=reader.history.questions.partition_point(|(r,_)|*r<=row);
    let base=if q==0 { 0 } else { reader.history.questions[q-1].0 };
    (q,row.saturating_sub(base))
}

/// anchor 的反向换算。超出这一问的范围时收到这一问的末行；找不到这一问时返回 None。
pub(in crate::window) fn locate(reader:&Reader,(q,delta):(usize,usize))->Option<usize> {
    let len=reader.history.rows.len();
    let base=if q==0 { 0 } else { reader.history.questions.get(q-1)?.0 };
    if base>=len { return None }
    let end=reader.history.questions.get(q).map_or(len,|v|v.0).clamp(base+1,len);
    Some((base+delta).min(end-1))
}

/// 恢复后正文已就绪：放回上次阅读位置与未读起点。返回是否已按保存的位置定位。
pub(in crate::window) fn settle(c:&mut chat::Chat,reader:&mut Reader)->bool {
    if let Some(a)=c.pending_unread.take() { c.unread_from=locate(reader,a); }
    let placed=c.position.take().and_then(|(q,d,offset)|locate(reader,(q,d)).map(|row|(row,offset)));
    if let Some((row,offset))=placed {
        c.question=None;
        reader.place(row,offset.max(0.));
        let q=reader.history.questions.partition_point(|(r,_)|*r<=row);
        reader.nav_top=q.saturating_sub(3);
    }
    // 生成中接回的起点同样有效。
    let live=c.unread || c.busy;
    c.seen_rows=c.unread_from.filter(|_|live).unwrap_or(reader.history.rows.len());
    // 正文重建时已是未读：没有保存过上翻位置就从第一条未读接着看。
    if placed.is_none() && live && let Some(row)=c.unread_from {
        reader.jump(row);
        return true
    }
    placed.is_some()
}
fn path(dir:&Path)->String { quote(&dir.to_string_lossy()) }

fn draft(text:&str,files:&attachments::Attachments)->io::Result<String> {
    let files=files.snapshot().ok_or(io::ErrorKind::WouldBlock)?;
    Ok(format!(r#"{{"text":{},"files":{files}}}"#,quote(text)))
}

fn capture(a:&App,c:&chat::Chat,current:bool,images:&mut [usize;2],patches:&mut usize)->io::Result<String> {
    let (reader,text,files,selection)=if c.active {
        (&a.reader,a.draft.text(),&a.files,a.draft.selection())
    } else { (&c.parked,c.draft.clone(),&c.files,c.selection) };
    // 输入框处于顺便问模式时，框里的文字是 BTW 草稿，单独存为 "btw"；主草稿取主发送方式自己的草稿。
    // BTW 抽屉输入框里没发的文字一并保存。恢复后都回到 BTW 输入框，绝不变成普通主草稿。
    let main=(if c.redirect() { super::super::steer::Mode::Steer } else { super::super::steer::Mode::Later }) as usize;
    let (body,selection,btw)=if c.compose.btw {
        let (main_text,main_files)=&c.compose.drafts[main];
        let keep=if main_files.empty() { files } else { main_files };
        (draft(main_text,keep)?,(0,0),crate::window::chat::join_btw(&text,&c.btw_pending()))
    } else { (draft(&text,files)?,selection,c.btw_pending()) };
    let panel=a.panel_draft(c);
    let btw=crate::window::chat::join_btw(&panel,&btw);
    let unsent=c.unsent.as_ref().map(|(s,f)|draft(s,f)).transpose()?.unwrap_or_else(||"null".into());
    let spare=c.manual_drafts().map(|(s,f)|draft(s,f)).collect::<io::Result<Vec<_>>>()?;
    let title=reader.history.questions.first().map_or(c.saved_title.as_str(),|(_,s)|s.as_str());
    // 正文尚未读入、或接回后台任务后还在重放时，沿用恢复时暂存的值，
    // 不按还没重建好的正文算位置。
    let pending=c.cold || c.loading || c.replaying;
    let question=if pending { c.question } else { reader.reading_question() };
    // 阅读位置精确到行，未读起点随未读状态一起保存。
    let position=if pending || c.position.is_some() { c.position }
        else if reader.following() { None }
        else { let row=reader.top_row().unwrap_or(0); let (q,d)=anchor(reader,row); Some((q,d,reader.top_offset())) };
    let position=position.map_or_else(||"null".into(),|(q,d,o)|format!("[{q},{d},{:.1}]",o.max(0.)));
    // 长回复仍在生成、用户离开期间已记下起点时同样保存起点，重启接回后仍从第一条新内容看起。
    let unread_at=if pending || c.pending_unread.is_some() { c.pending_unread } else if !c.unread && !c.busy { None } else { c.unread_from.map(|r|anchor(reader,r)) };
    let unread_at=unread_at.map_or_else(||"null".into(),|(q,d)|format!("[{q},{d}]"));
    let id=if let Some(p)=c.project() { if p.resume || c.cold || c.turn!=0 { &p.id } else { "" } } else { c.id.as_str() };
    let (origin,excerpt)=c.draft_origin.as_ref().map_or(("",""),|d|(d.title.as_str(),d.excerpt.as_str()));
    #[cfg(not(test))]
    let subscription=c.subscription();
    #[cfg(test)]
    let subscription="null";
    let outcome=if c.busy && subscription=="null" { 5 } else { match c.outcome {
        Some(Change::Failed)=>1,Some(Change::Partial)=>2,Some(Change::Stopped)=>3,
        Some(Change::Closed)=>4,Some(Change::Interrupted)=>5,_=>0
    }};
    let gemini=c.gemini.as_ref().map_or_else(||"null".into(),|s|s.save_with_budget(images));
    Ok(format!(concat!(r#"{{"handoffTurn":{},"subscription":{},"number":{},"highest":{},"waiting":{},"relay":{},"gemini":{},"claude":{},"id":{},"path":{},"review":{},"full":{},"current":{},"question":{},"title":{},"name":{},"pin":{},"archive":{},"#,
        r#""preview":{},"folded":{},"cli":{},"cliDraft":{},"meter":{},"explicit":{},"team":{},"redirect":{},"unread":{},"outcome":{},"origin":{},"excerpt":{},"draft":{},"btw":{},"unsent":{},"start":{},"end":{},"spare":[{}],"reviews":{},"activity":{},"position":{},"unreadAt":{},"closedFile":{},"localId":{},"last":{}}}"#),
        if c.relay.live() {c.turn} else {0},subscription,c.number,a.sessions.highest.get(),relay::waiting(a,c),c.relay.snapshot(),gemini,c.claude.is_some(),quote(id),path(&c.path),c.access==Permission::Review,c.access==Permission::Full,current,question.map_or(0,|q|q+1),quote(title),quote(&c.marks.name),
        c.marks.pinned,c.marks.archived,a.sessions.previews.contains(&c.key),columns::folded(c.key),c.cli_wait || c.shows_cli(),quote(&c.cli_unsent()),preferences::meter(c),c.explicit,c.flow.map_or("null".into(),|f|quote(f.key())),c.redirect.map_or("null",|v|if v { "true" } else { "false" }),c.unread,outcome,quote(origin),quote(excerpt),body,quote(&btw),unsent,selection.0,selection.1,spare.join(","),c.reviews.snapshot(patches)?,c.activity.get(),position,unread_at,quote(&c.closed_file),quote(&c.local_id),quote(a.last_words(c))))
}

// v2 增加会话 reviews、relay 的派单历史和后台标记。v1 缺失字段均按空值读取，不恢复执行权。
pub(super) fn snapshot()->io::Result<String> {
    let v=panes::view();
    let focus=columns::lead().unwrap_or(panes::side());
    DESKS.with_borrow(|ds|{
        let mut data=format!(r#"{{"format":2,"host":{},"left":{},"right":{},"selected":{},"pinL":{},"pinR":{},"focus":{},"tab":{},"windows":{},"diffWidths":{},"recent":{},"desks":["#,
            quote(&crate::bridge::instance()),path(&ds[v].dir),path(&ds[v].dir),path(&ds[v].dir),false,false,focus,sidebar::page(),screens::placement::capture(),changes::widths(),sidebar::recent());
        let mut first=true;
        let mut images=[12*1024*1024;2];
        let mut patches=12*1024*1024;
        for (index,d) in ds.iter().enumerate() {
            let mut panes=[Vec::new(),Vec::new()];
            for (side,cell) in d.apps.iter().enumerate() {
                let mut a=cell.try_borrow_mut().map_err(|_|io::ErrorKind::WouldBlock)?;
                a.poll_files();
                for slot in 0..=a.sessions.others.len() {
                    let c=a.slot(slot);
                    if c.temporary {
                        #[cfg(not(test))]
                        if c.busy && c.client.is_some() {
                            // 临时会话只落接管编号，不保存提示词、文本、图片和审批。
                            panes[side].push(format!("\n{{\"number\":{},\"current\":{},\"claude\":{},\"subscription\":{},\"draft\":{{\"text\":\"\",\"files\":[]}}}}\n",c.number,slot==a.sessions.active,c.claude.is_some(),c.subscription()));
                        }
                        continue
                    }
                    if !c.busy && !a.listed(c) && (slot!=a.sessions.active || a.sessions.others.is_empty()) && !a.has_unsent(c) { continue }
                    panes[side].push(format!("\n{}\n",capture(&a,c,slot==a.sessions.active,&mut images,&mut patches)?));
                }
            }
            if index!=v && panes.iter().all(Vec::is_empty) { continue }
            if !first { data.push(','); }
            first=false;
            // 主对话在哪一栏，没分团队的是上次用的那一栏。
            let side=d.lead.get().or(d.side.get()).map_or_else(||"null".into(),|s|s.to_string());
            let home=d.home.borrow().as_deref().map_or_else(||"null".into(),path);
            data.push_str(&format!(r#"{{"dir":{},"home":{home},"side":{side},"panes":[[{}],[{}]]}}"#,path(&d.dir),panes[0].join(","),panes[1].join(",")));
            if data.len()>LIMIT { return Err(too_large()) }
        }
        let closed=CLOSED.with_borrow(|map|map.iter().map(|(k,v)|format!("[{},{},{},{}]",quote(k),quote(&v.name),v.pinned,v.archived)).collect::<Vec<_>>());
        let owners=OWNERS.with_borrow(|map|map.iter().map(|(k,v)|format!("[{},{}]",quote(k),quote(v))).collect::<Vec<_>>());
        let notes=NOTES.with_borrow(|map|map.iter().map(|(k,list)|format!("[{},[{}]]",quote(k),list.iter().map(|(t,n,s,job)|format!("[{t},{n},{},{}]",quote(s),quote(job))).collect::<Vec<_>>().join(","))).collect::<Vec<_>>());
        // 已关闭主会话的目录逐条单独加密，损坏一条不影响其余。
        let catalog=catalog::save().into_iter().map(|row|format!("\n{row}\n")).collect::<Vec<_>>().join(",");
        // 目录状态的时刻。关闭、删除时目录索引会同步单独落盘，重启时与这里比较取较新的一份。
        data.push_str(&format!("],\"closed\":[{}],\"owners\":[{}],\"notes\":[{}],\"orders\":{},\"catalogStamp\":{},\"catalog\":[{catalog}]}}",closed.join(","),owners.join(","),notes.join(","),quote(&relay::disk()),catalog::stamp()));
        if data.len()>LIMIT { return Err(too_large()) }
        Ok(data)
    })
}

#[derive(Clone)]
struct Store {
    file:PathBuf,
    previous:Option<u64>,
    /// 下次保存时原文件另存的后缀。partial 是能读的已经接回，damaged 是还没接回来，换个版本也许能读。平时换名成 bak。
    aside:Option<&'static str>,
    /// 已经并进现场的旧存档，保存成功后改名，不再接第二次。
    rejoined:Option<PathBuf>,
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
                if f.metadata()?.len()>records::DISK_LIMIT as u64 { return Err(too_large()) }
                let mut bytes=Vec::new();
                f.take((records::DISK_LIMIT+1) as u64).read_to_end(&mut bytes)?;
                Ok(Some(bytes))
            }
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e),
        }
    }

    fn load(file:PathBuf)->io::Result<(Self,Option<Json>)> {
        let previous=Self::read(&file)?;
        let mut aside=None;
        let backup=file.with_extension("bak");
        let state=match previous.as_deref().map(records::decode).transpose() {
            Ok(Some((j,partial)))=>{ aside=partial.then_some("partial"); Some(j) }
            Ok(None) if !backup.try_exists()?=>None,
            other=>{
                let bytes=Self::read(&backup)?.ok_or_else(||other.err().unwrap_or(INVALID.into()))?;
                aside=Some("damaged");
                Some(records::decode(&bytes)?.0)
            }
        };
        Ok((Self { file,previous:previous.as_deref().map(Self::stamp),aside,rejoined:None },state))
    }

    fn save(&mut self,data:&str)->io::Result<()> {
        if data.len()>LIMIT { return Err(too_large()) }
        let file=&self.file;
        fs::create_dir_all(file.parent().ok_or(INVALID)?)?;
        let lock=fs::OpenOptions::new().create(true).truncate(false).write(true).open(file.with_extension("lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let old=Self::read(file)?;
        if old.as_deref().map(Self::stamp)!=self.previous { return Err(io::ErrorKind::AlreadyExists.into()) }
        let bytes=records::encode(data)?;
        let tmp=file.with_extension(format!("{:?}.tmp",unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(io::Error::other)?));
        let write=|target:&Path,content:&[u8]|->io::Result<()> {
            use io::Write;
            let mut f=fs::File::create_new(&tmp)?;
            let result=f.write_all(content).and_then(|_|f.sync_all());
            drop(f);
            result.and_then(|_|fs::rename(&tmp,target)).inspect_err(|_|{ let _=fs::remove_file(&tmp); })
        };
        if let Some(old)=old {
            // 换加密写法前的那份单独留着，换回旧版工作台时还能用。
            if records::older(&old) { let _=fs::hard_link(file,file.with_extension("old")); }
            // 上一份只换个名字留作备份，不再整份重写。文件系统不支持时才复制。
            let kept=self.aside.map_or_else(||file.with_extension("bak"),|ext|rejoin::free(file,ext));
            if self.aside.is_none() { let _=fs::remove_file(&kept); }
            if fs::hard_link(file,&kept).is_err() { write(&kept,&old)?; }
        }
        write(file,&bytes)?;
        self.aside=None;
        self.previous=Some(Self::stamp(&bytes));
        if let Some(p)=self.rejoined.take() { let _=fs::rename(p,rejoin::free(file,"rejoined")); }
        Ok(())
    }
}

pub(super) fn save()->io::Result<()> {
    // 关窗前先等旧快照落盘，再用此刻的输入框做最后一次保存。
    let _=finish_write();
    let text=snapshot()?;
    STORE.with_borrow_mut(|slot|slot.as_mut().ok_or(INVALID)?.save(&text))?;
    AUTO.with_borrow_mut(|a|{ a.since=None; a.completed=false; a.previous=Some(Store::stamp(text.as_bytes())); });
    crate::bridge::saved(u64::MAX);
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
    completed:bool,
    task:Option<WriteTask>,
    previous:Option<u64>,
    warned:bool,
}
thread_local! { static AUTO:RefCell<Auto>=RefCell::new(Auto::default()); }

// 终态回执需等新快照写完才能确认。多栏同一拍完成合并保存，不让后续输入继续推迟。
pub(in crate::window) fn completed() {
    changed();
    AUTO.with_borrow_mut(|a|a.completed=a.since.is_some());
}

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
    AUTO.with_borrow_mut(|a|{ a.saved=a.writes; a.previous=Some(hash); a.warned=false; crate::bridge::saved(a.saved); });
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
        if !a.completed && !due(first,last,Instant::now()) { return false }
        a.since=None;
        true
    });
    if !ready { return Ok(()) }
    start_write(false)?;
    AUTO.with_borrow_mut(|a|a.completed=false);
    Ok(())
}

fn start_write(force:bool)->io::Result<()> {
    let begin=Instant::now();
    let (text,held)=crate::gemini::hold(snapshot);
    let text=text?;
    if begin.elapsed().as_millis()>=60 { crate::fault::note(&format!("整理工作现场用了 {} 毫秒 · {} KB",begin.elapsed().as_millis(),text.len()/1024)); }
    let mut store=STORE.with_borrow(Clone::clone).ok_or(INVALID)?;
    let same=if force || crate::bridge::needs_save() { None } else { AUTO.with_borrow(|a|a.previous) };
    let job=std::thread::Builder::new().name("save".into()).spawn(move ||{
        let text=crate::gemini::fill(&text,&held);
        let hash=Store::stamp(text.as_bytes());
        if same!=Some(hash) { store.save(&text)?; }
        Ok((store,hash))
    })?;
    AUTO.with_borrow_mut(|a|{ a.writes+=1; a.task=Some(job); });
    Ok(())
}

// 同时确认的多项接力可以共用下一次落盘。确认前已经在写的旧现场不计入。
pub(in crate::window) fn next_write()->u64 {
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
            if e.kind()==io::ErrorKind::AlreadyExists { sidebar::error(crate::language::tr("另一窗口已保存，未覆盖它的记录","Another window saved changes. No files were overwritten.")); }
            else { sidebar::error(&format!("{} · {e}",crate::language::tr("自动保存失败，请先备份草稿","Autosave failed. Back up your draft."))); }
        }
    }
}

fn load_draft(v:&Json)->io::Result<(String,attachments::Attachments)> {
    Ok((value(v,"text").into(),attachments::Attachments::restore(v.get("files")).ok_or(INVALID)?))
}

fn install(a:&mut App,rows:&[Json])->io::Result<()> {
    if rows.is_empty() { a.start_as(sessions::starters()[0]); return Ok(()) }
    let mut current=None;
    let mut unread=Vec::new();
    let mut numbers=std::collections::HashSet::new();
    let mut highest=0;
    for (n,v) in rows.iter().enumerate() {
        if matches!(v,Json::Null) {
            if n>0 && !a.create_slot() { return Err(INVALID.into()) }
            a.chat.status=crate::language::tr("此会话损坏，已隔离","Damaged session isolated").into();
            continue
        }
        if n>0 && !a.create_slot() { return Err(INVALID.into()) }
        let number=load_row(a,v,n,false)?;
        highest=highest.max(number).max(v.get("highest").u64());
        if highest>100_000_000 || !numbers.insert(number) { return Err(INVALID.into()) }
        if v.get("current").bool() { current=Some(n); }
        if v.get("unread").bool() { unread.push(n); }
    }
    a.sessions.highest.update(|n|n.max(highest as u32));
    for (n,_) in rows.iter().enumerate().filter(|(_,v)|matches!(v,Json::Null)) {
        a.slot_mut(n).number=a.next_number();
    }
    // 前面那条没存下来（临时会话，或刚关掉还没来得及存）就回到最近用过的那条，一条都没有才补空白的。
    let latest=||(0..rows.len()).filter(|&n|{ let c=a.slot(n); rows[n]!=Json::Null && !c.marks.archived && !c.relay.background() }).max_by_key(|&n|{ let c=a.slot(n); (a.filled(c),c.activity.get()) });
    if let Some(n)=current.or_else(latest) { a.select_slot(n); }
    else if a.create_slot() { a.start_as(sessions::starters()[0]); }
    for n in unread {
        let c=a.slot_mut(n);
        c.unread=true;
        if let Some(row)=c.unread_from { c.seen_rows=row; }
    }
    // 未读起点与阅读位置已在装入每条会话时放好，这里不再无条件跳转。
    Ok(())
}

// 工作区和会话目录共用核对逻辑。旧记录只导入问答，不能从不一致的权限记录恢复执行权。
fn saved_gemini(data:&Json,review:bool,full:bool)->Option<crate::gemini::Session> {
    use crate::gemini::{Access,Session};
    if data.get("transport")==&Json::Null || value(data,"transport")=="acp" && (data.get("access")==&Json::Null || value(data,"access")=="local") {
        if full { return None }
        let mut local=Session::direct();
        local.load_turns(data)?;
        local.stamp("已导入历史问答，后续消息将新建本机会话。");
        return Some(local)
    }
    let session=Session::load(data)?;
    let mode=session.access();
    ((mode==Access::Full)==full && (mode==Access::Review)==review).then_some(session)
}

/// 把一条保存的会话装进当前页签，返回它的显示编号。工作现场恢复与从会话目录重新打开共用。
/// history 为真表示用户从 Claude/Codex 历史入口打开：权限按入口承诺一律恢复为只读，不沿用保存时的完整权限或改动前询问。
fn load_row(a:&mut App,v:&Json,n:usize,history:bool)->io::Result<u64> {
    let id=value(v,"id");
    let review=v.get("review").bool();
    let full=v.get("full")==&Json::Bool(true);
    if review && full { return Err(INVALID.into()) }
    let access=if history { Permission::Read } else if full { Permission::Full } else if review { Permission::Review } else { Permission::Read };
    let (review,full)=if history { (false,false) } else { (review,full) };
    if v.get("subscription").get("temp").bool() {
        if v.get("claude").bool() { a.init_claude(None,History::claude()); }
        else { a.fresh(true); }
    } else if !matches!(v.get("gemini"),Json::Null) {
        a.init_gemini(saved_gemini(v.get("gemini"),review,full).ok_or(INVALID)?);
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
    if number>100_000_000 { return Err(INVALID.into()) }
    c.number=number as u32;
    // 旧现场没有活动时刻，按本次读入的时刻计，升级后不会被自动归档一次收走。
    c.activity.set(if v.get("activity").num().is_some() { v.get("activity").u64() } else { catalog::now() });
    if let [q,d,o]=v.get("position").arr() { c.position=Some((q.u64() as usize,d.u64() as usize,o.num().unwrap_or(0.) as f32)); }
    if let [q,d]=v.get("unreadAt").arr() { c.pending_unread=Some((q.u64() as usize,d.u64() as usize)); }
    c.turn=v.get("handoffTurn").u64();
    c.relay=relay::Ticket::load(v.get("relay"));
    c.reviews=changes::Reviews::load(v.get("reviews"));
    if let Some(patch)=c.reviews.turn() { c.patch_seen=patch.len(); c.patch=patch; }
    c.explicit=v.get("explicit").bool();
    c.flow=Flow::parse(value(v,"team"));
    if let Json::Bool(value)=v.get("redirect") { c.redirect=Some(*value); }
    c.cold=!id.is_empty();
    if !c.cold { c.relay.markers(&mut a.reader,false); }
    c.question=(v.get("question").u64() as usize).checked_sub(1);
    if c.gemini.is_some() && let Some(i)=c.question.take().filter(|&n|n<a.reader.history.questions.len()) {
        a.reader.jump(a.reader.history.questions[i].0);
        a.reader.nav_top=i.saturating_sub(2);
    }
    preferences::load(c,v.get("meter"));
    c.saved_title=value(v,"title").into();
    c.last=value(v,"last").into();
    c.marks=chat::Marks { name:value(v,"name").into(),pinned:v.get("pin").bool(),archived:v.get("archive").bool() };
    c.outcome=match v.get("outcome").u64() { 1=>Some(Change::Failed),2=>Some(Change::Partial),3=>Some(Change::Stopped),4=>Some(Change::Closed),5=>Some(Change::Interrupted),6=>Some(Change::Interrupted),_=>None };
    if c.outcome==Some(Change::Interrupted) { c.status=crate::language::tr("上次执行结果待核对，未自动重发","Check the last result. Nothing was resent.").into(); }
    if v.get("preview").bool() && c.relay.background() { a.sessions.previews.insert(c.key); }
    if v.get("folded").bool() { columns::keep_folded(c.key); }
    // 上次停在 CLI 那一面的，回到这个标签时接着开。
    c.cli_wait=v.get("cli").bool() && !c.temporary;
    c.cli_draft=value(v,"cliDraft").into();
    let (text,files)=load_draft(v.get("draft"))?;
    a.files=files;
    a.draft.replace(&text);
    a.draft.select(v.get("start").u64() as u32,v.get("end").u64() as u32);
    if !value(v,"origin").is_empty() && !text.is_empty() {
        c.draft_origin=Some(chat::DraftOrigin { title:value(v,"origin").into(),excerpt:value(v,"excerpt").into() });
    }
    if v.get("unsent").get("text").str().is_some() {
        let pending=load_draft(v.get("unsent"))?;
        if v.get("subscription").get("turn").u64()!=0 { c.unsent=Some(pending); }
        else { c.spare.push_back(pending); }
    }
    for saved in v.get("spare").arr() { c.spare.push_back(load_draft(saved)?); }
    // 顺便问草稿保持 BTW 身份：打开本会话的 BTW 抽屉时进入 BTW 输入框，不进主输入框与暂存。
    c.btw_draft=value(v,"btw").into();
    c.draft_present=!text.is_empty() || !a.files.empty();
    // 未读状态与未读起点一起装回，后面装入其他页签切走时不会把尚未标记的分割线当作已读收起。
    c.unread=v.get("unread").bool();
    // 同一会话固定一个正文文件、本地 Gemini 问答固定一个本地编号，重启后照旧沿用。
    c.closed_file=value(v,"closedFile").into();
    if c.gemini.as_ref().is_some_and(|g|g.id().is_empty()) {
        // 旧现场没记下本地编号的，按问答原文算出同一个编号，与关闭、删除时写进索引的那条对上。
        c.local_id=if value(v,"localId").starts_with("local-") { value(v,"localId").into() }
            else if v.get("gemini").get("turns").arr().is_empty() { String::new() } else { catalog::local_id_of(v.get("gemini")) };
    }
    #[cfg(not(test))]
    c.subscribe(v.get("subscription"),&a.directory,a.hwnd);
    // 正文已在本地：立即放回阅读位置与未读起点；其余等正文重建后再放。
    // 接回后台任务的会话要等 Host 重放完正文再放，不在重放前的空正文上放掉。
    // 放回了上翻位置或未读起点时不再跟随底部，切换页签时不会被拉到末尾。
    if !a.chat.cold && !a.chat.replaying && settle(&mut a.chat,&mut a.reader) { a.follow=false; }
    Ok(number)
}

/// 从会话目录重新打开已关闭的主会话。按关闭时的快照装进新页签，正文在显示时从原始记录重建。
pub(in crate::window) fn reopen_row(a:&mut App,row:&str,history:bool)->io::Result<()> {
    let v=Json::parse(row).filter(|v|matches!(v,Json::Obj(_))).ok_or(INVALID)?;
    if !a.chat.active { a.switch(true); }
    if !a.create_slot() { return Err(io::ErrorKind::WouldBlock.into()) }
    let fresh=a.chat.key;
    let created=a.sessions.active;
    if let Err(e)=load_row(a,&v,0,history) {
        // 装入失败时撤掉刚建的空页签，不留半成品。
        if a.chat.key==fresh && a.sessions.others.len()>0 { a.close_slot(created); }
        return Err(e)
    }
    let number=a.chat.number;
    let clash=(0..=a.sessions.others.len()).filter(|&i|i!=a.sessions.active).any(|i|a.slot(i).number==number);
    if clash { a.chat.number=a.next_number(); }
    else { a.sessions.highest.update(|n|n.max(number)); }
    a.chat.explicit=true;
    Ok(())
}

fn needs_recovery(d:&Json)->bool { d.get("panes").arr().iter().flat_map(Json::arr).any(worth) }

/// 这条记录里有没有不能丢的内容。
fn worth(v:&Json)->bool {
    let draft=v.get("draft");
    v.get("subscription").get("turn").u64()!=0 || !value(v,"cliDraft").trim().is_empty() || v.get("unsent").get("text").str().is_some() || !value(draft,"text").is_empty() || !draft.get("files").arr().is_empty() || !v.get("spare").arr().is_empty() || !value(v,"btw").is_empty()
        || !v.get("gemini").get("turns").arr().is_empty() || matches!(v.get("waiting"),Json::Obj(_)|Json::Bool(true)) || v.get("outcome").u64()>0
        || !matches!(v.get("relay"),Json::Null) || v.get("reviews").arr().iter().any(|p|!p.get("notes").arr().is_empty())
        || v.get("claude").bool() && !value(v,"id").is_empty() || Path::new(value(v,"path")).is_file()
}

/// 早于归属登记的旧快照里，通用对话这组窗口保存的会话就是它属于通用对话的明确证据，补登记。
/// 已有登记的不改；主工作树与非通用目录的会话本来就默认归主工作树，不登记。没有快照证据的旧会话不猜。
fn adopt(d:&Json) {
    let space=PathBuf::from(value(d,"dir"));
    if !space.is_absolute() || !crate::projects::is_general(&space) { return }
    for v in d.get("panes").arr().iter().flat_map(Json::arr) {
        // Gemini 的会话编号在内层存档里，外层编号不作数；外层为空或另有值都按内层登记。
        let gemini=matches!(v.get("gemini"),Json::Obj(_));
        let id=if gemini { value(v.get("gemini"),"id") } else { value(v,"id") };
        if id.is_empty() { continue }
        let agent=if gemini { "Gemini" } else if v.get("claude").bool() { "Claude" } else { "Codex" };
        OWNERS.with_borrow_mut(|m|{ m.entry(session_tag(agent,id)).or_insert_with(||key(&space)); });
    }
}

/// 去掉旧现场里已被较新目录收进列表或已删除的会话页签。
fn superseded_removed(j:&Json)->Json { without(j,catalog::superseded) }

/// 现场里去掉这几条会话的页签，其余字段原样保留。
fn without(j:&Json,drop:impl Fn(&Path,&Json)->bool)->Json {
    let mut out=j.clone();
    let Json::Obj(fields)=&mut out else { return out };
    let Some(Json::Arr(desks))=fields.get_mut("desks") else { return out };
    for d in desks.iter_mut() {
        let space=PathBuf::from(value(d,"dir"));
        let Json::Obj(desk)=d else { continue };
        let Some(Json::Arr(panes))=desk.get_mut("panes") else { continue };
        for rows in panes.iter_mut() {
            if let Json::Arr(rows)=rows { rows.retain(|v|!drop(&space,v)); }
        }
    }
    out
}

/// 旧现场里仍会装回页签的会话身份。
fn present_tags(j:&Json)->std::collections::BTreeSet<String> {
    j.get("desks").arr().iter().flat_map(|d|{
        let space=PathBuf::from(value(d,"dir"));
        d.get("panes").arr().iter().flat_map(Json::arr).filter_map(|v|catalog::row_tag(&space,v)).collect::<Vec<_>>()
    }).collect()
}

pub(super) fn restore(j:&Json)->io::Result<usize> {
    CLOSED.with_borrow_mut(|map|for item in j.get("closed").arr() {
        if let [tag,name,pin,archived]=item.arr() && let (Some(tag),Some(name))=(tag.str(),name.str()) {
            map.insert(tag.into(),chat::Marks { name:name.into(),pinned:pin.bool(),archived:archived.bool() });
        }
    });
    OWNERS.with_borrow_mut(|map|for item in j.get("owners").arr() {
        if let [tag,space]=item.arr() && let (Some(tag),Some(space))=(tag.str(),space.str()) { map.insert(tag.into(),space.into()); }
    });
    NOTES.with_borrow_mut(|map|for item in j.get("notes").arr() {
        let [tag,list]=item.arr() else { continue };
        let Some(tag)=tag.str() else { continue };
        let list=list.arr().iter().filter_map(|v|{
            // 旧现场没有第四项，按空处理。
            let [t,n,s,rest @ ..]=v.arr() else { return None };
            Some((t.u64(),n.u64() as usize,s.str()?.to_owned(),rest.first().and_then(|j|j.str()).unwrap_or("").to_owned()))
        }).collect::<Vec<_>>();
        // 接回来的存档里，同一条会话可能前后各有一份：同一问用后面的，超出上限先丢最早的。
        let all=map.entry(tag.into()).or_default();
        all.retain(|old|list.iter().all(|new|new.1!=old.1));
        all.extend(list);
        let extra=all.len().saturating_sub(NOTES_PER_SESSION);
        all.drain(..extra);
        if all.is_empty() { map.remove(tag); }
    });
    // 关闭或删除后、工作现场还没来得及自动保存就退出时，单独落盘的目录索引更新。按它恢复列表，
    // 旧现场里已收进列表或已删除的会话不再装回页签，不会丢掉刚关的会话，也不会带回已删除或过期的副本。
    catalog::observe_stamp(j.get("catalogStamp").u64());
    let newer=catalog::read_index().filter(|x|x.get("stamp").u64()>j.get("catalogStamp").u64());
    if let Some(x)=&newer { catalog::load_index(x); } else { catalog::load(j.get("catalog")); }
    let filtered;
    let j=if newer.is_some() {
        filtered=superseded_removed(j);
        // 已删除会话的旧名称、归档与轮次标记不随旧现场带回；重开后尚未再关的会话，旧现场里没有它的页签时放回列表。
        catalog::purge_gone();
        catalog::settle_open(&present_tags(&filtered));
        &filtered
    } else { j };
    for d in j.get("desks").arr() { adopt(d); }
    let gfx=current().ok_or(INVALID)?.apps[0].borrow().gfx.clone();
    for d in j.get("desks").arr() {
        let dir=PathBuf::from(value(d,"dir"));
        if !dir.is_absolute() { return Err(INVALID.into()) }
        if !crate::projects::real(&dir).is_dir() && !needs_recovery(d) { continue }
        let index=open_desk(&dir,gfx.clone()).map_err(|_|INVALID)?;
        let desk=DESKS.with_borrow(|ds|ds[index].clone());
        if desk.home.borrow().is_none() { desk.home.replace(d.get("home").str().map(PathBuf::from)); }
        for (app,rows) in desk.apps.iter().zip(d.get("panes").arr()) {
            install(&mut app.borrow_mut(),rows.arr())?;
        }
        // 没有存档的那一栏只垫着一张空白页，编号让开另一栏装回来的。
        for (i,_) in d.get("panes").arr().iter().take(2).enumerate().filter(|(_,rows)|rows.arr().is_empty()) {
            let (mut a,b)=(desk.apps[i].borrow_mut(),desk.apps[1-i].borrow());
            if (0..=b.sessions.others.len()).any(|n|b.slot(n).number==a.chat.number) { a.chat.number=a.next_number(); }
        }
        relay::recover(&desk,d.get("panes").arr());
        point_to_closed(&desk);
        // 装标签时光标到过哪一栏不算数。
        desk.side.set(d.get("side").num().map(|n|usize::from(n==1.)));
        desk.lead.set(None);
    }
    sidebar::recall(j.get("recent"));
    // 旧现场的左右栏可能属于两棵树，按当时侧栏选中的目录恢复整对，其余会话留在后台。那个目录没了就落到第一棵的左栏。
    let last=DESKS.with_borrow(|ds|ds.iter().position(|d|crate::projects::real(&d.dir).is_dir() && key(&d.dir)==key(Path::new(value(j,"selected")))));
    let (next,side)=last.map_or((0,0),|i|(i,usize::from(j.get("focus").u64()==1)));
    panes::enter(next,side).map_err(|_|INVALID)?;
    sidebar::reopen(j.get("tab").u64());
    Ok(panes::side())
}

pub(super) fn start(frame:HWND)->usize {
    let init=||->io::Result<usize>{
        let folder=PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(INVALID)?);
        if !folder.is_absolute() { return Err(INVALID.into()) }
        let file=folder.join("Deckline/Workbench/desk.bin");
        // 已关闭会话的整条记录各自加密成单独文件，不占工作现场的容量上限。
        catalog::set_folder(Some(folder.join("Deckline/Workbench/closed")));
        let (mut store,mut data)=match Store::load(file.clone()) {
            Ok(pair)=>pair,
            Err(error)=>{
                let Some(bytes)=Store::read(&file)? else { return Err(error) };
                // 两份均不可恢复时也能保存新草稿。第一次落盘会另存故障原件。
                sidebar::error(&format!("{} · {error}",crate::language::tr("无法读取存档，保留原件","Unreadable workspace. Original retained")));
                (Store { file:file.clone(),previous:Some(Store::stamp(&bytes)),aside:Some("damaged"),rejoined:None },None)
            }
        };
        if let Some(j)=&mut data && records::isolate(j) { store.aside.get_or_insert("partial"); }
        let recovered=store.aside.is_some();
        let mut waits=false;
        if let Some((kept,old))=rejoin::find(&file) {
            waits=data.as_ref().is_some_and(rejoin::live);
            if !waits {
                data=Some(match &data { Some(now)=>rejoin::join(old,now,catalog::read_index().as_ref()),None=>old });
                store.rejoined=Some(kept);
            }
        }
        let rejoined=store.rejoined.is_some();
        STORE.set(Some(store));
        AUTO.with_borrow_mut(|a|a.window=frame);
        let initial=current().ok_or(INVALID)?;
        let restored=data.as_ref().is_some_and(|j|j.get("desks").arr().iter().any(|d|key(Path::new(value(d,"dir")))==key(&initial.dir)));
        let side=if let Some(j)=data {
            crate::bridge::previous(value(&j,"host"));
            screens::placement::remember(j.get("windows"));
            changes::set_widths(j.get("diffWidths"));
            let focus=restore(&j)?;
            relay::remember(value(&j,"orders"));
            focus
        } else {
            // 工作现场还没保存过时，仍按单独落盘的目录索引找回已关闭的会话。
            if let Some(x)=catalog::read_index() { catalog::load_index(&x); catalog::settle_open(&Default::default()); }
            0
        };
        if !restored { stock(&initial); }
        if recovered { sidebar::error(crate::language::tr("已恢复可用会话，异常记录已隔离，原文件已保留","Recovered available sessions. The original file is kept.")); }
        if rejoined {
            changed();
            sidebar::note(crate::language::tr("已接回之前的全部会话","Your earlier chats are back."),sidebar::Tone::Good);
        } else if waits { sidebar::error(crate::language::tr("还有任务在后台运行。等它们结束后重开工作台，就能接回之前的会话","Tasks are still running. Reopen after they finish to bring back your earlier chats.")); }
        Ok(side)
    };
    init().unwrap_or_else(|e|{
        // 没能装回来的会话还在原文件里，下次保存时另存，不当成普通备份覆盖掉。
        STORE.with_borrow_mut(|s|if let Some(s)=s { s.aside=Some("damaged"); s.rejoined=None; });
        sidebar::error(&format!("{} · {e}",crate::language::tr("工作现场未能完整恢复，原记录已保留","Workspace recovery failed. Original kept.")));
        0
    })
}
