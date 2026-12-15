//! 会话与本地预览分开保管。切换时交换阅读器、草稿、查找内容，绝不把预览文件拼到请求里。
use super::*;
use crate::codex::{Client,Entry,Event};
use workspace::{record,Change};
use std::collections::{HashMap,VecDeque};

type Draft=(String,attachments::Attachments);

// 每个会话最多排一条。显式点击排队后冻结原文和附件，不借用正在编辑的新草稿。
struct Queued {
    redirect:bool,
    power_epoch:u64,
    turn:u64,
    settings:Option<crate::codex::usage::Settings>,
    draft:Draft,
}

// 还没有服务端编号时，各模式也必须分开，避免将临时内容带入保存会话。
fn note_key(id:&str,temporary:bool,access:Permission) -> &str {
    if !id.is_empty() { id } else if temporary { ":temporary" } else if access==Permission::Full { ":full" } else if access==Permission::Review { ":review" } else { ":new" }
}
use std::sync::mpsc::TryRecvError;

pub(super) const POLL: usize = 2;
pub(super) const MAX_HANDOFF:usize=64*1024;

#[derive(Default)]
struct Note {
    next:Option<crate::codex::usage::Settings>,
    draft: String,
    files: attachments::Attachments,
    spare: VecDeque<Draft>,
    query: String,
    question: Option<usize>,
}

pub(super) struct DraftOrigin {
    pub title:String,
    pub excerpt:String,
}

#[derive(Default,Clone)]
pub(super) struct Marks {
    pub name:String,
    pub pinned:bool,
    pub archived:bool,
}

pub(super) struct Chat {
    // 同项目同栏里的显示编号，关闭前面的会话不影响它。实际投递仍核对 key 与 turn。
    pub number:u32,
    pub relay:workspace::relay::Ticket,
    pub marks:Marks,
    pub finished:Option<Instant>,
    pub outcome:Option<Change>,
    pub path:PathBuf,
    pub cold:bool,
    pub question:Option<usize>,
    pub saved_title:String,
    pub key:u64,
    pub turn:u64,
    pub(super) started:Option<Instant>,
    pub(super) pulse:u128,
    pub(super) patch:String,
    pub(super) patch_seen:usize,
    pub(super) reviews:workspace::changes::Reviews,
    pub(super) patch_large:bool,
    pub(super) last_time:String,
    steering:Option<Draft>,
    pub subject:String,
    pub active: bool,
    pub busy: bool,
    pub stopping: bool,
    pub status: String,
    pub meter: meter::Meter,
    pub temporary: bool,
    pub access: Permission,
    pub tasks: tasks::Tasks,
    pub menu: bool,
    pub loading: bool,
    pub listing: bool,
    pub unread: bool,
    pub entries: Vec<Entry>,
    pub top: usize,
    pub id: String,
    notes: HashMap<String,Note>,
    pub disconnected: bool,
    pub(super) client: Option<Client>,
    pub(super) claude:Option<crate::claude::Session>,
    pub(super) gemini:Option<crate::gemini::Session>,
    pub(super) agents:usize,
    pub(super) last_reply:Option<String>,
    pub(super) complete:bool,
    pub(super) explicit:bool,
    pub(super) parked: Reader,
    unsent: Option<Draft>,
    queued:Option<Queued>,
    pub(super) draft: String,
    pub(super) draft_origin:Option<DraftOrigin>,
    pub(super) draft_present:bool,
    pub(super) selection:(u32,u32),
    pub(super) files: attachments::Attachments,
    pub(super) spare: VecDeque<Draft>,
    pub(super) query: String,
    pub(super) follow: bool,
}

impl Chat {
    pub fn sleep_if_idle(&mut self)->bool {
        if self.relay.live() || self.busy || self.stopping || self.disconnected || self.queued() || self.tasks.pending().is_some() { return false }
        let Some(session)=self.claude.as_mut().filter(|s|s.started() && s.project.as_ref().is_some_and(|p|p.resume)) else { return false };
        session.sleep();
        self.finished=None;
        self.status="已休眠，发送时恢复".into();
        true
    }
    pub fn project(&self)->Option<&crate::claude::project::Project> { self.claude.as_ref()?.project.as_ref() }
    pub fn asleep(&self)->bool { self.claude.as_ref().is_some_and(crate::claude::Session::asleep) }
    pub fn provider(&self)->Agent {
        if self.gemini.is_some() { Agent::Gemini } else if self.claude.is_some() { Agent::Claude } else { Agent::Codex }
    }
    pub fn agent(&self)->&'static str { self.provider().name() }

