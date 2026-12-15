//! 历史列表只画当前工作区内由 Deckline 创建的会话，选中以后才读取正文。
use super::*;
use crate::claude::project::Project;
use crate::gemini::Access;
use windows::Win32::System::Time::{FileTimeToSystemTime,SystemTimeToTzSpecificLocalTime};

const TOP: f32 = HEADER+48.;

#[derive(Default,Clone,Copy,PartialEq)]
pub(super) enum Mode { Saved, Confirm, Temporary, #[default] Full }

const SCOPE:&str="可执行命令、联网、改项目内外文件";

impl Mode {
    pub(super) fn supports(self,agent:&str)->bool {
        match self { Self::Temporary=>agent!="Gemini",_=>true }
    }
}
const ROW: f32 = 42.;

fn capacity(h: f32) -> usize { ((h-COMPOSER-FOOT-TOP)/ROW).max(1.) as usize }

pub(super) fn updated(seconds: u64) -> String {
    let Some(local)=local_time(seconds) else { return String::new() };
    format!("{:04}-{:02}-{:02}  {:02}:{:02}",local.wYear,local.wMonth,local.wDay,local.wHour,local.wMinute)
}

pub(super) fn local_time(seconds:u64) -> Option<SYSTEMTIME> {
    let ticks = seconds.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let ft = FILETIME { dwLowDateTime:ticks as u32, dwHighDateTime:(ticks>>32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft,&mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None,&utc,&mut local).is_err() { return None }
    }
    Some(local)
}

enum Saved { List(Vec<Project>), Open(Project,Box<History>), Error }

#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum Close { Current, Left, Right, Others }
#[derive(Debug,PartialEq)]
enum Decision { Direct, Fold, Confirm(&'static str), Block(&'static str) }
pub(super) const CLOSE_TIMER:usize=86;

#[derive(Default)]
pub(super) struct Sessions {
    pub highest:u32,
    pub first_tab:usize,
    pub visible_key:u64,
    pub visible_count:usize,
    pub search_open:bool,
    pub search_start:Option<Instant>,
    pub tab_wheel:i32,
    pub mode:Mode,
    pub others:Vec<chat::Chat>,
    pub active:usize,
    pub confirm:Option<(u64,Instant)>,
    pub previews:std::collections::HashSet<u64>,
    pub skipped:Vec<u64>,
    pub skipped_at:Option<Instant>,
    pub slide:Option<(f32,Instant)>,
    pub pulses:std::collections::HashMap<u64,(Instant,bool)>,
    saved:Option<Vec<Project>>,
    loading:Option<Receiver<Saved>>,
}

impl App {
    pub(super) fn fork_client(&self,dir:&std::path::Path) -> Option<crate::codex::Client> {
        std::iter::once(&self.chat).chain(&self.sessions.others).filter_map(|c|c.client.as_ref()).find_map(|c|c.fork_at(dir))
    }

    pub(super) fn connect(&mut self) {
        if self.chat.gemini.is_some() || self.chat.claude.is_some() { return }
        if self.chat.client.is_none() {
            self.chat.client=Some(self.fork_client(&self.directory).or_else(||workspace::shared_client(&self.directory))
                .unwrap_or_else(||crate::codex::Client::launch(Some(self.directory.clone()))));
            if !self.chat.id.is_empty() && !self.chat.disconnected {
                self.chat.client.as_ref().unwrap().reopen(&self.chat.id);
            }
        }
    }

    pub(super) fn has_thread(&self,id:&str) -> bool {
        std::iter::once(&self.chat).chain(&self.sessions.others).any(|c|!c.disconnected && c.id==id)
    }

    pub(super) fn occupied(&self) -> bool {
        if self.chat.relay.present() || self.chat.reviews.pending() { return true }
        if self.chat.marks.pinned || self.chat.marks.archived || !self.chat.marks.name.is_empty() { return true }
        self.chat.busy || !self.chat.id.is_empty() || !self.reader.history.questions.is_empty() ||
            !self.files.empty() || self.chat.can_swap() || self.chat.meter.next.is_some() || unsafe { GetWindowTextLengthW(self.draft.hwnd)>0 }
    }

    pub(super) fn slot(&self,n:usize) -> &chat::Chat {
        let active=self.sessions.active;
        if n==active { &self.chat } else { &self.sessions.others[n-usize::from(n>active)] }
    }

    pub(super) fn slot_mut(&mut self,n:usize)->&mut chat::Chat {
        let active=self.sessions.active;
        if n==active { &mut self.chat } else { &mut self.sessions.others[n-usize::from(n>active)] }
    }

    pub(super) fn slot_draft(&self,c:&chat::Chat)->bool {
        if c.active { !self.files.empty() || unsafe { GetWindowTextLengthW(self.draft.hwnd)>0 } }
        else { !c.draft.is_empty() || !c.files.empty() }
    }

    // 只在空白和有内容之间切换时重画，避免输入每个字都刷新副屏。
    pub(super) fn sync_draft_badge(&mut self) {
        if !self.chat.active { return }
        let empty=unsafe { GetWindowTextLengthW(self.draft.hwnd) }==0;
        let present=!empty || !self.files.empty();
        let cleared=empty && self.chat.draft_origin.take().is_some();
        if cleared {
            unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
        }
        if std::mem::replace(&mut self.chat.draft_present,present)!=present || cleared { workspace::notify(); }
    }

