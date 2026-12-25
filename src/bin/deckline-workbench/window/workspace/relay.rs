//! 工作台持有路线。模型只提供本步的回答，不能指定收件人或自行派单。
use super::*;
use crate::json::{Json,quote};
use crate::relay_text::Step;
mod menu;
mod parallel;
mod debate;
mod attention;
mod orders;
mod archive;
mod parked;
pub(super) use parked::{park,resume_parked,writing,disk,remember};
#[cfg_attr(test,allow(unused_imports))]
pub(in crate::window) use parked::start_id;
#[cfg(test)]
pub(super) use parked::desk_of;
pub(in crate::window) use archive::visit_history;
mod card;
pub(in crate::window) use card::Stamp;
pub(in crate::window) use attention::sync_request;
use parallel::Branch;
mod questions;
mod development;
pub(super) use questions::recovery::{waiting,recover};
pub(in crate::window) use menu::open;
pub(in crate::window) use menu::visit_peer;
pub(in crate::window::workspace) use menu::{Action,Row};
#[cfg(test)]
mod tests;
#[cfg(test)]
mod steer_tests;

// 计时器挂在发起栏，切换会话、隐藏项目和重新分屏都不会换掉这个窗口。
pub(in crate::window) const TIMER:usize=86;
type Shared=Rc<RefCell<Job>>;
type Check<T>=std::result::Result<T,&'static str>;
const RELAY_BROKE:&str="接力中断，后续未发送，请核对本步结果";
// 回传包含原任务、来源和多份原文，避免共用单条草稿的上限。
const MAX_REPLY:usize=128*1024;
const MAX_REPORT:usize=256*1024;
const LONG_REPLY:&str="回复超过 128 KB，未自动回传。请查看原文，选中部分内容再复制到草稿";
const EMPTY_REPLY:&str="最终回复为空，未发送给下一位";
fn blind()->&'static str { crate::language::tr("只读的 Claude 读不到项目外的文件。把要用的内容写进 task，或者不派给它","A read-only Claude can't read files outside the project. Put what it needs into task, or don't dispatch to it") }
use crate::relay_text::report_rule;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Address {
    number:u32,
    side:usize,
    pane:HWND,
    key:u64,
    turn:u64,
    agent:&'static str,
    mode:&'static str,
}

impl Address {
    // mode 存稳定权限值：切换界面语言后仍能对上原会话，权限真的变了才拒绝。
    fn at(a:&App,c:&chat::Chat)->Self { Self {number:c.number,side:a.side,pane:a.hwnd,key:c.key,turn:c.turn,agent:c.agent(),mode:c.mode_key()} }
    fn access(self)->Permission {
        match self.mode {
            "完整权限"=>Permission::Full,
            "改动前询问"=>Permission::Review,
            _=>Permission::Read,
        }
    }

    fn mode_label(self)->&'static str {
        use crate::language::tr;
        match self.mode { "只读"=>tr("只读","Read only"),"改动前询问"=>tr("改动前询问","Ask first"),"完整权限"=>tr("完整权限","Full access"),"临时"=>tr("临时","Temporary"),other=>other }
    }
    /// 编号在整棵工作树里不重复，会话搬到另一栏、两栏对调以后名字照旧。也用于模型收到的来源标记。
    fn seat(self)->String { format!("{} #{}",self.agent,self.number) }
    fn locate(self,a:&App)->Option<usize> {
        (0..=a.sessions.others.len()).find(|&i|Self::at(a,a.slot(i))==self)
    }
}

#[derive(Clone,Copy,PartialEq,Eq,Hash)]
enum State { Ready, Sent, Received, Parallel, Partial, Waiting(u64), Writing, Ended }

struct Job {
    scope:u64,
    task:changes::Task,
    token:u64,
    ended:u64,
    entry:Option<archive::Entry>,
    renewal:Option<String>,
    carry:Vec<(u64,String)>,
    ordered:bool,
    /// CLI 里的队长派的，答复交回 CLI，不发到聊天里。
    ask:bool,
    /// 队友在 CLI 里做，不在聊天里。派单时按设置定下，中途改设置不影响这一单。
    cli:bool,
    /// 派单时列出的项目外文件，队友这一单里可以读。
    files:Vec<String>,
    /// 派单时谁只能看。中途换人，换上来的那位也照这份限制。
    watch:u8,
    /// CLI 派的单里没答完的队友：具体原因，和已经写出来的正文。
    partial:[Option<(String,String)>;2],
    pending:[Option<(u64,&'static str)>;3],
    direct:bool,
    followup:bool,
    delivered:bool,
    parallel:Option<[Branch;2]>,
    /// 拉群讨论：两位并行着写，一轮一轮互相反驳。
    debate:Option<debate::Debate>,
    expanded:Option<Rc<(String,String)>>,
    id:String,
    people:Vec<Address>,
    step:Step,
    state:State,
    paused:bool,
    git_pause:Option<&'static str>,
    epoch:u64,
    since:Instant,
    begun:Instant,
    /// 派单时刻（Unix 毫秒）。随接力现场保存，重启恢复后延续真实总用时；旧记录没有时为 None，不伪报总时长。
    started:Option<u64>,
    warned:bool,
    /// 结束时还没实际交到发起会话的并行成员及其最终结果，等改写成员正文里的「尚未交接」。
    unsettled:Vec<(usize,chat::Retag)>,
    /// 并行成员真正交到发起会话的分支序号（0 起）。新建与已有会话共用这一份事实；None 只出现在旧现场。
    handed:Option<Vec<usize>>,
    question:String,
    answers:Vec<(String,String)>,
    questions:questions::Round,
    confirming:Option<questions::Confirmation>,
    development:Option<development::Development>,
    log:Vec<String>,
    failure:Option<&'static str>,
    loading:Option<Receiver<Option<History>>>,
    /// 用户在协作中留给发起人或后续执行人的补充，交接到对应一步时附在任务末尾。
    notes:Vec<Note>,
    /// 本次派单附上的用户补充。在对方确认接收前保留原文与写入者，
    /// 发送失败、长度或目录检查不通过而结束时退回写下它的会话；确认接收后才算送达。
    attached:Vec<Note>,
    /// attached 已随某一次派单被对方确认接收。
    attached_received:bool,
    /// 已发出的步数；extra 对应的派单序号，避免等待重试时重复取补充。
    sends:usize,
    prepared:Option<usize>,
    /// 用户确认「中断并改发」后，被中断的这一轮与要改发的调整。
    redirect:Option<(u64,u64,String,u64)>,
    /// 中断已生效、待改发给同一位执行人的调整原文。
    resend:Option<(String,u64)>,
    /// 本步已确认中断改发的次数。正文派单的投递凭据据此换成新的一次性凭据，
    /// 原凭据不复用、不删除；同一次改发重复点击或断线重放仍用同一凭据，Host 防重照常拒收。
    redo:Option<(Step,usize,u32)>,
    /// 协作结束时仍未送达的补充：(写下它的会话, 原文)，放回该会话的暂存草稿。
    returned:Vec<(u64,String)>,
    /// 手动并行时绑定给某一位并行成员的后续补充，随该成员自己的任务发出；对方确认接收前保留原文与写入者。
    branch_notes:[Vec<Note>;2],
    branch_received:[bool;2],
    /// 自动新建、首发前读不到准确默认档位的成员会话。照常发出、沿用服务端默认，协作卡片与详情注明「服务端默认」。
    defaults:Vec<u64>,
    /// 从「已归档」发起、自己不发第一步的会话，
    /// 等实际发第一步的会话 (第二项) 确认受理才回到活跃列表；拒收、失败时仍留在已归档里。
    release:Option<(Address,u64)>,
}

/// 协作期消息的接收对象。
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(in crate::window) enum Target { Owner, Current, Next }

impl Target {
    const ALL:[Self;3]=[Self::Owner,Self::Current,Self::Next];
    /// 中文和英文的叫法。
    fn names(self)->[&'static str;2] {
        match self { Self::Owner=>["发起人","Owner"],Self::Current=>["当前执行人","Current"],Self::Next=>["后续执行人","Next"] }
    }
    pub(in crate::window) fn label(self)->&'static str { self.names()[usize::from(crate::language::is_en())] }
    /// 极窄状态条上的简写。
    pub(in crate::window) fn short(self)->&'static str {
        use crate::language::tr;
        match self { Self::Owner=>tr("发起","Own"),Self::Current=>tr("当前","Cur"),Self::Next=>tr("后续","Next") }
    }
}

/// key 是选定接收对象时绑定的具体会话；交接时只附给这个会话，换了人就不附。
struct Note { to:Target, role:usize, key:u64, step:Step, sends:usize, from:u64, text:String }

impl Note {
    fn applies(&self,step:Step,key:u64,sends:usize)->bool {
        match self.to {
            Target::Owner=>step==Step::Report,
            // 只附给选定时绑定的那个会话；同一角色换了人就不附，留到结束时退回写入者。
            Target::Next=>step.role()==self.role && self.key==key && (sends>self.sends || step!=self.step),
            Target::Current=>false,
        }
    }

    fn section(&self)->String { debate::note_section(&self.text) }
}

/// 协作期接收对象对应的会话。step 是这位对象将要接收的任务步骤：当前执行人是本步，后续执行人是下一步，发起人是汇总。
/// 用户选定对象时连同会话与步骤一起记下，之后换人或换步都要重选，不按角色改投他人。
#[derive(Clone,Debug)]
pub(in crate::window) struct Seat { pub key:u64, pub turn:u64, pub pane:HWND, pub agent:&'static str, pub label:String, pub step:Step }

impl Job {
    fn new(id:String,people:Vec<Address>,question:String)->Self {
        let scope=people.first().and_then(|a|owner(a.pane)).map_or(0,|(d,_)|crate::guard::Scope::stamp(crate::projects::real(&d.dir)));
        Self { scope,task:Default::default(),token:next_key(),id,people,question,ended:0,entry:None,renewal:None,carry:Vec::new(),pending:[None;3],direct:false,ordered:false,ask:false,cli:sidebar::mates_in_cli(false),files:Vec::new(),watch:0,partial:[None,None],followup:false,delivered:false,parallel:None,debate:None,expanded:None,development:None,step:Step::Plan,state:State::Ready,paused:false,git_pause:None,epoch:POWER_EPOCH.get(),
            since:Instant::now(),begun:Instant::now(),started:Some(now_ms()),warned:false,unsettled:Vec::new(),handed:None,answers:Vec::new(),log:Vec::new(),failure:None,questions:Default::default(),confirming:None,loading:None,
            notes:Vec::new(),attached:Vec::new(),attached_received:false,sends:0,prepared:None,redirect:None,resend:None,redo:None,returned:Vec::new(),branch_notes:Default::default(),branch_received:[false;2],defaults:Vec::new(),release:None }
    }

    fn current(&self)->Address { self.people[self.step.role()] }