    pub fn mode(&self)->&'static str {
        if let Some(s)=&self.gemini { s.access().label() } else if self.temporary { "临时" } else { self.access.label() }
    }

    pub fn has_spare(&self)->bool { !self.spare.is_empty() }
    pub(super) fn has_saved_drafts(&self)->bool { self.notes.keys().any(|id|self.has_draft(id)) }
    pub(super) fn has_notes(&self)->bool { !self.notes.is_empty() }
    pub(super) fn has_diff(&self)->bool { !self.patch.is_empty() || self.reviews.has_turn() }

    pub fn display_status(&self)->&str {
        if crate::language::is_en() && (matches!(self.status.as_str(),"等待发送"|"Claude 临时会话，关闭后不保留"|"写文件和运行命令前逐次确认"|"可读取项目，记录保存在本机") ||
            self.gemini.as_ref().is_some_and(|g|self.status==g.access().hint())) {
            return if self.temporary { "Not saved to history" } else { self.access.hint(self.agent()) }
        }
        &self.status
    }

    pub fn native_gemini(&self)->bool { self.gemini.is_some() }

    pub(super) fn backup_drafts(&self)->impl Iterator<Item=&Draft> {
        self.unsent.iter().chain(self.steering.iter()).chain(self.queued.iter().map(|q|&q.draft)).chain(&self.spare)
    }

    pub fn queued(&self) -> bool { self.queued.is_some() }

    pub(super) fn steering(&self)->bool { self.steering.is_some() }

    pub(super) fn diff_label(&self)->String {
        if self.patch_large { return "   ·   差异过大，请查工作区".into() }
        if self.patch.is_empty() { return String::new() }
        let (mut plus,mut minus)=(0,0);
        for line in self.patch.lines() {
            if line.starts_with('+') && !line.starts_with("+++ ") { plus+=1; }
            if line.starts_with('-') && !line.starts_with("--- ") { minus+=1; }
        }
        format!("   ·   改动 +{plus} −{minus}")
    }

    pub fn pause_queue(&mut self) -> bool {
        if let Some(q)=self.queued.take() {
            self.spare.push_front(q.draft);
            self.status="排队已暂停".into();
            return true
        }
        false
    }
    #[cfg(test)]
    pub fn generating(&self) -> bool { self.busy && self.unsent.is_none() }

    pub fn polling(&self) -> bool {
        self.busy || self.loading || self.listing || self.meter.loading || self.claude.as_ref().is_some_and(|s|s.exit_pending)
    }

    fn set_subject(&mut self,text:&str) {
        self.subject=if self.claude.is_some() && self.temporary { "Claude 临时会话".into() }
            else { text.lines().next().unwrap_or("").trim().chars().take(80).collect::<String>().replace("**","").replace('`',"") };
    }

    pub fn can_swap(&self) -> bool { self.active && !self.menu && !self.busy && !self.spare.is_empty() }

    pub fn has_draft(&self,id:&str) -> bool {
        self.notes.get(id).is_some_and(|note| !note.draft.is_empty() || !note.files.empty() || !note.spare.is_empty())
    }

    pub fn new(dir:&std::path::Path,side:usize) -> Self {
        Self {
            started:None,pulse:0,patch:String::new(),patch_seen:0,reviews:Default::default(),patch_large:false,last_time:String::new(),steering:None,
            number:1,key:next_key(),turn:0,explicit:false,subject:String::new(),relay:Default::default(),
            marks:Marks::default(),finished:None,outcome:None,
            path:PathBuf::new(),cold:false,question:None,saved_title:String::new(),
            draft_origin:None,draft_present:false,
            queued:None,
            active:false, busy:false, stopping:false, status:"等待发送".into(), meter:Default::default(), client:None,
            access:Permission::Read,tasks:Default::default(),claude:None,gemini:None,agents:0,last_reply:None,complete:false,
            unsent:None,spare:Default::default(),files:Default::default(),parked:Reader::new(History::welcome_at(false,dir,side)), draft:String::new(), selection:(0,0),query:String::new(), follow:false,
            listing:false,unread:false,temporary:false,menu:false,loading:false,entries:Vec::new(),top:0,id:String::new(),notes:HashMap::new(),disconnected:false,
        }
    }

    pub fn shutdown(&mut self,limit:Instant) {
        if let Some(session)=&mut self.claude { session.finish_shutdown(limit); }
        if let Some(session)=&mut self.gemini { session.shutdown(limit); }
        if let Some(client) = self.client.take() { client.shutdown(); }
    }
}

impl App {
    pub(super) fn change_thread(&mut self, id: String, model: String, history: History, temporary: bool) {
        self.activate(id,model,history,temporary,Permission::Read);
    }

    fn activate(&mut self,id:String,model:String,mut history:History,temporary:bool,access:Permission) {
        let chat = &mut self.chat;
        chat.pause_queue();
        self.files.close();
        if !chat.temporary || chat.id.is_empty() {
            chat.notes.insert(note_key(&chat.id,chat.temporary,chat.access).into(),Note {
                spare:std::mem::take(&mut chat.spare),
                next:chat.meter.next.take(),
                files:std::mem::take(&mut self.files),draft:self.draft.text(),query:self.search.text(),question:self.reader.reading_question(),
            });
        }
        let note = chat.notes.remove(note_key(&id,temporary,access)).unwrap_or_default();
        chat.spare=note.spare;
        chat.meter.reset(std::mem::take(&mut history.last),model,note.next);
        self.files=note.files;
        self.draft.replace(&note.draft);
        self.search.replace(&note.query);
        self.reader = Reader::new(history);
        if let Some(i) = note.question.filter(|&i| i<self.reader.history.questions.len()) {
            self.reader.jump(self.reader.history.questions[i].0);
            self.reader.nav_top = i.saturating_sub(2);
        } else { self.reader.tail(); }
        chat.id = id;
        chat.last_reply=None;
        chat.complete=false;
        chat.key=next_key();
        chat.relay=Default::default();
        chat.marks=workspace::restore::marks(&self.directory,"Codex",&chat.id);
        chat.path.clear();
        chat.cold=false;
        chat.question=None;
        chat.saved_title.clear();
        chat.outcome=None;
        chat.finished=None;
        chat.turn=0;
        chat.patch.clear();
        chat.patch_large=false;
        chat.last_time.clear();
        chat.started=None;
        chat.draft_origin=None;
        chat.subject.clear();
        chat.unread=false;
        chat.access=access;
        chat.tasks=Default::default();
        self.answer.clear();
        chat.temporary = temporary;
        chat.disconnected = false;
        chat.menu = false;
        chat.entries.clear();
        self.info.clear();
        chat.status = if chat.id.is_empty() { "等待发送" } else { "已恢复会话" }.into();
        self.poll_files();
        // 从磁盘恢复可能晚于用户切到另一栏或开始搜索。
        if unsafe { GetFocus()==self.hwnd } { self.draft.focus(false); }
    }

    pub(super) fn fresh(&mut self, temporary: bool) {
        if self.chat.loading || self.chat.busy { return }
        if let Some(c) = &self.chat.client { c.new_thread(); }
        self.change_thread(String::new(),String::new(),History::welcome_at(temporary,&self.directory,self.side),temporary);
    }

    pub(super) fn review_thread(&mut self) {
        if self.chat.loading || self.chat.busy { return }
        if let Some(c)=&self.chat.client { c.new_thread(); }
        self.activate(String::new(),String::new(),History::review(),false,Permission::Review);
    }

    pub(super) fn full_thread(&mut self) {
        if self.chat.loading || self.chat.busy { return }
        if let Some(c)=&self.chat.client { c.new_thread(); }
        self.activate(String::new(),String::new(),History::full(),false,Permission::Full);
    }