    // 会话外只取问题索引里的摘要，不解压正文，也不把临时对话投到副屏。
    pub(super) fn slot_title<'a>(&'a self,c:&'a chat::Chat)->&'a str {
        if !c.marks.name.is_empty() { return &c.marks.name }
        if let Some(title)=c.relay.title() { return title }
        if c.temporary { return crate::language::tr("临时对话","Temporary") }
        let reader=if c.active { &self.reader } else { &c.parked };
        if let Some((_,s))=reader.history.questions.first() { return s }
        if !c.saved_title.is_empty() { return &c.saved_title }
        if self.slot_draft(c) { return c.draft_origin.as_ref().map_or("待发送草稿",|d|d.title.as_str()) }
        if c.has_spare() { crate::language::tr("待取回的草稿","Draft saved") } else { crate::language::tr("新对话","New chat") }
    }

    pub(super) fn listed(&self,c:&chat::Chat)->bool {
        if c.explicit || c.relay.present() || c.reviews.pending() { return true }
        if c.marks.pinned || c.marks.archived || !c.marks.name.is_empty() { return true }
        c.turn!=0 || c.busy || c.unread || !c.id.is_empty() || c.claude.is_some() || c.gemini.is_some() || c.temporary || c.access!=Permission::Read ||
            c.has_spare() || self.slot_draft(c)
    }

    pub(super) fn new_slot(&mut self)->chat::Chat {
        let mut c=chat::Chat::new(&self.directory,self.side);
        self.sessions.highest=self.sessions.highest.max(self.chat.number)+1;
        c.number=self.sessions.highest;
        c
    }

    pub(super) fn create_slot(&mut self) -> bool {
        if !self.chat.active || self.chat.loading || self.details.is_some() { return false }
        let c=self.new_slot();
        self.sessions.others.push(c);
        self.select_slot(self.sessions.others.len());
        true
    }

    pub(super) fn preset(&mut self) {
        if !cfg!(test) {
            let agents=[("Claude",crate::claude_exe::find().is_some()),("Codex",crate::codex::executable().is_some()),("Gemini",crate::gemini::acp::executable().is_some())];
            let available=agents.into_iter().filter_map(|(agent,installed)|installed.then_some(agent)).collect::<Vec<_>>();
            if !available.is_empty() && available.len()<3 {
                match available[self.side.min(available.len()-1)] {
                    "Claude"=>if let Some(mut p)=Project::new(&self.directory) {
                        p.access=Permission::Full;
                        self.init_claude(Some(p),History::claude_project(&self.directory,Permission::Full));
                    }
                    "Gemini"=>self.init_gemini(crate::gemini::Session::with_access(Access::Full)),
                    _=>self.full_thread(),
                }
                self.chat.explicit=true;
                return
            }
        }
        if self.side==0 {
            let Some(mut project)=Project::new(&self.directory) else { self.info="无法创建 Claude 会话".into(); return };
            project.access=Permission::Full;
            self.init_claude(Some(project),History::claude_project(&self.directory,Permission::Full));
            let mut other=self.new_slot();
            other.access=Permission::Full;
            other.parked=Reader::new(History::full());
            other.explicit=true;
            self.sessions.others.push(other);
        } else { self.init_gemini(crate::gemini::Session::with_access(Access::Full)); }
        self.chat.explicit=true;
    }

    pub(super) fn add_agent(&mut self,agent:&str,mode:Mode) {
        if !mode.supports(agent) {
            self.info="Gemini 暂不支持临时会话，请切换模式".into();
            return
        }
        let placeholder=self.sessions.others.is_empty() && !self.listed(&self.chat) && !self.occupied() && !self.chat.has_notes();
        let created=match agent {
            "Claude" if mode==Mode::Temporary=>self.new_claude(),
            "Claude"=>self.create_project(match mode { Mode::Full=>Permission::Full,Mode::Confirm=>Permission::Review,_=>Permission::Read }),
            "Gemini" if mode==Mode::Full=>self.open_gemini(Access::Full),
            "Gemini" if mode==Mode::Confirm=>self.open_gemini(Access::Review),
            "Gemini"=>self.open_gemini(Access::Read),
            _=>{
                if !placeholder && !self.create_slot() { return }
                if mode==Mode::Full { self.full_thread(); } else if mode==Mode::Confirm { self.review_thread(); } else { self.fresh(mode==Mode::Temporary); }
                true
            }
        };
        if !created { return }
        if matches!(mode,Mode::Saved|Mode::Confirm|Mode::Full) { workspace::remember_permission(self.chat.access); }
        if placeholder && agent!="Codex" {
            self.chat.number=self.sessions.others.remove(0).number;
            self.sessions.highest-=1;
            self.sessions.active=0;
        }
        self.chat.explicit=true;
        self.reset_saved();
        self.draft.focus(false);
        workspace::notify();
    }

    pub(super) fn new_claude(&mut self)->bool {
        self.open_claude(None,History::claude())
    }

    pub(super) fn new_gemini(&mut self)->bool {
        self.open_gemini(Access::Full)
    }

    fn open_gemini(&mut self,access:Access)->bool {
        if !self.create_slot() { return false }
        self.init_gemini(crate::gemini::Session::with_access(access));
        true
    }

