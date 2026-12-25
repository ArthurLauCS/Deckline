//! 会话与本地预览分开保管。切换时交换阅读器、草稿、查找内容，绝不把预览文件拼到请求里。
use super::*;
use crate::language::tr;
use crate::{codex::{Entry,Event},profile::{Flow,Profile}};
#[cfg(not(test))]
mod remote;
use workspace::{record,Change};
use std::collections::{HashMap,VecDeque};

pub(super) fn git_label()->&'static str { crate::language::tr("等你确认 Git 操作","Confirm Git action") }

pub(super) fn waiting(approval:bool)->&'static str {
    if approval { crate::language::tr("等你确认修改","Waiting for approval") }
    else { crate::language::tr("等你回答","Waiting for answer") }
}

type Draft=(String,attachments::Attachments);

// 每个会话最多排一条。显式点击排队后冻结原文和附件，不借用正在编辑的新草稿。
struct Queued {
    redirect:bool,
    power_epoch:u64,
    turn:crate::protocol::TurnId,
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
    btw:String,
    redirect:Option<bool>,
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

#[derive(Default,Clone,Debug,PartialEq)]
pub(super) struct Marks {
    pub name:String,
    pub pinned:bool,
    pub archived:bool,
}

pub(super) struct Chat {
    // 同项目同栏里的显示编号，关闭前面的会话不影响它。实际投递仍核对 key 与 turn。
    #[cfg(not(test))]
    pub remote:remote::Resume,
    pub(super) terminal:Option<super::terminal::Terminal>,
    /// 主对话派来、正在 CLI 里做的一步。
    pub(super) errand:Option<super::terminal::Errand>,
    /// 等这轮结束后再做：切到 CLI、到了以后替用户输入的命令、发送草稿。
    pub(super) cli_wait:bool,
    /// CLI 关了、还停在那一面时留着的画面。
    pub(super) cli_left:Option<terminal::Left>,
    /// CLI 关着时，它的输入框里还没发的字。
    pub(super) cli_draft:String,
    pub(super) cli_typed:Option<String>,
    /// 点过发送、等条件齐了再发，记下当时的后台进程。后台重启过就作废，草稿不会自己发出去。
    pub(super) send_later:Option<u32>,
    pub number:u32,
    pub relay:workspace::relay::Ticket,
    pub marks:Marks,
    pub finished:Option<Instant>,
    pub outcome:Option<Change>,
    pub path:PathBuf,
    pub cold:bool,
    pub question:Option<usize>,
    pub saved_title:String,
    /// 用户最近一次说的话，只留一行。查找会话时靠它认。
    pub last:String,
    pub key:crate::protocol::SessionId,
    pub turn:crate::protocol::TurnId,
    pub(super) started:Option<Instant>,
    pub(super) pulse:u128,
    /// 本轮最近一次真实事件与当前工具的计时，用于工作提示和静默心跳。
    pub(super) work:super::working::Clock,
    /// 正在接收 Host 重放的旧事件。期间旧事件不算新进度，收到后台记录的真实最近事件时刻后结束。
    pub(super) replaying:bool,
    /// 本轮失败的具体原因，协作收尾时原样带进发起方的协作记录。
    pub(super) failed_reason:Option<String>,
    /// 上次重绘时工作提示显示的秒数，动效关闭时按秒刷新。
    pub(super) work_second:u64,
    pub(super) guard_label:Option<crate::guard::Session>,
    pub(super) git_wait:Option<(u64,isize,String)>,
    guard_title:String,
    pub(super) task:workspace::changes::Task,
    pub(super) locate_text:Option<(String,bool)>,
    pub(super) patch:std::sync::Arc<str>,
    pub(super) patch_seen:usize,
    pub(super) reviews:workspace::changes::Reviews,
    pub(super) patch_large:bool,
    pub(super) last_time:String,
    /// 本会话收到任务轮的轮次 → 收到任务轮序号。
    pub(super) turn_notes:Vec<(u64,usize)>,
    steering:Option<Draft>,
    /// 三态发送的模式、各模式暂存的草稿、接收对象与待确认的中断。
    pub(super) compose:super::steer::Compose,
    /// 测试用：模拟不支持运行中追加的模型，走中断并改发。
    #[cfg(test)]
    pub(super) no_steer:bool,
    pub subject:String,
    pub active: bool,
    pub busy: bool,
    pub stopping: bool,
    pub status: String,
    pub meter: meter::Meter,
    pub temporary: bool,
    pub access: Permission,
    /// 单人会话为空，团队会话是当前的分工流程。
    pub flow:Option<Flow>,
    pub tasks: tasks::Tasks,
    pub menu: bool,
    pub loading: bool,
    pub(super) rollout:Option<(Entry,Receiver<History>)>,
    pub(super) woken:bool,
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
    /// 当队友时，这一轮调用工具之前写的话。没答完时连同最后一段一起交给队长。
    pub(super) earlier:String,
    pub(super) complete:bool,
    pub(super) explicit:bool,
    pub(super) parked: Reader,
    pub(super) unsent: Option<Draft>,
    pub(super) redirect:Option<bool>,
    queued:Option<Queued>,
    pub(super) draft: String,
    pub(super) edits:edit::Undo,
    pub(super) draft_origin:Option<DraftOrigin>,
    pub(super) draft_present:bool,
    pub(super) selection:(u32,u32),
    pub(super) files: attachments::Attachments,
    pub(super) spare: VecDeque<Draft>,
    /// 没发出的顺便问草稿。始终保持 BTW 身份，不进普通暂存或主草稿；
    /// 打开本会话的 BTW 抽屉时移入 BTW 输入框，现场快照单独保存。
    pub(super) btw_draft: String,
    pub(super) query: String,
    pub(super) follow: bool,
    /// 最近活动时刻（Unix 秒）。发送、收到回复和状态变化时更新，用于排序和自动归档。
    pub activity:std::cell::Cell<u64>,
    /// 用户最后一次真正看到本会话时正文的行数。只在阅读时更新。
    pub(super) seen_rows:usize,
    /// 离开期间新增内容的起点。返回时据此画未读分割线并定位。
    pub(super) unread_from:Option<usize>,
    /// 恢复时还没读到正文的会话：未读起点按「第几问之后第几行」暂存，正文重建后再换算成行号。
    pub(super) pending_unread:Option<(usize,usize)>,
    /// 恢复时暂存的阅读位置。正文重建后放回原处。
    pub(super) position:Option<(usize,usize,f32)>,
    /// 这条会话在已关闭目录里固定使用的正文文件名。重开后仍记着，下次关闭覆盖写同一个文件，删除时一并移除。
    pub(super) closed_file:String,
    /// 没有服务编号的 Gemini 本地问答在会话目录里的工作台编号。关闭、撤销、重开与删除都认这一个编号。
    pub(super) local_id:String,
    /// 本次打开后第一条未读已经真正显示过。用户显式离开时据此清未读；没看到过的离开不清。
    pub(super) unread_seen:bool,
    /// 从「已归档」发出的新消息或协作，等后台确认受理后才回到活跃列表；被拒收或失败时仍在已归档里。
    pub(super) unarchive_pending:bool,
}

/// 新会话的模型面板。正式运行时为空，首屏再读本机配置。
#[cfg(not(test))]
fn initial_meter()->super::meter::Meter { Default::default() }

/// 测试夹具：相当于本机配置里已设好默认模型与档位。首发确认照常生效、
/// 没有任何跳过开关；核对首发拦截的用例会清掉这份默认值，验证读不到时确实拦截。
#[cfg(test)]
pub(super) fn initial_meter()->super::meter::Meter {
    let mut m=super::meter::Meter::default();
    m.defaults=crate::codex::usage::Settings { model:"gpt-test".into(),effort:"medium".into() };
    m
}

/// 新会话沿用上次选的工作方式。
#[cfg(not(test))]
pub(super) fn initial_flow()->Option<Flow> { workspace::flow() }
/// 协作测试都从团队会话出发。
#[cfg(test)]
pub(super) fn initial_flow()->Option<Flow> { workspace::flow().or(Some(Flow::Auto)) }

/// 用户显式离开这条会话。第一条未读已真正显示过的随之读掉并收起分割线；
/// 没看到的保留未读与起点，生成中途记下的起点也保留到用户真正看到。
pub(super) fn leave_unread(c:&mut Chat) {
    if c.unread_seen {
        if c.unread { c.unread=false; workspace::seen(c.key); }
        c.unread_from=None;
    } else if !c.unread && !c.busy { c.unread_from=None; }
    c.unread_seen=false;
}

impl Chat {
    pub fn sleep_if_idle(&mut self)->bool {
        if self.relay.live() || self.busy || self.stopping || self.disconnected || self.queued() || self.tasks.pending().is_some() { return false }
        let Some(session)=self.claude.as_mut().filter(|s|s.started() && s.project.as_ref().is_some_and(|p|p.resume)) else { return false };
        if session.hosted { self.client=None; }
        session.sleep();
        self.finished=None;
        self.status=crate::language::tr("已休眠，发送时恢复","Resumes on send").into();
        true
    }
    pub(super) fn git_request(&self)->Option<(u64,&'static str)> {
        let (key,_,_)=self.git_wait.as_ref()?;
        (!self.stopping).then_some((*key,git_label()))
    }

    pub(super) fn local_request(&self)->Option<(u64,&'static str)> {
        if self.stopping { return None }
        self.git_request().or_else(||self.tasks.items().next().map(|(key,label,_)|(key,label)))
    }

    // 只决定第一眼显示的状态。未读、执行、草稿以及后续请求各自保留。
    pub(super) fn display(&self,draft:bool)->Change {
        if let Some((key,label))=self.local_request() { return Change::Request(key,label) }
        if let Some(item)=self.relay.attention(self.key) { return Change::Request(item.request,item.label) }
        if self.relay.needs_decision(self.key) { return Change::RelayDecision }
        if self.terminal.as_ref().is_some_and(|t|t.waiting()) { return Change::Asking }
        // 聊天那边的进程已经收掉，CLI 还开着，就不算休眠。
        let idle=if self.terminal.is_none() && self.asleep() { Change::Session("已休眠") }
            else if self.outcome==Some(Change::Stopped) { Change::Stopped }
            else { Change::Session(if self.active { "当前" } else { "已打开" }) };
        [
            self.disconnected.then_some(Change::Closed),
            self.tasks.denied().then_some(Change::Denied),
            (self.relay.dispatch_error().is_some() || self.relay.problem(self.key).is_some()).then_some(Change::Failed),
            self.outcome.filter(|state|state.priority()==1),
            self.unread.then_some(Change::Unread),
            self.stopping.then_some(Change::Session("停止中")),
            // 下游这一步已交接、只等其他成员或汇总时，标签与侧栏都写「已交接」，不再算运行中。
            // 并行成员已回复但还没交给发起人时写「已收到」，未被选中写「未选中」，都不写「已交接」。
            (self.working() || self.relay.live() && !self.relay.handed_off(self.key) && self.relay.held(self.key).is_none()).then_some(Change::Running),
            (!self.busy && self.relay.handed_off(self.key)).then_some(Change::Session("已交接")),
            (!self.busy).then(||self.relay.held(self.key)).flatten().map(|held|Change::Session(match held { "未选中"=>"未选中","已选择"=>"已选择",_=>"已收到" })),
            self.queued().then_some(Change::Session("已排队")),
            (draft || self.has_spare()).then_some(Change::Session("有草稿")),
        ].into_iter().flatten().min_by_key(|state|state.priority()).unwrap_or(idle)
    }

    pub(super) fn sync_guard(&mut self,pane:HWND)->bool {
        let handle=self.guard_label.as_ref().and_then(|s|s.pending_handle());
        if self.git_wait.as_ref().map(|v|v.1)==handle { return false }
        let pending=self.guard_label.as_ref().and_then(|s|s.pending());
        self.git_wait=pending.map(|(hwnd,summary)|(next_key(),hwnd,summary));
        workspace::relay::sync_request(self);
        if let Some((key,label))=self.git_request() {
            record(pane,self,Change::Request(key,label),label);
        } else { record(pane,self,Change::Resolved,"Git"); }
        workspace::progress();
        true
    }

    pub fn project(&self)->Option<&crate::claude::project::Project> { self.claude.as_ref()?.project.as_ref() }
    pub fn asleep(&self)->bool { self.claude.as_ref().is_some_and(crate::claude::Session::asleep) }
    pub fn provider(&self)->Agent {
        if self.gemini.is_some() { Agent::Gemini } else if self.claude.is_some() { Agent::Claude } else { Agent::Codex }
    }
    pub fn agent(&self)->&'static str { self.provider().name() }