    fn stages(&self)->Option<(usize,usize)> {
        // 讨论按轮算，轮次已经写在状态里。
        if self.state==State::Ended || self.debating() { return None }
        if self.chain() { return Some((match self.step { Step::Work=>1,Step::Review=>2,_=>3 },3)) }
        if self.followup { return Some((if self.step==Step::Work { 1 } else { 2 },2)) }
        let total=if self.parallel.is_some() { 3 } else { self.people.len()+1 };
        let current=match self.resumable() {
            Step::Plan=>1,Step::Work=>2,Step::Review|Step::Revise=>3,Step::Report=>total,Step::Clarify=>return None,
        };
        Some((current,total))
    }

    fn stage(&self)->&'static str {
        use crate::language::tr;
        if self.direct { return self.display_action() }
        match self.step {
            Step::Clarify=>tr("发起人答疑","Owner clarification"),
            Step::Revise if self.development.is_some()=>tr("退回修改","Revision"),
            Step::Revise=>tr("退回补查","Recheck"),
            Step::Review=>tr("3/4 复核","3/4 Review"),
            Step::Plan if self.people.len()==3=>tr("1/4 分析","1/4 Analysis"),
            Step::Work if self.people.len()==3=>tr("2/4 执行","2/4 Execution"),
            Step::Report if self.people.len()==3=>tr("4/4 汇总","4/4 Summary"),
            Step::Plan=>tr("1/3 分析","1/3 Analysis"),
            Step::Work=>tr("2/3 执行","2/3 Execution"),
            Step::Report=>tr("3/3 汇总","3/3 Summary"),
        }
    }

    fn action_name(&self)->&'static str {
        if self.state==State::Partial { return "待核对" }
        if self.state==State::Parallel { return "并行中" }
        if !self.direct { return self.step.title() }
        if self.followup && self.step==Step::Work { return "追问中" }
        match self.step {
            Step::Plan=>"发起中",Step::Report=>"回传中",
            Step::Work if self.chain()=>"第 1/2 步",
            Step::Review if self.chain()=>"第 2/2 步",
            Step::Work if self.people.len()==3=>"第 2 步",Step::Review=>"第 3 步",_=>"协作中",
        }
    }

    fn chain(&self)->bool { self.ordered && self.parallel.is_none() && self.people.len()==3 }

    // 暂停原因按稳定的中文原句记入状态和过程日志，显示时再按当前语言翻译，中途切换语言也能跟上。
    fn pause_after_git(&mut self,result:crate::guard::Decision) {
        use crate::guard::Decision;
        let reason=match result {
            Decision::Denied=>"第 1 步 Git 操作被拒绝，已暂停交给下一步",
            Decision::TimedOut=>"第 1 步 Git 确认超时，已暂停交给下一步",
            Decision::Changed=>"Git 目标已变化，已暂停交给下一步",
            Decision::WindowFailed=>"第 1 步 Git 弹窗创建失败，已暂停交给下一步",
            Decision::Approved=>return,
        };
        self.paused=true;
        self.git_pause=Some(reason);
        self.log.push(reason.into());
    }

    fn status(&self)->String {
        use crate::language::tr;
        if let Some(reason)=self.git_pause { return shown(reason).into() }
        if let Some(item)=self.attention() { return item.text() }
        if let Some(status)=self.parallel_status() { return status }
        let action=self.display_action();
        let state=if !self.awake() { tr("后续已暂停","Next steps paused") } else if self.confirming.is_some() { tr("正在保存回答","Saving answer") }
        else if self.warned { tr("等待响应","Waiting for response") } else { match self.state {
            State::Parallel|State::Partial=>action,
            State::Ready=>tr("待发送","Ready to send"),State::Sent=>tr("待接收","Awaiting receipt"),
            State::Received=>tr("已接收","Received"),State::Ended=>tr("已结束","Ended"),
            State::Waiting(_)=>self.wait_label(),State::Writing=>tr("正在写入","Writing"),
        }};
        format!("{} · {action} · {state}",self.current().seat())
    }

    fn summary(&self)->String {
        format!("{} · {}",self.id,self.status())
    }

    fn message(&self,display:bool)->String { self.compose(display,"") }

    /// duty 是收件人在设置页「团队」里的职责，只写进真正发出去的那一份。
    fn compose(&self,display:bool,duty:&str)->String {
        let mut text=self.body(display,duty);
        // 直接协作的补充已插在工作台固定尾文之前，其余格式附在末尾。
        if !self.direct { text.push_str(&self.extra()); }
        text
    }

    /// 本步附上的用户补充原文。
    fn extra(&self)->String {
        self.attached.iter().map(Note::section).collect()
    }

    /// 这一步该带上的用户补充。发起人的补充在汇总那一步，后续执行人的补充在预计的下一步。
    fn attach_notes(&mut self) {
        if self.prepared==Some(self.sends) { return }
        self.prepared=Some(self.sends);
        let (role,step,sends)=(self.step.role(),self.step,self.sends);
        let key=self.people[role].key;
        let (now,later):(Vec<_>,Vec<_>)=std::mem::take(&mut self.notes).into_iter().partition(|n|n.applies(step,key,sends));
        self.notes=later;
        // 上一次附上但尚未确认接收的补充仍在 attached 里，不会丢；已确认接收的这时才清掉。
        if std::mem::take(&mut self.attached_received) { self.attached.clear(); }
        self.attached.extend(now);
    }

    /// 发给第 i 位并行成员之前，把绑定给这位成员的后续补充换到 attached，
    /// 返回换下来的原 attached，发完后用 `restore_branch` 换回。补充只附给选定时绑定的那个会话，不附给另一位。
    fn prepare_branch(&mut self,i:usize)->Vec<Note> {
        let key=self.people[i+1].key;
        let (mine,rest):(Vec<_>,Vec<_>)=std::mem::take(&mut self.notes).into_iter().partition(|n|n.to==Target::Next && n.key==key);
        self.notes=rest;
        self.branch_notes[i].extend(mine);
        std::mem::replace(&mut self.attached,std::mem::take(&mut self.branch_notes[i]))
    }
    fn restore_branch(&mut self,i:usize,attached:Vec<Note>) {
        self.branch_notes[i]=std::mem::replace(&mut self.attached,attached);
    }

    /// 预计的下一步由谁接手。汇总、答疑或并行之后都回到发起人。
    fn next_role(&self)->Option<usize> { self.next_step().map(Step::role) }

    /// 预计的下一步任务。
    fn next_step(&self)->Option<Step> {
        if matches!(self.state,State::Parallel|State::Partial|State::Ended) { return Some(Step::Report) }
        Some(match self.step {
            Step::Plan=>Step::Work,
            Step::Work if self.people.len()==3=>Step::Review,
            Step::Work|Step::Review|Step::Revise=>Step::Report,
            Step::Report|Step::Clarify=>return None,
        })
    }

    fn body(&self,display:bool,duty:&str)->String {
        if self.direct {
            let prompt=self.expanded.as_ref().map_or(&self.question,|s|if display { &s.1 } else { &s.0 });
            let turn=self.debate_turn();
            let mut text=turn.as_ref().map_or_else(||prompt.clone(),|t|t.0.clone());
            // 回到原会话时只附上其他人的答复。
            let skip=usize::from(self.step==Step::Report && !self.followup && !self.ordered);
            let halves=self.step==Step::Report && self.partial.iter().flatten().any(|p|!p.1.is_empty());
            if self.step==Step::Report && self.parallel.is_some() && self.answers.len()==skip+1 && !halves {
                text.push_str(parallel::partial_notice());
            }
            for (seat,reply) in turn.as_ref().map_or(&self.answers,|t|&t.1).iter().skip(skip) { append_reply(&mut text,seat,reply); }
            if halves { text.push_str(&self.gaps()); }
            text.push_str(&self.debate_extra());
            // 用户补充放在工作台固定尾文之前，尾文仍在末尾，重开历史时照样能识别并折叠。
            text.push_str(&self.extra());
            // 职责只给队友。发起人汇总和自己先跑的那一轮不加，队长的分工说明里已经有了。
            if !display && self.debate.is_some() { text.push_str(&self.debate_rule(duty)); }
            else if !display && !matches!(self.step,Step::Plan|Step::Report) { text.push_str(duty); }
            if self.ordered && !display {
                if self.chain() && self.step==Step::Work {
                    let next=self.people[2];
                    text+=&crate::relay_text::chain_first(next.agent,next.number);
                } else if self.chain() && self.step==Step::Review {
                    text+=crate::relay_text::chain_last();
                } else { text.push_str(if self.step==Step::Report { report_rule() } else { crate::relay_text::single_hop() }); }
            } else if !display && self.step==Step::Report {
                // 菜单发起的协作送回汇总时同样附上简洁排版引导。
                text.push_str(report_rule());
            } else if !display && self.step!=Step::Plan {
                // 手动协作的成员任务带上协作编号，原始记录重开时按同一任务轮次对齐，不被当作普通提问展开。
                text.push_str(&crate::relay_text::member_task(&self.id));
            }
            return text
        }
        if let Some(dev)=&self.development { return dev.message(self,display) }
        let mut text=if display { self.question.clone() } else { self.step.prompt(&self.id,&self.question) };
        for (label,answer) in &self.answers {
            text.push_str(&format!("\n\n〔{label}〕\n{answer}"));
        }
        if display { return self.step.summary(&self.id,&text) }
        self.instructions(&mut text);
        text
    }

    fn sent(&mut self,turn:u64) {
        self.sends+=1;
        // 这里只说明改发进了本地队列，Host 还可能异步拒收。改发原文、写入者与本次投递凭据
        // 保留到对方确认接收或本轮正常回复；拒收或失联时由 end() 原样退回写入者，不自动再投。
        self.people[self.step.role()].turn=turn;
        self.state=State::Sent;
        self.since=Instant::now();
        self.warned=false;
        let addr=self.current();
        self.log.push(format!("{} {} · 已发出，等待接收",self.action_name(),addr.seat()));
    }

    fn accept(&mut self,key:u64,turn:u64) {
        if let Some(branch)=self.branch_mut(key,turn) {
            branch.accept();
            // 这位并行成员确认接收，随它的任务附上的补充才算送达。
            if let Some(i)=self.people[1..].iter().position(|a|(a.key,a.turn)==(key,turn)) { self.branch_received[i]=true; }
            return
        }
        let a=self.current();
        if self.state!=State::Sent || (a.key,a.turn)!=(key,turn) { return }
        self.state=State::Received;
        // 改发已被对方确认接收，原文不再需要退回。迟到的旧轮回执对不上本轮 (key,turn)，到不了这里。
        self.resend=None;
        // 对方确认接收后，随本步附上的补充才算送达。
        self.attached_received=true;
        self.since=Instant::now();
        self.warned=false;
        *self.log.last_mut().unwrap()=format!("{} {} · 已接收，处理中",self.action_name(),a.seat());
        // 汇总的真实接收凭据到了，才登记并行成员已交接。
        self.hand_over();
    }

