//! 历史列表只画当前工作区内由 Deckline 创建的会话，选中以后才读取正文。
use super::*;
use crate::claude::project::Project;
use crate::gemini::Access;

const TOP: f32 = HEADER+48.;

#[derive(Default,Clone,Copy,PartialEq)]
pub(super) enum Mode { Saved, Confirm, Temporary, #[default] Full }


impl Mode {
    pub(super) fn supports(self,agent:&str)->bool {
        match self { Self::Temporary=>agent!="Gemini",_=>true }
    }
}
const ROW: f32 = 42.;

fn capacity(h: f32) -> usize { ((h-COMPOSER-FOOT-TOP)/ROW).max(1.) as usize }

pub(super) fn updated(seconds: u64) -> String {
    let Some(local)=local_time(seconds) else { return String::new() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}",local.wYear,local.wMonth,local.wDay,local.wHour,local.wMinute)
}

pub(super) use crate::fault::local_time;

enum Saved { List(Vec<Project>), Open(Project,Box<History>), Error }

/// 页签整理只收起或关闭标签，不停止任务、不删除历史。Reopen 携带的是要重新显示的协作预览。
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Close { Current, Left, Right, Others, Done, Fold, Reopen }
#[derive(Debug,PartialEq)]
enum Decision { Direct, Fold, Draft, Confirm(&'static str), Block(&'static str) }

/// 批量整理时的分类：安全项立即处理，硬保留项只汇总原因，不可完整恢复的记录留给集中确认条。
#[derive(Debug,PartialEq)]
enum Sort { Close, Fold, Keep(&'static str), Risk(Vec<Risk>) }

/// 关闭后无法完整找回的内容。按稳定值比较，显示时再翻译，切换界面语言不影响确认时的核对。
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub(super) enum Risk { Notes, Local, Temporary, Incomplete, Team }

impl Risk {
    pub(super) fn label(self)->&'static str {
        use crate::language::tr;
        match self {
            Self::Notes=>tr("未提交 Diff 批注","unsent diff comments"),
            Self::Local=>tr("仅本地记录","local-only history"),
            Self::Temporary=>tr("临时会话","temporary chat"),
            Self::Incomplete=>tr("记录无法完整恢复","incomplete record"),
            Self::Team=>tr("协作记录不能持久保留","team history not kept"),
        }
    }
}

/// 批量关闭后仍等用户决定的页签。记下每个会话已告知的风险，确认时逐个重新判定，新增风险重新说明。
#[derive(Debug,Default)]
pub(super) struct Pending {
    pub keys:Vec<u64>,
    pub kinds:Vec<(Risk,usize)>,
    pub told:Vec<(u64,Vec<Risk>)>,
    /// 同一次整理里已经关闭、收起和硬保留的汇总，与风险说明放在同一条里，不再另弹顶部提示。
    pub note:String,
    pub again:bool,
}

impl Pending {
    fn add(&mut self,key:u64,risks:Vec<Risk>) {
        for &r in &risks {
            match self.kinds.iter_mut().find(|v|v.0==r) { Some(v)=>v.1+=1, None=>self.kinds.push((r,1)) }
        }
        self.kinds.sort();
        self.keys.push(key);
        self.told.push((key,risks));
    }
    pub(super) fn text(&self)->String {
        let kinds=self.kinds.iter().map(|(r,n)|format!("{} {n}",r.label())).collect::<Vec<_>>().join(crate::language::tr("、",", "));
        let mut text=if self.again { crate::language::tr("风险已变化，请重新确认。","Risks changed. Confirm again. ").to_owned() } else { String::new() };
        if crate::language::is_en() { text+=&format!("{} {} can't be fully restored after closing: {kinds}",self.keys.len(),if self.keys.len()==1 { "tab" } else { "tabs" }) }
        else { text+=&format!("{} 个页签关闭后无法完整恢复：{kinds}",self.keys.len()) }
        // 没有可恢复记录的会话如实说明撤销范围，不暗示能从会话列表找回。
        if self.kinds.iter().any(|(r,_)|*r==Risk::Incomplete) {
            text.push('\n');
            text+=crate::language::tr("记录无法完整恢复的关闭后找不回，重启前可用 Ctrl+Shift+T 撤销最后 1 个","Incomplete records can't be reopened. Ctrl+Shift+T undoes the last one until restart");
        }
        if !self.note.is_empty() { text.push('\n'); text+=&self.note; }
        text
    }
    pub(super) fn confirm_label(&self)->String {
        if crate::language::is_en() { format!("Close these {}",self.keys.len()) } else { format!("一并关闭这 {} 个",self.keys.len()) }
    }
}
pub(super) const CLOSE_TIMER:usize=88;

/// Ctrl+Shift+T 可撤销的最近关闭。留在会话列表里的主会话记下列表身份，
/// 撤销时以会话列表为准：已删除或已从别处重新打开的不再恢复，关闭后在列表里改过的名称、置顶、归档原样保留。
#[derive(Clone,Debug)]
pub(super) struct Recent {
    pub key:u64,
    /// (工作区身份, AI, 会话编号)。没有进会话列表的页签为 None，只能用内存里的副本撤销。
    pub listed:Option<(std::path::PathBuf,String,String)>,
}

#[derive(Default)]
pub(super) struct Sessions {
    pub compact:bool,
    /// 标签和按钮放得进一行。两栏并排时还要看另一栏，见 `fit_header`。
    pub fits:bool,
    /// 只放一栏时，另一栏有几条会话、最要紧的是什么状态。
    pub peer:Option<(usize,workspace::Change)>,
    /// 团队分栏里这一栏是主对话还是队友，以及现在露面的队友。
    pub role:workspace::columns::Role,
    pub team:Vec<u64>,
    pub tab_width:f32,
    pub measured:std::collections::HashMap<String,f32>,
    /// 已经用到的最大会话编号，同一棵工作树的两栏共用，编号因此不会重复。
    pub highest:Rc<std::cell::Cell<u32>>,
    pub first_tab:usize,
    pub visible_key:u64,
    pub visible_count:usize,
    pub search_open:bool,
    pub search_start:Option<Instant>,
    pub tab_wheel:i32,
    pub mode:Mode,
    pub others:Vec<chat::Chat>,
    pub closed:Vec<chat::Chat>,
    pub recent:Vec<Recent>,
    pub active:usize,
    pub confirm:Option<(u64,Instant)>,
    pub previews:std::collections::HashSet<u64>,
    pub skipped:Vec<u64>,
    pub skipped_at:Option<Instant>,
    pub pending:Option<Pending>,
    /// 最近一次关闭因保存失败而保留页签的原因。批量关闭据此如实汇总「暂时无法保存」，不算成「状态已变化」。
    pub unsaved:Option<String>,
    pub slide:Option<(f32,Instant)>,
    pub pulses:std::collections::HashMap<u64,(Instant,bool)>,
    /// 标签图标画到了动效时钟的哪一格，没有图标在动时为空。
    pub beat:std::cell::Cell<Option<u64>>,
    saved:Option<Vec<Project>>,
    loading:Option<Receiver<Saved>>,
}

/// 新项目先开的几家，第一家排在最前。
pub(super) fn starters()->Vec<&'static str> {
    ready(workspace::starters(),|agent|cfg!(test) || match agent { "Claude"=>crate::claude_exe::find().is_some(),"Gemini"=>crate::gemini::acp::executable().is_some(),_=>crate::codex::executable().is_some() })
}

/// 没装的先跳过。选的几家都没装就照原样开，页面上会写怎么装，不换成没选的。
fn ready(picks:Vec<&'static str>,has:impl Fn(&str)->bool)->Vec<&'static str> {
    let found=picks.iter().copied().filter(|a|has(a)).collect::<Vec<_>>();
    if found.is_empty() { picks } else { found }
}

impl App {
    pub(super) fn fork_client(&self,dir:&std::path::Path) -> Option<Client> {
        std::iter::once(&self.chat).chain(&self.sessions.others).filter_map(|c|c.client.as_ref()).find_map(|c|c.fork_at(dir))
    }

    pub(super) fn connect(&mut self) {
        if self.chat.gemini.is_some() || self.chat.claude.is_some() { return }
        if self.chat.client.is_none() {
            self.chat.client=Some(self.fork_client(&self.directory).or_else(||workspace::shared_client(&self.directory))
                .unwrap_or_else(||Client::launch(Some(self.directory.clone()))));
            if !self.chat.id.is_empty() && !self.chat.disconnected {
                self.chat.client.as_ref().unwrap().reopen(&self.chat.id);
            }
        }
    }

    pub(super) fn has_thread(&self,id:&str) -> bool {
        std::iter::once(&self.chat).chain(&self.sessions.others).any(|c|!c.disconnected && c.id==id)
    }

    pub(super) fn btw_running(&self,c:&chat::Chat)->bool { self.btw.get(&c.key).is_some_and(btw::Log::busy) }

    pub(super) fn occupied(&self) -> bool {
        if self.btw_running(&self.chat) || self.chat.relay.present() || self.chat.reviews.pending() || self.has_unsent(&self.chat) { return true }
        if self.chat.marks.pinned || self.chat.marks.archived || !self.chat.marks.name.is_empty() { return true }
        self.chat.busy || !self.chat.id.is_empty() || !self.reader.history.questions.is_empty() ||
            self.chat.can_swap() || self.chat.meter.next.is_some()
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

    pub(super) fn panel_draft(&self,c:&chat::Chat)->String {
        // 切换页签时原生输入框可能暂时隐藏，直到绑定另一条会话前它仍持有最新文字。
        if self.btw_bound==c.key { self.btw_edit.text() }
        else { self.btw.get(&c.key).map(|l|l.draft.clone()).unwrap_or_default() }
    }

    /// 关闭页签、归档和恢复时统一判断未发内容，包括收起的顺便问草稿。
    pub(super) fn has_unsent(&self,c:&chat::Chat)->bool {
        self.slot_draft(c) || !c.cli_unsent().trim().is_empty() || c.backup_drafts().next().is_some() || c.has_saved_drafts() || !c.btw_pending().trim().is_empty()
            || if self.btw_bound==c.key { unsafe { GetWindowTextLengthW(self.btw_edit.hwnd)>0 } }
                else { self.btw.get(&c.key).is_some_and(|l|!l.draft.is_empty()) }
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
        if self.slot_draft(c) { return c.draft_origin.as_ref().map_or(crate::language::tr("待发送草稿","Unsent draft"),|d|d.title.as_str()) }
        if c.has_spare() { crate::language::tr("待取回的草稿","Draft saved") } else { crate::language::tr("新对话","New chat") }
    }

    /// 用户在这条会话里最近说的一句话。旧存档没有记下时，从已读出的记录里取。
    pub(super) fn last_words<'a>(&'a self,c:&'a chat::Chat)->&'a str {
        if !c.last.is_empty() || c.temporary { return &c.last }
        let reader=if c.active { &self.reader } else { &c.parked };
        reader.history.questions.last().and_then(|(_,s)|s.lines().find(|s|!s.trim().is_empty())).map_or("",|s|&s[..s.floor_char_boundary(240)])
    }

    pub(super) fn listed(&self,c:&chat::Chat)->bool {
        if c.explicit || c.relay.present() || c.reviews.pending() { return true }
        if c.marks.pinned || c.marks.archived || !c.marks.name.is_empty() { return true }
        c.turn!=0 || c.busy || c.unread || !c.id.is_empty() || c.claude.is_some() || c.gemini.is_some() || c.temporary || c.access!=Permission::Read ||
            c.has_spare() || self.slot_draft(c)
    }

    /// 这一栏里有内容的会话数，空白页签不算。
    pub(super) fn used(&self)->usize {
        (0..=self.sessions.others.len()).map(|i|self.slot(i)).filter(|c|!c.marks.archived && self.filled(c)).count()
    }

    /// 聊过、写了草稿或正替别的会话干活，不是空白页签。
    pub(super) fn filled(&self,c:&chat::Chat)->bool { c.relay.background() || self.conversed(c) || self.slot_draft(c) || !c.cli_unsent().trim().is_empty() }

    /// 已发生实际对话的主会话。空白页签、只有草稿的页签和协作专用会话不算。
    /// 只决定侧栏会话列表与会话目录，不影响页签本身和工作现场里草稿的保存。
    pub(super) fn conversed(&self,c:&chat::Chat)->bool {
        if c.relay.background() { return false }
        let reader=if c.active { &self.reader } else { &c.parked };
        // 只看内存里的状态，不读文件：侧栏每次重画都会调用。已保存过的 Claude 项目会话一定有提问或处于待恢复。
        c.turn!=0 || c.busy || c.unread || c.cold || c.cli_engaged() || !c.id.is_empty() || !reader.history.questions.is_empty() || c.last_reply.is_some()
            || c.tasks.pending().is_some() || c.relay.present()
            || c.project().is_some_and(|p|p.resume)
            || c.gemini.as_ref().is_some_and(|g|!g.id().is_empty() || g.usage().0>0)
    }

    /// 关闭后能否按工作台记录完整重开。Gemini 的正文就在记录里；Claude 项目会话要有可读的原始记录；
    /// Codex 要有工作台建立、目录与编号都匹配的原始记录。临时会话与拿不到服务编号的 Codex/Claude 会话不能。
    pub(super) fn recoverable(&self,c:&chat::Chat)->bool {
        if c.temporary { return false }
        if c.gemini.is_some() { return true }
        if let Some(p)=c.project() { return p.resume && p.complete() }
        workspace::restore::codex_record(&self.directory,&c.id,&c.path).is_some()
    }

    /// 自动归档不收的会话——运行中、待审批或待回答、有任何未发草稿、已置顶，
    /// 以及正在显示的当前页签。
    pub(super) fn keeps_open(&self,c:&chat::Chat)->bool {
        c.marks.pinned || c.busy || c.stopping || c.loading || c.terminal.is_some() || c.agents>0 || c.queued() || c.relay.live()
            || c.tasks.pending().is_some() || c.git_wait.is_some() || c.relay.attention(c.key).is_some() || c.relay.needs_decision(c.key)
            || self.btw_running(c) || self.has_unsent(c) || c.reviews.pending()
            || c.key==self.slot(self.sessions.active).key && workspace::displayed(self.hwnd)
    }

    /// 本栏超期的主会话自动归档，返回归档条数。协作专用会话与空白页签不在会话列表里，不处理。
    pub(super) fn auto_archive(&mut self,days:u8,now:u64)->usize {
        let mut n=0;
        for i in 0..=self.sessions.others.len() {
            let c=self.slot(i);
            if c.marks.archived || c.temporary || !self.conversed(c) || self.keeps_open(c)
                || !workspace::restore::catalog::expired(c.activity.get(),days,now) { continue }
            self.slot_mut(i).marks.archived=true;
            n+=1;
        }
        n
    }

    pub(super) fn next_number(&self)->u32 {
        let n=self.sessions.highest.get().max(self.chat.number)+1;
        self.sessions.highest.set(n);
        n
    }

    pub(super) fn new_slot(&mut self)->chat::Chat {
        let mut c=chat::Chat::new(&self.directory);
        c.number=self.next_number();
        c
    }

    /// 放下没读完的记录、详情和本地回放，随时都能换到别的会话。没读完的，回来时重新读。
    pub(super) fn step_away(&mut self) {
        self.stop_reopening();
        self.loading=None;
        if self.details.take().is_some() { self.info.clear(); }
        if self.replay.take().is_some() { unsafe { let _=KillTimer(Some(self.hwnd),super::REPLAY); } }
        let c=&mut self.chat;
        if !std::mem::take(&mut c.loading) { return }
        // 从历史打开时服务一直没回应：放掉这次连接，晚到的结果不会落到别的会话上。
        (c.rollout,c.listing,c.meter.loading)=(None,false,false);
        if !c.busy { c.client=None; }
        c.status=crate::language::tr("没读完，可以从历史重新打开","Not loaded. Open it again from history").into();
    }

    pub(super) fn create_slot(&mut self) -> bool {
        if !self.chat.active { return false }
        self.step_away();
        let c=self.new_slot();
        self.sessions.others.push(c);
        self.select_slot(self.sessions.others.len());
        true
    }

    /// 新项目一打开就有的几条会话，每家一条，第一家在前面。`cli` 是直接开在 CLI 那一面，轮到它露出来才真的打开。
    pub(super) fn preset(&mut self,agents:&[&str],cli:bool) {
        for (n,agent) in agents.iter().enumerate() {
            if n>0 {
                let c=self.new_slot();
                self.sessions.others.push(c);
                self.select_slot_quietly(self.sessions.others.len());
            }
            self.start_as(agent);
            self.chat.explicit=true;
        }
        self.select_slot_quietly(0);
        if cli { for i in 0..=self.sessions.others.len() { self.slot_mut(i).cli_wait=true; } }
    }

    /// 眼前这条还没用过的会话换成这一家，权限按新会话的默认。
    pub(super) fn start_as(&mut self,agent:&str) {
        let access=workspace::new_permission();
        match agent {
            "Claude"=>{
                let Some(mut project)=Project::new(&self.directory) else { self.info=crate::language::tr("无法创建 Claude 会话","Cannot create Claude chat").into(); return };
                project.access=access;
                self.init_claude(Some(project),History::claude_project(&self.directory,access));
            }
            "Gemini"=>self.init_gemini(crate::gemini::Session::with_access(match access { Permission::Read=>Access::Read,Permission::Review=>Access::Review,Permission::Full=>Access::Full })),
            _=>match access { Permission::Read=>self.fresh(false),Permission::Review=>self.review_thread(),Permission::Full=>self.full_thread() },
        }
    }

    /// 开成了返回真。
    pub(super) fn add_agent(&mut self,agent:&str,mode:Mode)->bool {
        if !mode.supports(agent) {
            self.info=crate::language::tr("Gemini 暂不支持临时会话，请切换模式","Gemini has no temporary chats. Pick another mode.").into();
            return false
        }
        let placeholder=self.sessions.others.is_empty() && self.spare(&self.chat);
        let reuse=placeholder && agent=="Codex" && self.chat.agent()=="Codex";
        if !self.open_agent(agent,mode,reuse) { return false }
        if matches!(mode,Mode::Saved|Mode::Confirm|Mode::Full) { workspace::remember_permission(self.chat.access); }
        if placeholder && !reuse {
            self.chat.number=self.sessions.others.remove(0).number;
            self.sessions.highest.update(|n|n-1);
            self.sessions.active=0;
        }
        self.chat.explicit=true;
        self.reset_saved();
        // 平时用 CLI 的，新会话也直接开在 CLI 那一面。
        if workspace::prefers_cli() && !self.chat.temporary { self.open_cli(None); }
        self.focus_input();
        workspace::notify();
        true
    }

    /// 垫着的空白会话：不是用户点名开的，也没用过，顺便问也没问过。
    pub(super) fn spare(&self,c:&chat::Chat)->bool {
        !c.explicit && !c.temporary && !c.loading && !self.filled(c) && !self.has_unsent(c) && !c.has_spare() && !c.reviews.pending() && self.btw.get(&c.key).is_none_or(|l|l.exchanges.is_empty())
            && !c.marks.pinned && !c.marks.archived && c.marks.name.is_empty() && c.terminal.is_none() && c.cli_left.is_none() && !c.cli_wait && c.meter.next.is_none()
    }

    /// 旧会话重新打开了，垫着的那条让出位置，旁边不多出一条用户没开过的。
    fn drop_spare(&mut self) {
        if let [c]=&self.sessions.others[..] && self.spare(c) { self.sessions.others.clear(); self.sessions.active=0; }
    }

    // 任务接手也使用正常新建入口，但不能改写用户下次新建的默认权限。
    pub(super) fn open_agent(&mut self,agent:&str,mode:Mode,placeholder:bool)->bool {
        match agent {
            "Claude" if mode==Mode::Temporary=>self.new_claude(),
            "Claude"=>self.create_project(match mode { Mode::Full=>Permission::Full,Mode::Confirm=>Permission::Review,_=>Permission::Read }),
            "Gemini" if mode==Mode::Full=>self.open_gemini(Access::Full),
            "Gemini" if mode==Mode::Confirm=>self.open_gemini(Access::Review),
            "Gemini"=>self.open_gemini(Access::Read),
            _=>{
                if !placeholder && !self.create_slot() { return false }
                if mode==Mode::Full { self.full_thread(); } else if mode==Mode::Confirm { self.review_thread(); } else { self.fresh(mode==Mode::Temporary); }
                true
            }
        }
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
        // 测试夹具：相当于已读到 Gemini 模型目录。首发确认照常生效。
        #[cfg(test)]
        if self.chat.meter.models.is_empty() {
            let model=session.settings().model;
            self.chat.meter.models=vec![crate::codex::usage::Model { text_only:true,name:model.clone(),id:model,efforts:vec![String::new()],default:String::new() }];
        }
        self.reader=Reader::new(History::gemini(&session,&self.directory));
        self.reader.tail();
        self.chat.access=match session.access() { Access::Review=>Permission::Review,Access::Full=>Permission::Full,_=>Permission::Read };
        self.chat.status=session.access().hint().into();
        self.chat.gemini=Some(session);
    }

    pub(super) fn create_project(&mut self,access:Permission)->bool {
        let Some(mut project)=Project::new(&self.directory) else { self.info=crate::language::tr("无法创建项目会话，请检查本机用户目录","Cannot create project chat. Check the user folder.").into(); return false };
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
        #[cfg(not(test))]
        let subscription=crate::events::Subscription::default();
        #[cfg(test)]
        let subscription=crate::events::Subscription::new(BackendWake { handle:self.hwnd.0 as usize,session:self.chat.key });
        self.chat.claude=Some(crate::claude::Session::new(subscription));
        // 测试夹具：相当于本机 Claude 设置里已写好模型与推理档位。首发确认照常生效。
        #[cfg(test)]
        { self.chat.claude.as_mut().unwrap().settings=crate::codex::usage::Settings { model:"opus".into(),effort:"high".into() }; }
        self.chat.temporary=project.is_none();
        self.chat.access=project.as_ref().map_or(Permission::Read,|p|p.access);
        self.chat.status=match &project {
            None=>crate::language::tr("Claude 临时会话，关闭后不保留","Temporary Claude chat, not kept after closing"),
            Some(p) if p.resume=>crate::language::tr("已休眠，发送时恢复","Resumes on send"),
            Some(p) if p.access==Permission::Review=>crate::language::tr("写文件和运行命令前逐次确认","Confirms each write and command"),
            Some(p) if p.access==Permission::Full=>crate::language::tr("可执行命令、联网、改项目内外文件","Runs commands, uses the network, edits files anywhere"),
            Some(_)=>crate::language::tr("可读取项目，记录保存在本机","Reads the project, history kept locally"),
        }.into();
        if let Some(p)=&project { self.chat.marks=workspace::restore::marks(&self.space,"Claude",&p.id); }
        self.chat.claude.as_mut().unwrap().project=project;
        self.reader=Reader::new(history);
        self.reader.tail();
    }

    pub(super) fn can_switch_permission(&self)->bool {
        let c=&self.chat;
        c.active && !c.temporary && !c.busy && !c.stopping && !c.loading && !c.cold && c.terminal.as_ref().is_none_or(|t|t.idle()) &&
            !c.disconnected && !c.queued() && !c.relay.live() && c.tasks.pending().is_none() && self.details.is_none()
    }

    pub(super) fn switch_permission(&mut self,access:Permission) {
        if !self.can_switch_permission() {
            self.info=crate::language::tr("会话状态已变化，请重新选择权限","Chat changed. Choose access again.").into();
            return
        }
        self.select_slot(self.sessions.active);
        let c=&mut self.chat;
        if c.access==access {
            workspace::remember_permission(access);
            return
        }
        // 权限在打开 CLI 时就定下了，换了以后重新打开。
        let back=self.cli_visible();
        if !self.release_cli() { return }
        let c=&mut self.chat;
        let empty=self.reader.history.questions.is_empty();
        if let Some(s)=&mut c.gemini {
            let mode=match access { Permission::Read=>Access::Read,Permission::Review=>Access::Review,Permission::Full=>Access::Full };
            if let Err(e)=s.switch_access(mode) { self.info=e.into(); return }
            if empty { self.reader=Reader::new(History::gemini(s,&self.directory)); }
        } else if let Some(s)=&mut c.claude {
            if !s.can_switch() { self.info=crate::language::tr("请等 Claude 保存当前会话后再切换","Wait for Claude to save this chat before switching").into(); return }
            if s.hosted { c.client=None; }
            s.sleep();
            let Some(p)=&mut s.project else { return };
            p.access=access;
            if empty { self.reader=Reader::new(History::claude_project(&self.directory,access)); }
        } else {
            // Codex 的旧线程可能仍在卸载，用独立连接恢复原编号。
            c.client=None;
            c.listing=false;
            c.meter.cancel_inspection();
            if !c.id.is_empty() {
                let client=Client::launch(Some(self.directory.clone()));
                client.reopen(&c.id);
                c.client=Some(client);
            } else if empty {
                self.reader=Reader::new(match access {
                    Permission::Read=>History::welcome_at(false,&self.directory),
                    Permission::Review=>History::review(),
                    Permission::Full=>History::full(),
                });
            }
        }
        c.access=access;
        workspace::remember_permission(access);
        c.status=format!("{} · {}",crate::language::tr("当前会话","Current chat"),access.label());
        workspace::notify();
        if back { self.open_cli(None); }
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
        // 这条会话关闭后仍在会话列表里时，从历史打开与从列表打开走同一份工作台记录，
        // 协作关系、草稿、阅读位置和关闭后改过的标记都一起回来；权限按历史入口的承诺恢复为只读，绝不放宽。
        if let Some(p)=&item && self.reopen_from_list("Claude",&p.id) { return }
        let (tx,rx)=mpsc::channel();
        let hwnd=self.hwnd.0 as usize;
        let dir=self.directory.clone();
        self.sessions.loading=Some(rx);
        self.sessions.confirm=None;
        if item.is_none() { self.sessions.saved=Some(Vec::new()); self.chat.top=0; }
        // 从列表重开同样补回保存的成员交接标记。
        let notes=item.as_ref().map(|p|workspace::restore::turn_notes("Claude",&p.id)).unwrap_or_default();
        std::thread::spawn(move ||{
            let result=match item {
                None=>Saved::List(Project::list(&dir)),
                Some(p)=>match History::project_noted(&p,notes) {
                    Ok(h)=>Saved::Open(p,Box::new(h)),
                    Err(_)=>Saved::Error,
                },
            };
            if tx.send(result).is_ok() {
                unsafe { let _=PostMessageW(Some(HWND(hwnd as _)),CLAUDE_HISTORY,WPARAM(0),LPARAM(0)); }
            }
        });
    }

    pub(super) fn opened_project(&self,id:&str)->Option<usize> {
        (0..=self.sessions.others.len()).find(|&i|{
            let chat=self.slot(i);
            !chat.disconnected && chat.project().is_some_and(|p|p.id==id)
        })
    }

    fn select_existing(&mut self,p:&Project)->bool {
        if let Some(slot)=self.opened_project(&p.id) { self.select_slot(slot); self.note_open_access(); }
        else if other_pane(self.hwnd,|peer|peer.opened_project(&p.id).is_some())==Some(true) {
            self.info=crate::language::tr("该会话已在另一栏打开","Already open in the other pane").into();
        } else { return false }
        true
    }

    /// 历史入口按只读承诺打开；同一会话已在本栏以更高权限打开时，切回原页并明确说明仍按原权限继续，
    /// 不在用户不知情下按完整权限续发，也不改动正在运行的任务。历史列表里这一行事先已标出「已开 · 权限」。
    pub(super) fn note_open_access(&mut self) {
        let access=self.chat.access;
        if access==Permission::Read || self.chat.gemini.is_some() { return }
        self.info=if crate::language::is_en() {
            format!("Already open here with {} access. Switched to it; new messages still use {}. The read-only history entry doesn't apply.",access.label(),access.label())
        } else {
            format!("该会话已在本栏以「{}」打开，已切回原页；继续发送仍按{}，历史入口的「只读」不适用于这一页",access.label(),access.label())
        };
    }

    /// 历史列表行左侧的标签。已在本栏打开的写明「已打开」与实际权限，不对仍开着的页给出「只读」承诺。
    pub(super) fn history_badge(&self,open:Option<usize>,fallback:&'static str)->(String,bool) {
        use crate::language::tr;
        let Some(i)=open else { return (fallback.into(),false) };
        match self.slot(i).access {
            Permission::Read=>(tr("已打开","Open").into(),false),
            Permission::Review=>(tr("已开·询问","Open·Ask").into(),true),
            Permission::Full=>(tr("已开·完整","Open·Full").into(),true),
        }
    }

    pub(super) fn opened_thread(&self,id:&str)->Option<usize> {
        (0..=self.sessions.others.len()).find(|&i|{ let c=self.slot(i); !c.disconnected && !id.is_empty() && c.id==id && c.claude.is_none() && c.gemini.is_none() })
    }

    pub(super) fn saved_ready(&mut self) {
        let Some(result)=self.sessions.loading.as_ref().and_then(|rx|rx.try_recv().ok()) else { return };
        self.sessions.loading=None;
        if !self.chat.menu || !self.chat.active { return }
        match result {
            Saved::List(mut v)=>{
                let visible=|a:&App,id:&str|!a.opened_project(id).is_some_and(|n|a.slot(n).relay.background());
                v.retain(|p|visible(self,&p.id) && workspace::restore::owns(&self.space,"Claude",&p.id));
                other_pane(self.hwnd,|a|v.retain(|p|visible(a,&p.id)));
                self.sessions.saved=Some(v);
            }
            Saved::Open(p,h)=>{
                if self.select_existing(&p) || self.reopen_from_list("Claude",&p.id) { return }
                if self.open_claude(Some(p),*h) {
                    // 从历史重新打开的会话以页签为准，会话列表里的已关闭条目随之移除，不重复列出。
                    let space=self.space.clone();
                    workspace::restore::catalog::forget_open(&space,&mut self.chat);
                }
            }
            Saved::Error=>self.info=crate::language::tr("无法打开这条记录，文件已移动或内容不完整","Cannot open this record. The file moved or is incomplete.").into(),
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
            if self.on_strip(i) { self.select_slot(i); break }
        }
    }

    pub(super) fn select_slot(&mut self,n:usize) { self.select_tab(n,true); }
    pub(super) fn select_slot_quietly(&mut self,n:usize) { self.select_tab(n,false); }

    fn select_tab(&mut self,n:usize,focus:bool) {
        if !self.chat.active { return }
        // 点的就是正看着的这条时，让它接着读。
        if n!=self.sessions.active { self.step_away(); }
        self.reset_saved();
        let active=self.sessions.active;
        self.chat.menu=false;
        self.chat.entries.clear();
        self.sessions.confirm=None;
        if self.slot(n).relay.background() {
            let key=self.slot(n).key;
            self.sessions.previews.insert(key);
            self.slot_mut(n).marks.archived=false;
        }
        if n==active {
            // 只有正文里真的看到了新内容才算已读；用户正在上翻时保留未读与顶部「回到未读」。
            self.acknowledge();
            if focus { self.focus_input(); }
            return
        }
        self.end_drag(false);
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
        old.edits=self.draft.take_history();
        self.draft.replace(&std::mem::replace(&mut old.draft,self.draft.text()));
        self.draft.set_history(std::mem::take(&mut next.edits));
        self.draft.select(a,b);
        self.search.replace(&std::mem::replace(&mut old.query,self.search.text()));
        old.active=false;
        next.active=true;
        // 显式离开。看到过第一条未读的随之读掉并收起分割线；没看到的保留未读与起点。
        chat::leave_unread(old);
        let previous=std::mem::replace(old,next);
        self.sessions.others.insert(active-usize::from(n<active),previous);
        self.sessions.active=n;
        // 返回有新回复的会话：离开前停在末尾的从第一条未读接着看，上翻过的保持原位。只定位不清未读，
        // 滚到底看完最新内容或再次离开时才算已读，用户刚定位后上翻仍能看到「回到未读」。
        self.chat.unread_seen=false;
        self.revisit();
        self.acknowledge();
        self.sessions.search_open=unsafe { GetWindowTextLengthW(self.search.hwnd)>0 };
        self.sessions.search_start=None;
        self.sync_draft_badge();
        self.info.clear();
        self.poll_files();
        self.show_waiting_cli();
        self.cli_pending();
        workspace::settle_soon();
        if focus { self.focus_input(); }
    }

    pub(super) fn confirming(&self,key:u64)->bool {
        self.sessions.confirm.is_some_and(|(k,t)|k==key && t.elapsed().as_secs()<3)
    }

    fn decision(&self,c:&chat::Chat)->Decision {
        use Decision::*;
        if let Some(reason)=c.terminal.as_ref().and_then(|t|t.interrupts()) { return Confirm(reason) }
        if c.terminal.as_ref().is_some_and(|t|t.busy()) { return Block(crate::language::tr("CLI 正在回答","the CLI is working")) }
        if c.loading || c.listing || c.active && (self.details.is_some() || self.loading.is_some()) { return Block(crate::language::tr("加载中","loading")) }
        if c.tasks.pending().is_some() { return Block(crate::language::tr("待审批或回答","awaiting review")) }
        if c.relay.live() { return Block(crate::language::tr("协作中","collaborating")) }
        if c.queued() { return Block(crate::language::tr("排队中","queued")) }
        if c.busy || c.stopping || c.agents>0 { return Block(crate::language::tr("运行中","running")) }
        if c.relay.background() { return Fold }
        if self.btw_running(c) {
            return Confirm(if self.has_unsent(c) { crate::language::tr("有未发草稿，关闭会中止顺便问","Unsent draft. Closing stops BTW") }
                else { crate::language::tr("顺便问正在回答，关闭会中止","Closing stops the current BTW reply") })
        }
        if self.has_unsent(c) { return Draft }
        if c.reviews.pending() { return Confirm(crate::language::tr("未提交 Diff 批注","unsent diff comments")) }
        let reader=if c.active { &self.reader } else { &c.parked };
        let empty=c.turn==0 && c.id.is_empty() && !c.cold && reader.history.questions.is_empty() && c.last_reply.is_none() && !c.project().is_some_and(|p|p.resume);
        if empty && !c.relay.present() { return Direct }
        if c.temporary { return Confirm(crate::language::tr("临时会话","temporary chat")) }
        // 先如实判断能否完整找回，再说协作记录，带协作记录又不能找回的明确写出。
        if !self.recoverable(c) {
            return Confirm(if c.relay.present() { crate::language::tr("记录无法完整恢复，含协作记录","incomplete record with team history") } else { crate::language::tr("记录无法完整恢复","incomplete record") })
        }
        if c.relay.present() { return Confirm(crate::language::tr("有协作记录","team history")) }
        if c.gemini.as_ref().is_some_and(|g|g.usage().0>0 || !g.id().is_empty()) { return Confirm(crate::language::tr("仅本地记录","local-only history")) }
        Direct
    }

    /// 单个页签等待第二次点击确认时的说明。没有可恢复记录的如实说明撤销范围，绝不暗示能从列表找回。
    fn confirm_note(&self,c:&chat::Chat,decision:&Decision)->String {
        use crate::language::tr;
        let reason=match decision { Decision::Confirm(r)=>*r, Decision::Draft=>tr("有未发草稿","unsent draft"), _=>return String::new() };
        let detail=if c.temporary { tr("关闭后不保留","not kept after closing") }
            else if self.conversed(c) && !self.recoverable(c) && c.relay.present() { tr("记录无法完整恢复，协作记录也不能保留，重启前可用 Ctrl+Shift+T 撤销","incomplete record, team history not kept, Ctrl+Shift+T undoes until restart") }
            else if self.conversed(c) && !self.recoverable(c) { tr("关闭后找不回，重启前可用 Ctrl+Shift+T 撤销","Ctrl+Shift+T undoes until restart") }
            else if self.conversed(c) { tr("关闭后可从会话列表重新打开","reopen it from the chat list later") }
            else { tr("重启前可用 Ctrl+Shift+T 撤销","Ctrl+Shift+T undoes until restart") };
        format!("{reason} · {detail} · {}",tr("再点一次关闭确认","click close again to confirm"))
    }

    // 批量整理：先判全部硬保留项，再判未提交批注与无法完整恢复的记录，最后才是普通关闭或预览收起。
    fn sort(&self,c:&chat::Chat)->Sort {
        if self.btw_running(c) { return Sort::Keep(crate::language::tr("顺便问正在回答","BTW in progress")) }
        if let Decision::Block(reason)=self.decision(c) { return Sort::Keep(reason) }
        // 批量关闭不替用户中断 CLI 里的事。AGY 的问答要收回 CLI 才读得到，开着的先留下。
        if let Some(t)=&c.terminal && let Some(reason)=t.note().or_else(||c.gemini.is_some().then(||crate::language::tr("CLI 还开着","CLI open"))) { return Sort::Keep(reason) }
        if self.has_unsent(c) { return Sort::Keep(crate::language::tr("有草稿","draft")) }
        let risks=self.risks(c);
        if !risks.is_empty() { Sort::Risk(risks) } else if c.relay.background() { Sort::Fold } else { Sort::Close }
    }

    /// 关闭后真实会丢的内容。普通发起会话只按记录能否完整恢复判断，不因有协作记录单独确认。
    fn risks(&self,c:&chat::Chat)->Vec<Risk> {
        let mut risks=Vec::new();
        if c.reviews.pending() { risks.push(Risk::Notes); }
        // 协作预览只收起，会话和历史都保留。
        if c.relay.background() { return risks }
        if c.gemini.as_ref().is_some_and(|g|g.usage().0>0 || !g.id().is_empty()) { risks.push(Risk::Local); return risks }
        let reader=if c.active { &self.reader } else { &c.parked };
        let empty=c.turn==0 && c.id.is_empty() && !c.cold && reader.history.questions.is_empty() && c.last_reply.is_none() && !c.project().is_some_and(|p|p.resume);
        if empty || self.recoverable(c) { return risks }
        risks.push(if c.temporary { Risk::Temporary } else { Risk::Incomplete });
        // 没有可恢复记录又带协作记录的，单独写明协作不能持久保留，不与「记录无法完整恢复」混成一项。
        if !c.temporary && c.relay.present() { risks.push(Risk::Team); }
        risks
    }

    pub(super) fn find_key(&self,key:u64)->Option<usize> { (0..=self.sessions.others.len()).find(|&i|self.slot(i).key==key) }

    /// 已收起、可以重新显示的协作预览，按会话顺序排列。
    pub(super) fn folded_previews(&self)->Vec<(u64,String)> {
        (0..=self.sessions.others.len()).map(|i|self.slot(i))
            .filter(|c|c.relay.background() && !c.active && !self.sessions.previews.contains(&c.key))
            .map(|c|(c.key,self.tab_text(c,true))).collect()
    }

    pub(super) fn close_group(&mut self,key:u64,which:Close) {
        let Some(index)=self.find_key(key) else { return };
        if which==Close::Current { self.close_slot(index); return }
        if !self.chat.active { self.switch(true); }
        if which==Close::Reopen {
            if let Some(i)=self.find_key(key) { self.select_slot(i); }
            return
        }
        // 左右与其他都按置顶排序后的可见标签栏顺序计算，协作预览和普通会话一视同仁。
        let slots=self.header_layout(self.size.0 as f32/self.scale).slots;
        let Some(at)=slots.iter().position(|&i|i==index) else { return };
        let keys=slots.iter().enumerate().filter(|&(n,&i)|match which {
            Close::Left=>n<at,Close::Right=>n>at,Close::Others=>n!=at,Close::Fold=>self.slot(i).relay.background(),_=>true,
        }).map(|(_,&i)|self.slot(i).key).collect::<Vec<_>>();
        self.sessions.confirm=None;
        self.sessions.skipped.clear();
        self.sessions.pending=None;
        let mut kept=std::collections::BTreeMap::new();
        let mut pending=Pending::default();
        let (mut closed,mut folded)=(0,0);
        for k in keys {
            let Some(i)=self.find_key(k) else { continue };
            match self.sort(self.slot(i)) {
                Sort::Close=>{
                    if !self.remove_slot(i,false) && self.find_key(k).is_some() {
                        self.sessions.skipped.push(k);
                        *kept.entry(crate::language::tr("暂时无法保存","not saved yet")).or_insert(0)+=1;
                    }
                    closed+=usize::from(self.find_key(k).is_none());
                }
                Sort::Fold=>{
                    self.remove_slot(i,true);
                    folded+=usize::from(!self.sessions.previews.contains(&k) && self.chat.key!=k);
                }
                Sort::Keep(reason)=>{
                    self.sessions.skipped.push(k);
                    *kept.entry(reason).or_insert(0)+=1;
                }
                Sort::Risk(risks)=>pending.add(k,risks),
            }
        }
        let tr=crate::language::tr;
        let mut parts=vec![format!("{} {closed}",tr("已关闭","Closed"))];
        if folded>0 { parts.push(format!("{} {folded}",tr("已收起协作预览","Folded team previews"))); }
        if !kept.is_empty() {
            parts.push(format!("{}{}",tr("保留 ","Kept: "),kept.into_iter().map(|(s,n)|format!("{s} {n}")).collect::<Vec<_>>().join(tr("、",", "))));
            self.sessions.skipped_at=Some(Instant::now());
            self.motion.start(self.hwnd);
        }
        let note=parts.join(" · ");
        if pending.keys.is_empty() { self.info=note; return }
        // 保留原因和风险说明排进同一条确认条，顶部不再另弹提示压住按钮。
        pending.note=note;
        self.info.clear();
        self.header_info=None;
        self.sessions.pending=Some(pending);
    }

    /// 集中确认条的两个按钮。确认时逐个重新判定：状态已变的不关；出现未告知的新风险时重新说明，不直接关闭。
    pub(super) fn settle_pending(&mut self,close:bool) {
        let Some(pending)=self.sessions.pending.take() else { return };
        let tr=crate::language::tr;
        if !close {
            self.info=format!("{} {}",tr("已保留","Kept"),pending.keys.len());
            return
        }
        if !self.chat.active { self.switch(true); }
        let (mut closed,mut folded,mut changed,mut unsaved)=(0,0,0,0);
        let mut reason=None;
        let mut again=Pending { again:true,..Default::default() };
        for (k,told) in pending.told {
            let Some(i)=self.find_key(k) else { continue };
            let close=match self.sort(self.slot(i)) {
                Sort::Keep(_)=>{ changed+=1; false }
                Sort::Close=>true,
                Sort::Fold=>{ self.remove_slot(i,true); folded+=1; false }
                // 已确认的协作预览仍只收起，保留历史。
                Sort::Risk(now) if now.iter().all(|r|told.contains(r)) && self.slot(i).relay.background()=>{ self.remove_slot(i,true); folded+=1; false }
                Sort::Risk(now) if now.iter().all(|r|told.contains(r))=>true,
                Sort::Risk(now)=>{ again.add(k,now); false }
            };
            if close {
                self.sessions.unsaved=None;
                self.remove_slot(i,false);
                if self.find_key(k).is_none() { closed+=1; }
                else if let Some(r)=self.sessions.unsaved.take() { unsaved+=1; reason=Some(r); }
                else { changed+=1; }
            }
        }
        let mut summary=format!("{} {closed}",tr("已关闭","Closed"));
        if folded>0 { summary+=&format!(" · {} {folded}",tr("已收起协作预览","Folded team previews")); }
        if changed>0 { summary+=&format!(" · {} {changed}",tr("状态已变化未关闭","changed, kept")); }
        // 保存失败而保留的页签如实写出原因，不混进「状态已变化」。
        if unsaved>0 { summary+=&format!(" · {} {unsaved} · {}",tr("暂时无法保存，页签已保留","not saved, tabs kept"),reason.unwrap_or_default()); }
        if again.keys.is_empty() { self.info=summary; return }
        again.note=summary;
        self.info.clear();
        self.header_info=None;
        self.sessions.pending=Some(again);
    }

    /// 删除会话。关闭页签并从工作台的会话列表与自有记录里移除；三家 CLI 的原始会话文件不动。
    /// 运行中、待审批、协作进行中或加载中的会话不删。
    pub(super) fn delete_session(&mut self,key:u64)->std::result::Result<&'static str,&'static str> {
        use crate::language::tr;
        let Some(n)=self.find_key(key) else { return Err(tr("会话已经关闭","Chat closed")) };
        if !self.chat.active { self.switch(true); }
        let c=self.slot(n);
        if c.relay.background() { return Err(tr("协作会话随所属主会话保留，不能单独删除","Team chats stay with their main chat")) }
        if let Decision::Block(_)=self.decision(c) { return Err(tr("会话运行中或有待处理事项，结束后再删除","Running or pending. Delete after it finishes.")) }
        let (agent,id,file)=(c.agent(),workspace::restore::catalog::session_id(c),c.closed_file.clone());
        self.sessions.confirm=None;
        self.remove_slot(n,false);
        if self.find_key(key).is_some() { return Err(tr("会话尚未关闭，请重试","Chat still open. Try again.")) }
        // 关闭时收进列表用的编号为准，删除、撤销与列表认同一条记录。
        let listed=self.sessions.recent.iter().rev().find(|r|r.key==key).and_then(|r|r.listed.clone());
        let id=listed.as_ref().map_or(id,|l|l.2.clone());
        let space=self.space.clone();
        // 目录索引先落盘「已删除」，成功后才移除正文文件；任何一步失败都原样保留，不报告已删除。
        if !id.is_empty() && workspace::restore::catalog::delete(&space,agent,&id,&file).is_err() {
            if listed.is_some() {
                return Err(tr("删除未能写入本地记录，会话仍留在会话列表里，请稍后重试","Could not save the deletion. The chat stays in the list; try again."))
            }
            // 没进列表的只有刚留下的内存副本，把它放回页签，不让会话凭空消失。
            if let Some(i)=self.sessions.closed.iter().position(|c|c.key==key) {
                let c=self.sessions.closed.remove(i);
                self.sessions.recent.retain(|r|r.key!=key);
                self.sessions.others.push(c);
                self.select_slot(self.sessions.others.len());
            }
            return Err(tr("删除未能写入本地记录，页签已保留，请稍后重试","Could not save the deletion. The tab was kept; try again."))
        }
        // 删除后不再从「重新打开刚关闭」里找回，两栏的撤销记录与内存副本一并清掉。
        self.sessions.closed.retain(|c|c.key!=key);
        self.sessions.recent.retain(|r|r.key!=key);
        if id.is_empty() { return Ok(tr("已从会话列表删除，CLI 记录保留","Removed from the list. CLI files kept.")) }
        self.forget_recent(&space,agent,&id);
        workspace::forget_recent(&space,agent,&id);
        Ok(tr("已从会话列表删除，CLI 记录保留","Removed from the list. CLI files kept."))
    }

    /// 删除会话后清掉本栏撤销关闭记录与内存副本里的同一会话，快捷键不会再找回它。
    pub(super) fn forget_recent(&mut self,space:&std::path::Path,agent:&str,id:&str) {
        let same=|s:&std::path::Path|crate::projects::key(s)==crate::projects::key(space);
        self.sessions.recent.retain(|r|r.listed.as_ref().is_none_or(|(s,a,i)|!(same(s) && a==agent && i==id)));
        let here=same(&self.space);
        self.sessions.closed.retain(|c|!(here && c.agent()==agent && workspace::restore::catalog::session_id(c)==id));
    }

    /// 同一会话有了更新的关闭结果，本栏内存里的旧副本作废。listed 为真表示已收进会话列表：
    /// 原来指向这份副本的撤销记录改为从列表的最新记录重开，绝不再拿出过期副本。
    pub(super) fn forget_copies(&mut self,space:&std::path::Path,agent:&str,id:&str,listed:bool) {
        if id.is_empty() || crate::projects::key(space)!=crate::projects::key(&self.space) { return }
        let stale=self.sessions.closed.iter().filter(|c|c.agent()==agent && workspace::restore::catalog::session_id(c)==id).map(|c|c.key).collect::<Vec<_>>();
        if stale.is_empty() { return }
        self.sessions.closed.retain(|c|!stale.contains(&c.key));
        if listed {
            for r in self.sessions.recent.iter_mut().filter(|r|r.listed.is_none() && stale.contains(&r.key)) {
                r.listed=Some((space.to_owned(),agent.to_owned(),id.to_owned()));
            }
        } else { self.sessions.recent.retain(|r|!(r.listed.is_none() && stale.contains(&r.key))); }
    }

    /// Ctrl+Shift+T：撤销最近一次关闭。进过会话列表的会话以列表为准——已删除、已从别处重新打开的跳过，
    /// 关闭后在列表里改过的名称、置顶、归档照旧。
    /// 留在列表里的一律从列表的最新记录重开，绝不拿本栏的旧副本顶替。
    pub(super) fn reopen_tab(&mut self) {
        if !self.chat.active { return }
        self.step_away();
        while let Some(r)=self.sessions.recent.pop() {
            let copy=self.sessions.closed.iter().position(|c|c.key==r.key).map(|i|self.sessions.closed.remove(i));
            let Some((space,agent,id))=r.listed else {
                let Some(c)=copy else { continue };
                let id=workspace::restore::catalog::session_id(&c);
                let same=|a:&App|(0..=a.sessions.others.len()).any(|i|{ let s=a.slot(i); s.agent()==c.agent() && workspace::restore::catalog::session_id(s)==id });
                if !id.is_empty() && (same(self) || other_pane(self.hwnd,|peer|same(peer))==Some(true)) { continue }
                // 这条会话后来已从别处重开并收进会话列表：以列表的最新记录为准，内存旧副本作废。
                if !id.is_empty() && let Some(entry)=workspace::restore::catalog::take_session(&self.space,c.agent(),&id) {
                    if let Err(e)=self.reopen_listed(entry,false) { self.info=e.into(); }
                    return
                }
                let offline=c.disconnected;
                self.sessions.others.push(c);
                self.select_slot(self.sessions.others.len());
                self.drop_spare();
                // 撤销取回的页已断开：如实说明无法直接续聊，不引导去会话列表找。
                if offline {
                    let note=crate::language::tr("已取回页签 · 没有可恢复的记录，无法直接续聊，请新建会话","Tab restored · no recoverable record. Start a new chat.");
                    self.chat.status=note.into();
                    self.info=note.into();
                }
                return
            };
            let Some(entry)=workspace::restore::catalog::take_session(&space,&agent,&id) else { continue };
            if let Err(e)=self.reopen_listed(entry,false) { self.info=e.into(); }
            return
        }
        self.info=crate::language::tr("没有可撤销关闭的会话","Nothing to reopen").into();
    }

    /// 从会话目录重新打开一条已关闭的主会话。失败时原样留在列表里。
    /// history 为真表示从 Claude 项目历史或 Codex 历史入口打开：协作关系、草稿与阅读位置照旧回来，
    /// 权限按入口承诺恢复为只读，绝不沿用或放宽成关闭前的完整权限、改动前询问。
    pub(super) fn reopen_listed(&mut self,entry:workspace::restore::catalog::Entry,history:bool)->std::result::Result<(),&'static str> {
        use workspace::restore::catalog;
        use crate::language::tr;
        let row=match catalog::row(&entry) {
            Ok(row)=>row,
            Err(_)=>{ catalog::put_back(entry); return Err(tr("本地记录暂时无法读取，会话仍留在列表里","Cannot read the saved record. The chat stays in the list.")) }
        };
        self.step_away();
        if workspace::restore::reopen_row(self,&row,history).is_err() {
            catalog::put_back(entry);
            return Err(tr("会话正忙或记录无法读取，请稍后重试","Chat busy or record unreadable. Try again."))
        }
        // 同一会话固定一个正文文件：重开后记着它，下次关闭覆盖写同一个文件；本地 Gemini 问答沿用同一个本地编号。
        self.chat.closed_file=entry.file().to_owned();
        if self.chat.gemini.as_ref().is_some_and(|g|g.id().is_empty()) && entry.id.starts_with("local-") { self.chat.local_id=entry.id.clone(); }
        // 关闭期间在列表里改过的名称、置顶与归档以列表为准。
        self.chat.marks=entry.marks.clone();
        self.chat.activity.set(entry.activity);
        self.drop_spare();
        self.note_archived(entry.marks.archived);
        workspace::notify();
        Ok(())
    }

    /// 打开的是已归档会话：只是查看，不自动移出归档；说明发送新消息后会回到会话列表。
    fn note_archived(&mut self,archived:bool) {
        if archived { self.info=crate::language::tr("已归档 · 发新消息后回到会话列表","Archived · sending a message restores it").into(); }
    }

    /// 从历史菜单等其他入口打开时，会话若仍在会话列表里，按列表记录重新打开。返回是否已处理。
    /// 这里只服务历史入口，权限一律按只读恢复。
    fn reopen_from_list(&mut self,agent:&str,id:&str)->bool {
        let Some(entry)=workspace::restore::catalog::take_session(&self.space,agent,id) else { return false };
        if let Err(e)=self.reopen_listed(entry,true) { self.info=e.into(); }
        true
    }

    pub(super) fn close_slot(&mut self,n:usize) {
        if n>self.sessions.others.len() { return }
        if n==self.sessions.active { self.step_away(); }
        if !self.chat.active { self.switch(true); }
        let key=self.slot(n).key;
        let decision=self.decision(self.slot(n));
        let confirmed=!matches!(decision,Decision::Block(_)) && (self.confirming(key) || self.slot(n).terminal.as_ref().is_some_and(|t|t.interrupts().is_none()));
        if confirmed && let Some(t)=&mut self.slot_mut(n).terminal {
            t.then_remove=true;
            t.close();
            self.info=crate::language::tr("正在从 CLI 接回会话，随后关闭","Resuming from the CLI, then closing.").into();
            return
        }
        match decision {
            Decision::Block(reason)=>{ self.info=format!("{reason}{}",crate::language::tr("，暂不能关闭",". Cannot close yet.")); return }
            Decision::Confirm(_)|Decision::Draft if !self.confirming(key)=>{
                self.sessions.confirm=Some((key,Instant::now()));
                unsafe { SetTimer(Some(self.hwnd),CLOSE_TIMER,3000,None); }
                self.info=self.confirm_note(self.slot(n),&decision);
                return
            }
            _=>{}
        }
        self.sessions.confirm=None;
        self.remove_slot(n,decision==Decision::Fold);
    }

    /// 收起或关闭一个页签，返回是否已离开标签栏。
    /// 主会话先收进会话列表再移除页签；暂时存不下时
    /// 保留原页、输入与草稿并说明原因，绝不出现「提示已关闭但列表里找不到」。
    pub(super) fn remove_slot(&mut self,n:usize,fold:bool)->bool {
        use crate::language::tr;
        let key=self.slot(n).key;
        let listed=if fold { None } else {
            match workspace::restore::catalog::remember(self,self.slot(n)) {
                Ok(Some(id))=>Some((self.space.clone(),self.slot(n).agent().to_owned(),id)),
                Ok(None)=>None,
                Err(e)=>{
                    let reason=if e.kind()==std::io::ErrorKind::WouldBlock { tr("附件仍在读取","attachments still loading").to_owned() } else { e.to_string() };
                    self.info=if e.kind()==std::io::ErrorKind::WouldBlock { tr("附件仍在读取，暂时无法保存这条会话，页签已保留，请稍后再关闭","Attachments are still loading. The tab was kept; close it again shortly.").into() }
                        else { format!("{} · {e}",tr("会话记录保存失败，页签已保留，未丢失任何内容","Could not save this chat. The tab was kept and nothing was lost")) };
                    self.sessions.unsaved=Some(reason);
                    return false
                }
            }
        };
        // 主会话已写入列表但页签最终没能移除时撤回列表记录，列表与标签栏不重复。
        let undo=||if let Some((space,agent,id))=&listed { let _=workspace::restore::catalog::take_session(space,agent,id); };
        if n==self.sessions.active {
            let neighbor=self.ordinary().filter(|&i|i!=n && !self.slot(i).marks.archived).min_by_key(|&i|(self.slot(i).loading,i.abs_diff(n)));
            if let Some(i)=neighbor { self.select_slot(i); }
            else if !self.create_slot() { undo(); return false }
            else { self.start_as(starters()[0]); workspace::columns::emptied(self.hwnd); }
        }
        if self.sessions.active==n { undo(); return false }
        self.sessions.previews.remove(&key);
        if fold { self.info=tr("已收起协作会话","Team chat folded").into(); return true }
        workspace::changes::detach(self.slot(n).key);
        let conversed=self.conversed(self.slot(n));
        let temporary=self.slot(n).temporary;
        let team=self.slot(n).relay.present();
        // 同一会话以这次关闭为最新——收进列表的，两栏留在内存里的旧副本作废；
        // 没进列表的，两栏更早的内存副本同样作废，撤销只会取回这一份。
        let (agent,id)=(self.slot(n).agent(),workspace::restore::catalog::session_id(self.slot(n)));
        if !id.is_empty() {
            let space=self.space.clone();
            self.forget_copies(&space,agent,&id,listed.is_some());
            workspace::forget_copies(&space,agent,&id,listed.is_some());
        }
        let active=&mut self.sessions.active;
        let mut closed=self.sessions.others.remove(n-usize::from(n>*active));
        if n<*active { *active-=1; }
        let panel=self.release_btw(key);
        workspace::restore::remember_closed(&self.space,&closed);
        closed.client=None;
        workspace::seen(closed.key);
        // Ctrl+Shift+T：留在列表里的只记列表身份，撤销时从列表的最新记录重开，不留可能过期的内存副本；
        // 不在列表里的用内存副本撤销，仅本次运行有效、只留最近 1 份。临时会话不保留。
        if !temporary {
            if listed.is_none() {
                closed.btw_draft=chat::join_btw(&panel,&closed.btw_draft);
                closed.sleep_if_idle();
                self.sessions.closed.clear();
                self.sessions.closed.push(closed);
            }
            if listed.is_some() || self.sessions.closed.last().is_some_and(|c|c.key==key) {
                if self.sessions.recent.len()>=20 { self.sessions.recent.remove(0); }
                self.sessions.recent.push(Recent { key,listed:listed.clone() });
            }
        }
        self.sessions.confirm=None;
        self.chat.menu=false;
        self.info=if listed.is_some() { tr("已关闭，可从会话列表重新打开","Closed. Reopen it from the chat list.") }
            else if conversed && !temporary && team { tr("已关闭 · 没有可恢复的记录，重启前可用 Ctrl+Shift+T 连同协作记录一起撤销","Closed · no recoverable record. Ctrl+Shift+T undoes it with team history until restart") }
            else if conversed && !temporary { tr("已关闭 · 没有可恢复的记录，重启前可用 Ctrl+Shift+T 撤销","Closed · no recoverable record. Ctrl+Shift+T undoes until restart") }
            else { tr("已关闭会话","Chat closed") }.into();
        true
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
        if others.is_empty() { "会话 ▾".into() } else { format!("会话 {} ▾",others.len()+1) }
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
            else { format!("{} {}",crate::language::tr("已打开","Open"),self.ordinary().count()) };
        p.line(18.,HEADER+13.,119.,&title,&f.single_bold,PAL.text);
        for (area,sleep) in self.history_controls() {
            let [x,y,width,height]=area;
            let label=if sleep { crate::language::tr("休眠","Sleep") } else if saved.is_some() { crate::language::tr("返回会话","Back") } else { crate::language::tr("Claude 历史","Claude history") };
            p.paragraph(rect(x,y,width,height),label,&f.caption,PAL.link);
        }
        if saved.is_some() && (self.sessions.loading.is_some() || self.row_count()==0) {
            p.line(20.,TOP+10.,w-40.,if self.sessions.loading.is_some() { crate::language::tr("正在读取记录…","Loading…") } else { crate::language::tr("这个项目还没有已保存的 Claude 对话","No saved Claude chats in this project") },&f.single,PAL.muted);
            return
        }
        let slots=self.ordinary().collect::<Vec<_>>();
        let opened=slots.len();
        for (n,i) in (chat.top..self.row_count()).take(capacity(h)).enumerate() {
            let y=TOP+n as f32*ROW;
            if let Some(entries)=saved {
                let item=&entries[i];
                p.fill(16.,y+ROW-1.,w-32.,1.,PAL.line);
                let (badge,raised)=self.history_badge(self.opened_project(&item.id),crate::language::tr("项目只读","Read-only"));
                p.line(16.,y+10.,64.,&badge,&f.single,if raised { PAL.accent } else { PAL.muted });
                p.label(82.,y+10.,w-244.,&workspace::restore::title(&self.space,"Claude",&item.id,&item.title),&f.project,PAL.text);
                p.line(w-150.,y+10.,137.,&updated(item.updated),&f.single,PAL.muted);
                continue
            }
            if slots.get(i)==Some(&self.sessions.active) { p.round(8.,y+2.,w-16.,ROW-4.,6.,PAL.surface); p.round(8.,y+10.,3.,ROW-20.,1.5,PAL.muted); }
            else { p.fill(16.,y+ROW-1.,w-32.,1.,PAL.line); }
            if i>=opened {
                let item=&chat.entries[i-opened];
                let (badge,raised)=self.history_badge(self.opened_thread(&item.id),if chat.has_draft(&item.id) { crate::language::tr("草稿","Draft") } else { crate::language::tr("历史","History") });
                p.line(16.,y+10.,64.,&badge,&f.single,if raised { PAL.accent } else { PAL.muted });
                p.label(82.,y+10.,w-244.,&workspace::restore::title(&self.space,"Codex",&item.id,&item.title),&f.project,PAL.text);
                p.line(w-150.,y+10.,137.,&updated(item.updated),&f.single,PAL.muted);
                continue
            }
            let c=self.slot(slots[i]);
            let reader=if c.active { &self.reader } else { &c.parked };
            let title=if c.temporary && c.marks.name.is_empty() { reader.history.questions.first().map_or(crate::language::tr("临时对话","Temporary"),|(_,s)|s.as_str()) }
                else { self.slot_title(c) };
            let (status,color)=if c.stopping { (crate::language::tr("停止中","Stopping"),PAL.muted) } else if let Some(label)=c.tasks.pending() { (label,PAL.accent) }
                else if c.relay.attention(c.key).is_some() { (crate::language::tr("协作待办","Review"),PAL.accent) }
                else if c.relay.needs_decision(c.key) { (crate::language::tr("待核对","Review"),PAL.accent) }
                else if c.relay.live() { (if c.busy { crate::language::tr("执行中","Running") } else { crate::language::tr("等待接力","Waiting") },PAL.link) }
                else if c.busy { (crate::language::tr("生成中","Working"),PAL.pos) } else if c.disconnected { (crate::language::tr("已断开","Offline"),PAL.neg) }
                else if c.unread { (crate::language::tr("新回复","Unread"),PAL.pos) }
                else if self.slot_draft(c) || c.has_spare() { (crate::language::tr("有草稿","Draft"),PAL.link) }
                else if c.terminal.is_none() && c.asleep() { (crate::language::tr("已休眠","Idle"),PAL.muted) } else if c.active { (crate::language::tr("当前","Active"),PAL.text) } else { (crate::language::tr("已打开","Open"),PAL.muted) };
            p.line(16.,y+10.,101.,&format!("#{} {}",c.number,c.agent()),&f.single,if c.active { PAL.text } else { PAL.muted });
            let prefix=if c.marks.archived { crate::language::tr("已归档 · ","Archived · ") } else if c.marks.pinned { "★ " } else { "" };
            p.label(120.,y+10.,w-342.,&format!("{prefix}{title}"),&f.project,PAL.text);
            if w>=620. { p.line(w-222.,y+10.,64.,c.mode(),&f.single,PAL.muted); }
            p.line(w-154.,y+10.,66.,status,&f.single,color);
            if !c.busy {
                let confirm=self.confirming(c.key);
                p.round(w-88.,y+6.,72.,30.,5.,if confirm { PAL.minus } else { PAL.surface });
                p.paragraph(rect(w-88.,y+6.,72.,30.),if confirm { crate::language::tr("确认关闭","Confirm") } else { crate::language::tr("关闭","Close") },&f.caption,if confirm { PAL.accent } else { PAL.muted });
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
    fn clients_that_are_not_installed_are_skipped_but_never_swapped_for_others() {
        let opens=|picks:&[&'static str],installed:&[&str]|ready(picks.to_vec(),|a|installed.contains(&a));
        assert_eq!(opens(&["Gemini","Claude"],&["Claude","Codex"]),["Claude"]);
        assert_eq!(opens(&["Gemini"],&["Claude","Codex"]),["Gemini"],"只选了没装的，不替用户换成别家");
        assert_eq!(opens(&["Claude","Codex","Gemini"],&[]),["Claude","Codex","Gemini"]);
    }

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
        // 原文还没展开完也不挡着关。
        app.details=Some(rx);
        app.close_slot(1);
        assert!(app.details.is_none());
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

#[test]
fn session_times_and_relay_targets_use_single_separators() {
    let stamp=updated(1_765_000_000);
    assert!(stamp.len()==16 && !stamp.contains("  ") && stamp.as_bytes()[10]==b' ',"{stamp}");
    for file in [include_str!("workspace/relay/menu.rs"),include_str!("workspace/sidebar/view.rs"),include_str!("sessions.rs")] {
        assert!(!file.contains(concat!("\"·","··\"")),"会话卡与项目菜单统一用 ⋯");
    }
    assert!(!include_str!("workspace/relay/menu.rs").contains(concat!("{}"," ","  {label}")));
}

#[cfg(test)]
fn tidy_setup()->(HWND,App) {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.size=(1280,800);
    a.switch(true);
    for _ in 0..5 { assert!(a.create_slot()); }
    (hwnd,a)
}

#[cfg(test)]
fn preview(a:&mut App,n:usize)->u64 {
    a.slot_mut(n).relay.finished_background();
    let key=a.slot(n).key;
    a.sessions.previews.insert(key);
    key
}

#[test]
fn batch_close_follows_the_pinned_tab_order_and_folds_finished_previews() {
    for en in [false,true] {
        crate::language::set(en);
        let (hwnd,mut a)=tidy_setup();
        let keys=(0..6).map(|i|a.slot(i).key).collect::<Vec<_>>();
        a.slot_mut(4).marks.pinned=true;
        let team=preview(&mut a,1);
        a.slot_mut(2).busy=true;
        a.slot_mut(3).spare.push_back(("未发".into(),Default::default()));
        // 置顶后的可见顺序：#4 在最左，左右按这个顺序算，而不是底层槽位。
        assert_eq!(a.header_layout(1280.).slots,[4,0,1,2,3,5]);
        a.close_group(keys[0],Close::Left);
        assert!(a.find_key(keys[4]).is_none(),"置顶的 #4 在可见顺序上位于左侧");
        assert_eq!(a.find_key(keys[1]).map(|i|a.slot(i).key),Some(team));
        a.close_group(keys[0],Close::Right);
        // 已完成的协作预览被收起而不是跳过，会话和历史仍在，只是不在标签栏。
        let n=a.find_key(team).unwrap();
        assert!(a.slot(n).relay.background() && !a.sessions.previews.contains(&team));
        assert!(!a.header_layout(1280.).slots.contains(&n));
        assert!(a.find_key(keys[2]).is_some() && a.find_key(keys[3]).is_some(),"运行中和有草稿的硬保留");
        assert!(a.find_key(keys[5]).is_none());
        let info=a.info.clone();
        if en { assert!(info.contains("Folded team previews 1") && info.contains("running 1") && info.contains("draft 1"),"{info}"); }
        else { assert!(info.contains("已收起协作预览 1") && info.contains("运行中 1") && info.contains("有草稿 1"),"{info}"); }
        assert!(a.sessions.pending.is_none());
        // 重新打开已收起的协作记录：回到标签栏并选中。
        assert_eq!(a.folded_previews().iter().map(|v|v.0).collect::<Vec<_>>(),[team]);
        a.close_group(team,Close::Reopen);
        assert_eq!(a.chat.key,team);
        assert!(a.sessions.previews.contains(&team) && a.folded_previews().is_empty());
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
    crate::language::set(false);
}

#[test]
fn others_done_and_fold_never_stop_running_or_waiting_tabs() {
    let (hwnd,mut a)=tidy_setup();
    let keys=(0..6).map(|i|a.slot(i).key).collect::<Vec<_>>();
    let finished=preview(&mut a,1);
    let running=preview(&mut a,2);
    a.slot_mut(2).busy=true;
    a.slot_mut(3).loading=true;
    a.close_group(keys[5],Close::Fold);
    assert!(!a.sessions.previews.contains(&finished) && a.sessions.previews.contains(&running),"运行中的协作预览不收起");
    assert!(a.find_key(keys[0]).is_some(),"收起协作预览不动普通会话");
    a.close_group(keys[5],Close::Done);
    assert!(a.find_key(keys[0]).is_none() && a.find_key(keys[4]).is_none());
    assert!(a.find_key(running).is_some_and(|i|a.slot(i).busy) && a.find_key(keys[3]).is_some());
    assert!(a.info.contains("运行中 1") && a.info.contains("加载中 1"),"{}",a.info);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn unrecoverable_tabs_wait_for_one_central_confirmation() {
    for (en,large) in [(false,false),(true,true),(false,true),(true,false)] {
        crate::language::set(en);
        let (hwnd,mut a)=tidy_setup();
        a.fonts=Rc::new(Fonts::from_metrics(crate::style::Metrics::for_size(large)).unwrap());
        for n in [1,2] {
            a.select_slot(n);
            a.fresh(true);
            a.chat.turn=next_key();
        }
        a.slot_mut(3).id="不存在的记录".into();
        a.slot_mut(5).busy=true;
        let safe=a.slot(4).key;
        let kept=a.slot(0).key;
        a.select_slot(0);
        a.close_group(kept,Close::Others);
        // 安全项先关，不可完整恢复的留在确认条里；保留原因和关闭数量写进同一条，不另弹顶部提示。
        assert!(a.find_key(safe).is_none());
        assert!(a.info.is_empty() && a.header_info.is_none());
        let pending=a.sessions.pending.as_ref().unwrap();
        assert_eq!(pending.keys.len(),3);
        let text=pending.text();
        if en { assert!(text.starts_with("3 tabs") && text.contains("temporary chat 2") && text.contains("incomplete record 1") && text.contains("running 1"),"{text}"); }
        else { assert!(text.starts_with("3 个页签") && text.contains("临时会话 2") && text.contains("记录无法完整恢复 1") && text.contains("保留 运行中 1"),"{text}"); }
        for w in [300.,640.,1280.] {
            let l=a.pending_layout(w).unwrap();
            assert!(l.close[0]>=8. && l.keep[0]+l.keep[2]<=w-8. && l.text[0]+l.text[2]<=w-16.,"{w} {l:?}");
            assert_eq!(a.pending_hit(w,l.close[0]+4.,l.close[1]+4.).map(|v|v.1),Some(Some(true)));
            assert_eq!(a.pending_hit(w,l.keep[0]+4.,l.keep[1]+4.).map(|v|v.1),Some(Some(false)));
            assert_eq!(a.pending_hit(w,l.text[0]+4.,l.text[1]+4.).map(|v|v.1),Some(None));
        }
        // 确认前其中一个又开始运行：不会被一并关闭。
        let busy=a.sessions.pending.as_ref().unwrap().keys[0];
        let i=a.find_key(busy).unwrap();
        a.slot_mut(i).busy=true;
        a.settle_pending(true);
        assert!(a.sessions.pending.is_none() && a.find_key(busy).is_some());
        assert_eq!(a.sessions.others.len(),2);
        assert!(a.info.contains(if en { "changed, kept 1" } else { "状态已变化未关闭 1" }),"{}",a.info);
        // 「保留」和 Esc 都只收起确认条。
        a.slot_mut(a.find_key(busy).unwrap()).busy=false;
        a.close_group(kept,Close::Others);
        assert!(a.sessions.pending.is_some());
        a.event(hwnd,WM_KEYDOWN,WPARAM(27),LPARAM(0));
        assert!(a.sessions.pending.is_none() && a.find_key(busy).is_some());
        drop(a);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }
    crate::language::set(false);
}

#[test]
fn drafts_and_notes_come_before_folding_and_new_risks_are_explained_again() {
    let (hwnd,mut a)=tidy_setup();
    let keys=(0..6).map(|i|a.slot(i).key).collect::<Vec<_>>();
    // 带暂存草稿的协作预览一定保留。带批注的协作预览进集中确认，确认后只收起。
    // 有协作记录但能完整恢复的普通会话直接关闭。临时会话进集中确认。
    let drafted=preview(&mut a,1);
    a.slot_mut(1).spare.push_back(("未发".into(),Default::default()));
    let noted=preview(&mut a,2);
    a.slot(2).reviews.sample_note();
    a.slot_mut(3).relay.finished_owner();
    assert!(a.slot(3).relay.present() && !a.slot(3).relay.background());
    a.select_slot(4);
    a.fresh(true);
    a.chat.turn=next_key();
    let temporary=a.chat.key;
    a.select_slot(0);
    // 「全部关闭」会关掉锚点标签，放在最后。
    for which in [Close::Fold,Close::Right,Close::Others,Close::Done] {
        a.sessions.pending=None;
        a.close_group(keys[0],which);
        assert!(a.find_key(drafted).is_some() && a.sessions.previews.contains(&drafted),"{which:?} 有草稿的协作预览不能被收起");
        assert!(a.sessions.pending.as_ref().unwrap().text().contains("有草稿 1"),"{which:?}");
        assert!(a.sessions.previews.contains(&noted),"{which:?} 有批注的协作预览先确认");
    }
    assert!(a.find_key(keys[3]).is_none(),"能完整恢复的普通会话不因协作记录多确认");
    let pending=a.sessions.pending.as_ref().unwrap();
    assert!(pending.keys.contains(&noted) && pending.keys.contains(&temporary));
    assert!(pending.text().contains("未提交 Diff 批注 1") && pending.text().contains("临时会话 1"),"{}",pending.text());
    // 确认前临时会话又加了批注：新风险没告知过，不关，重新说明。
    let i=a.find_key(temporary).unwrap();
    a.slot(i).reviews.sample_note();
    a.settle_pending(true);
    assert!(a.find_key(temporary).is_some());
    let again=a.sessions.pending.as_ref().expect("新增风险重新确认");
    assert!(again.again && again.keys==[temporary] && again.text().contains("风险已变化"),"{}",again.text());
    // 已确认的协作预览只收起：会话和历史都在，可以重新打开。
    let n=a.find_key(noted).unwrap();
    assert!(a.slot(n).relay.background() && !a.sessions.previews.contains(&noted));
    assert!(a.folded_previews().iter().any(|v|v.0==noted));
    a.settle_pending(true);
    assert!(a.find_key(temporary).is_none());
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}