    /// 收到一条后端事件。重放旧事件期间不把它算成新进度。
    pub(super) fn heard(&mut self,progress:bool,now:Instant) {
        if progress && !self.replaying { self.work.touch(now); }
    }

    /// 接回时 Host 在重放结束后报来的真实最近事件时刻：结束重放，静默计时从这一刻算。
    /// 新后台报 Unix 毫秒时间戳，按本机时钟换算，排队与传输的耗时都算进静默；早期后台报距今毫秒。
    pub(super) fn quiet_since(&mut self,ms:u64,now:Instant) {
        self.replaying=false;
        let age=if ms>crate::wire::QUIET_ABSOLUTE {
            let at=std::time::UNIX_EPOCH+std::time::Duration::from_millis(ms);
            std::time::SystemTime::now().duration_since(at).unwrap_or_default()
        } else { std::time::Duration::from_millis(ms) };
        if let Some(at)=now.checked_sub(age) { self.work.touch(at); }
    }

    /// 旧后台不报最近事件时刻。本轮积压的旧增量全部取完、
    /// 连接上暂时没有更多数据时，才结束重放保护；某一批只是用完了处理预算时不结束，余下的旧事件仍不算新进度。
    pub(in crate::window) fn legacy_drained(&mut self,legacy:bool) {
        #[cfg(not(test))]
        let backlog=self.remote.backlog();
        #[cfg(test)]
        let backlog=false;
        if legacy && self.replaying && !backlog { self.replaying=false; }
    }

    /// 连接重建或后台从头重放：之后到达的旧事件不算新进度，直到 Host 报来最近事件时刻。
    pub(super) fn replay_again(&mut self) { self.replaying=true; }

    /// 开始接回后台任务：静默计时先按接回时刻，等 Host 重放完再校正。
    pub(super) fn begin_replay(&mut self,now:Instant) {
        self.work.begin(now);
        self.replaying=true;
    }

    /// 这一轮按哪种方式送出。协作中的成员和收尾轮照样看得到团队技能，但不再派单。
    pub(super) fn profile(&self)->Profile {
        if self.relay.live() { Profile { team:true,..Default::default() } } else { Profile::new(self.flow,workspace::team_skills(),self.agent()) }
    }

    pub fn mode(&self)->&'static str {
        // 显示用文字随界面语言翻译；协作核对身份用 mode_key 的稳定值。
        if let Some(s)=&self.gemini { s.access().label() } else if self.temporary { crate::language::tr("临时","Temporary") } else { self.access.label() }
    }

    /// 权限的稳定值，不随界面语言变化。协作用它核对会话身份，显示时再经 mode_label 翻译。
    pub fn mode_key(&self)->&'static str {
        use crate::gemini::Access;
        let access=match self.gemini.as_ref().map(|s|s.access()) {
            Some(Access::Read)=>Permission::Read,Some(Access::Review)=>Permission::Review,Some(Access::Full)=>Permission::Full,
            None if self.temporary=>return "临时",
            None=>self.access,
        };
        match access { Permission::Read=>"只读",Permission::Review=>"改动前询问",Permission::Full=>"完整权限" }
    }

    pub fn has_spare(&self)->bool { !self.spare.is_empty() }

    /// 后台已确认受理这一轮：退回原稿不再需要；从已归档发出的这才回到活跃列表。
    pub(super) fn accepted(&mut self) {
        self.unsent=None;
        // 替已归档的发起会话发第一步的，此刻才让那条会话回到活跃列表。
        self.relay.released(self.key);
        if std::mem::take(&mut self.unarchive_pending) && self.marks.archived {
            self.marks.archived=false;
            self.activity.set(workspace::restore::catalog::now());
            workspace::restore::changed();
        }
    }
    pub(super) fn has_saved_drafts(&self)->bool { self.notes.keys().any(|id|self.has_draft(id)) }
    pub(super) fn has_notes(&self)->bool { !self.notes.is_empty() }
    pub(super) fn review_patch(&self)->Option<std::sync::Arc<str>> {
        self.task.patch().or_else(||(!self.patch.is_empty()).then(||self.patch.clone())).or_else(||self.reviews.turn())
    }
    pub(super) fn review_len(&self)->usize { self.task.patch().map_or(self.patch.len(),|p|p.len()) }
    pub(super) fn has_diff(&self)->bool { self.review_len()!=0 || self.reviews.has_turn() }

    pub fn display_status(&self)->&str {
        if crate::language::is_en() && (matches!(self.status.as_str(),"等待发送"|"Claude 临时会话，关闭后不保留"|"写文件和运行命令前逐次确认"|"可读取项目，记录保存在本机") ||
            self.gemini.as_ref().is_some_and(|g|{ let (zh,en)=g.access().hints(); self.status==zh || self.status==en })) {
            return if self.temporary { "Not saved to history" } else { self.access.hint(self.agent()) }
        }
        &self.status
    }

    pub fn native_gemini(&self)->bool { self.gemini.is_some() }

    pub(super) fn backup_drafts(&self)->impl Iterator<Item=&Draft> {
        self.unsent.iter().chain(self.manual_drafts())
    }
    /// 普通草稿。顺便问的草稿不在其中，见 `btw_pending`。
    pub(super) fn manual_drafts(&self)->impl Iterator<Item=&Draft> {
        let btw=super::steer::Mode::Btw as usize;
        self.steering.iter().chain(self.queued.iter().map(|q|&q.draft)).chain(&self.spare)
            .chain(self.compose.drafts.iter().enumerate().filter(move |(i,d)|*i!=btw && (!d.0.is_empty() || !d.1.empty())).map(|(_,d)|d)).chain(&self.compose.held)
    }

    /// 未发出的顺便问草稿。不含当前输入框里的文字。
    pub(super) fn btw_pending(&self)->String {
        let hidden=&self.compose.drafts[super::steer::Mode::Btw as usize].0;
        join_btw(&self.btw_draft,hidden)
    }

    /// 当前发送方式。顺便问优先，其余沿用本会话的「立即调整 / 稍后发送」偏好。
    pub(super) fn send_mode(&self)->super::steer::Mode {
        use super::steer::Mode;
        if self.compose.btw { Mode::Btw } else if self.redirect() { Mode::Steer } else { Mode::Later }
    }

    /// 运行中追加不中断。Codex 原生 turn/steer；Claude 的 stream-json 运行中消息不会中断当前回合，
    /// 需要后台支持；Gemini新的提示会结束当前回合，只能中断后改发。
    pub(super) fn native_steer(&self)->bool {
        #[cfg(test)]
        if self.no_steer { return false }
        if self.gemini.is_some() { return false }
        if self.claude.is_some() {
            // 只认本次已就绪连接确认的能力；断线或握手未就绪时不算支持。
            #[cfg(not(test))]
            return crate::bridge::handshake().is_ok_and(|c|c&crate::wire::caps::STEER!=0);
        }
        true
    }

    pub(super) fn redirect(&self)->bool { self.redirect.unwrap_or_else(workspace::redirect) }

    pub(super) fn queue_summary(&self)->Option<String> {
        use crate::language::tr;
        let (text,files)=&self.queued.as_ref()?.draft;
        let first=text.trim_start().chars().take(90).take_while(|c|!matches!(c,'\n'|'\r'|'。'|'！'|'？')).collect::<String>();
        Some(format!("{} · {} {} · {first}",tr("排队","Queued"),files.count(),crate::language::many(files.count(),"附件","file","files")))
    }

    pub fn queued(&self) -> bool { self.queued.is_some() }

    pub(super) fn steering(&self)->bool { self.steering.is_some() }
    fn wait_for_steer(&mut self,draft:Draft) {
        // 只当用户按下立即调整并发出时才收紧。正文等客户端确认后再写入对话。
        self.tasks.restrict_order(&draft.0);
        self.steering=Some(draft);
        workspace::restore::changed();
    }

    pub(super) fn diff_label(&self)->String {
        let task=self.task.patch();
        let patch=task.as_ref().unwrap_or(&self.patch);
        let incomplete=if self.task.incomplete() { crate::language::tr(" · 工作区对比不完整"," · Partial workspace comparison") } else { "" };
        if self.patch_large { return format!(" · {}",crate::language::tr("差异过大，请查工作区","Diff too large, check the folder")) }
        if patch.is_empty() { return incomplete.into() }
        let (mut plus,mut minus)=(0,0);
        for line in patch.lines() {
            if line.starts_with('+') && !line.starts_with("+++ ") { plus+=1; }
            if line.starts_with('-') && !line.starts_with("--- ") { minus+=1; }
        }
        let label=if task.is_some() { crate::language::tr("任务改动","Task changes") } else { crate::language::tr("改动","Changes") };
        format!(" · {label} +{plus} −{minus}{incomplete}")
    }

    pub fn pause_queue(&mut self) -> bool {
        if let Some(q)=self.queued.take() {
            self.spare.push_front(q.draft);
            self.status=crate::language::tr("排队已暂停","Queue paused").into();
            return true
        }
        false
    }
    #[cfg(test)]
    pub fn generating(&self) -> bool { self.busy && self.unsent.is_none() }

    /// 正在等用户审批。
    pub(super) fn awaiting(&self)->bool { self.tasks.pending().is_some() || self.git_request().is_some() }

    /// 正在回答，正文里会动的位置跟着动效时钟走。等用户审批时静止。
    pub(super) fn ticking(&self)->bool { self.busy && self.started.is_some() && !self.awaiting() }

    pub fn polling(&self) -> bool {
        self.busy || self.loading || self.listing || self.meter.loading || self.woken
    }

    /// 用户说了一句话。
    pub(super) fn set_subject(&mut self,text:&str) {
        self.note_subject(text);
        if !self.temporary { self.last=text.lines().find(|s|!s.trim().is_empty()).unwrap_or("").trim().chars().take(80).collect(); }
    }

    /// 「最近动态」这一行，用户的话和 AI 的答复都会写在这里。
    pub(super) fn note_subject(&mut self,text:&str) {
        self.subject=if self.claude.is_some() && self.temporary { tr("Claude 临时会话","Temporary Claude chat").into() }
            else { text.lines().next().unwrap_or("").trim().chars().take(80).collect::<String>().replace("**","").replace('`',"") };
    }

    /// 输入框处于顺便问模式时不提供「换草稿」：暂存全是主草稿，换进来就成了 BTW 文字；BTW 文字也不能换进主暂存。
    /// 只有用户在抽屉里点「带回主对话草稿 / 引用到草稿」才把 BTW 内容放进主草稿。
    pub fn can_swap(&self) -> bool { self.active && !self.menu && !self.busy && !self.compose.btw && !self.spare.is_empty() }

    pub fn has_draft(&self,id:&str) -> bool {
        self.notes.get(id).is_some_and(|note| !note.btw.is_empty() || !note.draft.is_empty() || !note.files.empty() || !note.spare.is_empty())
    }

    pub fn new(dir:&std::path::Path) -> Self {
        Self {
            started:None,pulse:0,work:Default::default(),replaying:false,failed_reason:None,work_second:0,guard_label:None,git_wait:None,guard_title:String::new(),task:Default::default(),locate_text:None,patch:Default::default(),patch_seen:0,reviews:Default::default(),patch_large:false,last_time:String::new(),turn_notes:Vec::new(),steering:None,compose:Default::default(),
            #[cfg(test)]
            no_steer:false,
            #[cfg(not(test))]
            remote:Default::default(),
            terminal:None,errand:None,cli_wait:false,cli_left:None,cli_draft:String::new(),cli_typed:None,send_later:None,
            number:1,key:next_key(),turn:0,explicit:false,subject:String::new(),relay:Default::default(),
            marks:Marks::default(),finished:None,outcome:None,
            path:PathBuf::new(),cold:false,question:None,saved_title:String::new(),last:String::new(),
            draft_origin:None,draft_present:false,
            queued:None,redirect:None,
            active:false, busy:false, stopping:false, status:"等待发送".into(), meter:initial_meter(), client:None,
            access:Permission::Read,tasks:Default::default(),claude:None,gemini:None,agents:0,last_reply:None,earlier:String::new(),complete:false,
            unsent:None,spare:Default::default(),btw_draft:String::new(),files:Default::default(),parked:Reader::new(History::welcome_at(false,dir)), edits:Default::default(),draft:String::new(), selection:(0,0),query:String::new(), follow:false,
            listing:false,unread:false,temporary:false,flow:initial_flow(),menu:false,loading:false,rollout:None,woken:false,entries:Vec::new(),top:0,id:String::new(),notes:HashMap::new(),disconnected:false,
            activity:std::cell::Cell::new(0),seen_rows:0,unread_from:None,pending_unread:None,position:None,closed_file:String::new(),local_id:String::new(),unread_seen:false,unarchive_pending:false,
        }
    }

    pub fn shutdown(&mut self,limit:Instant) {
        if let Some(session)=&mut self.claude { session.finish_shutdown(limit); }
        if let Some(session)=&mut self.gemini { session.shutdown(limit); }
        if let Some(client) = self.client.take() { client.shutdown_workspace(); }
    }
}