    fn end(&mut self,reason:&str) {
        if self.ask && !self.delivered { self.hand_broken(reason); }
        self.pending=[None;3];
        // 没来得及交接的补充不丢：放回写下它的会话。
        for n in std::mem::take(&mut self.notes) { self.returned.push((n.from,n.text)); }
        // 已附上但对方还没确认接收的补充，同样按写入者退回。
        let attached=std::mem::take(&mut self.attached);
        if !std::mem::take(&mut self.attached_received) { for n in attached { self.returned.push((n.from,n.text)); } }
        if let Some((_,_,text,from))=self.redirect.take() { self.returned.push((from,text)); }
        if let Some((text,from))=self.resend.take() { self.returned.push((from,text)); }
        // 手动并行成员没确认接收的补充，同样按写入者退回。
        for (i,notes) in std::mem::take(&mut self.branch_notes).into_iter().enumerate() {
            if !self.branch_received[i] { for n in notes { self.returned.push((n.from,n.text)); } }
        }
        self.state=State::Ended;
        self.task.finish();
        if self.direct && self.parallel.is_some() {
            let rest=(1..self.people.len()).filter_map(|i|match self.held(i)? {
                "未选中"=>Some((i,chat::Retag::Unselected)),
                "未交接"=>Some((i,chat::Retag::NotHanded)),
                _=>None,
            }).collect::<Vec<_>>();
            // 已在接收凭据时排队的「已交接」保留，其余成员按最终结果补上。
            self.unsettled.retain(|(i,_)|!rest.iter().any(|(n,_)|n==i));
            self.unsettled.extend(rest);
        }
        if !self.ordered && let Some(pair)=&mut self.parallel { for branch in pair { branch.release(); } }
        self.ended=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        if let Some(entry)=&self.entry {
            let mut record=entry.borrow_mut();
            record.delivered=self.delivered;
            record.ended=self.ended;
        }
        self.paused=false;
        self.git_pause=None;
        self.warned=false;
        if let Some(dev)=&self.development {
            self.log.push(format!("修改范围 {}",dev.target.name()));
        }
        self.log.push(reason.into());
        if !self.ordered { self.answers.clear(); }
        self.questions=Default::default();
        self.confirming=None;
        self.development=None;
        self.loading=None;
        self.question.clear();
        self.expanded=None;
    }

    fn finish_turn(&mut self,key:u64,turn:u64,done:bool,ok:bool,reply:Option<&str>,blocked:Option<crate::guard::Decision>)->bool {
        let pause=blocked.filter(|&result|result!=crate::guard::Decision::Approved && done && self.chain() && self.step==Step::Work
            && (self.current().key,self.current().turn)==(key,turn));
        let reply=if let Some(result)=pause {
            // 正常结束却没有正文时，继续后也要带上守卫的真实结果。
            Some(reply.filter(|s|!s.trim().is_empty()).unwrap_or_else(||result.reason()))
        } else { reply.filter(|s|done && (ok || s.trim().is_empty())) };
        let advance=self.finish(key,turn,ok || pause.is_some(),reply);
        if advance && let Some(result)=pause { self.pause_after_git(result); }
        advance
    }

    // 只有对应轮次的最终答复能推进一次。流程只允许固定复核者提出一次补查。
    fn finish(&mut self,key:u64,turn:u64,success:bool,reply:Option<&str>)->bool {
        if let Some(i)=self.people.iter().position(|p|(p.key,p.turn)==(key,turn)) {
            self.pending[i]=None;
            let expected=matches!(self.branch(key),Some(Branch::Pending {..})) ||
                matches!(self.state,State::Sent|State::Received) && self.step.role()==i;
            if expected && success && let (Some(entry),Some(text))=(&self.entry,reply) {
                if i>0 { entry.borrow_mut().answers[i-1].text=text.into(); }
                else if self.step==Step::Report { entry.borrow_mut().summary=text.into(); }
            }
        }
        if let Some(branch)=self.branch_mut(key,turn) { return branch.finish(success,reply) }
        let addr=self.current();
        if !matches!(self.state,State::Sent|State::Received) || (addr.key,addr.turn)!=(key,turn) { return false }
        // 本轮正常回复即说明改发已被接收，不再退回，也不会带到下一步。
        if success { self.resend=None; }
        // 仅完整结束的复核轮可报告失败。忽略模型给出的通过标记，断线和停止仍然中止。
        if !success && self.step==Step::Review && self.development.is_some() && reply.is_some_and(|s|!s.trim().is_empty()) {
            return self.incomplete_review("文件已改，复核未完成，请检查失败或被拒绝的操作")
        }
        let reason=match reply {
            Some(text) if text.trim().is_empty()=>Some(EMPTY_REPLY),
            _ if !success=>Some(RELAY_BROKE),
            None=>Some(EMPTY_REPLY),
            Some(text) if self.step!=Step::Report && text.len()>MAX_REPLY=>{
                if self.ordered { self.answers.push((addr.seat(),text.into())); self.keep_reason(key); }
                Some(LONG_REPLY)
            }
            _=>None,
        };
        if let Some(reason)=reason {
            *self.log.last_mut().unwrap()=format!("{} {} · 未交付",self.action_name(),addr.seat());
            self.failure=Some(reason);
            self.end(reason);
            return false
        }
        let reply=reply.unwrap();
        self.warned=false;
        if self.direct {
            *self.log.last_mut().unwrap()=format!("{} · 已回复",addr.seat());
            if self.step==Step::Report {
                self.delivered=true;
                // 没收到 Running 就已正常回复时，回复本身就是接收凭据。
                self.hand_over();
                self.end("回复已送回原会话");
                return false
            }
            self.answers.push((addr.seat(),reply.into()));
            self.step=match self.step {
                Step::Plan=>Step::Work,
                Step::Work if self.people.len()==3=>Step::Review,
                _=>Step::Report,
            };
            self.state=if self.parallel.is_some() { State::Parallel } else { State::Ready };
            return true
        }
        if let Some(advance)=self.handle_question(reply) { return advance }
        if let Some(advance)=self.development_reply(reply) { return advance }
        *self.log.last_mut().unwrap()=format!("{} {} · 已回复",self.step.title(),addr.seat());
        let next=match self.step {
            Step::Plan=>Step::Work,
            Step::Work if self.people.len()==3=>Step::Review,
            Step::Review if reply.lines().next().is_some_and(|s|s.trim()=="RECHECK")=>Step::Revise,
            Step::Review|Step::Revise|Step::Work=>Step::Report,
            Step::Report=>{ self.end("已回到发起会话，汇总已交付"); return false }
            Step::Clarify=>unreachable!("答疑由 handle_question 处理"),
        };
        self.answers.push((format!("{} · {}",addr.agent,self.step.display_title()),reply.into()));
        self.step=next;
        self.state=State::Ready;
        self.warned=false;
        true
    }

    /// 过程记录，按中文写下，显示时由 `menu::display_log` 按界面语言译。没结束的，末尾那行是此刻的状态。
    fn lines(&self)->Vec<String> {
        let owner=self.people[0].seat();
        let mut rows=if self.direct {
            let order=self.people[1..].iter().map(|a|a.seat()).collect::<Vec<_>>().join(if self.parallel.is_some() { " + " } else { " → " });
            vec![format!("协作 {} {owner} 发起",self.id),format!("{order} → 原会话")]
        } else {
            let mut route=vec![route(&self.id,&owner,&self.people[1].seat(),false)];
            if let Some(third)=self.people.get(2) { route.push(format!("独立复核 {}",third.seat())); }
            route
        };
        if let Some(dev)=&self.development { rows.push(format!("修改范围 {}",dev.target.name())); }
        rows.extend(self.log.iter().cloned());
        for n in &self.notes {
            let first=n.text.lines().next().unwrap_or("").chars().take(40).collect::<String>();
            rows.push(format!("稍后发送 · {} · {first}",n.to.names()[0]));
        }
        for n in self.attached.iter().filter(|_|!self.attached_received) {
            let first=n.text.lines().next().unwrap_or("").chars().take(40).collect::<String>();
            rows.push(format!("已附上，待对方接收 · {} · {first}",n.to.names()[0]));
        }
        for (i,notes) in self.branch_notes.iter().enumerate().filter(|(i,_)|!self.branch_received[*i]) {
            for n in notes {
                let first=n.text.lines().next().unwrap_or("").chars().take(40).collect::<String>();
                rows.push(format!("已附上，待对方接收 · {} · {first}",self.people[i+1].seat()));
            }
        }
        if self.state!=State::Ended { rows.push(self.summary()); }
        rows
    }

    fn awake(&self)->bool { self.epoch==POWER_EPOCH.get() && !self.paused }
}