    pub(super) fn init_gemini(&mut self,session:crate::gemini::Session) {
        self.chat.meter.gemini=Some(session.usage());
        self.reader=Reader::new(session.history(&self.directory));
        self.reader.tail();
        self.chat.access=match session.access() { Access::Review=>Permission::Review,Access::Full=>Permission::Full,_=>Permission::Read };
        self.chat.status=session.access().hint().into();
        self.chat.gemini=Some(session);
    }

    pub(super) fn create_project(&mut self,access:Permission)->bool {
        let Some(mut project)=Project::new(&self.directory) else { self.info="无法创建项目会话，请检查本机用户目录".into(); return false };
        project.access=access;
        let history=History::claude_project(&self.directory,access);
        self.open_claude(Some(project),history)
    }

    fn open_claude(&mut self,project:Option<Project>,history:History)->bool {
        if !self.create_slot() { return false }
        self.init_claude(project,history);
        true
    }

    pub(super) fn init_claude(&mut self,project:Option<Project>,mut history:History) {
        self.chat.meter.claude=Some(std::mem::take(&mut history.claude_stats));
        let (hwnd,key)=(self.hwnd.0 as usize,self.chat.key);
        self.chat.claude=Some(crate::claude::Session::new(move |generation|unsafe {
            let _=PostMessageW(Some(HWND(hwnd as _)),CLAUDE_EXIT,WPARAM(key as usize),LPARAM(generation as isize));
        }));
        self.chat.temporary=project.is_none();
        self.chat.access=project.as_ref().map_or(Permission::Read,|p|p.access);
        self.chat.status=match &project {
            None=>"Claude 临时会话，关闭后不保留",
            Some(p) if p.resume=>crate::language::tr("已休眠，发送时恢复","Resumes on send"),
            Some(p) if p.access==Permission::Review=>"写文件和运行命令前逐次确认",
            Some(p) if p.access==Permission::Full=>SCOPE,
            Some(_)=>"可读取项目，记录保存在本机",
        }.into();
        if let Some(p)=&project { self.chat.marks=workspace::restore::marks(&self.directory,"Claude",&p.id); }
        self.chat.claude.as_mut().unwrap().project=project;
        self.reader=Reader::new(history);
        self.reader.tail();
    }

    pub(super) fn can_switch_permission(&self)->bool {
        let c=&self.chat;
        c.active && !c.temporary && !c.busy && !c.stopping && !c.loading && !c.cold &&
            !c.disconnected && !c.queued() && !c.relay.live() && c.tasks.pending().is_none() && self.details.is_none()
    }

    pub(super) fn switch_permission(&mut self,access:Permission) {
        if !self.can_switch_permission() {
            self.info="会话状态已变化，请重新选择权限".into();
            return
        }
        self.select_slot(self.sessions.active);
        let c=&mut self.chat;
        if c.access==access {
            workspace::remember_permission(access);
            return
        }
        let empty=self.reader.history.questions.is_empty();
        if let Some(s)=&mut c.gemini {
            let mode=match access { Permission::Read=>Access::Read,Permission::Review=>Access::Review,Permission::Full=>Access::Full };
            if let Err(e)=s.switch_access(mode) { self.info=e.into(); return }
            if empty { self.reader=Reader::new(s.history(&self.directory)); }
        } else if let Some(s)=&mut c.claude {
            if !s.can_switch() { self.info="请等 Claude 保存当前会话后再切换".into(); return }
            s.sleep();
            let Some(p)=&mut s.project else { return };
            p.access=access;
            if empty { self.reader=Reader::new(History::claude_project(&self.directory,access)); }
        } else {
            // Codex 的旧线程可能仍在卸载，用独立连接恢复原编号。
            c.client=None;
            c.listing=false;
            c.meter.loading=false;
            if !c.id.is_empty() {
                let client=crate::codex::Client::launch(Some(self.directory.clone()));
                client.reopen(&c.id);
                c.client=Some(client);
            } else if empty {
                self.reader=Reader::new(match access {
                    Permission::Read=>History::welcome_at(false,&self.directory,self.side),
                    Permission::Review=>History::review(),
                    Permission::Full=>History::full(),
                });
            }
        }
        c.access=access;
        workspace::remember_permission(access);
        c.status=format!("当前会话 · {}",access.label());
        workspace::notify();
    }

    pub(super) fn use_current_mode(&mut self) {
        self.sessions.mode=if self.chat.temporary { Mode::Temporary }
            else { match self.chat.access {
                Permission::Read=>Mode::Saved,Permission::Review=>Mode::Confirm,Permission::Full=>Mode::Full,
            } };
    }

    pub(super) fn reset_saved(&mut self) {
        self.sessions.mode=match workspace::new_permission() {
            Permission::Full=>Mode::Full,Permission::Review=>Mode::Confirm,Permission::Read=>Mode::Saved,
        };
        self.sessions.saved=None;
        self.sessions.loading=None;
        self.chat.top=0;
    }

