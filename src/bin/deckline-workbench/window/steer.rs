//! 规则 11–13：运行中与协作期的三态发送（立即调整 / 稍后发送 / 顺便问 BTW）、接收对象与中断前确认。
//! 三种方式各自保留草稿；协作期的消息只走既有的追加、停止与接力派单通道，不绕过审批、目录核对与派单令牌。
use super::*;
use workspace::relay::{Target,Seat};
use crate::relay_text::Step;

type Draft=(String,attachments::Attachments);

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Mode { Steer, Later, Btw }

impl Mode {
    pub(super) const ALL:[Mode;3]=[Mode::Steer,Mode::Later,Mode::Btw];
    fn index(self)->usize { self as usize }
    pub(super) fn label(self,compact:bool)->&'static str {
        use crate::language::tr;
        match (self,compact) {
            (Self::Steer,false)=>tr("立即调整","Steer now"),(Self::Later,false)=>tr("稍后发送","Send later"),(Self::Btw,false)=>tr("顺便问 BTW","Ask BTW"),
            (Self::Steer,true)=>tr("调整","Steer"),(Self::Later,true)=>tr("稍后","Later"),(Self::Btw,true)=>"BTW",
        }
    }
}

/// 待确认的「中断并改发」：记下当时的接收对象和会话轮次，确认前若已变化就不中断。
/// later 是确认条上「改为稍后」会送达的对象、会话与任务步骤（确有下次接收机会时才有），点击时再核对，不随换步改人。
#[derive(Clone,Debug)]
pub(super) struct Pending { pub target:Target, pub seat:Seat, pub later:Option<Later> }

/// 「改为稍后」的具体去向。plain 为普通单会话排队（本轮结束后发给同一会话），否则是协作中的后续执行人或发起人。
#[derive(Clone,Debug)]
pub(super) struct Later { pub target:Target, pub key:u64, pub step:Step, pub label:String, pub plain:bool }

impl Later {
    /// 确认条与影响说明里写明稍后交给谁、什么时候交。
    pub(super) fn describe(&self)->String {
        use crate::language::tr;
        if self.plain { return tr("本轮结束后排队发给同一会话","queued for this chat after the turn").into() }
        match self.target {
            Target::Owner=>format!("{} {}",tr("汇总时交给发起人","to the owner with the summary:"),self.label),
            _=>format!("{} {}",tr("下一步交接时交给后续执行人","to the next member at the hand-off:"),self.label),
        }
    }
}

#[derive(Default)]
pub(super) struct Compose {
    /// 顺便问模式。其余两种沿用会话的 redirect 偏好。
    pub btw:bool,
    /// 不在当前模式的草稿，按 Mode 下标存放。
    pub drafts:[Draft;3],
    /// 用户选过的接收对象；不可达时退回默认。
    pub target:Option<Target>,
    /// 规则 12：选定对象时绑定的具体会话与它将接收的任务步骤。换人或换步后原选对象失效，保留草稿提示重选。
    pub bound:Option<(u64,Step)>,
    pub confirm:Option<Pending>,
    /// 改选稍后发送时让位的原有草稿。协作中不放进暂存（暂存会让发起会话无法接收汇总），结束后再放回。
    pub held:Vec<Draft>,
}

/// steer_now 的结果。
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Sent { Steered, Confirm, Interrupting }