impl App {
    pub(super) fn change_thread(&mut self, id: String, model: String, history: History, temporary: bool) {
        self.activate(id,model,history,temporary,Permission::Read);
    }

    fn activate(&mut self,id:String,model:String,mut history:History,temporary:bool,access:Permission) {
        if self.chat.compose.btw { self.leave_btw_mode(self.sessions.active); }
        let panel=self.release_btw(self.chat.key);
        let btw=join_btw(&panel,&self.chat.btw_pending());
        self.chat.compose.drafts[super::steer::Mode::Btw as usize].0.clear();
        let chat = &mut self.chat;
        chat.pause_queue();
        self.files.close();
        if !chat.temporary || chat.id.is_empty() {
            chat.notes.insert(note_key(&chat.id,chat.temporary,chat.access).into(),Note {
                btw,
                redirect:chat.redirect,
                spare:std::mem::take(&mut chat.spare),
                next:chat.meter.next.take(),
                files:std::mem::take(&mut self.files),draft:self.draft.text(),query:self.search.text(),question:self.reader.reading_question(),
            });
        }
        let note = chat.notes.remove(note_key(&id,temporary,access)).unwrap_or_default();
        chat.btw_draft=note.btw;
        chat.redirect=note.redirect;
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
        chat.task=Default::default();
        chat.locate_text=None;
        chat.patch_seen=0;
        chat.relay=Default::default();
        chat.marks=workspace::restore::marks(&self.space,"Codex",&chat.id);
        chat.path.clear();
        chat.cold=false;
        chat.question=None;
        chat.saved_title.clear();
        chat.last.clear();
        chat.outcome=None;
        chat.finished=None;
        chat.turn=0;
        chat.patch=Default::default();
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
        chat.status = if chat.id.is_empty() { crate::language::tr("等待发送","Ready to send") } else { crate::language::tr("已恢复会话","Chat restored") }.into();
        self.poll_files();
        // 从磁盘恢复可能晚于用户切到另一栏或开始搜索。
        if unsafe { GetFocus()==self.hwnd } { self.draft.focus(false); }
    }

    pub(super) fn fresh(&mut self, temporary: bool) {
        if self.chat.loading || self.chat.busy || !self.reclaim_cli() { return }
        if let Some(c) = &self.chat.client { c.new_thread(); }
        self.change_thread(String::new(),String::new(),History::welcome_at(temporary,&self.directory),temporary);
    }

    pub(super) fn review_thread(&mut self) {
        if self.chat.loading || self.chat.busy || !self.reclaim_cli() { return }
        if let Some(c)=&self.chat.client { c.new_thread(); }
        self.activate(String::new(),String::new(),History::review(),false,Permission::Review);
    }

    pub(super) fn full_thread(&mut self) {
        if self.chat.loading || self.chat.busy || !self.reclaim_cli() { return }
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
            self.info = crate::language::tr("请等当前操作结束后再切换会话","Wait for the current action before switching chats").into();
            return
        }
        if (self.chat.menu && id.is_none()) || (id==Some(&self.chat.id) && !self.chat.disconnected) {
            self.chat.menu=false;
            self.chat.entries.clear();
            if self.chat.disconnected { self.chat.status=crate::language::tr("连接已断开，请从历史恢复或新建会话","Disconnected. Restore from history or start a new chat").into(); }
            else if id.is_some() { self.note_open_access(); }
            return
        }
        if self.chat.claude.is_some() || self.chat.gemini.is_some() {
            // 先显示已打开的会话，点「项目历史」再读取工作台保存的列表。
            self.chat.menu=true;
            self.chat.top=0;
            self.sessions.confirm=None;
            return
        }
        if id.is_some() && !self.reclaim_cli() { return }
        if let Some(key)=id {
            if self.chat.listing { return }
            if other_pane(self.hwnd,|peer|peer.has_thread(key))==Some(true) {
                self.info=crate::language::tr("会话已在另一栏打开","Chat is open in the other pane").into();
                return
            }
            if let Some(i)=self.sessions.others.iter().position(|c|&c.id==key) {
                self.select_slot(i+usize::from(i>=self.sessions.active));
                // 已按更高权限打开的页不冒充只读，切回时明确说明仍按原权限继续。
                self.note_open_access();
                return
            }
            // 这条会话关闭后仍在会话列表里时，与从列表打开走同一份工作台记录，保留协作关系、草稿与阅读位置。
            if let Some(entry)=workspace::restore::catalog::take_session(&self.space,"Codex",key) {
                if let Err(e)=self.reopen_listed(entry,true) { self.info=e.into(); }
                return
            }
            if self.chat.id!=*key && self.occupied() && !self.create_slot() { return }
        }
        self.connect();
        let chat = &mut self.chat;
        if unsafe { SetTimer(Some(hwnd),POLL,16,None) }==0 {
            self.info = crate::language::tr("窗口无法接收会话信息","Window cannot receive chat updates").into();
            return
        }
        chat.menu=true;
        chat.top=0;
        self.sessions.confirm=None;
        let client=chat.client.as_ref().unwrap();
        let sent = if let Some(entry)=selected {
            chat.status=crate::language::tr("正在读取对话记录…","Loading chat history…").into();
            chat.loading=true;
            client.open(entry)
        } else {
            if chat.listing { return }
            chat.entries.clear();
            chat.listing=true;
            if !chat.busy { chat.status=crate::language::tr("正在读取本工作区的会话…","Loading this folder's chats…").into(); }
            client.list()
        };
        if !sent {
            chat.loading=false;
            chat.listing=false;
            chat.meter.loading=false;
            chat.meter.stale=true;
            chat.client=None;
            chat.disconnected=!chat.id.is_empty();
            chat.status=crate::language::tr("服务已退出，请重新打开会话列表","Service exited. Reopen the chat list").into();
            if chat.busy { self.finish_disconnected(); }
        }
    }

    pub(super) fn switch(&mut self,live:bool) { self.switch_view(live,true); }
    pub(super) fn switch_quietly(&mut self) { self.switch_view(true,false); }
    fn switch_view(&mut self,live:bool,focus:bool) {
        if live==self.chat.active { return }
        self.reader.release_images();
        if self.chat.loading { self.info=crate::language::tr("请等待会话加载完成","Wait for the chat to load").into(); return }
        if self.replay.is_some() || self.loading.is_some() || self.details.is_some() {
            self.info = crate::language::tr("请先停止回放或等待文件读完","Stop the replay or wait for the file to load").into();
            return
        }
        self.end_drag(false);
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
        // 从本地预览回到会话与切回页签同一判断：离开前停在末尾的定位到第一条未读，不核对视口就不清未读。
        if live && !chat.cold && !self.reader.overlay_open() { self.revisit(); }
        if !live && self.name.is_empty() { self.preview_example(); }
        if focus && unsafe { IsWindowVisible(self.hwnd).as_bool() } { self.draft.focus(false); }
    }

    pub(super) fn swap_draft(&mut self) {
        if self.chat.compose.btw {
            self.info=crate::language::tr("先退出顺便问，再换草稿","Leave BTW first, then switch drafts").into();
            return
        }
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

    pub(super) fn view_queue(&mut self) {
        let Some(q)=&self.chat.queued else { return };
        let (text,files)=&q.draft;
        self.files.preview_queue(self.hwnd,text,files);
    }

    pub(super) fn toggle_queue(&mut self) {
        // 协作期的「稍后发送」随交接送达，不进普通排队。
        if self.chat.relay.live() {
            if self.chat.send_mode()!=super::steer::Mode::Later { self.set_mode(super::steer::Mode::Later); }
            self.send_compose();
            return
        }
        if !self.chat.active || self.chat.menu || !self.chat.busy { return }
        if let Some(q)=self.chat.queued.take() {
            if self.files.queue_preview { self.files.close(); }
            self.return_queued(q.draft,crate::language::tr("已撤回排队","Unqueued"));
            return
        }
        if self.chat.stopping || self.chat.tasks.pending().is_some() || self.chat.disconnected || !self.chat.tasks.can_continue() {
            self.info=crate::language::tr("当前任务暂停中，草稿已保留","Task paused. Draft kept").into();
            return
        }
        if let Some(reason)=old_host() { self.info=reason.into(); self.show_header_info(); return }
        let draft=self.draft.text();
        if let Err(e)=self.prepare_message(&draft,&self.files) { self.info=e; return }
        self.files.close();
        self.chat.queued=Some(Queued { redirect:false,power_epoch:workspace::POWER_EPOCH.get(),turn:self.chat.turn,settings:self.chat.meter.next.clone(),draft:(draft,std::mem::take(&mut self.files)) });
        self.draft.clear();
        self.info.clear();
        self.draft.focus(false);
    }

    pub(super) fn send_busy(&mut self,withdraw:bool) {
        if !self.chat.queued() && let Some(reason)=old_host() {
            self.info=reason.into();
            self.show_header_info();
            return
        }
        if self.chat.queued() {
            if withdraw { self.toggle_queue(); } else { self.info=crate::language::tr("已有一条排队消息，当前草稿已保留","A message is already queued. Draft kept").into(); }
            return
        }
        if self.chat.steering() || self.chat.stopping || self.chat.relay.live() || self.chat.tasks.pending().is_some() ||
            self.chat.disconnected || !self.chat.active || self.chat.menu || !self.chat.busy {
            self.info=crate::language::tr("当前无法追加，草稿已保留","Cannot steer now. Draft kept").into();
            return
        }
        // 自带指令不能插进正在回答的一轮，排到这轮结束后执行。
        if !self.chat.redirect() || crate::profile::native_command(&self.draft.text()) {
            self.toggle_queue();
            return
        }
        if self.chat.unsent.is_some() {
            self.info=crate::language::tr("正在等待接收确认，稍后再追加","Waiting for receipt. Steer again later").into();
            return
        }
        // 普通单会话与协作一样按目标真实能力处理。Codex 原生 turn/steer、Claude 的 stream-json 运行中追加都不中断；
        // Gemini不能无中断注入，先在状态条给出完整影响说明，确认后才停止并改发。
        if !self.chat.native_steer() {
            if self.draft.text().trim().is_empty() && self.files.empty() { self.info=crate::language::tr("先写下要发送的内容","Write something first").into(); return }
            self.ask_plain_interrupt();
            return
        }
        let draft=self.draft.text();
        let (prompt,_)=match self.prepare_message(&draft,&self.files) {
            Ok(v)=>v,Err(e)=>{self.info=e; return}
        };
        #[cfg(test)]
        let ok=if let Some(s)=&self.chat.claude { s.steer(self.chat.turn,prompt.text.clone()) } else { self.chat.client.as_ref().is_some_and(|c|c.steer(self.chat.turn,prompt)) };
        #[cfg(not(test))]
        let ok=self.chat.client.as_ref().is_some_and(|c|c.steer(self.chat.turn,prompt));
        if !ok {
            self.info=crate::language::tr("未能追加，草稿已保留","Steer failed. Draft kept").into();
            return
        }
        self.files.close();
        self.chat.wait_for_steer((draft,std::mem::take(&mut self.files)));
        self.draft.clear();
        self.info.clear();
        self.chat.status=format!("{} · {}",crate::language::tr("已追加，等待确认","Added, waiting for confirmation"),self.chat.agent());
    }

    /// 把一段调整发给本会话正在运行的这一轮。
    /// 能原生追加的直接追加；否则 `interrupt` 为真时登记改发并中断本轮，为假时只报告需要确认。
    pub(super) fn steer_now(&mut self,text:String,interrupt:bool,from:u64)->std::result::Result<super::steer::Sent,&'static str> {
        use super::steer::Sent;
        use crate::language::tr;
        if let Some(reason)=old_host() { return Err(reason) }
        let c=&mut self.chat;
        if !c.busy || c.stopping { return Err(tr("对方这一轮已结束，没有可调整的运行","That chat is not running a turn now")) }
        if c.awaiting() { return Err(tr("对方正在等你审批，请先处理审批再调整","That chat is waiting for your approval. Handle it first.")) }
        if c.steering() { return Err(tr("上一条追加还在等待确认","The previous steer is still waiting for confirmation")) }
        if c.unsent.is_some() { return Err(tr("对方还未确认接收，稍后再调整","Not received yet. Adjust again later.")) }
        if c.disconnected { return Err(tr("对方连接已断开，未发送","That chat is disconnected. Not sent.")) }
        if !self.directory.is_dir() { return Err(tr("工作目录已移走，消息未发送","The working folder moved. Not sent.")) }
        if c.native_steer() {
            let prompt=crate::codex::Prompt {text:text.clone(),images:Vec::new()};
            #[cfg(test)]
            let ok=if let Some(s)=&c.claude { s.steer(c.turn,text.clone()) } else { c.client.as_ref().is_some_and(|client|client.steer(c.turn,prompt)) };
            #[cfg(not(test))]
            let ok=c.client.as_ref().is_some_and(|client|client.steer(c.turn,prompt));
            if !ok { return Err(tr("未能追加，草稿已保留","Steer failed. Draft kept.")) }
            c.wait_for_steer((text,Default::default()));
            c.status=format!("{} · {}",tr("运行中追加，等待确认","Steering, waiting for confirmation"),c.agent());
            return Ok(Sent::Steered)
        }
        if !interrupt { return Ok(Sent::Confirm) }
        if c.relay.live() { c.relay.redirect(c.key,c.turn,text,from)?; }
        if let Some(client)=&c.client { client.stop(); }
        if let Some(s)=&c.claude { s.stop(); }
        if let Some(s)=&c.gemini { s.stop(); }
        c.stopping=true;
        c.tasks.close();
        c.status=format!("{} {}{}",tr("正在中断","Interrupting"),c.agent(),tr("，停止后改发调整",", then resending the adjustment"));
        Ok(Sent::Interrupting)
    }

    /// 用户已确认「中断并改发」后，把刚排队的这一条标为改发，停止本轮；确认停止后自动发出。
    pub(super) fn interrupt_for_queued(&mut self) {
        let Some(q)=&mut self.chat.queued else { return };
        q.redirect=true;
        if let Some(c)=&self.chat.client { c.stop(); }
        if let Some(s)=&self.chat.claude { s.stop(); }
        if let Some(s)=&self.chat.gemini { s.stop(); }
        self.chat.stopping=true;
        self.chat.status=format!("{} {}{}",crate::language::tr("正在中断","Interrupting"),self.chat.agent(),crate::language::tr("，确认停止后发送新消息",", then sending the new message once stopped"));
    }

    fn return_queued(&mut self,draft:Draft,reason:&str) {
        // 输入框处于顺便问模式时不放回框里：主消息不能借道 BTW 发出。
        if self.chat.active && !self.chat.compose.btw && self.draft.text().is_empty() && self.files.empty() {
            self.files=draft.1;
            self.draft.replace(&draft.0);
            self.info=format!("{reason}{}",crate::language::tr("，已放回输入框",". Restored to the composer."));
        } else {
            self.chat.spare.push_front(draft);
            self.chat.status=reason.to_string();
            if self.chat.active { self.info=self.chat.status.clone(); }
        }
    }

    fn prepare_message(&self,draft:&str,files:&attachments::Attachments) -> std::result::Result<(crate::codex::Prompt,String),String> {
        if !self.directory.is_dir() { return Err(tr("工作目录已移走，消息未发送，请刷新项目列表","The working folder is gone. Message not sent. Refresh the project list").into()) }
        let (prompt,summary)=files.prepare(draft)?;
        if self.chat.claude.is_some() && !prompt.images.is_empty() {
            return Err(tr("Claude 只接收文字，请移除图片再发送","Claude takes text only here. Remove the pictures and send again").into())
        }
        if !prompt.images.is_empty() && self.chat.meter.text_only() {
            return Err(tr("所选模型只支持文字，请换模型或移除图片","This model takes text only. Switch models or remove the pictures").into())
        }
        Ok((prompt,summary))
    }

    fn finish_queue(&mut self,success:bool) {
        let Some(q)=self.chat.queued.take() else { return };
        if self.chat.active && self.files.queue_preview { self.files.close(); }
        if success && q.power_epoch==workspace::POWER_EPOCH.get() && q.turn==self.chat.turn && q.settings==self.chat.meter.next && (self.chat.client.is_some() || self.chat.claude.is_some() || self.chat.gemini.is_some()) &&
            self.chat.active && !self.chat.disconnected && !self.chat.asleep() && !self.chat.menu && !self.chat.loading && !self.chat.meter.open() &&
            !self.chat.tasks.open() && self.follow && workspace::foreground(self.hwnd) &&
            let Ok((prompt,summary))=self.prepare_message(&q.draft.0,&q.draft.1) &&
            self.start_turn(prompt,&summary) {
            self.chat.unsent=Some(q.draft);
            self.info=crate::language::tr("已发送排队消息","Queued message sent").into();
            return
        }
        self.return_queued(q.draft,tr("排队消息未发送","The queued message was not sent"));
    }
}