    pub(super) fn load_saved(&mut self,item:Option<Project>) {
        if let Some(p)=&item && self.select_existing(p) { return }
        let (tx,rx)=mpsc::channel();
        let hwnd=self.hwnd.0 as usize;
        let dir=self.directory.clone();
        self.sessions.loading=Some(rx);
        self.sessions.confirm=None;
        if item.is_none() { self.sessions.saved=Some(Vec::new()); self.chat.top=0; }
        std::thread::spawn(move ||{
            let result=match item {
                None=>Saved::List(Project::list(&dir)),
                Some(p)=>match p.history() {
                    Ok(h)=>Saved::Open(p,Box::new(h)),
                    Err(_)=>Saved::Error,
                },
            };
            if tx.send(result).is_ok() {
                unsafe { let _=PostMessageW(Some(HWND(hwnd as _)),CLAUDE_HISTORY,WPARAM(0),LPARAM(0)); }
            }
        });
    }

    fn opened_project(&self,id:&str)->Option<usize> {
        (0..=self.sessions.others.len()).find(|&i|{
            let chat=self.slot(i);
            !chat.disconnected && chat.project().is_some_and(|p|p.id==id)
        })
    }

    fn select_existing(&mut self,p:&Project)->bool {
        if let Some(slot)=self.opened_project(&p.id) { self.select_slot(slot); }
        else if other_pane(self.hwnd,|peer|peer.opened_project(&p.id).is_some())==Some(true) {
            self.info="该会话已在另一栏打开".into();
        } else { return false }
        true
    }

    pub(super) fn saved_ready(&mut self) {
        let Some(result)=self.sessions.loading.as_ref().and_then(|rx|rx.try_recv().ok()) else { return };
        self.sessions.loading=None;
        if !self.chat.menu || !self.chat.active { return }
        match result {
            Saved::List(mut v)=>{
                let visible=|a:&App,id:&str|!a.opened_project(id).is_some_and(|n|a.slot(n).relay.background());
                v.retain(|p|visible(self,&p.id));
                other_pane(self.hwnd,|a|v.retain(|p|visible(a,&p.id)));
                self.sessions.saved=Some(v);
            }
            Saved::Open(p,h)=>{
                if !self.select_existing(&p) { self.open_claude(Some(p),*h); }
            }
            Saved::Error=>self.info="无法打开这条记录，文件已移动或内容不完整".into(),
        }
    }

    fn can_sleep(&self)->bool {
        !self.chat.busy && !self.chat.disconnected && self.chat.project().is_some_and(|p|p.resume) && !self.chat.asleep()
    }

    pub(super) fn cycle(&mut self,reverse:bool) {
        if !self.chat.active || self.sessions.others.is_empty() { return }
        let len=self.sessions.others.len()+1;
        for step in 1..len {
            let i=(self.sessions.active+if reverse { len-step } else { step })%len;
            if !self.slot(i).relay.background() { self.select_slot(i); break }
        }
    }

    pub(super) fn select_slot(&mut self,n:usize) {
        if !self.chat.active || self.chat.loading || self.details.is_some() { return }
        self.reset_saved();
        let active=self.sessions.active;
        self.chat.menu=false;
        self.chat.entries.clear();
        self.sessions.confirm=None;
        if self.slot(n).relay.background() { let key=self.slot(n).key; self.sessions.previews.insert(key); }
        if n==active {
            if self.chat.unread && self.shows_reply() { self.chat.unread=false; workspace::seen(self.chat.key); }
            self.draft.focus(false);
            return
        }
        self.sessions.slide=Some((self.header_layout(self.size.0 as f32/self.scale).tab(active)[0],Instant::now()));
        self.motion.start(self.hwnd);
        self.chat.pause_queue();
        self.reader.release_images();
        self.chat.tasks.save_answer(&self.answer);
        self.chat.tasks.close();
        self.chat.meter.close();
        self.files.close();
        self.answer.clear();
        let mut next=self.sessions.others.remove(n-usize::from(n>active));
        if next.relay.background() && !next.relay.live() { next.marks.archived=true; workspace::restore::changed(); }
        let old=&mut self.chat;
        // 前台的 parked 存的是本地预览，后台的 parked 存的是各自的对话。
        // 切换时只交换所有权，不触碰本地输入框、不重读记录。
        std::mem::swap(&mut old.parked,&mut next.parked);
        std::mem::swap(&mut old.parked,&mut self.reader);
        std::mem::swap(&mut old.follow,&mut next.follow);
        std::mem::swap(&mut old.follow,&mut self.follow);
        std::mem::swap(&mut old.files,&mut next.files);
        std::mem::swap(&mut old.files,&mut self.files);
        std::mem::swap(&mut old.draft,&mut next.draft);
        std::mem::swap(&mut old.selection,&mut next.selection);
        let (a,b)=std::mem::replace(&mut old.selection,self.draft.selection());
        std::mem::swap(&mut old.query,&mut next.query);
        self.draft.replace(&std::mem::replace(&mut old.draft,self.draft.text()));
        self.draft.select(a,b);
        self.search.replace(&std::mem::replace(&mut old.query,self.search.text()));
        old.active=false;
        next.active=true;
        if next.unread && !next.cold && !self.reader.overlay_open() { workspace::seen(next.key); next.unread=false; }
        let previous=std::mem::replace(old,next);
        self.sessions.others.insert(active-usize::from(n<active),previous);
        self.sessions.active=n;
        self.sessions.search_open=unsafe { GetWindowTextLengthW(self.search.hwnd)>0 };
        self.sessions.search_start=None;
        self.sync_draft_badge();
        self.info.clear();
        self.poll_files();
        self.draft.focus(false);
    }