    pub(super) fn browse(&mut self, hwnd: HWND, selected: Option<Entry>) {
        self.reset_saved();
        let id=selected.as_ref().map(|e|&e.id);
        self.files.close();
        self.chat.meter.close();
        self.chat.tasks.save_answer(&self.answer);
        self.chat.tasks.close();
        if self.chat.loading || self.details.is_some() {
            self.info = "请等当前操作结束后再切换会话".into();
            return
        }
        if (self.chat.menu && id.is_none()) || (id==Some(&self.chat.id) && !self.chat.disconnected) {
            self.chat.menu=false;
            self.chat.entries.clear();
            if self.chat.disconnected { self.chat.status="连接已断开，请从历史恢复或新建会话".into(); }
            return
        }
        if self.chat.claude.is_some() || self.chat.gemini.is_some() {
            // 先显示已打开的会话，点「项目历史」再读取工作台保存的列表。
            self.chat.menu=true;
            self.chat.top=0;
            self.sessions.confirm=None;
            return
        }
        if let Some(key)=id {
            if self.chat.listing { return }
            if other_pane(self.hwnd,|peer|peer.has_thread(key))==Some(true) {
                self.info="会话已在另一栏打开".into();
                return
            }
            if let Some(i)=self.sessions.others.iter().position(|c|&c.id==key) {
                self.select_slot(i+usize::from(i>=self.sessions.active));
                return
            }
            if self.chat.id!=*key && self.occupied() && !self.create_slot() { return }
        }
        self.connect();
        let chat = &mut self.chat;
        if unsafe { SetTimer(Some(hwnd),POLL,16,None) }==0 {
            self.info = "窗口无法接收会话信息".into();
            return
        }
        chat.menu=true;
        chat.top=0;
        self.sessions.confirm=None;
        let client=chat.client.as_ref().unwrap();
        let sent = if let Some(entry)=selected {
            chat.status="正在读取对话记录…".into();
            chat.loading=true;
            client.open(entry)
        } else {
            if chat.listing { return }
            chat.entries.clear();
            chat.listing=true;
            if !chat.busy { chat.status="正在读取本工作区的会话…".into(); }
            client.list()
        };
        if !sent {
            chat.loading=false;
            chat.listing=false;
            chat.meter.loading=false;
            chat.meter.stale=true;
            chat.client=None;
            chat.disconnected=!chat.id.is_empty();
            chat.status="服务已退出，请重新打开会话列表".into();
            if chat.busy { self.finish_disconnected(); }
        }
    }

    pub(super) fn switch(&mut self, live: bool) {
        if live==self.chat.active { return }
        self.reader.release_images();
        if self.chat.loading { self.info="请等待会话加载完成".into(); return }
        if self.replay.is_some() || self.loading.is_some() || self.details.is_some() {
            self.info = "请先停止回放或等待文件读完".into();
            return
        }
        let chat = &mut self.chat;
        if !live { chat.pause_queue(); }
        chat.menu = false;
        chat.entries.clear();
        chat.meter.close();
        chat.tasks.save_answer(&self.answer);
        chat.tasks.close();
        self.files.close();
        std::mem::swap(&mut self.files,&mut chat.files);
        std::mem::swap(&mut self.reader,&mut chat.parked);
        std::mem::swap(&mut self.follow,&mut chat.follow);
        let (a,b)=std::mem::replace(&mut chat.selection,self.draft.selection());
        self.draft.replace(&std::mem::replace(&mut chat.draft,self.draft.text()));
        self.draft.select(a,b);
        self.search.replace(&std::mem::replace(&mut chat.query,self.search.text()));
        self.info.clear();
        chat.active = live;
        if live && chat.unread && !chat.cold && !self.reader.overlay_open() { workspace::seen(chat.key); chat.unread=false; }
        if !live && self.name.is_empty() { self.preview_example(); }
        if unsafe { IsWindowVisible(self.hwnd).as_bool() } { self.draft.focus(false); }
    }

    pub(super) fn swap_draft(&mut self) {
        if !self.chat.can_swap() { return }
        let Some((text,files))=self.chat.spare.pop_front() else { return };
        self.chat.draft_origin=None;
        self.files.close();
        let current=self.draft.text();
        if !current.is_empty() || !self.files.empty() {
            self.chat.spare.push_back((current,std::mem::take(&mut self.files)));
        }
        self.draft.replace(&text);
        self.files=files;
        self.poll_files();
        self.draft.focus(false);
    }

    pub(super) fn toggle_queue(&mut self) {
        if self.chat.relay.live() { self.info="接力期间草稿会保留，不会自动发送".into(); return }
        if !self.chat.active || self.chat.menu || !self.chat.busy { return }
        if let Some(q)=self.chat.queued.take() {
            self.return_queued(q.draft,"已撤回排队");
            return
        }
        if self.chat.stopping || self.chat.tasks.pending().is_some() || self.chat.disconnected || !self.chat.tasks.can_continue() {
            self.info="当前任务暂停中，草稿已保留".into();
            return
        }
        let draft=self.draft.text();
        if let Err(e)=self.prepare_message(&draft,&self.files) { self.info=e; return }
        self.files.close();
        self.chat.queued=Some(Queued { redirect:false,power_epoch:workspace::POWER_EPOCH.get(),turn:self.chat.turn,settings:self.chat.meter.next.clone(),draft:(draft,std::mem::take(&mut self.files)) });
        self.draft.clear();
        self.info.clear();
        self.draft.focus(false);
    }

    pub(super) fn send_busy(&mut self,withdraw:bool) {
        if self.chat.queued() {
            if withdraw { self.toggle_queue(); } else { self.info="已有一条排队消息，当前草稿已保留".into(); }
            return
        }
        if self.chat.steering() || self.chat.stopping || self.chat.relay.live() || self.chat.tasks.pending().is_some() ||
            self.chat.disconnected || !self.chat.active || self.chat.menu || !self.chat.busy {
            self.info="当前无法追加，草稿已保留".into();
            return
        }
        if !workspace::redirect() {
            self.toggle_queue();
            return
        }
        if self.chat.unsent.is_some() {
            self.info="正在等待接收确认，稍后再追加".into();
            return
        }
        if self.chat.claude.is_some() || self.chat.native_gemini() {
            self.toggle_queue();
            if let Some(q)=&mut self.chat.queued {
                q.redirect=true;
                if let Some(s)=&self.chat.claude { s.stop(); }
                if let Some(s)=&self.chat.gemini { s.stop(); }
                self.chat.stopping=true;
                self.chat.status=format!("正在停止 {}，确认停止后发送新消息",self.chat.agent());
            }
            return
        }
        let draft=self.draft.text();
        let (prompt,_)=match self.prepare_message(&draft,&self.files) {
            Ok(v)=>v,Err(e)=>{self.info=e; return}
        };
        if !self.chat.client.as_ref().is_some_and(|c|c.steer(self.chat.turn,prompt)) {
            self.info="未能追加，草稿已保留".into();
            return
        }
        self.files.close();
        self.chat.steering=Some((draft,std::mem::take(&mut self.files)));
        self.draft.clear();
        self.info.clear();
        self.chat.status="追加中，正在等待 Codex 确认".into();
    }