impl App {
    /// 断开页再次发送时的说明。有可恢复记录的，关闭后能从会话列表重新打开；
    /// 没有的如实说明无法续聊，不引导去列表找不存在的条目。
    pub(super) fn disconnected_note(&self)->&'static str {
        if self.recoverable(&self.chat) { crate::language::tr("连接已断开 · 关闭此页后可从会话列表重新打开续聊，或新建会话","Disconnected · close this tab and reopen it from the chat list to continue, or start a new chat") }
        else { crate::language::tr("连接已断开 · 没有可恢复的记录，无法直接续聊，请新建会话","Disconnected · no recoverable record. Start a new chat.") }
    }

    pub(super) fn submit(&mut self, hwnd: HWND) {
        if !self.chat.active { self.trial(hwnd); return }
        if self.chat.disconnected {
            self.info=self.disconnected_note().into();
            return
        }
        if self.chat.menu { self.info=crate::language::tr("请先选择会话","Pick a chat first").into(); return }
        if self.chat.loading || self.chat.cold { self.send_when_ready(crate::language::tr("记录读完就发送","Sends once the chat has loaded")); return }
        self.info.clear();
        if self.chat.busy {
            if self.chat.relay.live() {
                let said=workspace::relay::written(&mut self.chat,false);
                self.chat.relay.keep_partial(self.chat.key,self.chat.turn,tr("用户停止了这一轮","The user stopped this turn"),said);
            }
            self.chat.relay.cancel();
            if let Some(q)=self.chat.queued.take() { self.return_queued(q.draft,tr("排队已取消","Queue canceled")); }
            if let Some(client)=&self.chat.client {
                client.stop();
                self.chat.tasks.save_answer(&self.answer);
                self.chat.tasks.close();
                self.chat.stopping=true;
                self.chat.status=crate::language::tr("正在停止…","Stopping…").into();
            } else if let Some(session)=&self.chat.gemini {
                session.stop();
                self.chat.stopping=true;
                self.chat.tasks.close();
                self.chat.status=crate::language::tr("正在停止 Gemini…","Stopping Gemini…").into();
            } else if let Some(session)=&self.chat.claude {
                session.stop();
                self.chat.tasks.close();
                self.chat.stopping=true;
                self.chat.status=crate::language::tr("正在停止…","Stopping…").into();
            }
            return
        }
        if self.chat.relay.live() { self.info=crate::language::tr("接力中，点上方接力按钮可暂停或取消后续步骤","Relay running. Use the relay button above to pause or cancel").into(); return }
        // 后台还没有就绪时，保留草稿，不误开模型选择面板。
        if let Some(reason)=old_host() { self.info=reason.into(); self.show_header_info(); return }
        if let Some(reason)=super::updates::replacing(self.chat.agent()) { self.chat.send_later=Some(crate::bridge::host_pid()); self.info=reason.into(); self.show_header_info(); return }
        // 新会话首发前必须确认具体模型与推理档位。读不到准确默认值时不发送，打开模型面板请用户选定，草稿原样保留。
        if let Some(reason)=self.first_problem() {
            // 点过发送就算数：配置一读完自动发出。期间改动草稿就取消，仍以再次点击为准。
            self.chat.send_later=self.chat.meter.waiting_models().then(crate::bridge::host_pid);
            self.explain_first_problem(reason);
            return
        }
        // 会话还在 CLI 手里：闲着就当场收回，正在回答就等它答完。
        if self.warn_background() { return }
        if !self.reclaim_cli() {
            let (waiting,busy)=self.chat.terminal.as_ref().map_or((false,false),|t|(t.waiting(),t.busy()));
            self.send_when_ready(if waiting { crate::language::tr("CLI 在等你确认，处理完就发送","Sends after you answer the CLI") } else if busy { crate::language::tr("CLI 答完这轮就发送","Sends after the CLI finishes") } else { crate::language::tr("正在从 CLI 接回，马上发送","Resuming from the CLI, sending next") });
            return
        }
        if self.chat.cold { self.send_when_ready(crate::language::tr("记录读完就发送","Sends once the chat has loaded")); return }
        let draft=self.draft.text();
        let (prompt,summary)=match self.prepare_message(&draft,&self.files) {
            Ok(data)=>data,
            Err(e)=>{ self.info=e; self.draft.focus(false); return }
        };
        if unsafe { SetTimer(Some(hwnd),POLL,16,None) }==0 {
            self.info = crate::language::tr("窗口无法接收回复，消息未发送","Window cannot receive replies. Message not sent").into();
            return
        }
        if self.chat.claude.is_none() && self.chat.gemini.is_none() { self.connect(); }
        if !self.start_turn(prompt,&summary) { return }
        self.files.close();
        self.suggest_team(&draft);
        self.chat.unsent=Some((draft,std::mem::take(&mut self.files)));
        self.draft.clear();
        self.poll_files();
        self.draft.focus(false);
    }

    /// 现在还发不了：草稿留在输入框里，能发时自动发出。期间改动草稿就取消。
    fn send_when_ready(&mut self,why:&str) {
        self.chat.send_later=Some(crate::bridge::host_pid());
        self.info=why.into();
        self.show_header_info();
    }

    // 后续步骤直接发给绑定的会话，不读取输入框，也不切换用户正在看的页面。
    /// 发不出时返回具体原因，不再换成笼统的「未能启动」。
    pub(super) fn send_relay(&mut self,text:String,summary:&str,original:Option<String>)->std::result::Result<(),String> {
        if unsafe { SetTimer(Some(self.hwnd),POLL,16,None) }==0 { return Err(tr("接收回复失败，未发送","Could not start receiving replies. Not sent").into()) }
        if old_host().is_none() { self.connect(); }
        let info=std::mem::take(&mut self.info);
        let sent=self.start_turn(crate::codex::Prompt {text,images:Vec::new()},summary);
        let reason=std::mem::replace(&mut self.info,info);
        if !sent {
            return Err(if reason.trim().is_empty() { crate::language::tr("会话未能启动，请检查连接，未自动重发","The chat could not start. Check the connection. Not resent.").into() }
                else { format!("{reason}{}",crate::language::tr(" · 未自动重发"," · not resent")) })
        }
        if let Some(draft)=original {
            self.chat.unsent=Some((draft,std::mem::take(&mut self.files)));
            self.draft.clear();
            self.sync_draft_badge();
            self.info.clear();
        }
        Ok(())
    }

    #[cfg_attr(not(test),allow(unused_mut))]
    fn start_turn(&mut self,mut prompt:crate::codex::Prompt,summary:&str) -> bool {
        if !self.reclaim_cli() { return false }
        // 首轮显式带上的配置，发出后与手选一样进入核对。
        let first_choice=self.first_turn().then(||self.first_settings().ok()).flatten();
        // 新发、排队续发与接力续发统一先核对后台能力；旧 Host 不发新轮，草稿保留。
        if let Some(reason)=old_host() {
            self.info=reason.into();
            self.show_header_info();
            return false
        }
        let targets=crate::dispatch::allowed(&prompt.text);
        #[cfg(test)]
        let channel=self.dispatch_prompt(&mut prompt.text);
        #[cfg(not(test))]
        let channel=None;
        let turn=next_key();
        let images=prompt.images.clone();
        let title=self.slot_title(&self.chat).chars().filter(|c|!c.is_control()).take(72).collect::<String>();
        self.chat.guard_title=format!("#{} · {title}",self.chat.number);
        self.chat.guard_label=None;
        self.chat.git_wait=None;
        // 本机 Codex 执行规则含放行规则时照常发送，在顶栏提示放行范围；高危 Git 仍由受守卫进程逐条确认。
        let rules_notice=(self.chat.agent()=="Codex" && self.chat.access==Permission::Review).then(||crate::codex::rules::review_notice(&self.directory)).flatten();
        let usage_model=self.send_settings().model;
        let prompt_bytes=prompt.text.len();
        let relay_step=self.chat.relay.live();
        let task=self.chat.relay.task().unwrap_or_default();
        let before=task.prepare(&self.directory,self.git && !self.chat.temporary);
        #[cfg(not(test))]
        if !self.remote_start(turn,prompt,summary,before) { return false }
        #[cfg(test)]
        {
            if let Some(prepare)=before { prepare(); }
            // 与正式路径一致：首轮显式带上底栏显示的模型与档位。
            let chosen=self.first_turn().then(||self.first_settings().ok()).flatten().or_else(||self.chat.meter.next.clone());
            let agent=self.chat.agent();
            let id=if let Some(session)=&mut self.chat.gemini {
                session.prepare_guard()
            } else { self.chat.project().map_or(self.chat.id.as_str(),|p|&p.id) };
            self.chat.guard_label=publish_guard(agent,id,&self.chat.guard_title,&self.directory,workspace::main_frame(),self.hwnd);
            if let Some(session)=&mut self.chat.gemini {
                session.files=self.chat.relay.files(self.chat.key);
                if let Err(e)=session.submit_message(&self.directory,prompt.text,summary,chosen.clone(),prompt.images) {
                    self.chat.guard_label=None;
                    self.info=e.into();
                    return false
                }
            } else if let Some(session)=&mut self.chat.claude {
                if let Err(e)=session.submit_with_settings(prompt.text,summary,chosen.clone()) {
                    self.chat.disconnected=session.started();
                    self.chat.guard_label=None;
                    self.info=e;
                    return false
                }
            } else if !self.chat.client.as_mut().is_some_and(|client|{
                let thread=if self.chat.temporary { "" } else { self.chat.id.as_str() };
                client.bind(self.chat.access,&self.directory,thread) && client.send(prompt,self.chat.temporary,self.chat.access,chosen.clone())
            }) {
                self.chat.guard_label=None;
                self.chat.client = None;
                self.chat.listing=false;
                self.chat.meter.loading=false;
                self.chat.disconnected = !self.chat.id.is_empty();
                self.chat.status = self.disconnected_note().into();
                return false
            }
        }
        self.chat.task=task;
        let history=if self.chat.active { &self.reader.history } else { &self.chat.parked.history };
        let agent=self.chat.agent();
        let fresh=self.chat.id.is_empty() && self.chat.turn==0;
        self.chat.meter.track(self.chat.task.report.clone(),agent,usage_model,fresh,history.text_bytes(),prompt_bytes,relay_step);
        self.chat.patch_seen=0;
        // 通用对话里发出的会话登记归它，主工作树的历史列表不再列出。
        if !self.chat.temporary {
            // Gemini 以内层存档编号为准，与启动、存档和接回核对用的是同一个编号。
            let id=if let Some(g)=&self.chat.gemini { g.id().to_owned() } else { self.chat.project().map_or_else(||self.chat.id.clone(),|p|p.id.clone()) };
            workspace::restore::claim(&self.space,self.chat.agent(),&id);
        }
        let first = self.chat.turn==0 && self.chat.id.is_empty();
        if !self.chat.relay.live() { self.chat.relay.manual(); }
        self.chat.last_reply=Some(String::new());
        self.chat.earlier.clear();
        self.chat.complete=false;
        self.chat.meter.begin();
        self.meter_submitted();
        if self.chat.claude.is_none() && let Some(s)=first_choice { self.chat.meter.expect(s); }
        self.chat.started=Some(Instant::now());
        self.chat.work.begin(Instant::now());
        self.chat.patch=Default::default();
        self.chat.patch_large=false;
        self.chat.last_time.clear();
        self.chat.tasks=Default::default();
        if !self.chat.temporary { self.chat.relay.remember_task(&mut self.chat.tasks,summary); }
        self.chat.turn=turn;
        self.bind_dispatch(channel,targets);
        // 从「已归档」打开只是查看；发出新消息、后台确认受理后才自动回到活跃列表。
        if self.chat.marks.archived { self.chat.unarchive_pending=true; }
        self.chat.outcome=None;
        self.chat.finished=None;
        self.chat.draft_origin=None;
        // 用户正看着这条会话时发出新消息，旧的未读随之读掉；后台自动续跑的新一轮不清，最早的未读起点留到用户真正看到。
        let watching=self.chat.active && self.shows_reply() && workspace::reading(self.hwnd,&self.chat);
        if watching { self.chat.unread=false; }
        self.chat.set_subject(summary);
        let agent=self.chat.agent();
        let (reader,follow)=if self.chat.active { (&mut self.reader,&mut self.follow) } else { (&mut self.chat.parked,&mut self.chat.follow) };
        if !self.chat.relay.receive(reader,agent,*follow,self.chat.gemini.as_mut()) {
            reader.begin_with_images(summary,agent,images);
            *follow=true;
        }
        self.chat.busy = true;
        self.chat.stopping = false;
        self.chat.failed_reason=None;
        // 发出新消息即为最近活动；用户正看着时旧的未读分割线随之收起。
        self.chat.activity.set(workspace::restore::catalog::now());
        if watching { self.chat.unread_from=None; }
        workspace::restore::changed();
        self.chat.status = if first { format!("{} {}…",crate::language::tr("正在连接","Connecting to"),self.chat.agent()) } else { crate::language::tr("正在发送…","Sending…").into() };
        if let Some(notice)=rules_notice {
            self.chat.status=notice.into();
            if self.chat.active { self.info=notice.into(); self.show_header_info(); }
        }
        true
    }

    pub(super) fn restore_unsent(&mut self) {
        // 后台丢失时不会再收到追加回执。和正常收尾走同一条退稿路径，只退回一次。
        if let Some(draft)=self.chat.steering.take() {
            self.return_queued(draft,crate::language::tr("追加未获确认，请先核对记录","Steer not confirmed. Check the conversation first."));
        }
        let chat=&mut self.chat;
        // 没被受理：仍留在已归档里。
        chat.unarchive_pending=false;
        let Some((draft,files))=chat.unsent.take() else { return };
        // 输入框处于顺便问模式时，退回的主消息只进暂存，不进 BTW 输入框。
        if chat.compose.btw {
            chat.spare.push_front((draft,files));
            chat.status=crate::language::tr("上条未发出，已放进暂存草稿","Last message not sent. Kept in saved drafts.").into();
            return
        }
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
            chat.status=crate::language::tr("上条未发出","Last message not sent").into();
        }
    }

    // 后台确认找不到原任务，没有终帧可等。结束计时、冻结本轮改动，不把待确认操作当作成功。
    fn missing_turn(&mut self) {
        let c=&mut self.chat;
        if !c.busy { return }
        c.relay.clear_dispatch();
        c.pause_queue();
        c.tasks.finish();
        c.meter.finish();
        c.meter.end_step();
        if c.gemini.is_some() { c.meter.restore_unconfirmed(); }
        c.task.finish();
        c.git_wait=None;
        c.guard_label=None;
        c.stopping=false;
        c.busy=false;
        c.started=None;
        c.finished=Some(Instant::now());
        c.agents=0;
        c.outcome=Some(Change::Interrupted);
        c.status=crate::language::tr("上次执行结果待核对，未自动重发","Check the last result. Nothing was resent.").into();
        let reader=if c.active { &mut self.reader } else { &mut c.parked };
        reader.finish(false);
        reader.turn_info(&c.status,if c.active { self.follow } else { c.follow });
        record(self.hwnd,c,Change::Interrupted,&c.status);
        self.restore_unsent();
    }

    fn finish_disconnected(&mut self) {
        self.chat.meter.end_step();
        self.chat.task.finish();
        self.chat.guard_label=None;
        self.chat.sync_guard(self.hwnd);
        self.chat.relay.clear_dispatch();
        if self.chat.relay.live() {
            let _=workspace::relay::finish(self,false);
            self.chat.outcome=Some(Change::Closed);
            record(self.hwnd,&self.chat,Change::Closed,tr("服务断开，接力已中断","Disconnected. The relay was interrupted"));
        }
        self.chat.pause_queue();
        self.chat.busy=false;
        self.chat.stopping=false;
        self.chat.meter.finish();
        self.reader.finish(false);
        self.chat.tasks.finish();
        self.restore_unsent();
    }

    pub(super) fn poll(&mut self, hwnd: HWND) -> bool {
        let animate=motion::enabled() && workspace::shown(hwnd);
        let tick=if animate { super::working::clock() } else { 0 };
        let last=self.chat.pulse;
        // 计时跨秒只让会动的位置失效；等待审批时静止，不重画。
        let second=self.chat.polling() && self.chat.active && self.chat.meter.tick();
        let mut changed=self.poll_chat(64,animate,tick);
        // 只有动效相位变化时，只重画会动的位置，不整窗重绘。
        let phase=last!=self.chat.pulse && self.chat.active;
        let mut ticked=second && !self.chat.awaiting() && workspace::shown(hwnd);
        // 动效关闭或静止时，工作提示里的秒数只在整秒变化且窗口在前台可见时重绘一次。等待审批时文案不含秒数，不重绘。
        if let Some(second)=self.work_second(Instant::now()) && second!=self.chat.work_second {
            self.chat.work_second=second;
            ticked|=!self.chat.awaiting() && workspace::shown(hwnd);
        }
        // 后台只合并数据，只有待操作、结束等可见状态变化才触发重绘。标签图标有自己的节拍。
        for i in 0..self.sessions.others.len() {
            if !self.sessions.others[i].polling() { continue }
            std::mem::swap(&mut self.chat,&mut self.sessions.others[i]);
            changed|=self.poll_chat(24,false,tick);
            std::mem::swap(&mut self.chat,&mut self.sessions.others[i]);
        }
        // CLI 里跑的 Git 也会弹确认，那时聊天自己没有在轮询。
        for c in std::iter::once(&mut self.chat).chain(&mut self.sessions.others).filter(|c|c.terminal.is_some()) { changed|=c.sync_guard(hwnd); }
        // 动效相位变了才连标签行一起重画；只跨秒时只重画秒数所在的位置。
        if phase && !changed { self.pulse_redraw(hwnd); }
        else if ticked && !changed { self.second_redraw(hwnd); }
        if !self.chat.polling() && !self.sessions.others.iter().any(Chat::polling) {
            unsafe { let _=KillTimer(Some(hwnd),POLL); }
        }
        changed
    }

    fn poll_chat(&mut self,budget:usize,visible:bool,tick:u64) -> bool {
        if !self.chat.polling() { return false }
        #[cfg(not(test))]
        if !self.remote_history() { return false }
        let pending=self.chat.tasks.pending();
        // 计时的整秒变化不在这里算作整窗格更新，由 poll 只重画会动的位置。
        let mut update=false;
        // 等待审批是静止状态：点环不动，不发脉冲。相位变化只记下，由 poll 只重画会动的位置。
        if visible && self.chat.ticking() { self.chat.pulse=tick as u128; }
        let mut stopped = false;
        let mut completed=false;
        let running = self.chat.busy;
        let mut text = String::new();
        let mut edits:Option<String>=None;
        // 每次合并一批增量，给键盘、滚轮和窗口重绘留出时间。
        for _ in 0..budget {
            #[cfg(not(test))]
            let next=match self.remote_event(!text.is_empty() || edits.is_some()) {
                Ok(Some(event))=>Ok(event),
                Ok(None) if self.chat.remote.lost=>return true,
                Ok(None)=>{ update=true; continue }
                Err(e)=>Err(e),
            };
            #[cfg(test)]
            let next=if let Some(session)=&mut self.chat.gemini { session.next() }
                else if let Some(session)=&mut self.chat.claude { session.next() }
                else if let Some(client)=&self.chat.client { client.events.try_recv() } else { break };
            let event = match next {
                Ok(e) => e,
                Err(TryRecvError::Empty) => {
                    self.chat.woken=false;
                    // 旧 Host 不报最近事件时刻：积压的旧增量全部取完才结束重放保护，按接回时刻计，之后的事件照常算进度。
                    #[cfg(not(test))]
                    self.chat.legacy_drained(crate::bridge::legacy().is_some());
                    break
                }
                Err(TryRecvError::Disconnected) => Event::Closed(tr("服务已断开","Disconnected").into()),
            };
            let now=Instant::now();
            let resumed=matches!(&event,Event::ToolOutput{..}) && !self.chat.replaying && self.chat.work.quiet(now).is_some();
            self.chat.heard(super::working::progress(&event),now);
            self.chat.meter.observe(&event);
            let warning=if let Event::Tool(op)=&event { workspace::edit_warning(self,op) } else { None };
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
                        chat.status=if chat.meter.stale { crate::language::tr("额度未刷新，可稍后重试","Quota not refreshed. Try again later") } else { crate::language::tr("发送时新建会话","New chat on send") }.into();
                    }
                }
                Event::Usage(usage) => chat.meter.last.tokens=Some(usage),
                Event::ClaudeUsage(usage)=>chat.meter.claude_turn=Some(usage),
                Event::ClaudeContext(used,size)=>chat.meter.claude_live=Some((used,size)),
                Event::Duration(ms) => chat.meter.last.duration=Some(ms),
                Event::Rerouted(model) => chat.meter.routed=model,
                Event::Settings(actual) => {
                    if chat.meter.confirm(actual) && chat.active {
                        self.info=crate::language::tr("服务返回的设置与选择不同，已显示实际设置","The service used different settings. Showing the actual ones").into();
                    }
                }
                Event::Request(request,history) => {
                    if chat.pause_queue() && chat.active { self.info=crate::language::tr("排队已暂停","Queue paused").into(); }
                    chat.tasks.push(request,history.into());
                    workspace::relay::sync_request(chat);
                    if let Some((key,label,detail))=chat.tasks.items().last() {
                        record(self.hwnd,chat,Change::Request(key,label),detail);
                    }
                }
                Event::Resolved(request) => {
                    let Some(label)=chat.tasks.request_label(&request) else { continue };
                    record(self.hwnd,chat,Change::Resolved,label);
                    if chat.tasks.resolve(&request) {
                        if chat.active { self.answer.clear(); }
                        if chat.active && !chat.stopping { chat.status=if crate::language::is_en() { format!("Request handled. Waiting for {} to continue",chat.agent()) } else { format!("请求已处理，等待 {} 继续",chat.agent()) }; }
                    }
                    workspace::relay::sync_request(chat);
                }
                Event::Plan(plan) => { chat.tasks.plan(plan); workspace::notify(); }
                Event::Listed(mut entries) => {
                    // 同一实际目录下，主工作树和通用对话各列各的会话。
                    entries.retain(|e|workspace::restore::owns(&self.space,"Codex",&e.id));
                    if chat.active {
                        other_pane(self.hwnd,|peer|entries.retain(|e|!peer.has_thread(&e.id)));
                        entries.retain(|e| (e.id!=chat.id || chat.disconnected) &&
                            !self.sessions.others.iter().any(|c|c.id==e.id && !c.disconnected));
                    }
                    chat.listing=false;
                    if !chat.busy { chat.status=if crate::language::is_en() { format!("{} saved {} in this workspace",entries.len(),if entries.len()==1 { "chat" } else { "chats" }) } else { format!("本工作区共 {} 条已保存会话",entries.len()) }; }
                    if chat.active && chat.menu { chat.entries=entries; }
                }
                Event::NotLoaded(e) => {
                    chat.rollout=None;
                    chat.loading=false;
                    chat.listing=false;
                    chat.status=e;
                }
                Event::ReadRollout(entry)=>{
                    let Some(client)=&chat.client else { continue };
                    let path=entry.path().to_owned();
                    let receipt=client.read_receipt(entry.clone());
                    let (tx,rx)=mpsc::channel();
                    // 从列表重开同样补回保存的成员交接标记。
                    let notes=workspace::restore::turn_notes("Codex",&entry.id);
                    chat.rollout=Some((entry,rx));
                    std::thread::spawn(move ||{
                        let result=History::from_rollout_noted(&path,notes).and_then(|history|tx.send(history).map_err(|_|tr("会话已关闭","The chat was closed").to_owned()));
                        receipt(result);
                    });
                }
                Event::Restored(entry) => {
                    let Some((expected,rx))=chat.rollout.take() else { continue };
                    if expected!=entry { chat.rollout=Some((expected,rx)); continue }
                    // 读取线程先交付记录再发回执，后端确认切换后才替换原会话。
                    chat.loading=false;
                    let Ok(mut history)=rx.try_recv() else { chat.status=crate::language::tr("读取失败","Read failed").into(); continue };
                    debug_assert!(chat.active);
                    if !entry.effort.is_empty() { history.last.settings.effort=entry.effort.clone(); }
                    let path=entry.path().to_owned();
                    self.change_thread(entry.id,entry.model,history,false);
                    self.chat.path=path;
                    return true
                }
                Event::Ready { model,effort,id,path } => {
                    if !path.as_os_str().is_empty() { chat.path=path; }
                    if !chat.temporary { workspace::restore::claim(&self.space,"Codex",&id); }
                    chat.id = id;
                    #[cfg(test)]
                    if chat.guard_label.is_none() { chat.guard_label=publish_guard("Codex",&chat.id,&chat.guard_title,&self.directory,workspace::main_frame(),self.hwnd); }
                    chat.meter.last.settings=crate::codex::usage::Settings { model,effort };
                    if !chat.stopping { chat.status = crate::language::tr("已连接，正在发送…","Connected, sending…").into(); }
                }
                Event::Running => {
                    chat.relay.accept(chat.key,chat.turn);
                    chat.accepted();
                    if !chat.stopping { chat.status=crate::language::tr("正在处理…","Working…").into(); }
                    record(self.hwnd,chat,Change::Running,&chat.subject);
                }
                Event::Denied(s)=>{
                    chat.tasks.refuse(&s);
                    if chat.pause_queue() && chat.active { self.info=crate::language::tr("请求未获授权，排队已暂停","Request not approved. Queue paused").into(); }
                    chat.status=s;
                }
                Event::Activity(s) => {
                    if s.starts_with("停止失败") || s.starts_with("Could not stop") { chat.stopping=false; }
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
                    if chat.claude.is_none() && !chat.native_gemini() {
                        chat.patch_large=diff.len()>4*1024*1024;
                        edits=Some(if chat.patch_large { String::new() } else { diff });
                    } else if !chat.patch_large {
                        // 同一次轮询内只拼接一次前缀，发布后供阅读器、抽屉和评论共享。
                        let patch=edits.get_or_insert_with(||chat.patch.to_string());
                        let join=!patch.is_empty() && !patch.ends_with('\n');
                        if patch.len()+diff.len()+usize::from(join)>4*1024*1024 {
                            chat.patch_large=true;
                            patch.clear();
                        } else {
                            if join { patch.push('\n'); }
                            patch.push_str(&diff);
                        }
                    }
                }
                Event::Steered(token,accepted)=>{
                    if chat.turn!=token { continue }
                    let Some(draft)=chat.steering.take() else { continue };
                    if accepted && let Ok((prompt,summary))=draft.1.prepare(&draft.0) {
                        let agent=chat.agent();
                        let (reader,follow)=if chat.active { (&mut self.reader,self.follow) } else { (&mut chat.parked,chat.follow) };
                        if !text.is_empty() { reader.append(&text,follow); text.clear(); }
                        chat.tasks.remember_input(&summary,true);
                        reader.steered_with_images(&summary,agent,prompt.images);
                        chat.last_reply=Some(String::new());
                        chat.tasks.final_received=false;
                        chat.status=crate::language::tr("已收到追加指令","Steer received").into();
                        chat.set_subject(&summary);
                    } else {
                        self.return_queued(draft,crate::language::tr("追加未获确认，请核对后再发","Steer not confirmed. Check before resending."));
                        update=true;
                        continue
                    }
                }
                Event::Text(chunk) => {
                    chat.accepted();
                    if chat.native_gemini() { workspace::restore::changed(); }
                    if !chat.stopping { chat.status=crate::language::tr("正在回复","Replying").into(); }
                    // 64 KB 只限制向外发送，保留完整正文供查看、选取。
                    if !chat.tasks.final_received && let Some(reply)=&mut chat.last_reply { reply.push_str(&chunk); }
                    text.push_str(&chunk);
                    continue
                }
                Event::FinalText(answer)=>{
                    chat.accepted();
                    chat.tasks.final_received=true;
                    chat.last_reply=Some(answer);
                }
                Event::ToolOutput { item,delta } => {
                    let reader=if chat.active { &mut self.reader } else { &mut chat.parked };
                    reader.tool_output(&item,&delta);
                    // 折叠的工具只追加原文，进度和用量照记。恢复输出、展开详情或显示用量时仍及时刷新。
                    if chat.busy && !resumed && reader.refresh.is_empty() && chat.meter.tab!=meter::Tab::Usage { continue }
                }
                Event::Tool(op) => {
                    chat.task.used_tool();
                    if chat.native_gemini() { workspace::restore::changed(); }
                    if !chat.tasks.final_received && op.state==history::operation::State::Running {
                        // 工具之前的说明保留在主对话，交给另一栏的只有最终回答。
                        let said=chat.last_reply.replace(String::new()).unwrap_or_default();
                        if !said.trim().is_empty() && chat.relay.live() { chat.earlier+=said.trim(); chat.earlier+="\n\n"; }
                    }
                    chat.tasks.record_operation(&op);
                    if !chat.tasks.can_continue() && chat.pause_queue() && chat.active {
                        self.info=crate::language::tr("操作未正常完成，排队已暂停","Action did not finish. Queue paused").into();
                    }
                    let (reader,follow) = if chat.active { (&mut self.reader,self.follow) } else { (&mut chat.parked,chat.follow) };
                    if !text.is_empty() { reader.append(&text,follow); text.clear(); }
                    if let Some(message)=warning { reader.turn_info(&message,follow); }
                    let title=reader.operation(op,follow);
                    if !chat.stopping { chat.status=title.lines().next().unwrap_or("").into(); }
                    chat.agents=reader.history.agents.len();
                }
                Event::Done => {
                    if let Some(p)=chat.claude.as_mut().and_then(|s|s.project.as_mut()) { p.resume=true; }
                    if let Some(stats)=&mut chat.meter.claude { stats.add(chat.meter.claude_turn.take()); }
                    chat.complete=chat.tasks.end_turn(chat.stopping,chat.last_reply.as_deref());
                    crate::members::worked(chat.agent());
                    chat.unsent=None;
                    chat.busy=false;
                    chat.status=chat.tasks.summary();
                    completed=true;
                }
                Event::Stopped => {
                    chat.unsent=None;
                    chat.meter.count_claude();
                    let kind=Change::Stopped;
                    chat.outcome=Some(kind);
                    record(self.hwnd,chat,kind,&chat.subject);
                    stopped=true;
                    chat.busy=false;
                    chat.status=crate::language::tr("已停止","Stopped").into();
                    chat.subject=chat.status.clone();
                    text.push_str(crate::language::tr("\n〔本轮已停止〕","\n〔Turn stopped〕"));
                }
                Event::Failed(error) => {
                    // 还没受理就失败的，仍留在已归档里。
                    chat.unarchive_pending=false;
                    chat.failed_reason=Some(error.clone());
                    crate::members::failed(chat.agent(),&error);
                    chat.meter.count_claude();
                    chat.outcome=Some(Change::Failed);
                    record(self.hwnd,chat,Change::Failed,&error);
                    chat.busy=false;
                    chat.status=if chat.native_gemini() || chat.claude.is_some() && (error.contains("用量受限") || error.contains("usage limit")) { error.clone() }
                        else { crate::language::tr("本轮失败","Turn failed").into() };
                    chat.subject=format!("{} · {}",crate::language::tr("本轮失败","Turn failed"),error.chars().take(64).collect::<String>());
                    text.push_str(&format!("\n{} · {error}",crate::language::tr("请求失败","Request failed")));
                }
                Event::Closed(error) => {
                    chat.rollout=None;
                    chat.woken=false;
                    if let Some(s)=&mut chat.claude {
                        if s.hosted { s.hosted=false; chat.client=None; }
                        s.sleep();
                        if !running {
                            if chat.asleep() { chat.status=crate::language::tr("已休眠，发送时恢复","Resumes on send").into(); }
                            else {
                                chat.disconnected=true;
                                chat.status=crate::language::tr("Claude 已断开，请恢复或新建会话","Claude disconnected. Restore or start a new chat").into();
                                record(self.hwnd,chat,Change::Closed,&chat.status);
                            }
                            workspace::notify();
                            return true
                        }
                    }
                    chat.relay.clear_dispatch();
                    let resumable=chat.asleep();
                    if chat.busy {
                        chat.outcome=Some(Change::Closed);
                        chat.failed_reason=Some(error.clone());
                    }
                    if chat.busy || !resumable { record(self.hwnd,chat,Change::Closed,&error); }
                    chat.disconnected = !resumable && (chat.claude.is_some() || !chat.id.is_empty());
                    chat.loading=false;
                    chat.listing=false;
                    if chat.busy {
                        if resumable { text.push_str(&format!("\n{} · {error}\n{}",crate::language::tr("连接中断","Connection lost"),crate::language::tr("〔本轮不会自动重发。请先核对已经执行的操作，再发消息恢复会话。〕","〔This turn won't be resent. Check what already ran, then send a message to resume.〕"))); }
                        else { text.push_str(&format!("\n{} · {error}",crate::language::tr("连接失败","Connection failed"))); }
                    }
                    chat.busy=false;
                    chat.client=None;
                    chat.meter.loading=false;
                    chat.meter.stale=true;
                    chat.status=if resumable { crate::language::tr("连接中断，发送时恢复","Connection lost. Resumes when you send.").into() } else { format!("{} · {error}",crate::language::tr("连接失败","Connection failed")) };
                    if !completed { chat.subject=chat.status.chars().take(80).collect(); }
                }
            }
            update=true;
            if !chat.polling() {
                chat.stopping=false;
                break
            }
        }
        if let Some(patch)=edits {
            self.chat.patch=patch.into();
            self.chat.patch_seen=0;
        }
        update|=self.chat.sync_guard(self.hwnd);
        if self.chat.busy { update|=self.poll_dispatch(false); }
        // 新内容到达时用户没在底部看着，从用户最后看到的位置起记下未读起点，
        // 多轮回复保留最早的起点；同一行继续变长的首段文字也落在分割线之后。
        let watching=self.chat.active && self.follow && self.shows_reply() && workspace::reading(self.hwnd,&self.chat);
        if !text.is_empty() {
            let (reader,follow) = if self.chat.active { (&mut self.reader,self.follow) } else { (&mut self.chat.parked,self.chat.follow) };
            update |= reader.append(&text,follow);
            if !watching { self.mark_unread_start(); }
        }
        let (reader,follow) = if self.chat.active { (&mut self.reader,self.follow) } else { (&mut self.chat.parked,self.chat.follow) };
        let tool=reader.history.running_tool().map(|(row,..)|row);
        self.chat.work.track(tool,Instant::now());
        if running && !self.chat.busy {
            self.chat.finished=Some(Instant::now());
            workspace::changes::refresh();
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
                    self.chat.note_subject(&line);
                }
            }
            self.chat.meter.end_step();
            let elapsed=self.chat.started.take().map_or(0.,|s|s.elapsed().as_secs_f32());
            let elapsed=*self.chat.meter.last.duration.get_or_insert((elapsed*1000.) as u64) as f32/1000.;
            if self.chat.active && self.info==crate::language::tr("已发送排队消息","Queued message sent") { self.info.clear(); }
            let tr=crate::language::tr;
            let label=if stopped { tr("停止","Stopped") } else if !completed { tr("中断","Interrupted") } else if !self.chat.tasks.can_continue() { tr("部分完成","Partly done") } else { tr("完成","Done") };
            let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let t=sessions::local_time(now.as_secs()).unwrap_or_default();

            self.restore_unsent();
            self.chat.tasks.finish();
            if self.chat.active { self.answer.clear(); }
            let done=completed && !stopped && !self.chat.disconnected;
            let success=done && self.chat.complete;
            // 推进前记下本轮在协作中的位置：下游第几步，或发起会话的汇总轮。
            let handoff=self.chat.relay.handoff_position(self.chat.key);
            let reporting=self.chat.relay.reporting(self.chat.key);
            // 取消后续或协作已失败之后才到的回复：仍可查阅，但不算交接、不亮普通未读、不发完成通知。
            let late=done && self.chat.relay.late_member(self.chat.key,self.chat.turn);
            self.chat.task.record(format!("{} #{}",self.chat.agent(),self.chat.number),&self.chat.patch);
            let result=workspace::relay::finish(self,done);
            // 并行成员这一份已收到，但要等另一位收齐、合并或发起人选择后才真正交接。
            let held=matches!(result,Ok(true)) && self.chat.relay.held(self.chat.key).is_some();
            self.chat.guard_label=None;
            self.chat.sync_guard(self.hwnd);
            self.poll_dispatch(true);
            if !self.chat.relay.live() {
                self.chat.task.finish();
                if !self.chat.relay.present() && let Some(patch)=self.chat.task.patch() { self.chat.patch=patch; }
            }
            let rejected=self.chat.relay.dispatch_error();
            let dispatched=rejected.is_none() && !reporting && self.chat.relay.order_owner(self.chat.key);
            let advance=matches!(result,Ok(true)) || self.chat.relay.order_owner(self.chat.key);
            // 同一交付事实决定正文标记、未读、侧栏与通知：超 64 KB、并行合并超限或未交付的下游不写「已交接」。
            let undelivered=handoff.is_some() && !matches!(result,Ok(true)) && done;
            let reason=match result { Err(reason)=>Some(reason),_=>self.chat.relay.undelivered(self.chat.key) }.unwrap_or("回复未交接");
            let layer=if !done || label!=tr("完成","Done") && !undelivered { Layer::Plain(label) }
                else if dispatched { Layer::Dispatched }
                else if let (true,Some((step,total)))=(held,handoff) { Layer::Received(step,total) }
                else if let (Ok(true),Some((step,total)))=(result,handoff) { Layer::Handoff(step,total) }
                else if undelivered { Layer::Undelivered(reason) }
                else if late { Layer::Late }
                else if reporting && let Some(total)=self.chat.relay.delivered_total() { Layer::Delivered(total) }
                else { Layer::Plain(label) };
            let changes=self.chat.diff_label();
            self.chat.last_time=layer.text(elapsed,(t.wHour,t.wMinute,t.wSecond),&changes);
            let reader=if self.chat.active { &mut self.reader } else { &mut self.chat.parked };
            if completed && let Some(s)=&mut self.chat.gemini { s.stamp(&self.chat.last_time); }
            // 收到任务轮的结束标记按轮次记下，重开或改写交接结果时都定位到这一轮，不靠「最近一条同步号」猜。
            if let Some(ordinal)=reader.turn_note(&self.chat.last_time,follow) {
                let turn=self.chat.turn;
                self.chat.turn_notes.retain(|&(t,_)|t!=turn);
                self.chat.turn_notes.push((turn,ordinal));
                if self.chat.turn_notes.len()>workspace::restore::NOTES_PER_SESSION { self.chat.turn_notes.remove(0); }
                let reader=if self.chat.active { &self.reader } else { &self.chat.parked };
                let job=reader.history.received_jobs.get(&ordinal).cloned().unwrap_or_default();
                workspace::restore::note_turn(&self.chat,turn,ordinal,&self.chat.last_time,&job);
            }
            let reader=if self.chat.active { &mut self.reader } else { &mut self.chat.parked };
            let patch=self.chat.task.patch().filter(|_|self.chat.patch.is_empty() || reporting);
            reader.keep_patch(patch.as_ref().unwrap_or(&self.chat.patch));
            let no_answer=self.chat.native_gemini() && !self.chat.tasks.can_continue() && self.chat.last_reply.as_ref().is_some_and(|s|s.trim().is_empty());
            // 窗口在前台、正文可见还不够，用户正在上翻读旧内容时新回复仍是未读。
            let seen=self.shows_reply() && workspace::reading(self.hwnd,&self.chat) && (self.follow || self.reader.following());
            self.chat.unread=!advance && !late && completed && !stopped && !no_answer && (!seen || self.chat.unread);
            // 离开期间收到回复，从用户最后看到的位置起标出未读起点。用户还没看过这条会话时不猜。
            if self.chat.unread { self.mark_unread_start(); }
            if completed && let Some((key,label,question))=self.chat.tasks.items().next() {
                record(self.hwnd,&self.chat,Change::Request(key,label),question);
            } else if completed {
                let change=if let Some(reason)=rejected {
                    self.chat.subject=reason.into();
                    Change::Failed
                } else if let Err(reason)=result {
                    self.chat.status=workspace::relay::shown(reason).into();
                    self.chat.subject=self.chat.status.clone();
                    Change::Partial
                } else if dispatched { Change::Session("已派单") }
                else if held { Change::Session("已收到") }
                else if advance { Change::Session("已交接") }
                else if undelivered { self.chat.subject=workspace::relay::shown(reason).into(); Change::Partial }
                else if late { Change::Session("迟到回复") }
                else if self.chat.tasks.can_continue() { Change::Done } else { Change::Partial };
                self.chat.outcome=Some(change);
                if rejected.is_none() { record(self.hwnd,&self.chat,change,&self.chat.subject); }
            }
            #[cfg(not(test))]
            self.remote_finish();
            let redirected=stopped && self.chat.queued.as_ref().is_some_and(|q|q.redirect);
            if !self.chat.relay.live() && success && self.chat.relay.problem(self.chat.key).is_none() { self.chat.tasks.brief=None; }
            self.finish_queue((success || redirected) && rejected.is_none() && !self.chat.relay.live());
        }
        update || running!=self.chat.busy || pending!=self.chat.tasks.pending()
    }
}