    pub(super) fn confirming(&self,key:u64)->bool {
        self.sessions.confirm.is_some_and(|(k,t)|k==key && t.elapsed().as_secs()<3)
    }

    fn decision(&self,c:&chat::Chat)->Decision {
        use Decision::*;
        if c.loading || c.listing || c.active && (self.details.is_some() || self.loading.is_some()) { return Block("加载中") }
        if c.tasks.pending().is_some() { return Block("待审批或回答") }
        if c.relay.live() { return Block("协作中") }
        if c.queued() { return Block("排队中") }
        if c.busy || c.stopping || c.agents>0 { return Block("运行中") }
        if c.relay.background() { return Fold }
        if self.slot_draft(c) || c.backup_drafts().next().is_some() || c.has_saved_drafts() { return Confirm("有草稿") }
        if c.reviews.pending() { return Confirm("有未提交批注") }
        if c.relay.present() { return Confirm("有协作记录") }
        let reader=if c.active { &self.reader } else { &c.parked };
        if c.gemini.as_ref().is_some_and(|g|g.usage().0>0 || !g.id().is_empty()) { return Confirm("有本地记录") }
        let empty=c.turn==0 && c.id.is_empty() && !c.cold && reader.history.questions.is_empty() && c.last_reply.is_none() && !c.project().is_some_and(|p|p.resume);
        if empty || !c.temporary && (c.project().is_some_and(|p|p.resume && p.saved()) || workspace::restore::codex_record(&self.directory,&c.id,&c.path).is_some()) { Direct }
        else { Confirm("记录无法完整恢复") }
    }

    pub(super) fn close_group(&mut self,key:u64,which:Close) {
        let Some(index)=(0..=self.sessions.others.len()).find(|&i|self.slot(i).key==key) else { return };
        if which==Close::Current { self.close_slot(index); return }
        if !self.chat.active { self.switch(true); }
        let keys=self.ordinary().filter(|&i|!self.slot(i).marks.archived && match which {
            Close::Left=>i<index,Close::Right=>i>index,_=>i!=index,
        }).map(|i|self.slot(i).key).collect::<Vec<_>>();
        self.sessions.confirm=None;
        self.sessions.skipped.clear();
        let mut reasons=std::collections::BTreeMap::new();
        let mut count=0;
        for k in keys {
            let Some(i)=self.ordinary().find(|&n|self.slot(n).key==k) else { continue };
            match self.decision(self.slot(i)) {
                Decision::Direct=>{ self.remove_slot(i,false); count+=1; }
                Decision::Fold=>continue,
                Decision::Confirm(reason)|Decision::Block(reason)=>{
                    self.sessions.skipped.push(k);
                    *reasons.entry(reason).or_insert(0)+=1;
                }
            }
        }
        self.info=format!("已关闭 {count} 条");
        if !reasons.is_empty() {
            self.sessions.skipped_at=Some(Instant::now());
            self.info+="，跳过 ";
            self.info+=&reasons.into_iter().map(|(s,n)|format!("{s} {n}")).collect::<Vec<_>>().join("、");
            self.motion.start(self.hwnd);
        }
    }

    pub(super) fn close_slot(&mut self,n:usize) {
        if n>self.sessions.others.len() { return }
        if !self.chat.active { self.switch(true); }
        let key=self.slot(n).key;
        let decision=self.decision(self.slot(n));
        match decision {
            Decision::Block(reason)=>{ self.info=format!("{reason}，暂不能关闭"); return }
            Decision::Confirm(_) if !self.confirming(key)=>{
                self.sessions.confirm=Some((key,Instant::now()));
                unsafe { SetTimer(Some(self.hwnd),CLOSE_TIMER,3000,None); }
                self.info.clear();
                return
            }
            _=>{}
        }
        self.sessions.confirm=None;
        self.remove_slot(n,decision==Decision::Fold);
    }

    fn remove_slot(&mut self,n:usize,fold:bool) {
        let key=self.slot(n).key;
        if n==self.sessions.active {
            let neighbor=self.ordinary().filter(|&i|i!=n && !self.slot(i).marks.archived).min_by_key(|&i|(self.slot(i).loading,i.abs_diff(n)));
            if let Some(i)=neighbor { self.select_slot(i); }
            else { if !self.create_slot() { return } self.full_thread(); }
        }
        if self.sessions.active==n { return }
        self.sessions.previews.remove(&key);
        if fold { self.info="已收起协作会话".into(); return }
        workspace::changes::detach(self.slot(n).key);
        let active=&mut self.sessions.active;
        let closed=self.sessions.others.remove(n-usize::from(n>*active));
        workspace::restore::remember_closed(&self.directory,&closed);
        workspace::seen(closed.key);
        if n<*active { *active-=1; }
        self.sessions.confirm=None;
        self.chat.menu=false;
        self.info="已关闭会话".into();
    }