/// 工作台自产的原因与状态按当前语言显示；没有对应译文的保持原样。
pub(in crate::window) fn shown(reason:&'static str)->&'static str {
    if crate::language::is_en() { menu::english_reason(reason).unwrap_or(reason) } else { reason }
}

fn now_ms()->u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn route(id:&str,owner:&str,worker:&str,review:bool)->String {
    let last=if review { " · Claude 复核" } else { "" };
    format!("任务 {id} {owner} 发起 · {worker} 执行{last}")
}

#[cfg(test)]
pub(super) fn sample_progress(left:Pane,right:Pane) {
    let origin=right.inspect(|a|Address::at(a,&a.chat));
    let people=left.inspect(|a|vec![origin,Address::at(a,a.slot(1)),Address::at(a,a.slot(0))]);
    let mut j=Job::new("B18".into(),people,"复查异步回包与子代理状态".into());
    j.state=State::Parallel;
    j.parallel=Some([Branch::Done("已核对".into()),Branch::Pending { since:Instant::now(),accepted:true,warned:false }]);
    let job=Rc::new(RefCell::new(j));
    right.inspect(|a|{
        a.chat.relay.track(&job);
        a.chat.relay.bind(&job,"发起");
        a.chat.relay.history.last().unwrap().borrow_mut().answers[0].text="已核对".into();
    });
    left.inspect(|a|{
        for i in 0..2 {
            let c=a.slot_mut(i);
            c.relay.bind(&job,"协作");
            c.relay.dedicated=true;
            c.relay.latest="B18".into();
        }
    });
}

#[derive(Default)]
pub(in crate::window) struct Ticket {
    dispatch:orders::Dispatch,
    job:Option<Shared>,
    dedicated:bool,
    latest:String,
    ended:u64,
    followups:u8,
    history:Vec<archive::Entry>,
    past:Vec<String>,
    /// 标签上的名字：这条会话在协作里做什么、任务的第一行。中文和英文各一份，存档只记中文那份。
    title:[String;2],
}

/// 会话在协作里做什么。
const DUTIES:[[&str;2];6]=[["协作","Team"],["发起","Owner"],["执行","Worker"],["复核","Reviewer"],["追问","Follow-up"],["派单","Task"]];

fn titles(title:&str)->[String;2] {
    title.split_once(" · ").and_then(|(duty,task)|DUTIES.iter().find(|d|d.contains(&duty)).map(|d|d.map(|d|format!("{d} · {task}"))))
        .unwrap_or_else(||[title.into(),title.into()])
}

impl Ticket {
    fn bind(&mut self,job:&Shared,role:&str) {
        self.dedicated=false;
        // 任务书常用 Markdown 起头，标题里不带那些记号，单子里好认。
        let first=job.borrow().question.trim().lines().next().unwrap_or("").trim_start_matches(['#',' ']).replace("**","").replace('`',"");
        self.title=titles(&format!("{role} · {}",first.chars().take(50).collect::<String>()));
        self.job=Some(job.clone());
        self.past.clear();
    }

    pub(in crate::window) fn title(&self)->Option<&str> {
        Some(self.title[usize::from(crate::language::is_en())].as_str()).filter(|t|!t.is_empty())
    }
    pub(in crate::window) fn keep(&mut self) { self.dedicated=false; self.latest.clear(); self.followups=0; }
    pub(in crate::window) fn worker(&self,key:u64)->bool {
        self.job.as_ref().is_some_and(|job|job.try_borrow().is_ok_and(|j|j.people[0].key!=key && (j.state!=State::Ended || self.dedicated)))
    }
    pub(in crate::window) fn manual(&mut self) { self.keep(); self.title=Default::default(); }
    /// 测试用：把会话标成已完成的后台协作会话。
    #[cfg(test)]
    pub(in crate::window) fn finished_background(&mut self) { self.dedicated=true; self.latest="T0000001".into(); }
    /// 测试用：发起过协作、留有协作记录的普通会话。
    #[cfg(test)]
    pub(in crate::window) fn finished_owner(&mut self) { self.past=vec!["协作 T0000001 已完成".into()]; }

    pub(in crate::window) fn phase(&self,key:u64)->Option<&'static str> {
        let job=self.job.as_ref()?.borrow();
        if job.state==State::Ended { return None }
        if let Some(branch)=job.branch(key) { return Some(branch.display_label()) }
        use crate::language::tr;
        Some(if !job.awake() { tr("接力暂停","Relay paused") } else if job.warned { tr("等待响应","Waiting for response") } else {
            match job.state { State::Sent=>tr("待接收","Awaiting receipt"),State::Received=>tr("已接收","Received"),State::Waiting(_)=>job.wait_label(),State::Writing=>tr("正在写入","Writing"),_=>tr("待发送","Ready to send") }
        })
    }

    pub(super) fn progress(&self,key:u64)->&'static str {
        use crate::language::tr;
        let waiting=tr("等待接力","Waiting its turn");
        let Some(shared)=self.job.as_ref() else { return waiting };
        let job=shared.borrow();
        if let Some(branch)=job.branch(key) { return branch.display_label() }
        if !job.awake() { return tr("接力暂停","Relay paused") }
        if job.state==State::Writing { return tr("正在写入","Writing") }
        if job.direct && key!=job.current().key {
            if job.people[0].key==key { return tr("等回复","Awaiting reply") }
            if job.step==Step::Report || job.step==Step::Review && job.people[1].key==key { return tr("已回复","Replied") }
            return waiting
        }
        if job.warned { return tr("等待响应","Waiting for response") }
        job.stage()
    }

    /// 本会话是进行中协作的第几位执行人（从 1 起）与执行人总数，用于正文的「第 N/M 步已交接」。
    pub(in crate::window) fn handoff_position(&self,key:u64)->Option<(usize,usize)> {
        let j=self.job.as_ref()?.borrow();
        if j.state==State::Ended || !j.direct || j.people[0].key==key { return None }
        let step=j.people.iter().skip(1).position(|p|p.key==key)?+1;
        Some((step,j.people.len()-1))
    }

    pub(in crate::window) fn final_step(&self,key:u64)->bool {
        self.job.as_ref().is_some_and(|job|{
            let j=job.borrow();
            j.state!=State::Ended && j.step==Step::Report && j.people[0].key==key
        })
    }

    /// 发起会话正在跑汇总轮。
    pub(in crate::window) fn reporting(&self,key:u64)->bool {
        self.final_step(key) && self.job.as_ref().is_some_and(|job|job.borrow().direct)
    }

    /// 整个协作已交付时，从派单到汇总结束的总用时（秒）。旧记录恢复、无法还原开始时间时为 Some(None)。
    pub(in crate::window) fn delivered_total(&self)->Option<Option<f32>> {
        let j=self.job.as_ref()?.borrow();
        (j.state==State::Ended && j.delivered).then(||j.started.map(|_|j.begun.elapsed().as_secs_f32()))
    }

    /// 本会话是已结束且未交付的协作成员，这一轮正是派给它的任务：取消后续或失败之后迟到的回复。
    pub(in crate::window) fn late_member(&self,key:u64,turn:u64)->bool {
        self.job.as_ref().and_then(|j|j.try_borrow().ok()).is_some_and(|j|j.direct && j.state==State::Ended && !j.delivered && j.people.iter().skip(1).any(|p|p.key==key && p.turn==turn))
    }

    /// 本会话这一轮仍在等回复且已超时提醒，桌面延迟通知到期时据此核对是否仍然有效。
    /// 并行成员按各自分支的会话与轮次核对；串行按当前接收人与整项任务的等待标志核对。
    pub(in crate::window) fn overdue(&self,key:u64,turn:u64)->bool {
        let Some(j)=self.job.as_ref().and_then(|j|j.try_borrow().ok()) else { return false };
        if j.state==State::Ended { return false }
        if j.state==State::Parallel && let Some(i)=j.people.iter().skip(1).position(|p|(p.key,p.turn)==(key,turn)) {
            return matches!(j.parallel.as_ref().map(|pair|&pair[i]),Some(Branch::Pending { warned:true,.. }))
        }
        j.warned && (j.current().key,j.current().turn)==(key,turn) && matches!(j.state,State::Sent|State::Received)
    }

    /// 下游这一步没有交接成功的原因：并行分支超过 128 KB、合并后超限待选择或分支未交付。
    pub(in crate::window) fn undelivered(&self,key:u64)->Option<&'static str> {
        let j=self.job.as_ref()?.try_borrow().ok()?;
        match j.branch(key)? {
            Branch::Done(text) if text.len()>MAX_REPLY=>Some(LONG_REPLY),
            Branch::Failed(reason)=>Some(reason),
            Branch::Done(_) if j.state==State::Partial=>Some(j.decision_hint()),
            _=>None,
        }
    }

    /// 这位队友在这一单里可以读的项目外文件。
    pub(in crate::window) fn files(&self,key:u64)->Vec<String> {
        self.job.as_ref().map(|j|j.borrow()).filter(|j|j.state!=State::Ended && j.people[1..].iter().any(|p|p.key==key)).map_or_else(Vec::new,|j|j.files.clone())
    }
    pub(in crate::window) fn task(&self)->Option<changes::Task> {
        let j=self.job.as_ref()?.borrow();
        (j.state!=State::Ended).then(||j.task.clone())
    }

    pub(in crate::window) fn live(&self)->bool {
        self.job.as_ref().is_some_and(|j|j.borrow().state!=State::Ended)
    }

    /// 这条会话派出去的活还在做。暂停的和等用户决定的不算。
    pub(in crate::window) fn underway(&self,owner:u64)->bool {
        self.job.as_ref().is_some_and(|job|{
            let j=job.borrow();
            j.people[0].key==owner && j.awake() && !matches!(j.state,State::Partial|State::Ended)
        })
    }

    /// 协作期某个接收对象对应的会话。Err 为不可选的原因，界面据此隐藏或提示。
    pub(in crate::window) fn seat(&self,viewer:u64,target:Target)->std::result::Result<Seat,&'static str> {
        use crate::language::tr;
        let j=self.job.as_ref().filter(|_|self.live()).ok_or(tr("协作已结束","The team task has ended"))?.try_borrow().map_err(|_|tr("协作状态正在更新，请稍后再试","Team task is updating. Try again."))?;
        let pick=|a:Address,step:Step|Seat { key:a.key,turn:a.turn,pane:a.pane,agent:a.agent,label:a.seat(),step };
        match target {
            Target::Owner=>Ok(pick(j.people[0],Step::Report)),
            Target::Current=>{
                if j.parallel.is_some() && matches!(j.state,State::Parallel|State::Partial) {
                    // 并行时「当前执行人」只能是正在看的这位成员自己。
                    let i=j.people.iter().skip(1).position(|p|p.key==viewer).ok_or(tr("两位成员并行执行中，请到对应成员的会话里调整","Two members run in parallel. Adjust from that member's chat."))?;
                    return Ok(pick(j.people[i+1],j.step))
                }
                let a=j.current();
                if a.key==j.people[0].key { return Err(tr("当前由发起人执行，请选发起人","The owner is running this step. Pick Owner.")) }
                Ok(pick(a,j.step))
            }
            Target::Next=>match j.next_step().map(|s|(s,s.role())) {
                Some((s,r)) if r!=0 && r<j.people.len() && j.people[r].key!=j.people[0].key=>Ok(pick(j.people[r],s)),
                _=>Err(tr("没有后续执行人，下一步回到发起人；可选发起人稍后发送","No next member. The next step returns to the owner; send to Owner later.")),
            },
        }
    }

    /// 留给发起人或后续执行人的补充。返回接收席位。
    /// bound 是用户选定对象时记下的；与现在对不上就不排入，保留文字请用户重选。
    pub(in crate::window) fn queue_note(&self,viewer:u64,target:Target,text:String,bound:Option<(u64,Step)>)->std::result::Result<String,&'static str> {
        let seat=self.seat(viewer,target)?;
        if bound.is_some_and(|b|b!=(seat.key,seat.step)) {
            return Err(crate::language::tr("原选的接收对象已换人或换步，草稿已保留，请点「发给」重新选择","The chosen recipient changed (another member or step). Draft kept; pick again with To."))
        }
        if target==Target::Current { return Err(crate::language::tr("当前执行人本步结束后即交接，稍后的补充请发给后续执行人或发起人","The current member hands off after this step. Send later notes to Next or Owner.")) }
        let job=self.job.as_ref().unwrap();
        let mut j=job.borrow_mut();
        // 已进入汇总：这一次汇总已发出或正在准备，之后没有下一次送达发起人的机会，不排入。
        if target==Target::Owner && !owner_later(&j) {
            return Err(crate::language::tr("已进入汇总，发起人没有下一次接收机会；请直接在发起会话里补充","The summary has started; the owner has no later delivery. Add it in the owner's chat directly."))
        }
        let role=if target==Target::Owner { 0 } else { j.next_role().unwrap_or(0) };
        let note=Note { to:target,role,key:seat.key,step:j.step,sends:j.sends,from:viewer,text };
        j.notes.push(note);
        drop(j);
        repaint(job);
        Ok(seat.label)
    }

    /// 发起人是否还有一次「汇总时」的接收机会。
    pub(in crate::window) fn owner_later(&self)->bool {
        self.job.as_ref().filter(|_|self.live()).and_then(|j|j.try_borrow().ok()).is_some_and(|j|owner_later(&j))
    }

    /// 两位成员正在并行执行。
    pub(in crate::window) fn parallel_now(&self)->bool {
        self.job.as_ref().filter(|_|self.live()).and_then(|j|j.try_borrow().ok())
            .is_some_and(|j|j.parallel.is_some() && matches!(j.state,State::Parallel|State::Partial))
    }

    /// 尚未交接的协作期补充条数。
    pub(in crate::window) fn notes(&self)->usize {
        self.job.as_ref().and_then(|j|j.try_borrow().ok()).map_or(0,|j|j.notes.len())
    }

    /// 登记一次「中断并改发」。只认当前执行这一步的会话和轮次，并行分支不支持。
    /// 改发正文超过 64 KB 时在中断前就拒绝，不先停掉对方。
    pub(in crate::window) fn redirect(&self,key:u64,turn:u64,text:String,from:u64)->Check<()> {
        use crate::language::tr;
        let changed=tr("协作状态已变化，未中断，草稿已保留","Team task changed. Nothing interrupted. Draft kept.");
        let Some(job)=self.job.as_ref().filter(|_|self.live()) else { return Err(changed) };
        let mut j=job.borrow_mut();
        if j.parallel.is_some() && matches!(j.state,State::Parallel|State::Partial) || j.redirect.is_some() || j.resend.is_some() { return Err(changed) }
        if !matches!(j.state,State::Sent|State::Received) || (j.current().key,j.current().turn)!=(key,turn) { return Err(changed) }
        if resend_text(&text).len()>chat::MAX_HANDOFF { return Err(tr("调整内容超过 64 KB，未中断，草稿已保留","The adjustment exceeds 64 KB. Nothing interrupted. Draft kept.")) }
        j.redirect=Some((key,turn,text,from));
        Ok(())
    }

    /// 协作结束后未送达的补充，交还给写下它的会话。
    pub(in crate::window) fn take_returned(&self,key:u64)->Vec<String> {
        let Some(mut j)=self.job.as_ref().and_then(|j|j.try_borrow_mut().ok()) else { return Vec::new() };
        let (mine,rest):(Vec<_>,Vec<_>)=std::mem::take(&mut j.returned).into_iter().partition(|(from,_)|*from==key);
        j.returned=rest;
        mine.into_iter().map(|v|v.1).collect()
    }

    /// 这条后台会话是不是它派出去的队友。编号在整棵工作树里不重复。
    pub(in crate::window) fn leads(&self,c:&chat::Chat)->bool {
        self.job.as_ref().is_some_and(|j|j.borrow().people[1..].iter().any(|p|p.key==c.key))
            || self.history.iter().any(|h|h.borrow().answers.iter().any(|a|a.number==c.number && a.agent==c.agent()))
    }

    pub(in crate::window) fn present(&self)->bool { self.job.is_some() || !self.past.is_empty() || !self.history.is_empty() || self.dedicated }

    pub(in crate::window) fn remember_task(&self,tasks:&mut tasks::Tasks,summary:&str) {
        if let Some(job)=&self.job && job.borrow().state!=State::Ended {
            // 协作接手只带任务原文，不转发上游答卷、角色指令或投递凭据。
            let j=job.borrow();
            tasks.remember_input(j.expanded.as_ref().map_or(j.question.as_str(),|p|p.1.as_str()),false);
        } else { tasks.remember_input(summary,false); }
    }

    pub(in crate::window) fn receive(&self,reader:&mut Reader,agent:&str,follow:bool,gemini:Option<&mut crate::gemini::Session>)->bool {
        let Some(shared)=&self.job else { return false };
        let j=shared.borrow();
        if !j.direct || !matches!(j.state,State::Ready|State::Parallel) || j.step==Step::Plan || j.resend.is_some() { return false }
        let returning=j.step==Step::Report;
        let turn=j.debate_turn();
        let task=(!returning).then(||turn.as_ref().map_or(j.expanded.as_ref().map_or(j.question.as_str(),|p|p.1.as_str()),|t|t.0.as_str()));
        let replies=turn.as_ref().map_or(&j.answers[usize::from(returning && !j.followup && !j.ordered)..],|t|&t.1);
        if let Some(session)=gemini { session.mark_receipt(returning,j.followup,replies); }
        reader.received(task,agent,replies,follow);
        // 现场同样记下这一轮所属的协作，与原始记录重开时从成员约束里读到的编号一致。
        if !j.ordered && !returning { reader.history.tag_received(&j.id); }
        true
    }

    /// 重接回放的提问若正是本会话这一步收到的接力原文，返回折叠所需的任务与上游答复。
    #[cfg_attr(test,allow(dead_code))]
    pub(in crate::window) fn replay_receipt(&self,key:u64,summary:&str)->Option<(Option<String>,Vec<(String,String)>)> {
        let j=self.job.as_ref()?.try_borrow().ok()?;
        if let Some(d)=&j.debate && let Some(i)=j.people[1..].iter().position(|p|p.key==key) { d.speaker.set(i); }
        if !j.direct || j.state==State::Ended || j.current().key!=key && j.branch(key).is_none() || j.message(true)!=summary { return None }
        if let Some((task,replies))=j.debate_turn() { return Some((Some(task),replies)) }
        let returning=j.step==Step::Report;
        let task=(!returning).then(||j.expanded.as_ref().map_or(j.question.clone(),|p|p.1.clone()));
        let skip=usize::from(returning && !j.followup && !j.ordered);
        Some((task,j.answers.get(skip..).unwrap_or_default().to_vec()))
    }

    pub(in crate::window) fn stages(&self)->Option<(usize,usize)> {
        self.job.as_ref()?.borrow().stages()
    }

    pub(in crate::window) fn needs_decision(&self,key:u64)->bool {
        self.job.as_ref().is_some_and(|job|{
            let j=job.borrow();
            j.state==State::Partial && j.people[0].key==key
        })
    }

    pub(super) fn ended_at(&self)->u64 { self.job.as_ref().map_or(self.ended,|job|job.borrow().ended) }
    pub(super) fn task_number(&self)->Option<String> {
        self.tag().or_else(||(!self.latest.is_empty()).then(||self.latest.clone()))
    }

    pub(in crate::window) fn tag(&self)->Option<String> {
        self.job.as_ref().filter(|j|j.borrow().state!=State::Ended).map(|j|j.borrow().id.clone())
    }

    pub(in crate::window) fn status(&self)->Option<String> {
        let job=self.job.as_ref()?.borrow();
        if job.state!=State::Ended { return Some(job.status()) }
        self.title()?;
        use crate::language::tr;
        job.failure.map(|reason|if matches!(reason,LONG_REPLY|EMPTY_REPLY) { shown(reason).into() }
            else if job.both_failed() { tr("两份回复均未交付","Neither reply was delivered").into() }
            else { format!("{} {}",job.current().seat(),tr("未交付","not delivered")) })
    }

    fn lines(&self)->Vec<String> { self.job.as_ref().map_or_else(||self.past.clone(),|j|j.borrow().lines()) }

    // 保留每次派单的原文和最近一次进度，不恢复自动执行。
    pub(super) fn snapshot(&self)->String {
        let lines=self.lines();
        if lines.is_empty() && self.history.is_empty() && !self.dedicated { return "null".into() }
        let history=self.history.iter().map(|r|r.borrow().save()).collect::<Vec<_>>().join(",");
        format!(r#"{{"inFlight":{},"title":{},"log":[{}],"history":[{history}],"dedicated":{},"latest":{},"followups":{},"ended":{}}}"#,
            self.live(),quote(&self.title[0]),lines.iter().map(|s|quote(s)).collect::<Vec<_>>().join(","),self.dedicated,quote(&self.latest),self.followups,self.ended_at())
    }

    pub(super) fn load(v:&Json)->Self {
        let lines=if matches!(v,Json::Arr(_)) { v } else { v.get("log") };
        let mut past=lines.arr().iter().filter_map(|v|v.str().map(str::to_owned)).collect::<Vec<_>>();
        if let Some(first)=past.first_mut()
            && let Some((id,agents))=first.strip_prefix("任务 ").and_then(|s|s.split_once("   ")) {
            match agents.split(" → ").collect::<Vec<_>>().as_slice() {
                [a,b,c] if a==c=>*first=route(id,a,b,false),
                [a,b,"Claude",c] if a==c=>*first=route(id,a,b,true),
                _=>{}
            }
        }
        if v.get("inFlight").bool() {
            past.push("上次执行结果待核对，未自动重发".into());
        }
        let title=titles(v.get("title").str().unwrap_or_default());
        Self { job:None,ended:v.get("ended").u64(),title,past,dedicated:v.get("dedicated").bool(),dispatch:Default::default(),
            latest:v.get("latest").str().unwrap_or_default().into(),followups:v.get("followups").u64().min(3) as u8,
            history:v.get("history").arr().iter().filter_map(archive::Record::load).collect() }
    }

    /// 这条会话的这一轮已确认受理。若它正替一个已归档的发起会话发第一步，此刻才让那条会话回到活跃列表。
    pub(in crate::window) fn released(&self,key:u64) {
        let Some(job)=&self.job else { return };
        let Ok(mut j)=job.try_borrow_mut() else { return };
        let Some((addr,_))=j.release.filter(|r|r.1==key) else { return };
        j.release=None;
        drop(j);
        RELEASES.with_borrow_mut(|r|r.push(addr));
        unsafe { let _=InvalidateRect(Some(addr.pane),None,false); }
        notify();
    }

    pub(in crate::window) fn accept(&self,key:u64,turn:u64) {
        if let Some(job)=&self.job && self.live() {
            job.borrow_mut().accept(key,turn);
            repaint(job);
        }
    }

    /// 这一轮不会再有结束回执了：先记下已经写出来的，随后结束派单时一起交回。
    pub(in crate::window) fn keep_partial(&self,key:u64,turn:u64,why:&str,text:String) {
        if let Some(job)=&self.job && self.live() { job.borrow_mut().keep_partial(key,turn,why.into(),text); }
    }

    pub(in crate::window) fn cancel(&self) {
        if let Some(job)=&self.job && self.live() {
            job.borrow_mut().end("已取消后续接力，当前操作请在原会话核对");
            repaint(job);
        }
    }
}