/// 并行成员收尾时写下「已收到回复 · 尚未交接」，之后的真实结果：已交到发起会话、未被选中或最终未交接。
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(in crate::window) enum Retag { Handed, Unselected, NotHanded }

/// 把成员正文里第 step/total 步「已收到回复 · 尚未交接」的标记改成真实交接结果，保留用时与改动统计。
/// 按原标记的语言改写，不受当前界面语言影响；不是该步的待交接标记时返回 None。
pub(in crate::window) fn retag_received(text:&str,step:usize,total:usize,outcome:Retag)->Option<String> {
    let zh=format!("第 {step}/{total} 步已收到回复 · 尚未交接");
    let en=format!("Step {step}/{total} reply received · not handed off yet");
    let (rest,english)=if let Some(rest)=text.strip_prefix(&zh) { (rest,false) } else { (text.strip_prefix(&en)?,true) };
    let head=match (outcome,english) {
        (Retag::Handed,false)=>format!("第 {step}/{total} 步已交接"),
        (Retag::Unselected,false)=>format!("第 {step}/{total} 步已收到回复 · 未选中 · 未交接"),
        (Retag::NotHanded,false)=>format!("第 {step}/{total} 步已收到回复 · 未交接"),
        (Retag::Handed,true)=>format!("Step {step}/{total} handed off"),
        (Retag::Unselected,true)=>format!("Step {step}/{total} reply received · not selected"),
        (Retag::NotHanded,true)=>format!("Step {step}/{total} reply received · not handed off"),
    };
    Some(head+rest)
}