    #[cfg(test)]
    pub(super) fn badge(&self) -> String {
        let others=&self.sessions.others;
        let live=self.chat.active;
        let pending=others.iter().filter(|c|c.tasks.pending().is_some()).count()
            +usize::from(!live && (self.chat.tasks.pending().is_some()));
        if pending>0 { return format!("待处理 {pending}") }
        let running=others.iter().filter(|c|c.busy).count()+usize::from(!live && self.chat.busy);
        if running>0 { return format!("后台 {running}") }
        if others.iter().any(|c|c.unread) || self.chat.unread { return "有新回复".into() }
        if others.is_empty() { "会话  ▾".into() } else { format!("会话 {} ▾",others.len()+1) }
    }

    fn ordinary(&self)->impl Iterator<Item=usize> + '_ {
        (0..=self.sessions.others.len()).filter(|&i|!self.slot(i).relay.background())
    }

    fn row_count(&self) -> usize { self.sessions.saved.as_ref().map_or(self.ordinary().count()+self.chat.entries.len(),Vec::len) }

    pub(super) fn scroll_sessions(&mut self,h:f32,by:isize) {
        let max=self.row_count().saturating_sub(capacity(h));
        self.chat.top=self.chat.top.saturating_add_signed(by).min(max);
    }

    pub(super) fn sessions(&self,p:&Paint,w:f32,h:f32) {
        let chat=&self.chat;
        let f=p.fonts;
        p.fill(0.,HEADER,w,TOP-HEADER,PAL.panel);
        let saved=self.sessions.saved.as_ref();
        let title=if saved.is_some() { crate::language::tr("Claude 历史","Claude history").into() }
            else if chat.loading || chat.listing { crate::language::tr("读取中…","Loading…").into() }
            else { format!("{}   {}",crate::language::tr("已打开","Open"),self.ordinary().count()) };
        p.label(18.,HEADER+13.,119.,&title,&f.bold,PAL.text);
        for (area,sleep) in self.history_controls() {
            let [x,y,width,height]=area;
            let label=if sleep { crate::language::tr("休眠","Sleep") } else if saved.is_some() { crate::language::tr("返回会话","Back") } else { crate::language::tr("Claude 历史","Claude history") };
            p.paragraph(rect(x,y,width,height),label,&f.caption,PAL.link);
        }
        if saved.is_some() && (self.sessions.loading.is_some() || self.row_count()==0) {
            p.label(20.,TOP+10.,w-40.,if self.sessions.loading.is_some() { crate::language::tr("正在读取记录…","Loading…") } else { crate::language::tr("这个项目还没有已保存的 Claude 对话","No saved Claude chats in this project") },&f.small,PAL.muted);
            return
        }
        let slots=self.ordinary().collect::<Vec<_>>();
        let opened=slots.len();
        for (n,i) in (chat.top..self.row_count()).take(capacity(h)).enumerate() {
            let y=TOP+n as f32*ROW;
            if let Some(entries)=saved {
                let item=&entries[i];
                p.fill(16.,y+ROW-1.,w-32.,1.,PAL.line);
                p.label(16.,y+10.,64.,"项目只读",&f.small,PAL.muted);
                p.label(82.,y+10.,w-244.,&workspace::restore::title(&self.directory,"Claude",&item.id,&item.title),&f.project,PAL.text);
                p.label(w-150.,y+10.,137.,&updated(item.updated),&f.small,PAL.muted);
                continue
            }
            if slots.get(i)==Some(&self.sessions.active) { p.round(8.,y+2.,w-16.,ROW-4.,6.,PAL.surface); p.round(8.,y+10.,3.,ROW-20.,1.5,PAL.muted); }
            else { p.fill(16.,y+ROW-1.,w-32.,1.,PAL.line); }
            if i>=opened {
                let item=&chat.entries[i-opened];
                p.label(16.,y+10.,64.,if chat.has_draft(&item.id) { "草稿" } else { "历史" },&f.small,PAL.muted);
                p.label(82.,y+10.,w-244.,&workspace::restore::title(&self.directory,"Codex",&item.id,&item.title),&f.project,PAL.text);
                p.label(w-150.,y+10.,137.,&updated(item.updated),&f.small,PAL.muted);
                continue
            }
            let c=self.slot(slots[i]);
            let reader=if c.active { &self.reader } else { &c.parked };
            let title=if c.temporary && c.marks.name.is_empty() { reader.history.questions.first().map_or(crate::language::tr("临时对话","Temporary"),|(_,s)|s.as_str()) }
                else { self.slot_title(c) };
            let (status,color)=if c.stopping { (crate::language::tr("停止中","Stopping"),PAL.muted) } else if let Some(label)=c.tasks.pending() { (label,PAL.accent) }
                else if c.relay.attention(c.key).is_some() { (crate::language::tr("协作待办","Review"),PAL.accent) }
                else if c.relay.needs_decision(c.key) { (crate::language::tr("待核对","Review"),PAL.accent) }
                else if c.relay.live() { (if c.busy { "执行中" } else { crate::language::tr("等待接力","Waiting") },PAL.link) }
                else if c.busy { (crate::language::tr("生成中","Working"),PAL.pos) } else if c.disconnected { (crate::language::tr("已断开","Offline"),PAL.neg) }
                else if c.unread { (crate::language::tr("新回复","Unread"),PAL.pos) }
                else if self.slot_draft(c) || c.has_spare() { (crate::language::tr("有草稿","Draft"),PAL.link) }
                else if c.asleep() { (crate::language::tr("已休眠","Idle"),PAL.muted) } else if c.active { (crate::language::tr("当前","Active"),PAL.text) } else { (crate::language::tr("已打开","Open"),PAL.muted) };
            p.label(16.,y+10.,101.,&format!("#{}  {}",c.number,c.agent()),&f.small,if c.active { PAL.text } else { PAL.muted });
            let prefix=if c.marks.archived { "已归档 · " } else if c.marks.pinned { "★ " } else { "" };
            p.label(120.,y+10.,w-342.,&format!("{prefix}{title}"),&f.project,PAL.text);
            if w>=620. { p.label(w-222.,y+10.,64.,c.mode(),&f.small,PAL.muted); }
            p.label(w-154.,y+10.,66.,status,&f.small,color);
            if !c.busy {
                let confirm=self.confirming(c.key);
                p.round(w-88.,y+6.,72.,30.,5.,if confirm { PAL.minus } else { PAL.surface });
                p.paragraph(rect(w-88.,y+6.,72.,30.),if confirm { "确认关闭" } else { crate::language::tr("关闭","Close") },&f.caption,if confirm { PAL.accent } else { PAL.muted });
            }
        }
        let count=self.row_count() as f32;
        if count>capacity(h) as f32 {
            let span=h-COMPOSER-FOOT-TOP;
            let thumb=(span*capacity(h) as f32/count).max(10.);
            p.fill(w-6.,TOP+(span-thumb)*chat.top as f32/(count-capacity(h) as f32),4.,thumb,PAL.track);
        }
    }