/// 这一轮写出来的话。写了最后答复的把它放前面，半路断掉的按先后接起来。
pub(in crate::window) fn written(chat:&mut chat::Chat,done:bool)->String {
    let earlier=std::mem::take(&mut chat.earlier);
    let (before,last)=(earlier.trim(),chat.last_reply.as_deref().unwrap_or_default().trim());
    if done && !before.is_empty() && !last.is_empty() { return format!("{last}\n\n{}\n{before}",crate::language::tr("〔答复之前它还说过〕","〔What it said before the answer〕")) }
    format!("{earlier}{last}").trim().into()
}

pub(in crate::window) fn finish(app:&mut App,done:bool)->Check<bool> {
    let here=Address::at(app,&app.chat);
    let folder=app.directory.is_dir();
    let chat=&mut app.chat;
    let ok=done && chat.complete;
    let Some(job)=chat.relay.job.as_ref().filter(|_|chat.relay.live()).cloned() else { return Ok(false) };
    // 用户确认中断并改发的这一轮结束时，先核对守卫结果，再区分确实停止、自然完成、失败与失联。
    // 只有确实停止、且原任务、成员、目录与权限都没变时，才回到待发送、换新的一次性投递凭据，把调整改发给同一位执行人一次；
    // 其余结局不改发，调整原文放回写下它的会话，本轮按原结局收尾。
    let redirected={
        let mut j=job.borrow_mut();
        match j.redirect.take() {
            Some((key,turn,text,from)) if (key,turn)==(chat.key,chat.turn)=>{
                let seat=j.current().seat();
                let guard=chat.guard_label.as_ref().and_then(|s|s.blocked());
                let why=if guard.is_some_and(|d|d!=crate::guard::Decision::Approved) { Some("守卫结果未通过") }
                    else if done { Some("本轮已自然完成") }
                    else if chat.outcome==Some(Change::Stopped) && !chat.disconnected {
                        if !folder { Some("工作目录已移走") } else if here!=j.current() { Some("成员或权限已变化") } else { None }
                    }
                    else if chat.outcome==Some(Change::Failed) { Some("本轮失败") }
                    else { Some("连接中断，未确认停止") };
                match why {
                    None=>{
                        let (step,role)=(j.step,j.step.role());
                        let n=match j.redo { Some((s,r,n)) if s==step && r==role=>n+1,_=>1 };
                        j.redo=Some((step,role,n));
                        j.resend=Some((text,from));
                        // 被中断的这一轮已在对方会话里运行过，随它附上的补充算已送达。
                        j.attached_received=true;
                        j.state=State::Ready;
                        j.since=Instant::now();
                        j.warned=false;
                        let line=format!("{} {seat} · 已确认停止，改发调整",j.action_name());
                        if let Some(last)=j.log.last_mut() { *last=line; }
                        true
                    }
                    Some(why)=>{
                        j.returned.push((from,text));
                        // 插在本步状态行之前：本步收尾时会改写最后一行。
                        let at=j.log.len().saturating_sub(1);
                        j.log.insert(at,format!("{seat} · {why}，调整未改发，已放回写下它的会话"));
                        false
                    }
                }
            }
            other=>{ j.redirect=other; false }
        }
    };
    if redirected {
        let pane=job.borrow().people[0].pane;
        repaint(&job);
        arm(pane)?;
        return Ok(false)
    }
    if chat.relay.order_owner(chat.key) && !matches!((job.borrow().step,job.borrow().state),(Step::Report,State::Sent|State::Received)) {
        if !ok {
            let mut j=job.borrow_mut();
            j.failure=Some("发起轮已中断，不再自动回传");
            j.end("发起轮已中断，不再自动回传");
            drop(j);
            repaint(&job);
        }
        return Ok(ok)
    }
    let blocked=chat.guard_label.as_ref().and_then(|s|s.blocked());
    // 本轮失败的具体原因。只认这一轮自己的失败，不笼统写成「接力中断」。
    let detail=(!done).then(||chat.failed_reason.take()).flatten().filter(|d|!d.trim().is_empty())
        .map(|d|d.chars().filter(|c|!c.is_control()).take(240).collect::<String>());
    // 并行成员只有自己的这一轮能记下失败原因，不把迟到的回执记给新任务。
    if let Some(d)=&detail {
        let mut j=job.borrow_mut();
        if matches!(j.branch_mut(here.key,here.turn),Some(Branch::Pending {..})) {
            j.log.push(format!("{} · 未交付原因：{d}",here.seat()));
        }
    }
    let current=job.borrow().current();
    let text=written(chat,done);
    if !ok {
        use crate::language::tr;
        let why=detail.clone().unwrap_or_else(||match blocked.filter(|&d|d!=crate::guard::Decision::Approved) {
            Some(d)=>d.reason().into(),
            None if done && !chat.tasks.denied() && chat.last_reply.as_deref().unwrap_or_default().trim().is_empty()=>tr("结束了，但没有写出最后的答复","it ended without writing a final answer").into(),
            None if done=>chat.tasks.shortfall(),
            None if chat.outcome==Some(Change::Stopped)=>tr("这一轮被停止了","this turn was stopped").into(),
            None=>tr("连接中断，没有收到结束确认","the connection dropped before the turn was confirmed finished").into(),
        });
        job.borrow_mut().keep_partial(chat.key,chat.turn,why,text);
    }
    let advance=job.borrow_mut().finish_turn(chat.key,chat.turn,done,ok,chat.last_reply.as_deref(),blocked);
    // 守卫拦下以后用户让它接着走的，正文已经算进答复，队长仍要知道拦过什么。
    if advance && !ok { job.borrow_mut().keep_reason(chat.key); }
    let detail=detail.filter(|_|(current.key,current.turn)==(chat.key,chat.turn) && job.borrow().failure==Some(RELAY_BROKE));
    if let Some(d)=&detail {
        let mut j=job.borrow_mut();
        // 插在收尾原因之前，协作记录里能直接看到具体拒收或失败原因。
        let at=j.log.len().saturating_sub(1);
        j.log.insert(at,format!("{} · {}{d}",current.seat(),"未交付原因："));
    }
    if let State::Waiting(key)=job.borrow().state {
        let j=job.borrow();
        if let Some(dev)=j.development.as_ref().filter(|d|d.pending.is_some()) {
            chat.tasks.ask_edit(key,dev.target.name().into(),dev.preview(&j));
            chat.face_chat();
            chat.status=crate::language::tr("请核对修改内容，尚未写入","Review the edits. Not written yet.").into();
        } else {
            let (title,question)=j.pending_text();
            chat.tasks.ask_relay(key,title,question);
            chat.face_chat();
            chat.status=crate::language::tr("接力需要你回答，后续步骤等待中","The relay needs your answer. Next steps are waiting.").into();
        }
    }
    let j=job.borrow();
    if j.state==State::Ended && j.failure.is_none() && j.step==Step::Report && (j.people[0].key,j.people[0].turn)==(chat.key,chat.turn)
        && j.parallel.as_ref().is_none_or(|pair|pair.iter().all(|b|matches!(b,Branch::Done(_)))) {
        // 仅归档从未打开的后台会话。
        for &addr in &j.people[1..] {
            if addr.pane==app.hwnd { continue }
            with_app(addr.pane,|a|{
                let Some(n)=addr.locate(a) else { return };
                let c=a.slot(n);
                if a.sessions.previews.contains(&c.key) || !c.relay.dedicated || !c.relay.job.as_ref().is_some_and(|p|Rc::ptr_eq(p,&job)) || !available(c)
                    || c.marks.pinned || !c.marks.name.is_empty() || a.slot_draft(c) || c.has_notes() || c.backup_drafts().next().is_some() { return }
                a.slot_mut(n).marks.archived=true;
                restore::changed();
            });
        }
    }
    repaint(&job);
    if let Some(Branch::Failed(reason))=j.branch(chat.key) { return Err(reason) }
    if let Some(reason)=j.failure {
        let origin=j.people[0];
        if origin.key!=j.current().key {
            let report=|a:&mut App|if let Some(i)=origin.locate(a) {
                let c=a.slot_mut(i);
                let reason=shown(reason);
                c.status=match &detail { Some(d)=>format!("{} · {reason} · {d}",j.current().seat()),None=>format!("{} · {reason}",j.current().seat()) };
                c.outcome=Some(Change::Failed);
                record(origin.pane,c,Change::Failed,&c.status);
            };
            if origin.pane==app.hwnd { report(app); } else { with_app(origin.pane,report); }
        }
        return Err(reason)
    }
    Ok(advance)
}