#[test]
fn received_marks_are_rewritten_to_the_real_handoff() {
    let zh=Layer::Received(2,2).text(7.25,(0,0,0)," · +1 −0");
    assert_eq!(retag_received(&zh,2,2,Retag::Handed).unwrap(),"第 2/2 步已交接 · 用时 7.2s · +1 −0");
    assert_eq!(retag_received(&zh,2,2,Retag::Unselected).unwrap(),"第 2/2 步已收到回复 · 未选中 · 未交接 · 用时 7.2s · +1 −0");
    assert!(retag_received(&zh,1,2,Retag::Handed).is_none(),"步号不同不改");
    let en="Step 1/2 reply received · not handed off yet · took 3.0s";
    assert_eq!(retag_received(en,1,2,Retag::Handed).unwrap(),"Step 1/2 handed off · took 3.0s");
    assert_eq!(retag_received(en,1,2,Retag::NotHanded).unwrap(),"Step 1/2 reply received · not handed off · took 3.0s");
    assert!(retag_received("完成 09:00:00 · 1.0 秒",1,2,Retag::Handed).is_none());
}

/// 三层完成态的正文标记：单次回复派单、下游单步交接、整体协作交付，其余沿用普通完成标记。
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) enum Layer { Plain(&'static str), Dispatched, Received(usize,usize), Handoff(usize,usize), Undelivered(&'static str), Late, Delivered(Option<f32>) }