    fn history_controls(&self)->impl Iterator<Item=([f32;4],bool)> {
        [([140.,HEADER+9.,110.,30.],false),([256.,HEADER+9.,78.,30.],true)].into_iter()
            .filter(|(_,sleep)|!*sleep || self.can_sleep())
    }

    pub(super) fn session_control(&self,x:f32,y:f32)->Option<([f32;4],bool)> {
        self.history_controls().find(|&(area,_)|tabs::inside(area,x,y))
    }

    pub(super) fn pick_session(&mut self,hwnd:HWND,x:f32,y:f32,h:f32) {
        if self.chat.loading || self.details.is_some() { return }
        if let Some((_,sleep))=self.session_control(x,y) {
            if sleep {
                self.chat.claude.as_mut().unwrap().sleep();
                self.chat.status=crate::language::tr("已休眠","Sleeping").into();
                self.select_slot(self.sessions.active);
            } else if self.sessions.saved.is_some() { self.reset_saved(); }
            else { self.load_saved(None); }
        } else if y>=TOP {
            let n=((y-TOP)/ROW) as usize;
            let i=self.chat.top+n;
            if n>=capacity(h) || i>=self.row_count() { return }
            let ordinary=self.ordinary().nth(i);
            if let Some(list)=&self.sessions.saved {
                if self.sessions.loading.is_none() { self.load_saved(Some(list[i].clone())); }
            } else if let Some(i)=ordinary {
                let w=self.size.0 as f32/self.scale;
                if (w-88. ..w-16.).contains(&x) { self.close_slot(i); }
                else { self.select_slot(i); }
            } else {
                let row=&self.chat.entries[i-self.ordinary().count()];
                self.browse(hwnd,Some(row.clone()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_provider_buttons_open_without_submitting_or_leaving_a_placeholder() {
        for provider in ["Codex","Claude","Gemini"] {
            let hwnd=create().unwrap();
            let mut a=App::new(hwnd).unwrap();
            a.switch(true);
            a.chat.menu=true;
            assert!(a.session_control(380.,HEADER+20.).is_none());
            a.add_agent(provider,Mode::Full);
            assert_eq!(a.chat.agent(),provider);
            assert!(a.sessions.others.is_empty() && !a.chat.menu && a.listed(&a.chat));
            assert!(!a.chat.busy && !a.chat.unread && a.chat.access==Permission::Full && !a.chat.temporary);
            a.draft.replace("自己写的任务");
            a.chat.menu=true;
            a.add_agent("Claude",Mode::Full);
            assert_eq!(a.sessions.others.len(),1);
            assert_eq!(a.slot(0).draft,"自己写的任务");
            assert_eq!(a.chat.agent(),"Claude");
            assert!(a.draft.text().is_empty() && a.chat.project().is_some());
            drop(a);
            unsafe { DestroyWindow(hwnd).unwrap(); }
        }
    }

    #[test]
    fn permission_choice_respects_support_for_all_three_providers() {
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.switch(true);
        for option in [Mode::Full,Mode::Saved,Mode::Temporary,Mode::Confirm] {
            for agent in ["Codex","Claude","Gemini"] {
                a.chat.menu=true;
                let prior=a.chat.key;
                a.add_agent(agent,option);
                if agent=="Gemini" && option==Mode::Temporary {
                    assert!(a.chat.menu && a.chat.key==prior);
                    continue
                }
                assert_eq!(a.chat.agent(),agent);
                assert_eq!(a.chat.access==Permission::Review,option==Mode::Confirm);
                assert_eq!(a.chat.access==Permission::Full,option==Mode::Full);
                assert_eq!(a.chat.temporary,option==Mode::Temporary);
                if agent=="Gemini" { assert_eq!(a.chat.mode(),a.chat.access.label()); }
                assert!(a.sessions.mode==Mode::Full);
            }
        }
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    #[test]
    fn permission_switch_only_changes_the_selected_idle_codex() {
        let hwnd=create().unwrap();
        let mut a=App::new(hwnd).unwrap();
        a.switch(true);
        assert!(a.create_slot());
        a.draft.replace("保留草稿");
        let key=a.chat.key;
        a.switch_permission(Permission::Full);
        assert_eq!(a.chat.access,Permission::Full);
        assert_eq!(a.chat.key,key);
        assert_eq!(a.slot(0).access,Permission::Read);
        a.chat.busy=true;
        a.switch_permission(Permission::Read);
        assert_eq!(a.chat.access,Permission::Full);
        a.chat.busy=false;
        a.switch_permission(Permission::Review);
        assert_eq!(a.chat.access,Permission::Review);
        assert_eq!(a.draft.text(),"保留草稿");
        a.fresh(true);
        assert!(!a.can_switch_permission());
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    #[test]
    fn foreground_keeps_order_selection_and_attachments() {
        let hwnd=create().unwrap();
        let mut app=App::new(hwnd).unwrap();
        app.draft.replace("留在本地");
        app.switch(true);
        app.fresh(true);
        app.chat.id="one".into();
        app.reader=Reader::new(History::demo(30));
        app.reader.jump(app.reader.history.questions[10].0);
        app.draw(hwnd).unwrap();
        let question=app.reader.reading_question();
        app.draft.replace("甲😀乙");
        app.paste_text("第一条".repeat(600)).unwrap();
        app.draft.select(1,3);
        app.search.replace("查找第一条");
        app.chat.busy=true;
        app.chat.menu=true;
        app.add_agent("Codex",Mode::Full);
        assert_eq!(app.sessions.active,1);
        assert!(!app.chat.temporary && app.files.empty() && app.draft.text().is_empty());
        assert_eq!(app.badge(),"后台 1");
        app.draft.replace("第二条");
        app.chat.id="two".into();
        assert!(app.create_slot());
        app.chat.id="three".into();
        app.cycle(false);
        assert!(app.chat.busy && app.chat.temporary);
        assert_eq!(app.draft.selection(),(1,3));
        assert_eq!(app.reader.reading_question(),question);
        assert_eq!(app.search.text(),"查找第一条");
        assert!(app.files.prepare(&app.draft.text()).unwrap().0.text.ends_with(&"第一条".repeat(600)));
        app.chat.menu=true;
        app.draw(hwnd).unwrap();
        app.close_slot(0);
        assert_eq!(app.sessions.others.len(),2);
        app.select_slot(1);
        assert_eq!(app.draft.text(),"第二条");
        assert_eq!([app.slot(0).id.as_str(),app.slot(1).id.as_str(),app.slot(2).id.as_str()],["one","two","three"]);
        app.close_slot(1);
        assert!(app.confirming(app.chat.key));
        let (_tx,rx)=mpsc::channel();
        app.details=Some(rx);
        app.close_slot(1);
        assert_eq!(app.sessions.others.len(),2);
        assert!(!app.create_slot());
        app.details=None;
        app.close_slot(1);
        assert_eq!(app.chat.id,"one");
        assert_eq!(app.slot(1).id,"three");
        app.switch(false);
        assert_eq!(app.draft.text(),"留在本地");
        app.switch(true);
        assert_eq!(app.draft.selection(),(1,3));
        app.chat.busy=false;
        app.close_slot(1);
        app.close_slot(1);
        app.close_slot(0);
        app.close_slot(0);
        assert!(app.chat.id.is_empty() && app.files.empty() && app.sessions.others.is_empty());
        drop(app);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
}


#[test]
fn batch_close_rechecks_keys_and_protects_drafts_and_running_tabs() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    for _ in 0..9 { assert!(a.create_slot()); }
    let keep=a.slot(5).key;
    let draft=a.slot(2).key;
    a.slot_mut(2).spare.push_back(("未发".into(),Default::default()));
    a.slot_mut(3).busy=true;
    a.slot_mut(6).marks.archived=true;
    a.slot_mut(7).loading=true;
    a.sessions.first_tab=4;
    a.close_group(keep,Close::Others);
    assert_eq!(a.sessions.others.len(),4);
    assert_eq!(a.slot(0).key,draft);
    assert_eq!(a.slot(2).key,keep);
    assert!(a.slot(3).marks.archived);
    assert!(a.info.contains("有草稿") && a.info.contains("运行中") && a.info.contains("加载中"));
    a.close_slot(0);
    assert!(a.confirming(draft));
    assert!(a.header_layout(480.).close(0)[2]>40.);
    a.event(hwnd,WM_KEYDOWN,WPARAM(27),LPARAM(0));
    assert!(!a.confirming(draft));
    a.close_slot(0);
    a.event(hwnd,WM_MOUSEMOVE,WPARAM(0),LPARAM(0));
    assert!(!a.confirming(draft));
    a.close_slot(0);
    a.sessions.confirm=Some((draft,Instant::now()-std::time::Duration::from_secs(4)));
    a.close_slot(0);
    assert_eq!(a.slot(0).key,draft);
    a.close_slot(0);
    assert_eq!(a.sessions.others.len(),3);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