/// 正文完成标记里的未交接原因：取第一句，英文界面换成对应英文。
pub(in crate::window) fn reason_label(reason:&'static str)->&'static str {
    let short=reason.split_once('。').map_or(reason,|v|v.0);
    if !crate::language::is_en() { return short }
    match reason {
        LONG_REPLY=>"Reply exceeds 128 KB, not returned",
        EMPTY_REPLY=>"Empty reply, not sent on",
        _=>menu::english_reason(reason).map_or("Not delivered",|s|s.split_once(". ").map_or(s,|v|v.0)),
    }
}

/// 会话换栏后，协作记录里的位置和编号跟着改，回执照样能打开原来的队友。`lead` 是主对话换到的那一栏。
pub(super) fn rehome(c:&mut chat::Chat,moved:&[columns::Moved],lead:usize) {
    if let Some(job)=&c.relay.job {
        for p in &mut job.borrow_mut().people {
            if let Some(m)=moved.iter().find(|m|m.key==p.key) { (p.side,p.pane,p.number)=(m.side,m.pane,m.number); }
        }
    }
    for entry in &c.relay.history {
        for a in &mut entry.borrow_mut().answers {
            if a.side!=lead { continue }
            a.side=1-lead;
            if let Some(m)=moved.iter().find(|m|m.old==a.number && m.agent==a.agent) { a.number=m.number; }
        }
    }
}

fn repaint(job:&Shared) {
    settle(job);
    restore::changed();
    for p in &job.borrow().people { unsafe { let _=InvalidateRect(Some(p.pane),None,false); } }
    if let Ok(j)=job.try_borrow() && j.ask && j.state!=State::Ended { crate::ask::progress(&j.id,&j.status()); }
    notify();
}

/// 正文派单的并行任务结束后，未实际交到发起会话的成员把「尚未交接」改成未选中或未交接。
fn settle(job:&Shared) {
    let outcomes=match job.try_borrow_mut() { Ok(mut j)=>std::mem::take(&mut j.unsettled),Err(_)=>return };
    for (i,outcome) in outcomes { retag(job,i,outcome); }
}

fn available(c:&chat::Chat)->bool {
    unavailable_reason(c).is_none()
}

/// 发起会话可以是从「已归档」打开的会话，发起协作时照常读取输入框并自动回到活跃列表。
fn source_available(c:&chat::Chat)->bool {
    blocker(c,false).is_none()
}

fn unavailable_reason(c:&chat::Chat)->Option<&'static str> { blocker(c,true) }

fn blocker(c:&chat::Chat,archive_blocks:bool)->Option<&'static str> {
    use crate::language::tr;
    if c.temporary { Some(tr("临时会话","Temporary chat")) }
    else if archive_blocks && c.marks.archived { Some(tr("已归档","Archived")) }
    else if c.disconnected { Some(tr("连接不可用","Disconnected")) }
    else if c.tasks.pending().is_some() { Some(tr("待你处理","Needs your attention")) }
    else if c.busy || c.stopping || c.queued() || c.errand.is_some() { Some(tr("工作中","Busy")) }
    else if c.terminal.as_ref().is_some_and(|t|t.in_use()) { Some(tr("正在 CLI 里使用","Open in the CLI")) }
    else if c.cold || c.loading { Some(tr("请先打开","Open first")) }
    else if c.unread { Some(tr("有未读回复","Unread reply")) }
    else if c.has_spare() { Some(tr("有暂存草稿","Saved draft")) }
    else { None }
}