    fn return_queued(&mut self,draft:Draft,reason:&str) {
        if self.chat.active && self.draft.text().is_empty() && self.files.empty() {
            self.files=draft.1;
            self.draft.replace(&draft.0);
            self.info=format!("{reason}，已放回输入框");
        } else {
            self.chat.spare.push_front(draft);
            self.chat.status=reason.to_string();
            if self.chat.active { self.info=self.chat.status.clone(); }
        }
    }

    fn prepare_message(&self,draft:&str,files:&attachments::Attachments) -> std::result::Result<(crate::codex::Prompt,String),String> {
        if !self.directory.is_dir() { return Err("工作目录已移走，消息未发送，请刷新项目列表".into()) }
        let (prompt,summary)=files.prepare(draft)?;
        if self.chat.claude.is_some() && !prompt.images.is_empty() {
            return Err("Claude 只接收文字，请移除图片再发送".into())
        }
        if !prompt.images.is_empty() && self.chat.meter.text_only() {
            return Err("所选模型只支持文字，请换模型或移除图片".into())
        }
        Ok((prompt,summary))
    }

    fn finish_queue(&mut self,success:bool) {
        let Some(q)=self.chat.queued.take() else { return };
        if success && q.power_epoch==workspace::POWER_EPOCH.get() && q.turn==self.chat.turn && q.settings==self.chat.meter.next && (self.chat.client.is_some() || self.chat.claude.is_some() || self.chat.gemini.is_some()) &&
            self.chat.active && !self.chat.disconnected && !self.chat.asleep() && !self.chat.menu && !self.chat.loading && !self.chat.meter.open() &&
            !self.chat.tasks.open() && self.follow && workspace::foreground(self.hwnd) &&
            let Ok((prompt,summary))=self.prepare_message(&q.draft.0,&q.draft.1) &&
            self.start_turn(prompt,&summary) {
            self.chat.unsent=Some(q.draft);
            self.info="已发送排队消息".into();
            return
        }
        self.return_queued(q.draft,"排队消息未发送");
    }

    pub(super) fn submit(&mut self, hwnd: HWND) {
        if !self.chat.active { self.trial(hwnd); return }
        if self.chat.disconnected {
            self.info="连接已断开，请从会话列表恢复或新建".into();
            return
        }
        if self.chat.menu || self.chat.loading || self.chat.cold { self.info="请先选择会话或等记录加载完成".into(); return }
        self.info.clear();
        if self.chat.busy {
            self.chat.relay.cancel();
            if let Some(q)=self.chat.queued.take() { self.return_queued(q.draft,"排队已取消"); }
            if let Some(session)=&self.chat.gemini {
                session.stop();
                self.chat.stopping=true;
                self.chat.tasks.close();
                self.chat.status="正在停止 Gemini…".into();
            } else if let Some(session)=&self.chat.claude {
                session.stop();
                self.chat.tasks.close();
                self.chat.stopping=true;
                self.chat.status="正在停止…".into();
            } else if let Some(client) = &self.chat.client {
                client.stop();
                self.chat.tasks.save_answer(&self.answer);
                self.chat.tasks.close();
                self.chat.stopping = true;
                self.chat.status = "正在停止…".into();
            }
            return
        }
        if self.chat.relay.live() { self.info="接力中，点上方接力按钮可暂停或取消后续步骤".into(); return }
        let draft=self.draft.text();
        let (prompt,summary)=match self.prepare_message(&draft,&self.files) {
            Ok(data)=>data,
            Err(e)=>{ self.info=e; self.draft.focus(false); return }
        };
        if unsafe { SetTimer(Some(hwnd),POLL,16,None) }==0 {
            self.info = "窗口无法接收回复，消息未发送".into();
            return
        }
        if self.chat.claude.is_none() && self.chat.gemini.is_none() { self.connect(); }
        if !self.start_turn(prompt,&summary) { return }
        self.files.close();
        self.chat.unsent=Some((draft,std::mem::take(&mut self.files)));
        self.draft.clear();
        self.poll_files();
        self.draft.focus(false);
    }