impl Layer {
    pub(super) fn text(self,elapsed:f32,(h,m,s):(u16,u16,u16),changes:&str)->String {
        let tr=crate::language::tr;
        match self {
            Self::Plain(label)=>format!("{label} {h:02}:{m:02}:{s:02} · {elapsed:.1} {}{changes}",tr("秒","s")),
            Self::Dispatched=>format!("{} · {} {elapsed:.1}s{changes}",tr("已派单","Dispatched"),tr("用时","took")),
            Self::Handoff(step,total)=>if crate::language::is_en() { format!("Step {step}/{total} handed off · took {elapsed:.1}s{changes}") }
                else { format!("第 {step}/{total} 步已交接 · 用时 {elapsed:.1}s{changes}") },
            Self::Received(step,total)=>if crate::language::is_en() { format!("Step {step}/{total} reply received · not handed off yet · took {elapsed:.1}s{changes}") }
                else { format!("第 {step}/{total} 步已收到回复 · 尚未交接 · 用时 {elapsed:.1}s{changes}") },
            Self::Undelivered(reason)=>format!("{} · {} · {} {elapsed:.1}s{changes}",tr("未交接","Not handed off"),workspace::relay::reason_label(reason),tr("用时","took")),
            Self::Late=>format!("{} · {} {elapsed:.1}s{changes}",tr("协作已结束 · 回复未回传，可在此查阅","Team task ended · reply not returned, kept here"),tr("用时","took")),
            Self::Delivered(None)=>format!("{}{changes}",tr("协作完成 · 总用时未记录","Team task complete · total time not recorded")),
            Self::Delivered(Some(total))=>{
                // 保留一位小数秒，不足 1 分钟写「0 分 Y 秒」。
                let tenths=(total.max(0.)*10.).round() as u64;
                let (minutes,seconds)=(tenths/600,(tenths%600) as f32/10.);
                if crate::language::is_en() { format!("Team task complete · total {minutes}m {seconds:.1}s{changes}") }
                else { format!("协作完成 · 总用时 {minutes} 分 {seconds:.1} 秒{changes}") }
            }
        }
    }
}