/// 按当前模式和接收对象，主按钮会做什么。
#[derive(Clone,PartialEq,Debug)]
pub(super) enum Plan { /// 在群聊里插话。
    Speak, Btw, Steer(&'static str), Interrupt(&'static str), Later(Target), Blocked(&'static str) }

/// 状态条上的发送控件。
#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Ctl { View, Mode(Mode), Target, Confirm, Defer, Dismiss }

impl App {
    /// 输入框走三态发送：协作进行中，或普通运行中选了顺便问。待审批、排队、停止和追加确认期间沿用原有处理。
    pub(super) fn compose_on(&self)->bool {
        let c=&self.chat;
        c.active && !c.menu && c.tasks.pending().is_none() && !c.queued() && !c.stopping && !c.steering()
            && (c.relay.live() || c.busy && c.compose.btw)
    }

    /// 切换发送方式。当前草稿（含附件）存进原模式，换出新模式自己的草稿。
    pub(super) fn set_mode(&mut self,mode:Mode) {
        use crate::language::tr;
        let old=self.chat.send_mode();
        self.chat.compose.confirm=None;
        if old!=mode {
            self.files.close();
            let text=self.draft.text();
            let files=std::mem::take(&mut self.files);
            self.chat.compose.drafts[old.index()]=(text,files);
            let (text,files)=std::mem::take(&mut self.chat.compose.drafts[mode.index()]);
            self.draft.replace(&text);
            self.files=files;
            self.poll_files();
            self.chat.compose.btw=mode==Mode::Btw;
            if mode!=Mode::Btw { self.chat.redirect=Some(mode==Mode::Steer); }
            // 按新模式的草稿重算输入框指令菜单：进入顺便问时收起，回到主模式时按原草稿恢复。
            if !self.commands.more { self.command_changed(); }
        }
        self.info=match mode {
            Mode::Steer=>tr("已切换为立即调整","Steer now"),
            Mode::Later=>if self.chat.relay.live() { tr("已切换为稍后发送：本步完成后随交接送达","Send later: delivered with the next hand-off") } else { tr("已切换为排队发送","Queue messages") },
            Mode::Btw=>tr("已切换为顺便问：单独回答，不改变任务","Ask BTW: answered separately, the task is unchanged"),
        }.into();
        self.draft.focus(false);
    }

    /// 某个接收对象在指定发送方式下能否接收；不能时给出原因。
    /// 规则 12：发起人只能「稍后」（附在汇总轮，已进入汇总则不可选），当前执行人只能「立即调整」，后续执行人两种都附在下一步。
    pub(super) fn target_for(&self,t:Target,mode:Mode)->std::result::Result<Seat,&'static str> {
        use crate::language::tr;
        let c=&self.chat;
        let seat=c.relay.seat(c.key,t)?;
        // 并行成员只列实际可用的操作：不能原生追加的成员既不能追加也不能中断改发，「当前执行人」不出现在立即调整的列表里。
        if t==Target::Current && mode==Mode::Steer && c.relay.parallel_now()
            && workspace::relay::peek(self,&seat,chat::Chat::native_steer)!=Some(true) {
            return Err(tr("两位成员并行执行中，这位成员不支持不中断追加，也不能中断改发；可改为稍后发送（汇总时交给发起人）","Members run in parallel; this one cannot be steered or interrupted. Use Send later (to the owner with the summary)."))
        }
        match (t,mode) {
            (Target::Current,Mode::Later)=>Err(tr("当前执行人只支持立即调整，稍后的补充请发给后续执行人或发起人","The current member only takes Steer now. Send later notes to Next or Owner.")),
            (Target::Owner,_) if !c.relay.owner_later()=>Err(tr("已进入汇总，发起人没有下一次接收机会","The summary has started; the owner has no later delivery.")),
            (Target::Owner,Mode::Steer)=>Err(tr("发起人的补充在汇总时送达，请用稍后发送","Owner notes arrive with the summary. Use Send later.")),
            _=>Ok(seat),
        }
    }

    /// 当前发送方式下可选的接收对象（已按方式过滤，去掉不可达的）。
    pub(super) fn targets(&self)->Vec<Target> {
        let mode=self.chat.send_mode();
        [Target::Owner,Target::Current,Target::Next].into_iter().filter(|&t|self.target_for(t,mode).is_ok()).collect()
    }

    /// 实际使用的接收对象。用户选过的对象失效时返回 Err（保留草稿、提示重选），绝不自动替用户改选；
    /// 从没选过时按当前方式取第一个可选对象。
    pub(super) fn target_choice(&self)->std::result::Result<Target,&'static str> {
        use crate::language::tr;
        let mode=self.chat.send_mode();
        match self.chat.compose.target {
            // 选定时绑定的会话或任务步骤变了（例如执行人已交给复核人、发起轮切到执行轮）：不按角色改投，提示重选。
            Some(t)=>match self.target_for(t,mode) {
                Ok(seat) if self.chat.compose.bound.is_some_and(|b|b!=(seat.key,seat.step))=>
                    Err(tr("原选的接收对象已换人或换步，草稿已保留，请点「发给」重新选择","The chosen recipient changed (another member or step). Draft kept; pick again with To.")),
                Ok(_)=>Ok(t),
                Err(_) if self.targets().is_empty()=>Err(tr("当前没有可接收的对象，草稿已保留","Nobody can receive this now. Draft kept.")),
                Err(_)=>Err(tr("原选的接收对象已不可用，草稿已保留，请点「发给」重新选择","The chosen recipient is no longer available. Draft kept; pick again with To.")),
            },
            None=>self.targets().first().copied().ok_or(tr("当前没有可接收的对象，草稿已保留","Nobody can receive this now. Draft kept.")),
        }
    }