fn append_reply(text:&mut String,seat:&str,reply:&str) {
    text.push_str(&crate::relay_text::source(seat));
    text.push_str(reply);
}

/// 发起人是否还有一次「汇总时」的接收机会。已进入汇总就没有了。
fn owner_later(j:&Job)->bool {
    j.state!=State::Ended && j.step!=Step::Report && j.step!=Step::Clarify
}

/// 中断后改发给同一位执行人的正文。
fn resend_text(adjust:&str)->String {
    if crate::language::is_en() {
        return format!("〔User's change of direction〕\n{adjust}\n\nThe last turn was interrupted at the user's request. Changes already made stay in place. Go on with this step following the change above, and give its final reply the way the original task asks.")
    }
    format!("〔用户调整方向〕\n{adjust}\n\n上一轮已按用户要求中断，已产生的改动保留。请按以上调整继续完成本步任务，并按原任务约定给出本步最终回复。")
}

fn too_long(_addr:Address,text:&str)->bool {
    text.len()>chat::MAX_HANDOFF
}

/// 接力续发被拒收时的固定回执；具体原因见成员会话状态与协作记录。
const RELAY_REFUSED:&str="会话未能启动，未自动重发；具体原因见该会话状态与协作记录";

fn arm(from:HWND)->Check<()> {
    if unsafe { SetTimer(Some(from),TIMER,250,None) }==0 { return Err("无法启动接力计时器") }
    Ok(())
}

fn dispatch(job:&Shared)->Check<()> {
    let addr={
        let j=job.borrow();
        if j.state!=State::Ready || !j.awake() { return Ok(()) }
        j.current()
    };
    if !questions::confirmed(job)? { return Ok(()) }
    job.borrow_mut().attach_notes();
    if job.borrow().ask && job.borrow().step==Step::Report && orders::hand_in(job) { return Ok(()) }
    if let Some(turn)=send_step(job,addr)? {
        // 这里只说明请求进了本地队列，交接在收到本轮接收凭据后才登记。
        job.borrow_mut().sent(turn);
        repaint(job);
    }
    Ok(())
}

/// 一条待改写的成员交接结果。绑定任务编号与成员轮次，同一会话的不同任务、不同轮次互不覆盖。
#[derive(Clone,PartialEq,Debug)]
pub(in crate::window) struct Retarget {
    pub key:u64,
    pub job:String,
    pub turn:u64,
    pub step:usize,
    pub total:usize,
    pub outcome:chat::Retag,
}

thread_local! {
    /// 第一步已受理、待移出归档的发起会话。由所在栏下次重画时处理。
    static RELEASES:RefCell<Vec<Address>>=const { RefCell::new(Vec::new()) };
}

/// 把本栏中第一步已受理的已归档发起会话移回活跃列表。
pub(in crate::window) fn release_archived(a:&mut App) {
    let hwnd=a.hwnd;
    let due=RELEASES.with_borrow_mut(|r|{ let (mine,rest)=std::mem::take(r).into_iter().partition::<Vec<_>,_>(|x|x.pane==hwnd); *r=rest; mine });
    for addr in due {
        let Some(n)=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==addr.key) else { continue };
        let c=a.slot_mut(n);
        if !c.marks.archived { continue }
        c.marks.archived=false;
        c.activity.set(restore::catalog::now());
        restore::changed();
    }
}

/// 发起会话自己不发第一步时，登记由 sender 受理后再移出归档。
fn hold_archive(job:&Shared,source:Address,sender:u64) {
    let archived=with_app(source.pane,|a|(0..=a.sessions.others.len()).any(|i|a.slot(i).key==source.key && a.slot(i).marks.archived));
    if archived==Some(true) { job.borrow_mut().release=Some((source,sender)); }
}

thread_local! {
    /// 待改写的成员轮次标记。成员所在栏当时正忙、休眠或已关闭时留到正文可改时再写，不设条数上限、不静默丢弃。
    pub(in crate::window) static RETAGS:RefCell<Vec<Retarget>>=const { RefCell::new(Vec::new()) };
}

fn retag(job:&Shared,i:usize,outcome:chat::Retag) {
    // 在 CLI 里做的，正文里没有这一步的标记。
    if i>0 && job.borrow().cli { return }
    let request={ let j=job.borrow(); let addr=j.people[i]; Retarget { key:addr.key,job:j.id.clone(),turn:addr.turn,step:i,total:j.people.len()-1,outcome } };
    let pane=job.borrow().people[i].pane;
    RETAGS.with_borrow_mut(|list|{
        list.retain(|r|(r.key,&r.job,r.turn)!=(request.key,&request.job,request.turn));
        list.push(request);
    });
    with_app(pane,apply_retags);
}

/// 把排队的交接结果写进对应成员正文和本地存档。由协作推进时和各栏绘制前调用。
/// 正文真正改到才算完成；只改到底栏时间不算。
pub(in crate::window) fn apply_retags(a:&mut App) {
    a.settle_compose();
    // 结束时任务正被占用、没来得及排队的结果，在发起栏绘制时补上。
    if let Some(job)=a.chat.relay.job.clone() && job.try_borrow().is_ok_and(|j|!j.unsettled.is_empty()) { settle(&job); }
    if RETAGS.with_borrow(Vec::is_empty) { return }
    let pending=RETAGS.take();
    let rest=pending.into_iter().filter(|r|{
        let (step,total,outcome)=(r.step,r.total,r.outcome);
        let change=|text:&str|chat::retag_received(text,step,total,outcome);
        let Some(n)=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==r.key) else {
            // 已关闭的会话：改它保存的轮次标记或 Gemini 存档标记，重开后与回执一致。都没有时留到会话回来，不吞掉。
            let Some(c)=a.sessions.closed.iter_mut().find(|c|c.key==r.key) else { return true };
            let saved=restore::retouch_note(c,r.turn,change).is_some_and(|f|f.1);
            let archived=c.gemini.as_mut().is_some_and(|g|g.retouch(change));
            if saved || archived { restore::changed(); return false }
            return true
        };
        let hwnd=a.hwnd;
        let c=a.slot(n);
        // 先按轮次定位：现场写下时记住的序号，或重开后保存的标记给出的序号。
        let ordinal=c.turn_notes.iter().find(|(t,_)|*t==r.turn).map(|&(_,o)|o);
        let saved=restore::retouch_note(c,r.turn,change);
        let ordinal=ordinal.or(saved.as_ref().map(|f|f.0));
        let loading=c.cold || c.loading;
        let reader=if a.slot(n).active { &mut a.reader } else { &mut a.slot_mut(n).parked };
        let mut body=if let Some(o)=ordinal && !loading { reader.retag_note(o,change).is_some() } else { false };
        // 正文这一轮的标记已经是保存的结果：同样算写好了。
        let settled=!loading && ordinal.zip(saved.as_ref()).is_some_and(|(o,f)|reader.note_text(o).is_some_and(|t|t==f.2) && change(&f.2).is_none());
        // 旧现场没有轮次定位：只有正文里恰好一条待改写的标记时才改它；有多条时不猜，不改另一轮。
        if ordinal.is_none() && !loading { body|=reader.retag_unique(change).is_some(); }
        let c=a.slot_mut(n);
        if c.turn==r.turn && let Some(new)=change(&c.last_time) { c.last_time=new; }
        if c.gemini.as_mut().is_some_and(|g|g.retouch(change)) { body=true; }
        if body || saved.as_ref().is_some_and(|f|f.1) {
            restore::changed();
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
        }
        if body || settled { return false }
        // 正文还没载入时留着，载入后再改。
        if loading { return true }
        // 已载入却找不到这一轮的标记：不静默丢弃，在会话状态里明确报出，交接事实仍以协作记录为准。
        c.status=crate::language::tr("交接结果未能写回正文，请在协作详情核对","Hand-off result could not be written into the chat. Check team details.").into();
        false
    }).collect::<Vec<_>>();
    RETAGS.with_borrow_mut(|list|list.splice(0..0,rest).for_each(drop));
}