    // 后续步骤直接发给绑定的会话，不读取输入框，也不切换用户正在看的页面。
    pub(super) fn send_relay(&mut self,text:String,summary:&str,original:Option<String>)->std::result::Result<(),&'static str> {
        if unsafe { SetTimer(Some(self.hwnd),POLL,16,None) }==0 { return Err("接收回复失败，未发送") }
        self.connect();
        let info=std::mem::take(&mut self.info);
        let sent=self.start_turn(crate::codex::Prompt {text,images:Vec::new()},summary);
        self.info=info;
        if !sent { return Err("会话未能启动，请检查连接，未自动重发") }
        if let Some(draft)=original {
            self.chat.unsent=Some((draft,std::mem::take(&mut self.files)));
            self.draft.clear();
            self.sync_draft_badge();
            self.info.clear();
        }
        Ok(())
    }

    fn start_turn(&mut self,mut prompt:crate::codex::Prompt,summary:&str) -> bool {
        let channel=self.dispatch_prompt(&mut prompt.text);
        let images=prompt.images.clone();
        if let Some(session)=&mut self.chat.gemini {
            if let Err(e)=session.submit_message(&self.directory,prompt.text,summary,self.chat.meter.next.clone(),prompt.images) {
                self.info=e.into();
                return false
            }
        } else if let Some(session)=&mut self.chat.claude {
            if let Err(e)=session.submit_with_settings(prompt.text,summary,self.chat.meter.next.clone()) {
                self.chat.disconnected=session.started();
                self.info=e;
                return false
            }
        } else if !self.chat.client.as_ref().is_some_and(|client|client.send(prompt,self.chat.temporary,self.chat.access,self.chat.meter.next.clone())) {
            self.chat.client = None;
            self.chat.listing=false;
            self.chat.meter.loading=false;
            self.chat.disconnected = !self.chat.id.is_empty();
            self.chat.status = "连接已断开，请从会话列表恢复或新建".into();
            return false
        }
        let first = self.chat.turn==0 && self.chat.id.is_empty();
        if !self.chat.relay.live() { self.chat.relay.manual(); }
        self.chat.last_reply=Some(String::new());
        self.chat.complete=false;
        self.chat.meter.begin();
        self.meter_submitted();
        self.chat.started=Some(Instant::now());
        self.chat.patch.clear();
        self.chat.patch_large=false;
        self.chat.last_time.clear();
        self.chat.tasks=Default::default();
        self.chat.turn=next_key();
        self.bind_dispatch(channel);
        self.chat.marks.archived=false;
        self.chat.outcome=None;
        self.chat.finished=None;
        self.chat.draft_origin=None;
        self.chat.unread=false;
        self.chat.set_subject(summary);
        let agent=self.chat.agent();
        let (reader,follow)=if self.chat.active { (&mut self.reader,&mut self.follow) } else { (&mut self.chat.parked,&mut self.chat.follow) };
        if !self.chat.relay.receive(reader,agent,*follow,self.chat.gemini.as_mut()) {
            reader.begin_with_images(summary,agent,images);
            *follow=true;
        }
        self.chat.busy = true;
        self.chat.stopping = false;
        self.chat.status = if first { format!("正在连接 {}…",self.chat.agent()) } else { "正在发送…".into() };
        true
    }

    fn restore_unsent(&mut self) {
        let chat=&mut self.chat;
        let Some((draft,files))=chat.unsent.take() else { return };
        if chat.active && self.files.empty() && self.draft.text().is_empty() {
            self.files=files;
            self.draft.replace(&draft);
        } else if !chat.active && chat.files.empty() && chat.draft.is_empty() {
            let end=draft.encode_utf16().count() as u32;
            chat.selection=(end,end);
            chat.files=files;
            chat.draft=draft;
        } else {
            chat.spare.push_front((draft,files));
            chat.status="上条未发出".into();
        }
    }

    fn finish_disconnected(&mut self) {
        self.bind_dispatch(None);
        if self.chat.relay.live() {
            let _=workspace::relay::finish(self,false);
            self.chat.outcome=Some(Change::Closed);
            record(self.hwnd,&self.chat,Change::Closed,"服务断开，接力已中断");
        }
        self.chat.pause_queue();
        self.chat.busy=false;
        self.chat.stopping=false;
        self.chat.meter.finish();
        self.reader.finish(false);
        self.chat.tasks.finish();
        if let Some(draft)=self.chat.steering.take() { self.return_queued(draft,"追加未获确认，请先核对记录"); }
        self.restore_unsent();
    }

    pub(super) fn poll(&mut self, hwnd: HWND) -> bool {
        let mut changed=self.poll_chat(64);
        // 后台只合并数据，只有待操作、结束等可见状态变化才触发重绘。
        for i in 0..self.sessions.others.len() {
            if !self.sessions.others[i].polling() { continue }
            std::mem::swap(&mut self.chat,&mut self.sessions.others[i]);
            changed|=self.poll_chat(24);
            std::mem::swap(&mut self.chat,&mut self.sessions.others[i]);
        }
        if !self.chat.polling() && !self.sessions.others.iter().any(Chat::polling) {
            unsafe { let _=KillTimer(Some(hwnd),POLL); }
        }
        changed
    }

    fn poll_chat(&mut self,budget:usize) -> bool {
        if !self.chat.polling() { return false }
        let pending=self.chat.tasks.pending();
        let mut update = self.chat.meter.tick() && self.chat.active;
        if let Some(at)=self.chat.started && self.chat.busy && motion::enabled() && workspace::foreground(self.hwnd) && unsafe { GetForegroundWindow()==GetAncestor(self.hwnd,GA_ROOT) }
            && (self.chat.active || !self.chat.unread && pending.is_none() && !self.chat.relay.needs_decision(self.chat.key)) {
            let pulse=at.elapsed().as_millis()/100;
            if pulse!=self.chat.pulse { self.chat.pulse=pulse; update=true; }
        }
        let mut stopped = false;
        let mut completed=false;
        let running = self.chat.busy;
        let mut text = String::new();
        // 每次合并一批增量，给键盘、滚轮和窗口重绘留出时间。
        for _ in 0..budget {
            let next=if let Some(session)=&mut self.chat.gemini { session.next() }
                else if let Some(session)=&mut self.chat.claude { session.next() }
                else if let Some(client)=&self.chat.client { client.events.try_recv() } else { break };
            let event = match next {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Event::Closed("服务已断开".into()),
            };
            let chat = &mut self.chat;
            match event {
                Event::Models(models) => {
                    if matches!(chat.meter.tab,meter::Tab::Effort(_)) { chat.meter.tab=meter::Tab::Models; }
                    chat.meter.models=models;
                }
                Event::Defaults(defaults) => chat.meter.defaults=defaults,
                Event::Limits(snapshot) => {
                    chat.meter.stale=snapshot.is_none();
                    if let Some(limits)=snapshot { chat.meter.limits=limits; }
                }
                Event::Rolling(update) => chat.meter.limits.merge(update),
                Event::Inspected => {
                    chat.meter.loading=false;
                    if !chat.busy && chat.id.is_empty() && !chat.loading {
                        chat.status=if chat.meter.stale { "额度未刷新，可稍后重试" } else { "发送时新建会话" }.into();
                    }
                }
                Event::Usage(usage) => chat.meter.last.tokens=Some(usage),
                Event::ClaudeUsage(usage)=>chat.meter.claude_turn=Some(usage),
                Event::ClaudeContext(used,size)=>chat.meter.claude_live=Some((used,size)),
                Event::Duration(ms) => chat.meter.last.duration=Some(ms),
                Event::Rerouted(model) => chat.meter.routed=model,
                Event::Settings(actual) => {
                    if chat.meter.confirm(actual) && chat.active {
                        self.info="服务返回的设置与选择不同，已显示实际设置".into();
                    }
                }
                Event::Request(request,history) => {
                    if chat.pause_queue() && chat.active { self.info="排队已暂停".into(); }
                    chat.tasks.push(request,*history);
                    workspace::relay::sync_request(chat);
                    if let Some((key,label,detail))=chat.tasks.items().last() {
                        record(self.hwnd,chat,Change::Request(key,label),detail);
                    }
                }
                Event::Resolved(request) => {
                    record(self.hwnd,chat,Change::Resolved,request.label());
                    if chat.tasks.resolve(&request) {
                        if chat.active { self.answer.clear(); }
                        if chat.active && !chat.stopping { chat.status=format!("请求已处理，等待 {} 继续",chat.agent()); }
                    }
                    workspace::relay::sync_request(chat);
                }
                Event::Plan(plan) => { chat.tasks.plan(plan); workspace::notify(); }
                Event::Listed(mut entries) => {
                    if chat.active {
                        other_pane(self.hwnd,|peer|entries.retain(|e|!peer.has_thread(&e.id)));
                        entries.retain(|e| (e.id!=chat.id || chat.disconnected) &&
                            !self.sessions.others.iter().any(|c|c.id==e.id && !c.disconnected));
                    }
                    chat.listing=false;
                    if !chat.busy { chat.status=format!("本工作区共 {} 条已保存会话",entries.len()); }
                    if chat.active && chat.menu { chat.entries=entries; }
                }
                Event::NotLoaded(e) => { chat.loading=false; chat.listing=false; chat.status=e; }
                Event::Restored { id,model,history,path } => {
                    chat.loading = false;
                    debug_assert!(chat.active);
                    self.change_thread(id,model,*history,false);
                    self.chat.path=path;
                    return true
                }
                Event::Ready { model,effort,id,path } => {
                    if !path.as_os_str().is_empty() { chat.path=path; }
                    chat.id = id;
                    chat.meter.last.settings=crate::codex::usage::Settings { model,effort };
                    if !chat.stopping { chat.status = "已连接，正在发送…".into(); }
                }
                Event::Running => {
                    chat.relay.accept(chat.key,chat.turn);
                    chat.unsent=None;
                    if !chat.stopping { chat.status="正在处理…".into(); }
                    record(self.hwnd,chat,Change::Running,&chat.subject);
                }
                Event::Denied(s)=>{
                    chat.tasks.record(history::operation::State::Declined);
                    if chat.pause_queue() && chat.active { self.info="请求未获授权，排队已暂停".into(); }
                    chat.status=s;
                }
                Event::Activity(s) => {
                    if s.starts_with("停止失败") { chat.stopping=false; }
                    if !chat.stopping { chat.status=s; }
                    if chat.gemini.is_some() { workspace::progress(); }
                }
                Event::Image(data)=>{
                    let (reader,follow)=if chat.active { (&mut self.reader,self.follow) } else { (&mut chat.parked,chat.follow) };
                    if !text.is_empty() { reader.append(&text,follow); text.clear(); }
                    reader.generated_image(&data,follow);
                }
                Event::Patch(diff)=>{
                    // Codex 给出整轮快照，Claude 和直连 Gemini 逐次报告成功写入。
                    if chat.claude.is_none() && !chat.native_gemini() { chat.patch.clear(); chat.patch_large=false; }
                    if chat.patch.len()+diff.len()>4*1024*1024 { chat.patch_large=true; chat.patch.clear(); }
                    else if !chat.patch_large {
                        if !chat.patch.is_empty() && !chat.patch.ends_with('\n') { chat.patch.push('\n'); }
                        chat.patch_seen=0;
                        chat.patch.push_str(&diff);
                    }
                }
                Event::Steered(token,accepted)=>{
                    if chat.turn!=token { continue }
                    let Some(draft)=chat.steering.take() else { continue };
                    if accepted && let Ok((prompt,summary))=draft.1.prepare(&draft.0) {
                        let agent=chat.agent();
                        let (reader,follow)=if chat.active { (&mut self.reader,self.follow) } else { (&mut chat.parked,chat.follow) };
                        if !text.is_empty() { reader.append(&text,follow); text.clear(); }
                        reader.begin_with_images(&summary,agent,prompt.images);
                        chat.last_reply=Some(String::new());
                        chat.tasks.final_received=false;
                        chat.status="已收到追加指令".into();
                        chat.set_subject(&summary);
                    } else {
                        self.return_queued(draft,"追加未获确认，请核对后再发");
                        update=true;
                        continue
                    }
                }
                Event::Text(chunk) => {
                    if chat.native_gemini() { workspace::restore::changed(); }
                    if !chat.stopping { chat.status="正在回复".into(); }
                    // 64 KB 只限制向外发送，保留完整正文供查看、选取。
                    if !chat.tasks.final_received && let Some(reply)=&mut chat.last_reply { reply.push_str(&chunk); }
                    text.push_str(&chunk);
                    continue
                }
                Event::FinalText(answer)=>{
                    chat.tasks.final_received=true;
                    chat.last_reply=Some(answer);
                }
                Event::Tool(op) => {
                    if chat.native_gemini() { workspace::restore::changed(); }
                    if !chat.tasks.final_received && op.state==history::operation::State::Running {
                        // 工具之前的说明保留在主对话，交给另一栏的只有最终回答。
                        chat.last_reply=Some(String::new());
                    }
                    chat.tasks.record_operation(&op);
                    if !chat.tasks.can_continue() && chat.pause_queue() && chat.active {
                        self.info="操作未正常完成，排队已暂停".into();
                    }
                    if !chat.stopping { chat.status=op.title.lines().next().unwrap_or("").into(); }
                    let (reader,follow) = if chat.active { (&mut self.reader,self.follow) } else { (&mut chat.parked,chat.follow) };
                    if !text.is_empty() { reader.append(&text,follow); text.clear(); }
                    reader.operation(op,follow);
                    chat.agents=reader.history.agents.len();
                }
                Event::Done => {
                    if let Some(stats)=&mut chat.meter.claude { stats.add(chat.meter.claude_turn.take()); }
                    chat.complete=chat.tasks.end_turn(chat.stopping,chat.last_reply.as_deref());
                    chat.unsent=None;
                    chat.busy=false;
                    chat.status=chat.tasks.summary();
                    completed=true;
                }
                Event::Stopped => {
                    chat.meter.count_claude();
                    let kind=Change::Stopped;
                    chat.outcome=Some(kind);
                    record(self.hwnd,chat,kind,&chat.subject);
                    stopped=true;
                    chat.busy=false;
                    chat.status="已停止".into();
                    chat.subject=chat.status.clone();
                    text.push_str("\n〔本轮已停止〕");
                }
                Event::Failed(error) => {
                    chat.meter.count_claude();
                    chat.outcome=Some(Change::Failed);
                    record(self.hwnd,chat,Change::Failed,&error);
                    chat.busy=false;
                    chat.status=if chat.native_gemini() { error.clone() } else { "本轮失败".into() };
                    chat.subject=format!("本轮失败 · {}",error.chars().take(64).collect::<String>());
                    text.push_str(&format!("\n请求失败 · {error}"));
                }
                Event::Closed(error) => {
                    chat.relay.clear_dispatch();
                    if let Some(s)=&mut chat.claude {
                        s.exit_pending=false;
                        s.sleep();
                    }
                    let resumable=chat.asleep();
                    if chat.busy { chat.outcome=Some(Change::Closed); }
                    if chat.busy || !resumable { record(self.hwnd,chat,Change::Closed,&error); }
                    chat.disconnected = !resumable && (chat.claude.is_some() || !chat.id.is_empty());
                    chat.loading=false;
                    chat.listing=false;
                    if chat.busy {
                        if resumable { text.push_str(&format!("\n连接中断 · {error}\n〔本轮不会自动重发。请先核对已经执行的操作，再发消息恢复会话。〕")); }
                        else { text.push_str(&format!("\n连接失败 · {error}")); }
                    }
                    chat.busy=false;
                    chat.client=None;
                    chat.meter.loading=false;
                    chat.meter.stale=true;
                    chat.status=if resumable { "连接中断，发送时恢复".into() } else { format!("连接失败 · {error}") };
                    if !completed { chat.subject=chat.status.chars().take(80).collect(); }
                }
            }
            update=true;
            if !chat.polling() {
                chat.stopping=false;
                break
            }
        }
        if self.chat.busy { update|=self.poll_dispatch(false); }
        let (reader,follow) = if self.chat.active { (&mut self.reader,self.follow) } else { (&mut self.chat.parked,self.chat.follow) };
        if !text.is_empty() { update |= reader.append(&text,follow); }
        if running && !self.chat.busy {
            self.chat.finished=Some(Instant::now());
            if !completed && self.chat.gemini.is_some() { self.chat.meter.restore_unconfirmed(); }
            self.chat.meter.finish();
            self.chat.stopping=false;
            reader.finish(stopped);
            self.chat.agents=0;
            if completed {
                // 只取已在内存中的近期正文，不能为侧栏解压整份记录或工具输出。
                if let Some(row)=reader.history.rows.iter().rev().take(16)
                    .take_while(|r|!matches!(r.kind,history::Kind::Answer|history::Kind::User|history::Kind::Tool))
                    .find(|r|matches!(r.kind,history::Kind::Text|history::Kind::Heading|history::Kind::Markdown(_)) && !r.text.trim().is_empty()) {
                    let line=row.text.trim().chars().take(80).collect::<String>();
                    self.chat.set_subject(&line);
                }
            }
            let elapsed=self.chat.started.take().map_or(0.,|s|s.elapsed().as_secs_f32());
            self.chat.meter.last.duration=Some((elapsed*1000.) as u64);
            if self.chat.active && self.info=="已发送排队消息" { self.info.clear(); }
            let label=if stopped { "停止" } else if !completed { "中断" } else if !self.chat.tasks.can_continue() { "部分完成" } else { "完成" };
            let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let t=sessions::local_time(now.as_secs()).unwrap_or_default();
            let changes=self.chat.diff_label();
            self.chat.last_time=format!("{label}  {:02}:{:02}:{:02}   ·   {elapsed:.1} 秒{changes}",t.wHour,t.wMinute,t.wSecond);
            let reader=if self.chat.active { &mut self.reader } else { &mut self.chat.parked };
            if completed && let Some(s)=&mut self.chat.gemini { s.stamp(&self.chat.last_time); }
            reader.turn_info(&self.chat.last_time,follow);
            reader.keep_patch(&self.chat.patch);
            if let Some(draft)=self.chat.steering.take() { self.return_queued(draft,"追加未获确认，请先核对记录"); }
            self.restore_unsent();
            self.chat.tasks.finish();
            if self.chat.active { self.answer.clear(); }
            let done=completed && !stopped && !self.chat.disconnected;
            let success=done && self.chat.complete;
            let result=workspace::relay::finish(self,done);
            self.poll_dispatch(true);
            let advance=matches!(result,Ok(true)) || self.chat.relay.order_owner(self.chat.key);
            let no_answer=self.chat.native_gemini() && !self.chat.tasks.can_continue() && self.chat.last_reply.as_ref().is_some_and(|s|s.trim().is_empty());
            self.chat.unread=!advance && completed && !stopped && !no_answer && (!self.shows_reply() || !workspace::reading(self.hwnd,&self.chat));
            if completed && let Some((key,label,question))=self.chat.tasks.items().next() {
                record(self.hwnd,&self.chat,Change::Request(key,label),question);
            } else if completed {
                let change=if let Err(reason)=result {
                    self.chat.status=reason.into();
                    self.chat.subject=reason.into();
                    Change::Partial
                } else if advance { Change::Session("本步已回复") } else if self.chat.tasks.can_continue() { Change::Done } else { Change::Partial };
                self.chat.outcome=Some(change);
                record(self.hwnd,&self.chat,change,&self.chat.subject);
            }
            let redirected=stopped && self.chat.queued.as_ref().is_some_and(|q|q.redirect);
            self.finish_queue((success || redirected) && !self.chat.relay.live());
        }
        update || running!=self.chat.busy || pending!=self.chat.tasks.pending()
    }
}