    /// 界面显示用的接收对象：失效时仍显示用户原选的对象（标为需重选），不偷偷换人。
    pub(super) fn target(&self)->Target {
        self.target_choice().unwrap_or_else(|_|self.chat.compose.target.unwrap_or(Target::Owner))
    }

    pub(super) fn cycle_target(&mut self) {
        use crate::language::tr;
        let list=self.targets();
        self.chat.compose.confirm=None;
        if list.is_empty() { self.info=tr("当前没有可接收的对象，草稿已保留","Nobody can receive this now. Draft kept.").into(); return }
        let now=self.target_choice().ok();
        let next=now.and_then(|n|list.iter().position(|&t|t==n)).map_or(list[0],|i|list[(i+1)%list.len()]);
        self.chat.compose.target=Some(next);
        let mode=self.chat.send_mode();
        self.chat.compose.bound=self.target_for(next,mode).ok().map(|s|(s.key,s.step));
        let missing=[Target::Owner,Target::Current,Target::Next].into_iter().filter(|t|!list.contains(t))
            .filter_map(|t|self.target_for(t,mode).err()).next();
        self.info=match (list.len(),missing) {
            (1,Some(reason))=>format!("{}{}：{reason}",tr("只能发给","Only reachable: "),next.label()),
            _=>format!("{} {}",tr("接收对象：","Send to:"),next.label()),
        };
    }

    /// 主按钮将要做的事。只在 compose_on 时有意义。
    pub(super) fn plan(&self)->Plan {
        use crate::language::tr;
        let c=&self.chat;
        let mode=c.send_mode();
        if mode==Mode::Btw { return Plan::Btw }
        // 规则 27：旧 Host 不接受追加、改发或续发，确认前就说明。
        if let Some(reason)=chat::old_host() { return Plan::Blocked(reason) }
        if !c.relay.live() { return self.plain_plan() }
        if self.speaking() { return Plan::Speak }
        let target=match self.target_choice() { Ok(t)=>t,Err(e)=>return Plan::Blocked(e) };
        let seat=match self.target_for(target,mode) { Ok(s)=>s,Err(e)=>return Plan::Blocked(e) };
        // 后续执行人还没开始：立即调整与稍后发送一样，附在下一步任务里。
        if mode==Mode::Later || target==Target::Next { return Plan::Later(target) }
        let state=workspace::relay::peek(self,&seat,|c|(c.busy && !c.stopping && c.turn==seat.turn || c.busy && !c.stopping && target==Target::Owner,c.native_steer(),c.awaiting(),c.steering()));
        match state {
            None=>Plan::Blocked(tr("暂时读不到对方会话，请稍后再试","That chat is not reachable right now")),
            Some((false,..)) if target==Target::Owner=>Plan::Blocked(tr("发起人正在等成员回复，没有运行中的回合；可改为稍后发送（汇总时一并送达）","The owner is waiting for members. Use Send later (delivered with the summary).")),
            Some((false,..))=>Plan::Blocked(tr("当前执行人还没开始运行或已结束；可改为稍后发送","The current member is not running. Use Send later.")),
            Some((_,_,true,_))=>Plan::Blocked(tr("对方正在等你审批，请先处理审批再调整","Waiting for your approval there. Handle it first.")),
            Some((_,_,_,true))=>Plan::Blocked(tr("上一条追加还在等待确认","The previous steer is still waiting")),
            Some((true,true,..))=>Plan::Steer(seat.agent),
            // 并行分支只支持原生追加：在点确认之前就说明，不先给中断确认再报错。
            Some((true,false,..)) if target==Target::Current && c.relay.parallel_now()=>Plan::Blocked(tr("两位成员并行执行中，这位成员不支持不中断追加，也不能中断改发；可改为稍后发送（汇总时交给发起人）","Members run in parallel; this one cannot be steered or interrupted. Use Send later (to the owner with the summary).")),
            Some((true,false,..))=>Plan::Interrupt(seat.agent),
        }
    }