fn send_step(job:&Shared,addr:Address)->Check<Option<u64>> {
    let Some((desk,side))=owner(addr.pane) else { return Err("接力会话已关闭，后续未发送") };
    let Ok(mut app)=desk.apps[side].try_borrow_mut() else { return Err("窗口正在切换，未发送") };
    let a=&mut *app;
    let n=addr.locate(a).ok_or("原会话或轮次已更换，未改投其他会话")?;
    if job.borrow().ordered && job.borrow().step==Step::Report && a.slot(n).busy { return Ok(None) }
    // 协作专用的会话可以在 CLI 里做。那边忙着或有没发的字，由 CLI 那一侧等到闲下来再放。
    let hired=job.borrow().cli && a.slot(n).relay.dedicated && a.slot(n).key!=job.borrow().people[0].key;
    if !hired && (a.slot(n).loading || a.slot(n).terminal.as_ref().is_some_and(|t|t.in_use())) { return Ok(None) }
    if !hired && a.slot(n).cold && !a.slot(n).disconnected {
        if job.borrow().state==State::Parallel { return Err("会话已休眠，未发送") }
        let mut j=job.borrow_mut();
        let rx=j.loading.get_or_insert_with(||restore::local_history(a.slot(n),&a.directory,None));
        let history=match rx.try_recv() {
            Ok(Some(h))=>h,
            Err(mpsc::TryRecvError::Empty)=>return Ok(None),
            _=>return Err("无法核对原接力记录，未继续发送"),
        };
        let c=a.slot_mut(n);
        let reader=restore::restored_reader(c,history);
        if c.active { a.reader=reader; } else { c.parked=reader; }
    }
    job.borrow_mut().loading=None;
    let c=a.slot(n);
    if c.relay.dedicated && (a.slot_draft(c) || c.has_spare() || c.reviews.pending()) {
        return Err("会话有草稿，未发送")
    }
    // 从「已归档」打开的发起会话自己发第一步时照常发出，后台确认受理后才回到活跃列表。
    let owner=c.key==job.borrow().people[0].key;
    let usable=if owner { source_available(c) } else if hired { !(c.temporary || c.marks.archived || c.disconnected || c.busy || c.stopping || c.queued() || c.errand.is_some()) } else { available(c) };
    if !usable || !c.relay.job.as_ref().is_some_and(|s|Rc::ptr_eq(job,s)) {
        return Err("原接力会话已不可用，后续未发送")
    }
    if !a.directory.is_dir() { return Err("项目目录不存在，后续未发送") }
    if job.borrow().scope!=crate::guard::Scope::stamp(&a.directory) {
        return Err("仓库、分支或远端配置已变化，后续步骤未发送，请核对实际结果")
    }
    if let Some(dev)=&job.borrow().development { dev.target.verify()?; }
    let (mut text,summary,first)={
        let j=job.borrow();
        (j.compose(false,&crate::roles::brief(addr.agent)),j.message(true),j.log.is_empty())
    };
    if let Some((_,context))=job.borrow().carry.iter().find(|(k,_)|*k==addr.key) {
        append_reply(&mut text,crate::relay_text::last_task(),context);
    }
    // 中断后改发的是用户的调整，不重发整份任务；原任务仍在该会话上下文里。
    let resend=job.borrow().resend.clone();
    let with_answers=resend.is_none() && (!job.borrow().answers.is_empty() || job.borrow().debate_turn().is_some());
    let (text,summary)=match resend {
        Some((adjust,_))=>(resend_text(&adjust)+&job.borrow().extra(),adjust),
        None=>(text,summary),
    };
    // 只有带有既有答复的后续步骤才使用较大的预算。新任务和用户改发仍按原限制。
    let limit=if with_answers { MAX_REPORT } else { chat::MAX_HANDOFF };
    if text.len()>limit {
        return Err("交接内容过长，请在原会话核对，未截断发送")
    }
    let original=first.then(||job.borrow().question.clone());
    let other=(n!=a.sessions.active).then(||n-usize::from(n>a.sessions.active));
    if let Some(i)=other { std::mem::swap(&mut a.chat,&mut a.sessions.others[i]); }
    // 用户主动发起的主会话首发已在发起前确认过；这里是协作自动派到的成员会话，读不到准确默认档位时不中途拦截，
    // 沿用服务端默认，并在协作卡片与详情注明「服务端默认」。
    // 只算协作自动新建的专用成员页；用户直接指派的已有成员已在发起前核对，不混算进「服务端默认」。
    let problem=a.first_problem();
    let server_default=a.chat.relay.dedicated && a.chat.key!=job.borrow().people[0].key && problem.is_some();
    // 用户自己的会话首发时仍确认不了配置的，不以空配置代发，如实停在这一步。
    let unconfirmed=if a.chat.relay.dedicated { None } else { problem };
    let sent=match unconfirmed { _ if hired=>a.send_errand(text,&summary), Some(reason)=>Err(reason.to_owned()), None=>a.send_relay(text,&summary,original) };
    if sent.is_ok() && server_default && !hired { job.borrow_mut().defaults.push(a.chat.key); }
    let turn=a.chat.turn;
    if let Some(i)=other { std::mem::swap(&mut a.chat,&mut a.sessions.others[i]); }
    if let Err(reason)=sent {
        // 具体原因写进成员会话状态与协作记录，失败回执只用固定文字。
        a.slot_mut(n).status=reason.clone();
        job.borrow_mut().log.push(reason);
        return Err(RELAY_REFUSED)
    }
    if job.borrow().ordered && job.borrow().step==Step::Review && job.borrow().parallel.is_none() {
        let owner=job.borrow().people[0].key;
        a.preview_orders(&[Address {turn,..addr}],other_pane(a.hwnd,|o|o.chat.key==owner)!=Some(false));
    }
    Ok(Some(turn))
}

fn failed(job:&Shared,reason:&'static str) {
    let source=job.borrow().people[0];
    {
        let mut j=job.borrow_mut();
        j.failure=Some(reason);
        j.end(reason);
    }
    let reason=shown(reason);
    with_app(source.pane,|a|{
        if let Some(n)=source.locate(a) {
            let c=a.slot_mut(n);
            c.status=reason.into();
            c.outcome=Some(Change::Failed);
            record(source.pane,c,Change::Failed,reason);
        }
    });
    sidebar::error(reason);
    repaint(job);
}

fn drive(job:&Shared,now:Instant) {
    let (state,addr,overdue)={
        let mut j=job.borrow_mut();
        if j.state==State::Ended { return }
        if j.epoch!=POWER_EPOCH.get() {
            if j.ordered {
                drop(j);
                failed(job,"系统已休眠，派单已停止，已收到的回复可查看");
                return
            }
            j.epoch=POWER_EPOCH.get();
            j.paused=true;
            drop(j);
            repaint(job);
            return
        }
        if matches!(j.state,State::Waiting(_)) { return }
        let seconds=now.saturating_duration_since(j.since).as_secs();
        let overdue=!j.warned && seconds>=if j.state==State::Sent { 30 } else { 120 };
        (j.state,j.current(),overdue)
    };
    if state==State::Parallel {
        parallel::drive(job,now);
    } else if state==State::Writing {
        development::poll(job);
    } else if state==State::Ready {
        if let Err(reason)=dispatch(job) { failed(job,reason); }
    } else if overdue {
        let alerted=with_app(addr.pane,|a|{
            let Some(n)=addr.locate(a) else { return false };
            let c=a.slot(n);
            if c.git_request().is_some() || c.tasks.pending().is_some() || c.terminal.as_ref().is_some_and(|t|t.waiting()) { return false }
            job.borrow_mut().warned=true;
            record(addr.pane,c,Change::Delayed,parallel::late(state!=State::Sent));
            true
        });
        if alerted==Some(true) { repaint(job); }
    }
}

/// 发起会话空闲、只等成员时，逐位核对运行中成员自己的真实事件时钟，
/// 返回第一位超过 15 秒没有新进度的成员。另一栏正被借用时跳过，不阻塞绘制。
pub(in crate::window) fn quiet_member(a:&App,now:Instant)->Option<(String,u64)> {
    let job=a.chat.relay.job.as_ref()?.try_borrow().ok()?;
    if job.state==State::Ended { return None }
    let gap=|app:&App,key:u64|(0..=app.sessions.others.len()).map(|i|app.slot(i)).find(|c|c.key==key)
        // 等用户审批或回答的成员是人在决策，不是 AI 静默：不计入静默，也不为它逐秒重画。
        .filter(|c|c.busy && !c.stopping && !c.awaiting()).and_then(|c|c.work.quiet(now));
    job.people.iter().filter(|p|p.key!=a.chat.key).find_map(|p|{
        let quiet=if p.pane==a.hwnd { gap(a,p.key) }
            else { owner(p.pane).and_then(|(desk,i)|desk.apps[i].try_borrow().ok().and_then(|other|gap(&other,p.key))) };
        quiet.map(|g|(p.seat(),g))
    })
}

pub(in crate::window) fn tick(hwnd:HWND) {
    #[cfg(not(test))]
    if !crate::bridge::online() { return }
    let Some(jobs)=with_app(hwnd,|a|std::iter::once(&a.chat).chain(&a.sessions.others)
        .filter_map(|c|c.relay.job.as_ref().filter(|j|{
            let job=j.borrow();
            job.people[0].key==c.key && !matches!(job.state,State::Ended|State::Partial|State::Waiting(_))
                && !(job.paused && job.state==State::Ready)
        }).cloned()).collect::<Vec<_>>()) else { return };
    if jobs.is_empty() { unsafe { let _=KillTimer(Some(hwnd),TIMER); } }
    let now=Instant::now();
    // 只在真正前台可见时刷新；切到其他应用立即停。
    let shown=workspace::shown(hwnd);
    let mut pulse=false;
    for job in &jobs {
        drive(job,now);
        // 直接协作与分析复核接力都算：有成员在跑，发起栏的点环和协作条才会动。
        pulse|=motion::enabled() && shown && job.borrow().members_running();
    }
    // 发起会话空闲、只等成员时，成员静默秒数按整秒刷新一次。关闭动效或非直接接力同样生效，满 15 秒即可见。
    let quiet=with_app(hwnd,|a|(!a.chat.busy && a.chat.relay.live()).then(||quiet_member(a,now).map(|(_,gap)|gap)).flatten()).flatten();
    let seconds=QUIET_SECOND.with_borrow_mut(|m|{
        let key=hwnd.0 as isize;
        // 没有记录等同于「没有静默成员」：两次都没有时不算变化，不再每 250 毫秒空刷。
        let changed=m.get(&key).copied().flatten()!=quiet;
        if quiet.is_none() { m.remove(&key); } else { m.insert(key,quiet); }
        changed
    });
    // 协作条和接力点环的脉冲只重画会动的位置；只有成员静默秒数变了时只重画秒数所在的位置。
    if pulse { with_app(hwnd,|a|a.pulse_redraw(hwnd)); }
    else if seconds && shown { with_app(hwnd,|a|a.second_redraw(hwnd)); }
}

thread_local! {
    /// 各发起栏上次画出的成员静默秒数，只在整秒变化时刷新。
    static QUIET_SECOND:RefCell<std::collections::HashMap<isize,Option<u64>>>=RefCell::new(std::collections::HashMap::new());
}

/// 只读查看某个接收对象所在会话。同栏直接读，另一栏正被占用时返回 None，不阻塞绘制。
pub(in crate::window) fn peek<R>(a:&App,seat:&Seat,f:impl FnOnce(&chat::Chat)->R)->Option<R> {
    let find=|app:&App|(0..=app.sessions.others.len()).map(|i|app.slot(i)).find(|c|c.key==seat.key).map(f);
    if seat.pane==a.hwnd { return find(a) }
    let (desk,side)=owner(seat.pane)?;
    let other=desk.apps[side].try_borrow().ok()?;
    find(&other)
}

/// 在接收对象所在会话上执行操作。该会话临时换到所在栏的当前位置，操作只能动会话本身，不碰输入框。
pub(in crate::window) fn operate<R>(a:&mut App,seat:&Seat,f:impl FnOnce(&mut App)->R)->Option<R> {
    let run=|app:&mut App,f:Box<dyn FnOnce(&mut App)->R+'_>|{
        let n=(0..=app.sessions.others.len()).find(|&i|app.slot(i).key==seat.key)?;
        let other=(n!=app.sessions.active).then(||n-usize::from(n>app.sessions.active));
        if let Some(i)=other { std::mem::swap(&mut app.chat,&mut app.sessions.others[i]); }
        let result=f(app);
        if let Some(i)=other { std::mem::swap(&mut app.chat,&mut app.sessions.others[i]); }
        Some(result)
    };
    if seat.pane==a.hwnd { return run(a,Box::new(f)) }
    let (desk,side)=owner(seat.pane)?;
    let mut other=desk.apps[side].try_borrow_mut().ok()?;
    run(&mut other,Box::new(f))
}