#[cfg(test)]
#[test]
fn stale_withdraw_button_and_denied_request_do_not_send() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (client,emit,receive)=Client::local_queue();
    app.chat.client=Some(client);
    app.chat.busy=true;
    app.follow=true;
    app.draft.replace("不要发出");
    app.toggle_queue();
    app.draw(hwnd).unwrap();
    assert!(app.chat.queued());
    emit.send(Event::Failed("本轮失败".into())).unwrap();
    app.poll(hwnd);
    let point=LPARAM((((app.size.1-(96.*app.scale) as u32)<<16)|(app.size.0-(70.*app.scale) as u32)) as isize);
    app.event(hwnd,WM_LBUTTONDOWN,WPARAM(0),point);
    assert!(receive().is_none() && !app.chat.busy);
    assert!(app.info.contains("状态已变化"));
    assert_eq!(app.draft.text(),"不要发出");
    app.chat.busy=true;
    app.toggle_queue();
    emit.send(Event::Denied("不支持此请求".into())).unwrap();
    emit.send(Event::Done).unwrap();
    app.poll(hwnd);
    assert!(receive().is_none() && app.chat.can_swap());
    app.swap_draft();
    assert_eq!(app.draft.text(),"不要发出");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[cfg(test)]
#[test]
fn disconnect_while_waiting_for_steering_returns_the_correct_draft() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.chat.busy=true;
    a.chat.steering=Some(("只给原会话".into(),Default::default()));
    a.draft.replace("另外的文字");
    a.finish_disconnected();
    assert_eq!(a.draft.text(),"另外的文字");
    assert!(a.chat.can_swap() && !a.chat.steering());
    a.swap_draft();
    assert_eq!(a.draft.text(),"只给原会话");
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[cfg(test)]
#[test]
fn authoritative_answer_with_an_unmatched_tool_survives_poll_boundaries() {
    use history::operation::{Operation,State};
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,emit,_)=Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    emit.send(Event::Tool(Operation::local("a","patchUpdated","更新".into(),State::Running,"",""))).unwrap();
    emit.send(Event::Tool(Operation::local("b","patchUpdated","完成".into(),State::Passed,"",""))).unwrap();
    emit.send(Event::FinalText("确认完成".into())).unwrap();
    a.poll(hwnd);
    emit.send(Event::Done).unwrap();
    a.poll(hwnd);
    assert!(a.chat.complete && a.chat.tasks.can_continue());
    assert_eq!(a.chat.last_reply.as_deref(),Some("确认完成"));
    assert!(a.reader.history.rows.iter().any(|r|r.state==State::Unknown));
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[cfg(test)]
#[test]
fn recovered_commands_continue_queue_but_empty_answer_blocks() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (client,emit,receive)=Client::local_queue();
    app.chat.client=Some(client);
    app.chat.busy=true;
    app.follow=true;
    let command=|id:&str,cmd:&str,status:&str,code:i32|{
        let raw=format!(r#"{{"id":"{id}","type":"commandExecution","command":"{cmd}","exitCode":{code},"status":"{status}"}}"#);
        let op=history::operation::Operation::new(crate::json::Json::parse(&raw).unwrap().into(),Default::default(),true).unwrap();
        emit.send(Event::Tool(op)).unwrap();
    };
    app.draft.replace("继续");
    app.toggle_queue();
    command("a","cargo test","failed",101);
    app.poll(hwnd);
    assert!(app.chat.queued() && app.chat.status.contains("测试失败"));
    app.toggle_queue();
    app.toggle_queue();
    assert!(app.chat.queued());
    command("b","cargo test","completed",0);
    command("probe","ls missing","failed",1);
    emit.send(Event::FinalText("已核对".into())).unwrap();
    emit.send(Event::Done).unwrap();
    app.poll(hwnd);
    assert_eq!(receive().as_deref(),Some("继续"));
    emit.send(Event::Running).unwrap();
    app.poll(hwnd);
    app.draft.replace("保留");
    app.toggle_queue();
    command("c","cargo build","failed",1);
    command("d","cargo test","completed",1);
    app.poll(hwnd);
    assert!(app.chat.queued());
    emit.send(Event::Done).unwrap();
    app.poll(hwnd);
    assert!(!app.chat.queued() && app.draft.text()=="保留");
    assert!(receive().is_none());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[cfg(test)]
#[test]
fn queue_sends_only_the_explicit_draft_once_and_leaves_new_typing_alone() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (client,emit,receive)=Client::local_queue();
    app.chat.client=Some(client);
    app.chat.busy=true;
    app.follow=true;
    app.draft.replace("第一条排队");
    app.toggle_queue();
    assert!(app.chat.queued());
    for w in [446.,680.] { app.input_layout(w,0.).check_right(w); }
    app.toggle_queue();
    assert_eq!(app.draft.text(),"第一条排队");
    app.toggle_queue();
    app.draft.replace("不要自动发这一条");
    app.draft.select(1,3);
    emit.send(Event::FinalText("已完成".into())).unwrap();
    emit.send(Event::Done).unwrap();
    app.poll(hwnd);
    assert_eq!(receive().as_deref(),Some("第一条排队"));
    assert!(app.chat.busy && !app.chat.queued());
    assert_eq!(app.draft.text(),"不要自动发这一条");
    assert_eq!(app.draft.selection(),(1,3));
    emit.send(Event::Running).unwrap();
    app.poll(hwnd);
    app.toggle_queue();
    app.draft.replace("后续草稿");
    emit.send(Event::Failed("模拟断开".into())).unwrap();
    app.poll(hwnd);
    assert!(receive().is_none());
    assert_eq!(app.draft.text(),"后续草稿");
    app.swap_draft();
    assert_eq!(app.draft.text(),"不要自动发这一条");
    app.chat.busy=true;
    app.toggle_queue();
    app.switch(false);
    app.switch(true);
    emit.send(Event::Done).unwrap();
    app.poll(hwnd);
    assert!(receive().is_none());
    assert!(app.chat.can_swap());
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[cfg(test)]
#[test]
fn failed_send_keeps_both_drafts() {
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    app.paste_text("第一条".repeat(500)).unwrap();
    app.chat.unsent=Some((app.draft.text(),std::mem::take(&mut app.files)));
    app.draft.replace("第二条");
    app.switch(false);
    app.restore_unsent();
    assert!(app.files.empty() && app.draft.text().is_empty());
    app.switch(true);
    assert!(app.chat.can_swap());
    assert_eq!(app.draft.text(),"第二条");
    app.swap_draft();
    assert_eq!(app.files.prepare(&app.draft.text()).unwrap().0.text,"第一条".repeat(500));
    app.swap_draft();
    assert_eq!(app.draft.text(),"第二条");
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