#[test]
fn completion_layers_use_distinct_wording() {
    assert_eq!(Layer::Plain("完成").text(3.24,(9,5,7),""),"完成 09:05:07 · 3.2 秒");
    assert_eq!(Layer::Dispatched.text(4.,(0,0,0),""),"已派单 · 用时 4.0s");
    assert_eq!(Layer::Handoff(1,2).text(12.34,(0,0,0)," · +3 -1"),"第 1/2 步已交接 · 用时 12.3s · +3 -1");
    assert_eq!(Layer::Delivered(Some(185.4)).text(9.,(0,0,0),""),"协作完成 · 总用时 3 分 5.4 秒");
    assert_eq!(Layer::Delivered(Some(42.)).text(9.,(0,0,0),""),"协作完成 · 总用时 0 分 42.0 秒");
    assert_eq!(Layer::Delivered(Some(59.96)).text(9.,(0,0,0),""),"协作完成 · 总用时 1 分 0.0 秒","进位不出现 60 秒");
    assert!(!Layer::Delivered(None).text(9.,(0,0,0),"").contains("0 分"),"无法还原开始时间时不伪报 0 秒");
    assert_eq!(Layer::Undelivered("回复超过 64 KB，未自动回传。请查看原文，选中部分内容再复制到草稿").text(2.,(0,0,0),""),"未交接 · 回复超过 64 KB，未自动回传 · 用时 2.0s");
    assert!(Layer::Late.text(2.,(0,0,0),"").starts_with("协作已结束 · 回复未回传"));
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
fn stage5_missing_host_returns_unconfirmed_steer_once_without_replacing_new_input() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.chat.busy=true;
    a.chat.started=Some(Instant::now());
    a.chat.meter.begin();
    a.chat.steering=Some(("未确认的追加".into(),Default::default()));
    a.draft.replace("另一个问题");
    a.missing_turn();
    a.missing_turn();
    assert!(!a.chat.busy && a.chat.started.is_none() && a.chat.meter.last.duration.is_some());
    assert_eq!(a.chat.outcome,Some(Change::Interrupted));
    assert!(!a.chat.steering());
    assert_eq!(a.draft.text(),"另一个问题");
    assert_eq!(a.chat.spare.len(),1);
    assert_eq!(a.chat.spare[0].0,"未确认的追加");
    drop(a);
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

#[test]
fn deep_collapsed_tool_stream_only_redraws_when_visible_data_changes() {
    use crate::operation::{Operation,State};
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,send,_)=Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    let op=|state|Event::Tool(Operation::local("tool","Bash","test".into(),state,"cmd",""));
    let chunk=|delta:&str|Event::ToolOutput {item:"tool".into(),delta:delta.into()};
    send.send(op(State::Running)).unwrap();
    assert!(a.poll(hwnd));
    for n in 0..32 { send.send(chunk(&format!("log {n}\n"))).unwrap(); }
    assert!(!a.poll(hwnd),"折叠的输出没有改变可见区域");
    a.chat.work.touch(Instant::now()-std::time::Duration::from_secs(3600));
    send.send(chunk("resumed\n")).unwrap();
    assert!(a.poll(hwnd),"恢复输出后要清除静默提示");
    assert!(a.chat.work.quiet(Instant::now()).is_none());
    a.chat.meter.tab=meter::Tab::Usage;
    send.send(chunk("visible\n")).unwrap();
    assert!(a.poll(hwnd),"用量面板要跟随输出更新");
    a.chat.meter.close();
    send.send(op(State::Passed)).unwrap();
    assert!(a.poll(hwnd));
    let output=a.reader.history.outputs.values().next().unwrap().load().unwrap();
    assert!(output.iter().any(|r|r.text=="log 31"));
    assert_eq!(output.last().unwrap().text,"visible");
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn streamed_test_summary_matches_the_completed_row_even_with_a_short_receipt() {
    use crate::{json::Json,operation::Operation};
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let (client,emit,_)=Client::local_queue();
    a.chat.client=Some(client);
    a.chat.busy=true;
    let item=|done|{
        let raw=if done { r#"{"type":"commandExecution","id":"cmd","command":"cargo test","status":"completed","exitCode":0,"aggregatedOutput":"short"}"# }
            else { r#"{"type":"commandExecution","id":"cmd","command":"cargo test","status":"inProgress"}"# };
        Event::Tool(Operation::new(Json::parse(raw).unwrap(),done).unwrap())
    };
    emit.send(item(false)).unwrap();
    for delta in ["test result: ok. ","3 passed; 0 failed;"] {
        emit.send(Event::ToolOutput { item:"cmd".into(),delta:delta.into() }).unwrap();
        a.poll(hwnd);
    }
    let index=a.reader.history.rows.len()-1;
    assert!(a.reader.history.outputs[&index].load().unwrap().last().unwrap().text.contains("3 passed"));
    emit.send(item(true)).unwrap();
    a.poll(hwnd);
    assert!(a.reader.history.rows[index].text.contains("通过 3 失败 0"));
    assert_eq!(a.chat.status,a.reader.history.rows[index].text);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn rollout_is_installed_only_after_both_read_and_confirmation() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    let temp=crate::config::TempDir(crate::config::temp_path());
    std::fs::create_dir_all(&temp.0).unwrap();
    let path=temp.0.join("saved.jsonl");
    a.chat.id="previous".into();
    a.draft.replace("保留草稿");
    for valid in [false,true] {
        if valid {
            std::fs::write(&path,r#"{"role":"user","content":"上次的问题"}
{"role":"assistant","content":"上次的答案"}"#).unwrap();
        }
        a.chat.client=Some(Client::local_rollout(path.clone()));
        a.chat.loading=true;
        a.poll_chat(1,false,0);
        assert!(a.chat.loading && a.chat.rollout.is_some());
        assert_eq!(a.chat.id,"previous");
        let start=Instant::now();
        while a.chat.loading && start.elapsed().as_secs()<5 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            a.poll(hwnd);
        }
        assert!(!a.chat.loading && a.chat.rollout.is_none());
        if !valid {
            assert_eq!(a.chat.id,"previous");
            assert_eq!(a.draft.text(),"保留草稿");
        }
    }
    assert_eq!(a.chat.id,"saved");
    assert_eq!(a.chat.path,path);
    assert_eq!(a.chat.meter.last.settings.model,"test-model");
    assert_eq!(a.chat.meter.last.settings.effort,"high");
    assert_eq!(a.reader.history.questions[0].1,"上次的问题");
    assert!(a.reader.history.rows.iter().any(|r|r.text=="上次的答案"));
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
        let op=history::operation::Operation::new(crate::json::Json::parse(&raw).unwrap(),true).unwrap();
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
    assert_eq!(receive().as_deref().map(crate::dispatch::original),Some("继续"));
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
    assert_eq!(receive().as_deref().map(crate::dispatch::original),Some("第一条排队"));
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

// 本机 Codex 规则里有放行规则时，审批模式不再拒发，照常发出，
// 并在顶栏与状态条提示「本机 Codex 规则已放行部分常规命令，高危 Git 仍由工作台逐条弹窗确认」。没有放行规则时不提示。
#[cfg(test)]
#[test]
fn ask_first_codex_sends_and_names_the_local_allow_rules() {
    let home=std::env::temp_dir().join(format!("deckline-review-rules-{}",std::process::id()));
    std::fs::create_dir_all(home.join("rules")).unwrap();
    let rule=home.join("rules").join("default.rules");
    std::fs::write(&rule,r#"prefix_rule(pattern=["git","status"], decision="allow")"#).unwrap();
    crate::codex::rules::HOME.set(Some(home.clone()));
    let hwnd=create().unwrap();
    let mut app=App::new(hwnd).unwrap();
    app.switch(true);
    let (client,_emit,receive)=Client::local_queue();
    app.chat.client=Some(client);
    app.chat.access=Permission::Review;
    app.draft.replace("检查一下");
    app.submit(hwnd);
    assert!(receive().is_some() && app.chat.busy,"有放行规则也照常发出");
    assert!(app.chat.status.contains("已放行部分常规命令") && app.chat.status.contains("高危 Git"),"{}",app.chat.status);
    assert!(app.header_info.as_ref().is_some_and(|(_,t)|t.contains("高危 Git")));
    crate::language::set(true);
    assert!(crate::codex::rules::review_notice(&app.directory).is_some_and(|n|n.contains("risky Git")));
    crate::language::set(false);
    std::fs::write(&rule,r#"prefix_rule(pattern=["git","status"], decision="prompt")"#).unwrap();
    assert!(crate::codex::rules::review_notice(&app.directory).is_none(),"没有放行规则时不提示");
    crate::codex::rules::HOME.set(None);
    drop(app);
    unsafe { DestroyWindow(hwnd).unwrap(); }
    let _=std::fs::remove_dir_all(&home);
}

#[cfg(test)]
thread_local! { pub(super) static OLD_HOST:std::cell::Cell<bool>=const { std::cell::Cell::new(false) }; }

/// 连到缺少新能力的旧 Host，或断线重连握手尚未就绪时的原因。新发、运行中追加、确认中断与自动续发都先过这一道，
/// 一律以本次已就绪连接确认的能力为准，不沿用上一次连接；旧任务的正常结束、审批与用户主动停止不经过这里。
pub(super) fn old_host()->Option<&'static str> {
    #[cfg(test)]
    { if RECONNECTING.get() { return Some(crate::language::tr("后台正在重新连接，草稿已保留，任务没有中断","The host is reconnecting. Draft kept, nothing was interrupted.")) }
      OLD_HOST.get().then(crate::bridge::legacy_hint) }
    #[cfg(not(test))]
    { crate::bridge::handshake().err() }
}

#[cfg(test)]
thread_local! { pub(super) static RECONNECTING:std::cell::Cell<bool>=const { std::cell::Cell::new(false) }; }

/// 合并两段顺便问草稿，空的不留分隔。
pub(super) fn join_btw(a:&str,b:&str)->String {
    match (a.trim().is_empty(),b.trim().is_empty()) {
        (true,_)=>b.to_string(),
        (_,true)=>a.to_string(),
        _=>format!("{}\n\n{b}",a.trim_end()),
    }
}