    /// 主按钮文字。窄按钮用短写法。
    pub(super) fn plan_label(&self,wide:bool)->&'static str {
        use crate::language::tr;
        match self.plan() {
            Plan::Speak=>if wide { tr("插话给两位","Tell both") } else { tr("插话","Tell both") },
            Plan::Btw=>tr("顺便问","Ask BTW"),
            Plan::Steer(_)=>if wide { tr("运行中追加（不中断）","Steer (no stop)") } else { tr("追加·不中断","Steer") },
            Plan::Interrupt(_)=>if wide { tr("中断并改发","Stop & resend") } else { tr("中断并改发","Interrupt") },
            Plan::Later(Target::Next)=>if wide { tr("附加到下一步","Add to next step") } else { tr("附加下一步","Add next") },
            Plan::Later(_)=>tr("稍后发送","Send later"),
            Plan::Blocked(_)=>tr("暂不可发","Unavailable"),
        }
    }

    /// 三态发送的主按钮与 Enter。
    pub(super) fn send_compose(&mut self) {
        use crate::language::tr;
        let text=self.draft.text();
        if text.trim().is_empty() && self.files.empty() { self.info=tr("先写下要发送的内容","Write something first").into(); self.draft.focus(false); return }
        let plan=self.plan();
        if plan==Plan::Btw { self.open_btw(text); return }
        if !self.files.empty() {
            self.info=tr("协作中的补充只发文字，请先移除附件","Team notes are text only. Remove the attachments first.").into();
            return
        }
        match plan {
            Plan::Btw=>unreachable!(),
            Plan::Speak=>match self.chat.relay.speak(self.chat.key,text) {
                Some(both)=>{
                    self.draft.clear();
                    self.info=if both { tr("下一轮转给两位","Goes to both next round") } else { tr("后面没有下一轮了，裁决时交给队长","No more rounds. The lead gets it with the verdict") }.into();
                    self.show_header_info();
                    self.info.clear();
                }
                None=>self.info=tr("讨论已经结束，草稿已保留","The discussion has ended. Draft kept").into(),
            },
            Plan::Blocked(reason)=>self.info=reason.into(),
            Plan::Later(_) if !self.chat.relay.live()=>{ self.queue_plain(); return }
            Plan::Later(target)=>match self.chat.relay.queue_note(self.chat.key,target,text,self.chat.compose.bound.filter(|_|self.chat.compose.target==Some(target))) {
                Ok(seat)=>{
                    self.draft.clear();
                    self.info=if target==Target::Owner { format!("{} · {seat}",tr("已加入稍后发送，汇总时一并送达","Queued; delivered with the summary")) }
                        else { format!("{} · {seat}",tr("已附加到下一步任务，交接时一并送达","Added to the next step; delivered with the hand-off")) };
                }
                Err(e)=>self.info=e.into(),
            },
            Plan::Steer(_)|Plan::Interrupt(_) if !self.chat.relay.live()=>{ self.steer_plain(false); return }
            Plan::Steer(_)|Plan::Interrupt(_)=>{
                let Ok(target)=self.target_choice() else { self.info=tr("协作状态已变化，请核对后再发","Team task changed. Check before sending.").into(); return };
                let Ok(seat)=self.chat.relay.seat(self.chat.key,target) else { self.info=tr("协作状态已变化，请核对后再发","Team task changed. Check before sending.").into(); return };
                let from=self.chat.key;
                let result=workspace::relay::operate(self,&seat,|b|b.steer_now(text,false,from)).unwrap_or(Err(tr("暂时读不到对方会话，草稿已保留","That chat is not reachable. Draft kept.")));
                match result {
                    Ok(Sent::Steered)=>{
                        self.draft.clear();
                        self.info=format!("{} · {}",tr("已运行中追加（不中断），等待确认","Steered without stopping; waiting for confirmation"),seat.label);
                    }
                    Ok(Sent::Confirm)=>{
                        let later=self.defer_seat();
                        self.chat.compose.confirm=Some(Pending { target,seat,later });
                        self.info.clear();
                    }
                    Ok(Sent::Interrupting)=>unreachable!("未确认不会中断"),
                    Err(e)=>self.info=e.into(),
                }
            }
        }
        self.draft.focus(false);
    }

    /// 内联确认后真正中断并改发。确认前对象或轮次变了就不中断。
    pub(super) fn confirm_interrupt(&mut self) {
        use crate::language::tr;
        let Some(p)=self.chat.compose.confirm.take() else { return };
        let text=self.draft.text();
        if text.trim().is_empty() { self.info=tr("草稿已清空，未中断","Draft is empty. Nothing interrupted.").into(); return }
        // 普通单会话：中断本会话这一轮，确认停止后把草稿作为下一条发出。
        if p.seat.key==self.chat.key && !self.chat.relay.live() {
            if p.seat.turn!=self.chat.turn || !self.chat.busy { self.info=tr("这一轮已结束，未中断，草稿已保留","The turn already ended. Nothing interrupted. Draft kept.").into(); return }
            self.steer_plain(true);
            return
        }
        let now=self.chat.relay.seat(self.chat.key,p.target).ok();
        if now.as_ref().is_none_or(|s|(s.key,s.turn)!=(p.seat.key,p.seat.turn)) {
            self.info=tr("协作状态已变化，未中断，草稿已保留","Team task changed. Nothing interrupted. Draft kept.").into();
            return
        }
        let from=self.chat.key;
        match workspace::relay::operate(self,&p.seat,|b|b.steer_now(text,true,from)) {
            Some(Ok(Sent::Interrupting|Sent::Steered))=>{
                self.draft.clear();
                self.info=format!("{} {}{}",tr("正在中断","Interrupting"),p.seat.label,tr("，确认停止后改发调整",", then resending the adjustment once it has stopped"));
            }
            Some(Ok(Sent::Confirm))=>unreachable!(),
            Some(Err(e))=>self.info=e.into(),
            None=>self.info=tr("暂时读不到对方会话，草稿已保留","That chat is not reachable. Draft kept.").into(),
        }
        self.draft.focus(false);
    }

    /// 普通单会话（没有协作）时的主按钮计划。三态控件在普通运行中只用于顺便问，主按钮仍走 send_busy。
    fn plain_plan(&self)->Plan { Plan::Blocked(crate::language::tr("没有进行中的协作","No team task running")) }

    /// 普通单会话：草稿排到本轮结束后发出。
    pub(super) fn queue_plain(&mut self) {
        self.chat.redirect=Some(false);
        self.toggle_queue();
    }

    /// 普通单会话的立即调整。confirmed 为假时与按 Enter 相同（能原生追加就追加，否则先出影响说明）；
    /// 为真时是用户已确认「中断并改发」：排队这段草稿，停止本轮，确认停止后自动发出。
    pub(super) fn steer_plain(&mut self,confirmed:bool) {
        if !confirmed { self.send_busy(false); return }
        self.chat.redirect=Some(false);
        self.toggle_queue();
        self.interrupt_for_queued();
        self.chat.redirect=Some(true);
    }

    /// 普通单会话里不能无中断注入的目标（Gemini，或缺追加能力的旧后台下的 Claude）：先在状态条给出完整影响说明。
    pub(super) fn ask_plain_interrupt(&mut self) {
        let c=&self.chat;
        let seat=Seat { key:c.key,turn:c.turn,pane:self.hwnd,agent:c.agent(),label:format!("{} #{}",c.agent(),c.number),step:Step::Work };
        let later=self.defer_seat();
        self.chat.compose.confirm=Some(Pending { target:Target::Current,seat,later });
        self.info.clear();
    }

    /// 确认条上「改为稍后」会送达的对象：协作中是后续执行人，没有时是汇总时的发起人，记下对方会话与任务步骤；
    /// 普通单会话是本轮结束后排队发出。没有下次接收机会时为 None，按钮不出现。
    fn defer_seat(&self)->Option<Later> {
        let c=&self.chat;
        if !c.relay.live() {
            return c.busy.then(||Later { target:Target::Current,key:c.key,step:Step::Work,label:format!("{} #{}",c.agent(),c.number),plain:true })
        }
        [Target::Next,Target::Owner].into_iter().find_map(|t|self.target_for(t,Mode::Later).ok().map(|s|Later { target:t,key:s.key,step:s.step,label:s.label,plain:false }))
    }

    /// 一键改选「稍后发送（本步完成后发给下一阶段）」：只送到确认条出现时说明的那个对象；
    /// 若这期间换了步、对象变了或已没有下次接收机会，不改投他人，草稿保留并提示重选。
    pub(super) fn defer_interrupt(&mut self) {
        use crate::language::tr;
        let Some(p)=self.chat.compose.confirm.take() else { return };
        let Some(later)=p.later else { self.info=tr("没有下次接收机会，草稿已保留","No later delivery available. Draft kept.").into(); return };
        let (target,key)=(later.target,later.key);
        if later.plain {
            // 普通单会话：确认条出现时就是普通会话，且仍是同一会话的同一轮，才排到本轮结束后发出。
            if self.chat.relay.live() || !self.chat.busy || self.chat.key!=key || self.chat.turn!=p.seat.turn {
                self.info=tr("会话状态已变化，未改为排队，草稿已保留","The chat changed. Not queued; draft kept.").into();
                return
            }
            self.queue_plain();
            return
        }
        // 协作中的稍后对象：协作已结束或换了任务，不盲目转入普通排队，保留文字提示重选。
        if !self.chat.relay.live() {
            self.info=tr("协作已结束，原定的稍后接收对象已失效，草稿已保留","The team task ended; the later recipient is gone. Draft kept.").into();
            return
        }
        let same=self.target_for(target,Mode::Later).is_ok_and(|s|(s.key,s.step)==(key,later.step));
        if !same {
            self.info=tr("协作已换步，原定的稍后接收对象已变化，草稿已保留，请重新选择","The team moved on and the later recipient changed. Draft kept; choose again.").into();
            return
        }
        let text=self.draft.text();
        let files=std::mem::take(&mut self.files);
        self.draft.clear();
        self.set_mode(Mode::Later);
        // 稍后发送原有的草稿不丢：放进暂存，再发这一段。
        let (old,old_files)=(self.draft.text(),std::mem::take(&mut self.files));
        if !old.is_empty() || !old_files.empty() { self.chat.compose.held.push((old,old_files)); }
        self.draft.replace(&text);
        self.files=files;
        self.poll_files();
        self.chat.compose.target=Some(target);
        self.chat.compose.bound=Some((key,later.step));
        self.send_compose();
        if !self.draft.text().is_empty() { return }
        self.info=format!("{} · {}",tr("已改为稍后发送","Changed to send later"),later.describe());
    }

    pub(super) fn dismiss_interrupt(&mut self) {
        self.chat.compose.confirm=None;
        self.info=crate::language::tr("未中断，草稿已保留","Nothing interrupted. Draft kept.").into();
        self.draft.focus(false);
    }

    /// 规则 14 的入口：主输入框以「顺便问」发送。打开 BTW 抽屉并经只读通道直接发出，不发给本会话或任何协作成员；
    /// 发不出时草稿留在主输入框。附件不随顺便问发送。
    pub(super) fn open_btw(&mut self,question:String) {
        use crate::language::tr;
        if !self.files.empty() { self.info=tr("顺便问只发文字，请先移除附件","BTW is text only. Remove the attachments first.").into(); return }
        self.open_btw_panel(None,true);
        match self.btw_ask(question) {
            Ok(())=>{ self.draft.clear(); self.info=tr("已在顺便问里提问，主任务不受影响","Asked in BTW. The main task is unchanged.").into(); }
            Err(e)=>self.info=e,
        }
    }

    /// 三态控件只在运行中或协作中出现。之后其他主发送方式的草稿放进暂存（可「换草稿」取回），协作结束时没交接的补充也放回来。
    /// 规则 11/14–16：顺便问的草稿（无论在输入框里还是隐藏着）始终保持 BTW 身份，移进本会话的 BTW 草稿，
    /// 输入框换回主发送方式自己的草稿；绝不留在主输入框里等着被 Enter 发给主任务。
    pub(super) fn settle_compose(&mut self) {
        for i in 0..=self.sessions.others.len() {
            let c=self.slot_mut(i);
            let returned=c.relay.take_returned(c.key);
            if !returned.is_empty() {
                for text in returned { c.spare.push_back((text,Default::default())); }
                c.status=crate::language::tr("协作已结束，未送达的补充已放回暂存草稿","Team task ended. Undelivered notes are back in saved drafts.").into();
            }
            if c.busy || c.relay.live() { continue }
            c.compose.confirm=None;
            // 协作结束：选定的接收对象与绑定的会话、步骤都随之失效。
            c.compose.target=None;
            c.compose.bound=None;
            if c.compose.btw { self.leave_btw_mode(i); }
            let c=self.slot_mut(i);
            let btw=std::mem::take(&mut c.compose.drafts[Mode::Btw.index()]).0;
            c.btw_draft=chat::join_btw(&c.btw_draft,&btw);
            let held=std::mem::take(&mut c.compose.held);
            for d in c.compose.drafts.iter_mut().map(std::mem::take).chain(held) {
                if !d.0.is_empty() || !d.1.empty() { c.spare.push_back(d); }
            }
        }
    }

    /// 把第 i 个会话输入框里的顺便问文字移进它的 BTW 草稿，输入框换回主发送方式的草稿，退出顺便问模式。
    pub(super) fn leave_btw_mode(&mut self,i:usize) {
        let shown=self.slot(i).active;
        let main=if self.slot(i).redirect() { Mode::Steer } else { Mode::Later };
        let (text,files)=if shown { (self.draft.text(),std::mem::take(&mut self.files)) }
            else { let c=self.slot_mut(i); (std::mem::take(&mut c.draft),std::mem::take(&mut c.files)) };
        let c=self.slot_mut(i);
        c.btw_draft=chat::join_btw(&c.btw_draft,&text);
        c.compose.btw=false;
        // 顺便问不带附件：留下的附件交回主草稿。
        let (main_text,mut main_files)=std::mem::take(&mut c.compose.drafts[main.index()]);
        if main_files.empty() { main_files=files; } else if !files.empty() { c.spare.push_back((String::new(),files)); }
        if shown {
            self.draft.replace(&main_text);
            self.files=main_files;
            self.poll_files();
            self.sync_draft_badge();
            if !text.trim().is_empty() {
                self.info=crate::language::tr("任务已结束，未发的顺便问已移到 BTW 输入框（Ctrl+B 打开），不会发给主对话","Task ended. Your unsent BTW question moved to the BTW box (Ctrl+B); it will not go to the chat.").into();
            }
        } else {
            let c=self.slot_mut(i);
            c.draft=main_text;
            c.files=main_files;
        }
    }

    /// 输入框处于顺便问模式时的 Enter 与主按钮：不论主任务处于什么状态（审批、排队、停止中、已结束），都只发往 BTW。
    pub(super) fn send_btw_draft(&mut self) {
        let text=self.draft.text();
        if text.trim().is_empty() { self.info=crate::language::tr("先写下要问的内容","Write a question first").into(); self.draft.focus(false); return }
        self.open_btw(text);
    }

    /// 状态条上的发送控件：排队时只有「查看」；运行中或协作中是三段发送方式，协作中再加接收对象；待确认中断时是确认条。
    pub(super) fn send_controls(&self,w:f32,bottom:f32)->Vec<([f32;4],Ctl,String)> {
        use crate::language::tr;
        let c=&self.chat;
        let relay=c.relay.live();
        if !c.active || c.menu || c.stopping || c.steering() || c.tasks.pending().is_some() || !(c.busy || relay) { return Vec::new() }
        if self.speaking() { return Vec::new() }
        let small=self.fonts.metrics.small;
        let width=|s:&str|(mono_width(s,small)*0.86+16.).round();
        let mut right=w-12.;
        match self.request_target() {
            Some(0) if relay && !c.busy=>right=w-104.-6.,
            Some(_)=>return Vec::new(),
            None=>{}
        }
        let mut out=Vec::new();
        let push=|items:Vec<(Ctl,String)>,right:&mut f32,out:&mut Vec<([f32;4],Ctl,String)>|{
            for (ctl,label) in items.into_iter().rev() {
                let wd=width(&label);
                *right-=wd;
                out.push(([*right,bottom-30.,wd,26.],ctl,label));
                *right-=4.;
            }
        };
        if let Some(p)=&c.compose.confirm {
            let wide=w>=900.;
            let mut items=vec![(Ctl::Confirm,tr("确认中断并改发","Interrupt & resend").into())];
            // 「改为稍后」只在确有下次接收机会时出现。
            // 按钮上写明稍后具体交给谁（后续执行人或发起人），不再含糊写「下一阶段」。
            if let Some(l)=&p.later {
                let defer=if l.plain { tr("改为排队","Queue").to_string() }
                    else if wide { format!("{}（{}）",tr("改为稍后","Send later"),l.describe()) }
                    else { format!("{}{}",tr("稍后给","Later→"),l.target.short()) };
                items.push((Ctl::Defer,defer));
            }
            items.push((Ctl::Dismiss,tr("取消","Cancel").into()));
            push(items,&mut right,&mut out);
            return out
        }
        if c.queued() && !relay { push(vec![(Ctl::View,tr("查看","View").into())],&mut right,&mut out); return out }
        let compact=w<760.;
        let mut items=Vec::new();
        let notes=if relay { c.relay.notes() } else { 0 };
        for m in Mode::ALL {
            // 已留下、尚未交接的补充条数挂在「稍后发送」上。
            let label=if m==Mode::Later && notes>0 { format!("{} {notes}",m.label(compact)) } else { m.label(compact).to_string() };
            items.push((Ctl::Mode(m),label));
        }
        let target=relay && c.send_mode()!=Mode::Btw;
        if target {
            let t=self.target();
            let stale=self.target_choice().is_err() && c.compose.target.is_some();
            let label=if compact { format!("→ {}{}",t.label(),if stale { "?" } else { "" }) } else { format!("{} {}{} ⇄",tr("发给","To"),t.label(),if stale { tr("（需重选）"," (pick again)") } else { "" }) };
            items.push((Ctl::Target,label));
        }
        let start=right;
        push(items.clone(),&mut right,&mut out);
        // 极窄时把三种方式收成一个轮换按钮，接收对象仍保留（不再拿掉对象入口）。
        if right<40. {
            out.clear();
            right=start;
            let mode=c.send_mode();
            let next=Mode::ALL[(mode.index()+1)%Mode::ALL.len()];
            let mut narrow=vec![(Ctl::Mode(next),format!("{}⇄",mode.label(true)))];
            if target { narrow.push((Ctl::Target,format!("→{}",self.target().short()))); }
            push(narrow,&mut right,&mut out);
        }
        out
    }

    /// 内联影响说明按可用宽度完整换行（中英文都按字符折行，不截断）。measure 返回一段文字的显示宽度。
    pub(super) fn wrap_notice(text:&str,room:f32,measure:impl Fn(&str)->f32)->Vec<String> {
        let mut lines=Vec::new();
        let mut line=String::new();
        for ch in text.chars() {
            line.push(ch);
            if measure(&line)>room && line.chars().count()>1 {
                line.pop();
                // 英文尽量在空格处断开。
                let cut=line.rfind(' ').filter(|&i|i>0 && ch!=' ' && line.is_ascii());
                if let Some(i)=cut { let rest=line[i+1..].to_string(); line.truncate(i); lines.push(std::mem::take(&mut line)); line=rest; }
                else { lines.push(std::mem::take(&mut line)); }
                if ch!=' ' || !line.is_empty() { line.push(ch); }
            }
        }
        if !line.is_empty() { lines.push(line); }
        lines
    }

    /// 内联影响说明（待确认中断时显示在状态条左侧）。
    pub(super) fn interrupt_notice(&self)->Option<String> {
        use crate::language::tr;
        let p=self.chat.compose.confirm.as_ref()?;
        let later=match &p.later {
            None=>tr("。没有下次接收机会，不能改为稍后发送",". No later delivery is available.").to_string(),
            Some(l) if l.plain=>tr("；也可改为排队，本轮结束后发出","; or queue it for after this turn").to_string(),
            Some(l)=>format!("{}{}",tr("；也可改为稍后发送，","; or send it later "),l.describe()),
        };
        Some(format!("{} {}{}{later}",tr("中断","Interrupt"),p.seat.label,tr("：将中止当前未完成的生成和工具调用，已产生的改动会保留",": stops the unfinished reply and tool calls; changes already made are kept")))
    }

    /// 点中状态条上的发送控件。
    pub(super) fn click_send_control(&mut self,ctl:Ctl) {
        match ctl {
            Ctl::View=>self.view_queue(),
            Ctl::Mode(m)=>self.set_mode(m),
            Ctl::Target=>self.cycle_target(),
            Ctl::Confirm=>self.confirm_interrupt(),
            Ctl::Defer=>self.defer_interrupt(),
            Ctl::Dismiss=>self.dismiss_interrupt(),
        }
    }
}

#[cfg(test)]
mod tests;
