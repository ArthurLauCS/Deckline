use super::*;
use crate::language::tr;

#[derive(Clone,Copy)]
pub(super) enum Worker { New(&'static str), Existing(Address), Chain(Address,Address), Parallel(Address,Address), Invite(Invite) }

#[derive(Clone,Copy)]
pub(super) enum Invite { One(&'static str), Chain, Parallel }

impl Job {
    pub(super) fn display_action(&self)->&'static str {
        if !crate::language::is_en() { return self.action_name() }
        if self.state==State::Partial { return "Needs review" }
        if self.state==State::Parallel { return "In parallel" }
        if !self.direct { return self.step.display_title() }
        match self.step {
            Step::Plan=>"Starting",Step::Report=>"Returning reply",
            Step::Work if self.followup=>"Following up",
            Step::Work if self.chain()=>"Step 1/2",Step::Review if self.chain()=>"Step 2/2",
            Step::Work if self.people.len()==3=>"Step 2",Step::Review=>"Step 3",_=>"In a relay",
        }
    }

}

/// 协作的过程记录一律按中文写下和保存，英文界面显示时才译，重启前写下的也一样。认不出的保持原样。
pub(super) fn display_log(line:&str)->String {
    if crate::language::is_en() && let Some(text)=english_log(line) { text } else { line.into() }
}

fn english_log(line:&str)->Option<String> {
    // 用户留的补充：给谁的，开头写了什么。里面是用户自己的话，先认出来，后面的固定写法不碰它。
    for (zh,en) in [("稍后发送 · ","Send later"),("已附上，待对方接收 · ","Attached, awaiting receipt")] {
        if let Some((to,text))=line.strip_prefix(zh).and_then(|s|s.split_once(" · ")) {
            let to=Target::ALL.into_iter().map(Target::names).find(|n|n[0]==to).map_or(to,|n|n[1]);
            return Some(format!("{en} · {to} · {text}"))
        }
    }
    if let Some(text)=english_reason(line) { return Some(text.into()) }
    if let Some(text)=debate::english_log(line) { return Some(text) }
    // 开头几行：谁发起、交给谁、改哪个文件。
    if let Some((id,owner))=line.strip_prefix("协作 ").and_then(|s|s.strip_suffix(" 发起")).and_then(|s|s.split_once(' ')) { return Some(format!("Team {id} · Owner: {owner}")) }
    if let Some((id,rest))=line.strip_prefix("任务 ").and_then(|s|s.split_once(' ')) && let Some((owner,rest))=rest.split_once(" 发起 · ") {
        let (worker,review)=rest.strip_suffix(" · Claude 复核").map_or((rest,""),|w|(w," · Claude reviews"));
        return Some(format!("Task {id} · Owner: {owner} · Worker: {}{review}",worker.strip_suffix(" 执行")?))
    }
    if let Some(who)=line.strip_prefix("独立复核 ") { return Some(format!("Independent review by {who}")) }
    if let Some(scope)=line.strip_prefix("修改范围 ") { return Some(format!("Edit scope {scope}")) }
    if let Some(order)=line.strip_suffix(" → 原会话").filter(|s|s.split(" → ").flat_map(|s|s.split(" + ")).all(is_seat)) { return Some(format!("{order} → Original chat")) }
    if let Some(route)=line.strip_prefix("已派单 · ") { return Some(format!("Dispatched · {}",english_route(route))) }
    if let Some((id,n))=line.strip_prefix("追问 ").and_then(|s|s.strip_suffix(" 份回复")).and_then(|s|s.split_once(" 的第 ")) { return Some(format!("Follow-up on reply {n} of {id}")) }
    if let Some(n)=line.strip_prefix("已确认只回传第 ").and_then(|s|s.strip_suffix(" 份，未重新请求")) { return Some(format!("Returning reply {n} only. Not requested again")) }
    if let Some(change)=line.strip_suffix(" · 已确认替换，仅补发失败项") { return Some(format!("{change} · Replacement confirmed for failed task only")) }
    if let Some((seat,cause))=line.split_once(" · 未交付原因：") && is_seat(seat) { return Some(format!("{seat} · Not delivered: {cause}")) }
    if let Some((seat,why))=line.strip_suffix("，调整未改发，已放回写下它的会话").and_then(|s|s.split_once(" · ")) {
        return Some(format!("{seat} · {}. Adjustment not sent, returned to the chat that wrote it",state_text(why)))
    }
    // 写入文件的那一步：「步骤 · 座位 · 已写入并回读 · 第 N 次」。
    if let Some((head,n))=line.strip_suffix(" 次").and_then(|s|s.split_once(" · 已写入并回读 · 第 ")) && let Some((step,seat))=head.split_once(" · ") {
        return Some(format!("{} · {seat} · Written and read back · write {n}",english_step(step)?))
    }
    let (source,state)=line.rsplit_once(" · ")?;
    let state=english_state(state)?;
    if is_seat(source) { return Some(format!("{source} · {state}")) }
    // 「步骤 · 座位」，并行的是「序号 · 座位」。
    if let Some((head,seat))=source.rsplit_once(" · ") && is_seat(seat) {
        let head=if head.bytes().all(|b|b.is_ascii_digit()) { head } else { english_step(head)? };
        return Some(format!("{head} · {seat} · {state}"))
    }
    // 退出时停在哪一步：「编号 · 座位 · 步骤」。
    if let [id,seat,step]=source.split(" · ").collect::<Vec<_>>()[..] && is_seat(seat) { return Some(format!("{id} · {seat} · {} · {state}",english_step(step)?)) }
    // 「第 2 步 Codex #3」。
    let (step,seat)=source.split_at(source.rmatch_indices(' ').nth(1)?.0);
    is_seat(&seat[1..]).then_some(())?;
    Some(format!("{}{seat} · {state}",english_step(step)?))
}

/// 「Codex #3」这样的会话名，老一点的记录只写了哪一家。
fn is_seat(s:&str)->bool {
    let (agent,n)=s.split_once(" #").unwrap_or((s,"1"));
    crate::roles::AGENTS.contains(&agent) && !n.is_empty() && n.bytes().all(|b|b.is_ascii_digit())
}

fn english_step(name:&str)->Option<&str> {
    Some(match name {
        "发起中"=>"Starting","回传中"=>"Returning reply","追问中"=>"Following up","并行中"=>"In parallel","待核对"=>"Needs review","协作中"=>"In a relay",
        "第 1/2 步"=>"Step 1/2","第 2/2 步"=>"Step 2/2","第 2 步"=>"Step 2","第 3 步"=>"Step 3",
        _ if name.is_ascii()=>name,
        _=>[Step::Plan,Step::Work,Step::Review,Step::Revise,Step::Report,Step::Clarify].into_iter().find(|s|s.title()==name)?.display_title(),
    })
}

/// 某一步走到哪了。
fn english_state(state:&str)->Option<&str> {
    if let Some(text)=english_reason(state) { return Some(text) }
    Some(match state {
        "请发起人答疑"=>"Asked owner for clarification","等你回答"=>"Waiting for answer","用户已回答"=>"Answered by user",
        "未保存，等你回答"=>"Not saved. Waiting for answer","已答复，返回原步骤"=>"Answered. Resuming previous step",
        "等你审批"=>"Waiting for your approval","已确认，正在写入"=>"Confirmed. Writing","正在写入"=>"Writing",
        "后续已暂停"=>"Next steps paused","正在保存回答"=>"Saving answer","已接收"=>"Received",
        _=>{ let text=state_text(state); return (text!=state).then_some(text) }
    })
}

fn english_route(route:&str)->String {
    if let Some(name)=route.strip_prefix("单独提问 · ") { return format!("Solo · {name}") }
    if let Some(names)=route.strip_prefix("并行 · ") { return format!("Parallel · {names}") }
    if let Some(names)=route.strip_prefix("依次 · ") { return format!("In order · {names}") }
    if let Some(names)=route.strip_prefix("拉群讨论 · ") { return format!("Debate · {names}") }
    route.into()
}

/// 复核结论和改发结果的写法，按界面语言。
pub(super) fn state_text(state:&str)->&str {
    if !crate::language::is_en() { return state }
    match state {
        "退回原执行者"=>"sent back to the worker","通过"=>"passed","仍未通过，请人工核对"=>"still not passed, please check it yourself",
        "守卫结果未通过"=>"Git action not approved","本轮已自然完成"=>"The turn had already finished","工作目录已移走"=>"Project folder moved",
        "成员或权限已变化"=>"Member or access changed","本轮失败"=>"The turn failed","连接中断，未确认停止"=>"Connection lost, stop not confirmed",
        other=>other,
    }
}

/// 工作台写进过程记录的固定状态和结束原因。
pub(super) fn english_reason(text:&str)->Option<&'static str> {
    Some(match text {
        "仓库、分支或远端配置已变化，后续步骤未发送，请核对实际结果"=>"Repository, branch or remote changed. Next steps not sent. Check the actual result",
        RELAY_REFUSED=>"The chat could not start. Not sent again. Its status and the team history show the reason",
        "两份回复均未交付，已停止回传"=>"Neither reply was delivered. Nothing returned",
        "会话仍在加载，未发送"=>"Chat still loading. Not sent",
        "无法启动接力计时器"=>"Could not start the relay timer",
        "回复未交接"=>"Reply not handed off",
        "未收到完整回复"=>"No complete reply received",
        "回复已交给 CLI 里的会话"=>"Reply handed to the chat in the CLI",
        "已确认停止，改发调整"=>"Stop confirmed. Sending your adjustment",
        "已恢复收到的回复，等待你选择回传内容，未重新派发"=>"Replies restored. Choose what to return. Nothing sent again",
        "本步已经问过用户，仍有疑问，请人工核对"=>"This step already asked you once and still has questions. Please check it yourself",
        "提问编号或内容不完整，未转发，请核对本轮"=>"The question's number or text is incomplete. Not forwarded. Check this turn",
        "接力提问或答疑过长，未截断转发，请人工核对"=>"The question or answer is too long. Not cut or forwarded. Please check it yourself",
        "这一步不能继续自动追问，已停止接力，请核对"=>"This step can't ask again. Relay stopped. Please check it",
        "文件已改，复核缺少明确结论或依据"=>"File changed, but the review gave no clear verdict or basis",
        "文件已改，返工后复核仍未通过"=>"File changed, but the review still did not pass after the rework",
        "汇总期间文件已变化，原复核结论已过期，请重新核对"=>"The file changed during the summary. The review is out of date. Check it again",
        "接力已暂停，请先继续接力，再确认修改"=>"Relay paused. Resume it before confirming the edit",
        "修改已失效"=>"The edit is no longer valid","修改已处理"=>"The edit was already handled",
        "修改回执过长，复核会话无法接收，本次未写入"=>"The edit record is too long for the reviewer. Nothing written",
        "无法开始写入，文件未修改"=>"Could not start writing. File unchanged",
        "未找到修改记录"=>"No record of the edit","未找到写入记录"=>"No record of the write",
        "写入中断，请核对目标文件"=>"Writing was interrupted. Check the target file",
        "目标文件已变化，已停止接力，请重新核对"=>"The target file changed. Relay stopped. Check it again",
        "请选择工作树内已有的普通 UTF-8 文件，最大 1 MB"=>"Choose an existing plain UTF-8 file in the worktree, up to 1 MB",
        "修改格式或编号不符，未写入，请核对执行结果"=>"The edit's format or number does not match. Nothing written. Check the result",
        "文件为只读，请选择可写文件"=>"The file is read-only. Choose a writable one",
        "文件换行格式不一致，已停止接力"=>"The file mixes line endings. Relay stopped",
        "没有匹配的完整原文，未写入"=>"The original text was not found. Nothing written",
        "原文有多处匹配，未写入"=>"The original text matches more than once. Nothing written",
        "修改后超过 1 MB，本次未写入"=>"The result would exceed 1 MB. Nothing written",
        "未能替换文件，请核对原文件及占用情况"=>"Could not replace the file. Check the original and whether it is in use",
        "已替换文件，但回读未通过，请核对磁盘内容"=>"File replaced, but reading it back failed. Check what is on disk",
        "Git 目标已变化，已暂停交给下一步"=>"Git target changed · Handoff paused",
        "第 1 步 Git 操作被拒绝，已暂停交给下一步"=>"Step 1 Git denied · Handoff paused",
        "第 1 步 Git 确认超时，已暂停交给下一步"=>"Step 1 Git timed out · Handoff paused",
        "第 1 步 Git 弹窗创建失败，已暂停交给下一步"=>"Step 1 Git dialog failed · Handoff paused",
        "Git 操作未通过，已暂停"=>"Git action blocked. Paused.",
        "上次执行结果待核对，未自动重发"=>"Check the last result. Nothing was resent",
        "已发出，等待接收"=>"Awaiting receipt","已接收，处理中"=>"Working","已回复"=>"Replied","未交付"=>"Not delivered",
        "待发送"=>"Ready to send","等待响应"=>"Waiting for response","处理中"=>"Working","待接收"=>"Awaiting receipt",
        "回复超过 128 KB"=>"Reply exceeds 128 KB","回复为空"=>"Empty reply","本轮未完成"=>"Turn not finished","上次未交付"=>"Not delivered",
        "回复已送回原会话"=>"Reply returned to the original chat",
        "已回到发起会话，汇总已交付"=>"Back in the original chat. Summary delivered",
        "已取消后续接力，当前操作请在原会话核对"=>"Next steps cancelled. Check the current step in its chat",
        "已取消后续接力，当前操作仍可完成"=>"Next steps cancelled. The current step can still finish",
        "已取消后续步骤，未提交本次请求"=>"Next steps cancelled. This request was not submitted",
        "用户取消了接力，未提交回答"=>"Relay cancelled. No answer submitted",
        "发起轮已中断，不再自动回传"=>"Owner turn interrupted. No automatic return",
        "接力中断，后续未发送，请核对本步结果"=>"Relay interrupted. Next step not sent. Check this step",
        "文件已改，复核未完成，请检查失败或被拒绝的操作"=>"Files changed but review incomplete. Check failed or denied actions",
        "回复超过 128 KB，未自动回传。请查看原文，选中部分内容再复制到草稿"=>"Reply exceeds 128 KB and was not returned. Open it and copy the parts you need",
        "最终回复为空，未发送给下一位"=>"Final reply was empty. Not sent on",
        "接力会话已关闭，后续未发送"=>"Relay chat closed. Next step not sent",
        "窗口正在切换，未发送"=>"Window was switching. Not sent",
        "原会话或轮次已更换，未改投其他会话"=>"Original chat or turn changed. Not sent elsewhere",
        "会话已休眠，未发送"=>"Chat is asleep. Not sent",
        "无法核对原接力记录，未继续发送"=>"Can't verify the relay record. Stopped",
        "会话有草稿，未发送"=>"Chat has a draft. Not sent",
        "原接力会话已不可用，后续未发送"=>"Relay chat unavailable. Next step not sent",
        "项目目录不存在，后续未发送"=>"Project folder missing. Next step not sent",
        "交接内容过长，请在原会话核对，未截断发送"=>"Handoff too long. Not truncated or sent",
        "系统已休眠，派单已停止，已收到的回复可查看"=>"System slept. Dispatch stopped. Received replies are kept",
        "已拒绝本次修改，后续已取消，之前已写入的内容保留"=>"Edit rejected. Next steps cancelled. Earlier writes kept",
        "未核实本轮完整答复，已停发"=>"Final reply unverified. Delivery stopped",
        "成员或轮次已变，已停发"=>"Session or turn changed. Delivery stopped",
        _=>return None,
    })
}

impl Branch {
    pub(super) fn display_label(&self)->&'static str {
        if !crate::language::is_en() { return self.label() }
        match self {
            Self::Ready=>"Ready to send",Self::Pending { warned:true,.. }=>"Waiting for response",
            Self::Pending { accepted:true,.. }=>"Working",Self::Pending { .. }=>"Awaiting receipt",
            Self::Done(text) if text.len()>MAX_REPLY=>"Reply exceeds 128 KB",
            Self::Done(_)=>"Replied",Self::Failed(EMPTY_REPLY)=>"Empty reply",Self::Failed(_)=>"Not delivered",
        }
    }
}

pub(super) fn peers(owner:&str)->[&'static str;2] {
    match owner { "Claude"=>["Codex","Gemini"],"Codex"=>["Claude","Gemini"],_=>["Codex","Claude"] }
}

#[derive(Clone)]
pub(super) struct Start {
    pub scope:u64,
    pub source:Address,
    pub target:HWND,
    pub draft:Rc<String>,
    pub expanded:Option<Rc<(String,String)>>,
    pub epoch:u64,
}

impl Start {
    fn limit(&self,agent:&str)->Permission {
        let mask=crate::dispatch::read_only(&self.draft) | self.expanded.as_ref().map_or(0,|p|crate::dispatch::read_only(&p.0)) | crate::roles::read_only();
        if mask & crate::dispatch::agent_bit(agent)!=0 { Permission::Read } else { self.source.access() }
    }

    fn member_label(&self,addr:Address)->String {
        let mode=addr.access().capped(self.limit(addr.agent));
        if mode==addr.access() { return mode.label().into() }
        format!("{} · {}",crate::language::tr("另开","New"),mode.label())
    }
}

pub(in crate::window::workspace) struct Action(HWND,Command);
enum Command {
    Draft(Address,bool),
    Takeover(Address,&'static str),
    Begin(Start,Worker,bool),
    Pair(Start,Address),
    Invite(Start,Invite),
    Follow(Start,Shared,Address),
    ChooseThird(Start,Address),
    Chain(Start,Address,Address),
    Parallel(Start,Address,Address),
    UseOne(Shared,usize),
    Replace(Shared,Address,Address,&'static str,u64),
    Presets(Start),
    Develop(Start,&'static str),
    Pause(Shared,State,bool),
    Cancel(Shared,State),
    Visit(Shared,Address),
    Inspect(Shared,Address),
    Handle(Shared,Address,u64),
    History(u64,usize,usize,bool),
}

pub(in crate::window::workspace) struct Row {
    pub title:String,
    pub command:Option<Action>,
    pub children:Vec<Row>,
}

impl Row {
    fn label(title:impl Into<String>)->Self { Self { title:title.into(),command:None,children:Vec::new() } }
    fn action(title:impl Into<String>,from:HWND,cmd:Command)->Self {
        Self { title:title.into(),command:Some(Action(from,cmd)),children:Vec::new() }
    }
}

fn occupied(a:&App,c:&chat::Chat)->Option<&'static str> {
    if c.relay.live() || c.relay.background() { Some(crate::language::tr("协作中","In a relay")) }
    else if a.slot_draft(c) { Some(crate::language::tr("有草稿","Has draft")) }
    else { unavailable_reason(c) }
}

pub(super) fn choices(a:&App,start:&Start)->Vec<Row> {
    use crate::language::tr;
    let from=start.source.pane;
    let mut help=Row::label(tr("发给对方并回传","Send and return reply"));
    let mut discuss=Row::label(tr("多方讨论","Group discussion"));
    let mut develop=Row::label(tr("研发协作","Development"));
    let [first,second]=peers(start.source.agent);
    discuss.children.push(Row::label(format!("{} · {first} {} + {second} {}",tr("新建两位参与者","Two new chats"),start.limit(first).label(),start.limit(second).label())));
    discuss.children.push(Row::action(tr("同时回答，收齐后回传","Ask both in parallel"),from,Command::Invite(start.clone(),Invite::Parallel)));
    discuss.children.push(Row::action(format!("{} · {first} → {second}",tr("依次接力","In order")),from,Command::Invite(start.clone(),Invite::Chain)));
    help.children.push(Row::label(if start.expanded.is_some() { tr("共享问题、粘贴内容和技能","Shares the prompt, pasted text and skills") }
        else { tr("共享问题和上条回复","Shares the prompt and previous reply") }));
    let mut blocked=Vec::new();
    let mut manual=Some(Row::label(tr("已有会话","Choose an existing participant, then a third chat")));
    for n in 0..=a.sessions.others.len() {
        let c=a.slot(n);
        if !a.listed(c) || c.relay.background() || c.marks.archived { continue }
        let target=Address::at(a,c);
        let title=a.slot_title(c).lines().next().unwrap_or("");
        if let Some(reason)=occupied(a,c) {
            blocked.push(Row::label(format!("{} · {reason} · {title}",target.seat())));
            continue
        }
        let current=if c.active { tr("当前 ","Current ") } else { "" };
        let label=format!("{current}{} {} · {title}",target.seat(),start.member_label(target));
        help.children.push(Row::action(format!("{} {label}",tr("发给","Send to")),from,Command::Pair(start.clone(),target)));
        if let Some(header)=manual.take() { discuss.children.push(header); }
        discuss.children.push(Row::action(label,from,Command::ChooseThird(start.clone(),target)));
    }
    for agent in ["Codex","Claude","Gemini"] {
        help.children.push(Row::action(format!("＋ {} {agent} · {}",tr("新建","New"),start.limit(agent).label()),from,Command::Invite(start.clone(),Invite::One(agent))));
    }
    help.children.extend(blocked);
    if start.expanded.is_some() {
        develop.children.push(Row::label(tr("仅支持纯文字","Remove pasted blocks and skills to start development")));
    } else {
        develop.children.push(Row::action(tr("分工分析与复核…","Analysis and review…"),from,Command::Presets(start.clone())));
        develop.children.push(Row::label(tr("单文件 · 确认后写入","Quick edit · Confirm before writing one file")));
        develop.children.push(Row::action(tr("Codex 提议修改 → Claude 复核","Codex proposes → Claude reviews"),from,Command::Develop(start.clone(),"Codex")));
        develop.children.push(Row::action(tr("Claude 提议修改 → Codex 复核","Claude proposes → Codex reviews"),from,Command::Develop(start.clone(),"Claude")));
    }
    vec![help,discuss,develop]
}

// 定向追问直接交给原答复者，省去发起会话先生成一轮。两席都要仍在原轮次。
fn can_follow(a:&App,c:&chat::Chat,prior:&Shared)->bool {
    if !c.relay.job.as_ref().is_some_and(|p|Rc::ptr_eq(p,prior)) { return false }
    let j=prior.borrow();
    if j.entry.is_some() { archive::reusable(a,c,&j.id) }
    else { occupied(a,c).is_none() }
}

pub(super) fn follow(start:Start,prior:&Shared,peer:Address)->Check<Shared> {
    let from=start.source;
    let Some((d,side))=owner(from.pane) else { return Err(tr("原会话已关闭","The original chat is closed")) };
    if start.scope!=crate::guard::Scope::stamp(crate::projects::real(&d.dir)) { return Err(tr("仓库、分支或远端配置已变化，未追问","Repository, branch or remote changed. Not sent.")) }
    if start.epoch!=POWER_EPOCH.get() || panes::visible().is_none_or(|p|p[side].hwnd!=from.pane || p[1-side].hwnd!=start.target)
        || d.panes[peer.side].hwnd!=peer.pane { return Err(tr("项目或窗口已切换，请重新选择","The project or window switched. Choose again.")) }
    let index={
        let old=prior.borrow();
        let Some(i)=old.people[1..].iter().position(|a|*a==peer) else { return Err(tr("找不到原答复者","The original answerer was not found")) };
        if old.scope!=start.scope || !old.delivered || old.state!=State::Ended || old.people[0]!=from ||
            old.parallel.as_ref().is_some_and(|p|!matches!(p[i],Branch::Done(_))) { return Err(tr("原协作已变化，请重新选择","The original team task changed. Choose again.")) }
        i
    };
    let same=|c:&chat::Chat|c.relay.job.as_ref().is_some_and(|p|Rc::ptr_eq(p,prior));
    {
        let a=d.apps[side].try_borrow().map_err(|_|tr("请稍后重试","Try again in a moment"))?;
        if from!=Address::at(&a,&a.chat) || !same(&a.chat) || !source_available(&a.chat) || !handoff::conversation(&a) ||
            start.draft.trim().is_empty() || a.draft.text()!=*start.draft || expanded_prompt(&a,&start.draft)!=start.expanded ||
            start.expanded.is_none() && (!a.files.empty() || attachments::pasted(&start.draft)) { return Err(tr("追问或原会话已变化，请重新选择","The question or the chat changed. Choose again.")) }
    }
    let mut combined=start.expanded.as_ref().map_or(&*start.draft,|v|&v.0).clone();
    if too_long(peer,&combined) { return Err(tr("追问内容过长，请缩短后再发","The follow-up is too long. Shorten it first.")) }
    append_reply(&mut combined,&peer.seat(),"x");
    if too_long(from,&combined) { return Err(tr("内容过长，无法附上回复","Too long to attach the reply")) }
    let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|tr("无法创建追问编号","Could not create a follow-up number"))?);
    let mut j=Job::new(id[..8].into(),vec![from,peer],(*start.draft).clone());
    j.direct=true;
    j.followup=true;
    j.step=Step::Work;
    let limit=start.limit(peer.agent);
    j.expanded=start.expanded;
    j.log.push(format!("追问 {} 的第 {} 份回复",prior.borrow().id,index+1));
    let (peer,dedicated,old_archive,old_count,fresh)={
        let mut a=d.apps[peer.side].try_borrow_mut().map_err(|_|tr("请稍后重试","Try again in a moment"))?;
        let n=peer.locate(&a).ok_or(crate::language::tr("对方已开始新一轮，未发送","The other chat started a new turn. Not sent."))?;
        let c=a.slot(n);
        if !can_follow(&a,c,prior) { return Err(tr("原答复者正在工作或有草稿，未发送","The original answerer is busy or has a draft. Not sent.")) }
        let clean=crate::dispatch::independent(j.expanded.as_ref().map_or(&j.question,|p|&p.0));
        let reason=archive::rollover(c.meter.context(),c.relay.followups,combined.len());
        arm(from.pane)?;
        if clean || reason.is_some() || peer.access().capped(limit)!=peer.access() {
            let previous=if clean {None} else {c.last_reply.clone()};
            // 换页接替原答复者：沿用原页权限与模型档位。
            let mut heir=heir(&mut a,peer)?;
            heir.access=heir.access.capped(limit);
            let next=succeed(&mut a,heir)?;
            let addr=Address::at(&a,&next);
            j.people[1]=addr;
            if !clean {
                j.renewal=reason;
                let old=prior.borrow();
                if let Some(e)=&old.entry {
                    let record=e.borrow();
                    j.carry.push((addr.key,record.context(&record.answers[index])));
                } else if let Some(text)=previous { j.carry.push((addr.key,text)); }
            }
            a.sessions.others.push(next);
            (addr,true,false,0,true)
        } else { (peer,c.relay.dedicated,c.marks.archived,c.relay.followups,false) }
    };
    let job=Rc::new(RefCell::new(j));
    {
        let mut a=d.apps[peer.side].borrow_mut();
        let n=peer.locate(&a).ok_or(crate::language::tr("会话已变化","The chat changed"))?;
        let c=a.slot_mut(n);
        c.marks.archived=false;
        c.relay.bind(&job,"追问");
        if dedicated {
            c.relay.dedicated=true;
            c.relay.latest=job.borrow().id.clone();
            c.relay.followups=if fresh {0} else {old_count.saturating_add(1)};
        }
    }
    let turn=match send_step(&job,peer) {
        Ok(Some(turn))=>turn,
        other=>{
            let mut a=d.apps[peer.side].borrow_mut();
            if let Some(n)=peer.locate(&a) {
                if fresh { a.sessions.others.retain(|c|c.key!=peer.key); }
                else {
                    let c=a.slot_mut(n);
                    c.marks.archived=old_archive;
                    c.relay.bind(prior,"协作");
                    c.relay.dedicated=dedicated;
                    c.relay.followups=old_count;
                    if dedicated { c.relay.latest=prior.borrow().id.clone(); }
                }
            }
            return Err(other.err().unwrap_or(tr("对方仍在加载，未发送","The other chat is still loading. Not sent.")))
        }
    };
    job.borrow_mut().sent(turn);
    // 发起会话这次不自己发消息，等原答复者确认受理追问才移出归档；对方拒收时仍留在已归档里。
    hold_archive(&job,from,peer.key);
    let mut a=d.apps[side].borrow_mut();
    a.chat.relay.bind(&job,"追问");
    a.chat.task=job.borrow().task.clone();
    a.chat.meter.report=a.chat.task.report.clone();
    a.chat.meter.step=None;
    a.chat.patch_seen=0;
    let question=job.borrow().message(true);
    a.reader.begin_with_images(&question,&format!("{} · {}",crate::language::tr("追问","Follow-up"),peer.seat()),vec![]);
    if dedicated {
        let a=&mut *a;
        a.chat.relay.track(&job);
        a.chat.relay.markers(&mut a.reader,true);
    }
    a.follow=true;
    a.draft.clear();
    a.files=Default::default();
    a.sync_draft_badge();
    a.info.clear();
    drop(a);
    repaint(&job);
    Ok(job)
}

fn third_choices(start:&Start,second:Address)->Check<Vec<Row>> {
    let mut rows=Vec::new();
    let from=start.source.pane;
    let chosen=with_app(start.target,|a|{
        let i=second.locate(a)?;
        let c=a.slot(i);
        if occupied(a,c).is_some() { return None }
        Some(format!("{} {} · {}",second.seat(),start.member_label(second),a.slot_title(c).lines().next().unwrap_or("")))
    }).flatten().ok_or(crate::language::tr("所选会话已变化，请重新选择","The selected chat changed. Choose again."))?;
    for pane in [start.target,from] {
        with_app(pane,|a|{
            for i in 0..=a.sessions.others.len() {
                let c=a.slot(i);
                if c.key==start.source.key || c.key==second.key || !a.listed(c) || occupied(a,c).is_some() { continue }
                let third=Address::at(a,c);
                let title=a.slot_title(c).lines().next().unwrap_or("");
                let mut row=Row::label(format!("{} {} · {title}",third.seat(),start.member_label(third)));
                row.children.push(Row::label(format!("1 · {chosen}")));
                row.children.push(Row::label(format!("2 · {}",row.title)));
                row.children.push(Row::label(format!("{} {} {}",start.source.seat(),start.source.mode_label(),crate::language::tr("发起，收结果","starts and receives"))));
                row.children.push(Row::action(crate::language::tr("依次处理 · 1 → 2","In turn · 1 → 2"),from,Command::Chain(start.clone(),second,third)));
                row.children.push(Row::action(crate::language::tr("同时回答 · 收齐后回传","Both at once · return when both reply"),from,Command::Parallel(start.clone(),second,third)));
                row.children.push(Row::label(crate::language::tr("避免同时改同一个文件","Avoid editing the same file at once")));
                rows.push(row);
            }
        }).ok_or(crate::language::tr("窗口正在切换，请重新选择","Window is switching. Choose again."))?;
    }
    if rows.is_empty() { rows.push(Row::label(crate::language::tr("缺少空闲且无草稿的会话","No idle chat without a draft"))); }
    Ok(rows)
}

fn presets(a:&App,start:&Start)->Vec<Row> {
    let mut rows=Vec::new();
    let mut add=|title:String,worker:Worker,name:&str|{
        let mut row=Row::label(title);
        let from=start.source.pane;
        let owner=start.source.agent;
        // 两边是同一家 AI 时，用「主对话」分清谁是谁。
        let main=crate::language::tr("主对话","This chat");
        let route=if owner==name {
            if crate::language::is_en() { format!("{main} plans → {name} works → {main} sums up") } else { format!("{main}分析 → {name} 执行 → {main}汇总") }
        } else if crate::language::is_en() { format!("{owner} plans → {name} works → {owner} sums up") } else { format!("{owner} 分析 → {name} 执行 → {owner} 汇总") };
        row.children.push(Row::action(route,from,Command::Begin(start.clone(),worker,false)));
        if owner!="Claude" && name=="Codex" {
            let label=if owner=="Codex" { crate::language::tr("主对话发起 → Codex 执行 → Claude 复核","This chat starts → Codex works → Claude reviews").into() }
            else if crate::language::is_en() { format!("{owner} starts → Codex works → Claude reviews") } else { format!("{owner} 发起 → Codex 执行 → Claude 复核") };
            row.children.push(Row::action(label,from,Command::Begin(start.clone(),worker,true)));
        }
        rows.push(row);
    };
    for agent in ["Codex","Claude","Gemini"] {
        add(format!("＋ {} {agent} · {}",crate::language::tr("新建","New"),start.limit(agent).label()),Worker::New(agent),agent);
    }
    for n in 0..=a.sessions.others.len() {
        let c=a.slot(n);
        if c.relay.background() || !available(c) || c.relay.live() || a.slot_draft(c) { continue }
        let title=a.slot_title(c).chars().take(17).collect::<String>();
        let current=if n==a.sessions.active { crate::language::tr("当前 ","Current ") } else { "" };
        let addr=Address::at(a,c);
        add(format!("{current}{} {} · {title}",addr.seat(),start.member_label(addr)),Worker::Existing(addr),c.agent());
    }
    rows
}

pub(in crate::window) fn visit_peer(from:HWND,key:u64) {
    let Some(action)=with_app(from,|a|{
        let job=a.chat.relay.job.as_ref()?;
        let j=job.borrow();
        if j.people[0].key!=a.chat.key { return None }
        if let Some((_,addr))=j.people.iter().enumerate().skip(1).find(|(i,_)|j.request_at(*i).is_some_and(|(k,_)|k==key)) {
            return Some(Action(from,Command::Handle(job.clone(),*addr,key)))
        }
        if j.parallel.is_none() && j.failure.is_none() { return None }
        let addr=j.people[1..].iter().find(|p|p.key==key)?;
        Some(Action(from,Command::Inspect(job.clone(),*addr)))
    }).flatten() else { return };
    action.apply();
}

fn interrupted(a:&App)->bool {
    let c=&a.chat;
    handoff::conversation(a) && !c.temporary && !c.cold && !c.busy && !c.stopping && !c.relay.live() && !c.awaiting()
        && !c.queued() && !c.steering() && a.details.is_none()
        && (matches!(c.outcome,Some(Change::Failed|Change::Closed|Change::Interrupted)) || c.relay.problem(c.key).is_some())
}

pub(super) fn takeover(a:&mut App,from:Address,agent:&str)->Check<()> {
    use crate::language::tr;
    use sessions::Mode;
    if !interrupted(a) || Address::at(a,&a.chat)!=from || !peers(from.agent).contains(&agent) {
        return Err(tr("原任务已变化，请重新选择","The original task changed. Choose again."))
    }
    if !a.directory.is_dir() { return Err(tr("原目录已移动，未创建草稿","Project moved. No draft created.")) }
    let text=a.chat.tasks.brief.as_deref().ok_or(tr("没有可用的任务原文，请手动选择内容","No task text available. Select the text manually."))?;
    let seat=format!("{} #{}",from.agent,from.number);
    let mut draft=if crate::language::is_en() {
        format!("Take over the task that {seat} left unfinished. Check the changes and results so far first, so that nothing is done twice. Only this turn's request is attached. Attachments have to be added again. Earlier permission to commit, push or release does not carry over.\r\n\r\n〔Original task〕\r\n{text}")
    } else { format!("请接手 {seat} 中断的任务。先核对已有改动和执行结果，避免重复操作。仅附本轮要求，附件需另补。不得沿用之前的提交、推送或发布授权。\r\n\r\n〔原任务〕\r\n{text}") };
    if let Some(reply)=a.chat.last_reply.as_deref().filter(|r|!r.trim().is_empty() && r.len()<=8192 && !attachments::pasted(r)
        && !r.contains('\0') && !r.contains("DECKLINE_DISPATCH") && !r.contains("〔Deckline 本轮派单约定〕")) {
        let note=format!("\r\n\r\n{}\r\n{reply}",tr("〔未核实的回复片段，仅供参考〕","〔Part of an unverified reply, for reference only〕"));
        if draft.len()+note.len()<=chat::MAX_HANDOFF { draft.push_str(&note); }
    }
    if draft.len()>chat::MAX_HANDOFF { return Err(tr("接手草稿超过 64 KB，请手动选取原文","Draft exceeds 64 KB. Select the text manually.")) }
    let limit=if a.chat.tasks.read_only_order & crate::dispatch::agent_bit(agent)!=0 { Permission::Read } else { from.access() };
    let mode=match limit { Permission::Read=>Mode::Saved,Permission::Review=>Mode::Confirm,Permission::Full=>Mode::Full };
    if !a.open_agent(agent,mode,false) { return Err(tr("无法新建接手会话，原任务已保留","Cannot open chat. Original task kept.")) }
    a.chat.explicit=true;
    a.reset_saved();
    a.draft.replace(&draft);
    a.sync_draft_badge();
    a.draft.focus(false);
    a.info=tr("接手草稿未发送，请核对任务、附件和已有改动","Draft only. Review task, attachments and changes before sending.").into();
    a.show_header_info();
    restore::changed();
    notify();
    Ok(())
}

pub(in crate::window) fn open(from:HWND) {
    let Some((source,job,lines,draft,expanded,can,unread,blocked,recover))=with_app(from,|a|{
        let c=&a.chat;
        let draft=a.draft.text();
        let expanded=expanded_prompt(a,&draft);
        let blocked=draft.len()>chat::MAX_HANDOFF || (expanded.is_none() && (!a.files.empty() || attachments::pasted(&draft)));
        let can=handoff::conversation(a) && source_available(c) && !blocked && !draft.trim().is_empty();
        let job=c.relay.job.clone();
        (Address::at(a,c),job,c.relay.lines(),draft,expanded,can,c.unread,blocked,interrupted(a).then_some(c.tasks.brief.is_some()))
    }) else { return };
    let mut rows=Vec::new();
    let active=job.as_ref().is_some_and(|j|j.borrow().state!=State::Ended);
    let mut caption=format!("{} · {}",source.agent,crate::language::tr("协作","Team"));
    if active {
        let job=job.as_ref().unwrap();
        caption=format!("{} · {}",crate::language::tr("协作","Team"),job.borrow().stage());
        let pause=job.borrow().awake();
        let state=job.borrow().state;
        {
            let j=job.borrow();
            for (i,&addr) in j.people.iter().enumerate() {
                if let Some((key,label))=j.request_at(i) {
                    rows.push(Row::action(format!("{} · {} · {label}",crate::language::tr("处理","Handle"),addr.seat()),from,Command::Handle(job.clone(),addr,key)));
                }
            }
        }
        if state==State::Partial {
            let j=job.borrow();
            rows.push(Row::label(j.decision_hint()));
            for (i,&addr) in j.people[1..].iter().enumerate() {
                if j.replaceable(source,addr) {
                    let tr=crate::language::tr;
                    for agent in peers(addr.agent) {
                        let mut item=Row::label(format!("{} → {agent} · {}",addr.seat(),tr("替换失败成员","Replace failed member")));
                        // 用不了的说清原因，不给确认。
                        if let Some(t)=crate::roles::AGENTS.iter().position(|a|*a==agent).and_then(crate::members::trouble) {
                            item.children.push(Row::label(t.label()));
                            rows.push(item);
                            continue
                        }
                        item.children.push(Row::label(format!("{} · {}",tr("新建会话","New chat"),j.stand_in(source,addr,agent).label())));
                        item.children.push(Row::label(tr("保留另一份回复，请先核对已有改动","Other reply kept. Check previous changes first.")));
                        item.children.push(Row::action(format!("{} {agent}",tr("确认仅补发失败项给","Confirm sending failed task only to")),from,
                            Command::Replace(job.clone(),source,addr,agent,j.epoch)));
                        rows.push(item);
                    }
                }
                if j.fits(Some(i)) {
                    rows.push(Row::action(if crate::language::is_en() { format!("Return reply {} only · {}",i+1,addr.seat()) } else { format!("只回传第 {} 份 · {}",i+1,addr.seat()) },from,Command::UseOne(job.clone(),i)));
                } else if matches!(j.branch(addr.key),Some(Branch::Done(_))) {
                    rows.push(Row::label(if crate::language::is_en() { format!("Reply {} is too long. View it and copy by hand.",i+1) } else { format!("第 {} 份过长，请查看原文后手动选取",i+1) }));
                }
            }
        } else {
            rows.push(Row::action(if pause { crate::language::tr("暂停后续步骤","Pause next steps") } else { crate::language::tr("继续后续步骤","Resume next steps") },from,Command::Pause(job.clone(),state,pause)));
        }
        if matches!(state,State::Waiting(_)) {
            let mut cancel=Row::label(crate::language::tr("取消接力 · 放弃本次待办","Cancel relay · drop this request"));
            cancel.children.push(Row::label(crate::language::tr("已完成的修改会保留","Finished edits are kept")));
            cancel.children.push(Row::action(crate::language::tr("确认取消后续接力","Confirm cancel"),from,Command::Cancel(job.clone(),state)));
            rows.push(cancel);
        } else if state==State::Writing {
            rows.push(Row::label(crate::language::tr("写入中，暂不可取消","Writing. Cannot cancel now")));
        } else {
            rows.push(Row::action(crate::language::tr("取消后续步骤 · 当前操作仍可完成","Cancel next steps · current one can finish"),from,Command::Cancel(job.clone(),state)));
        }
        let j=job.borrow();
        if matches!(state,State::Parallel|State::Partial) {
            for (i,&addr) in j.people[1..].iter().enumerate() {
                let status=j.request_at(i+1).map_or_else(||j.branch(addr.key).unwrap().display_label(),|v|v.1);
                rows.push(Row::action(format!("{} {} · {} · {status}",crate::language::tr("查看","View"),i+1,addr.seat()),from,Command::Inspect(job.clone(),addr)));
            }
        } else {
            let addr=j.current();
            rows.push(Row::action(format!("{} · {} {}",crate::language::tr("查看当前步骤","View current step"),addr.seat(),j.display_action()),from,Command::Visit(job.clone(),addr)));
        }
    } else if can {
        let Some((d,side))=owner(from) else { return };
        let target=d.panes[1-side].hwnd;
        if panes::visible().is_some_and(|pair|pair[side].hwnd==from && pair[1-side].hwnd==target) {
            let start=Start {scope:crate::guard::Scope::stamp(crate::projects::real(&d.dir)),source,target,draft:Rc::new(draft),expanded,epoch:POWER_EPOCH.get()};
            rows=with_app(target,|a|choices(a,&start)).unwrap_or_default();
            if let Some(prior)=&job {
                let j=prior.borrow();
                if j.delivered && j.people[0]==source {
                    let mut group=Row::label(crate::language::tr("追问上次的答复者…","Follow up with a previous answerer…"));
                    group.children.push(Row::label(crate::language::tr("发送当前输入和技能","Sends the current input and skills")));
                    for (i,&peer) in j.people[1..].iter().enumerate() {
                        if j.parallel.as_ref().is_some_and(|p|!matches!(p[i],Branch::Done(_))) { continue }
                        let title=with_app(peer.pane,|a|{
                            let c=a.slot(peer.locate(a)?);
                            if !can_follow(a,c,prior) { return None }
                            Some(a.slot_title(c).lines().next().unwrap_or("").to_owned())
                        }).flatten();
                        if let Some(title)=title {
                            group.children.push(Row::action(if crate::language::is_en() { format!("Reply {} · {} {} · {title}",i+1,peer.seat(),peer.mode_label()) } else { format!("第 {} 份 · {} {} · {title}",i+1,peer.seat(),peer.mode_label()) },from,Command::Follow(start.clone(),prior.clone(),peer)));
                        }
                    }
                if group.children.len()>1 { rows.push(group); }
                }
            }
        } else { rows.push(Row::label(crate::language::tr("两栏工作树不同","The panes use different worktrees"))); }
    } else if unread {
        rows.push(Row::label(crate::language::tr("请先查看新回复","Read the new reply first")));
    } else if blocked {
        rows.push(Row::label(crate::language::tr("文字和技能，64 KB 内","Text and skills, up to 64 KB")));
    } else if lines.is_empty() && recover.is_none() {
        rows.push(Row::label(crate::language::tr("请先输入任务","Type a task first")));
    }
    if !active && let Some(job)=job.as_ref() {
        let j=job.borrow();
        let origin=j.people[0];
        if j.both_failed() {
            for &addr in &j.people[1..] {
                if source.key!=addr.key {
                    rows.push(Row::action(format!("{} · {}",crate::language::tr("查看中断位置","View where it stopped"),addr.seat()),from,Command::Inspect(job.clone(),addr)));
                }
            }
        } else if j.failure.is_some() && source.key!=j.current().key {
            let addr=j.current();
            let label=if j.failure==Some(LONG_REPLY) { crate::language::tr("查看超长回复原文","View the long reply") } else { crate::language::tr("查看未交付的会话","View the undelivered chat") };
            rows.push(Row::action(format!("{label} · {}",addr.seat()),from,Command::Inspect(job.clone(),addr)));
        }
        if source.key!=origin.key {
            rows.push(Row::action(format!("{} · {}",crate::language::tr("回到发起会话","Back to the starting chat"),origin.seat()),from,Command::Inspect(job.clone(),origin)));
        }
        if j.delivered && source.key==origin.key {
            for (i,&addr) in j.people[1..].iter().enumerate() {
                let title=if j.parallel.as_ref().is_some_and(|p|matches!(p[i],Branch::Failed(_))) { crate::language::tr("查看中断的会话","View the stopped chat").into() } else if crate::language::is_en() { format!("View reply {}",i+1) } else { format!("查看第 {} 份原文",i+1) };
                rows.push(Row::action(format!("{title} · {}",addr.seat()),from,Command::Inspect(job.clone(),addr)));
            }
        }
    }
    with_app(from,|a|{
        for (index,entry) in a.chat.relay.history.iter().enumerate().rev() {
            let h=entry.borrow();
            let mut group=Row::label(format!("{} {} · {}",crate::language::tr("任务","Task"),h.id,h.task.lines().next().unwrap_or("").chars().take(30).collect::<String>()));
            for (i,ans) in h.answers.iter().enumerate() {
                if i>=2 {
                    group.children.push(Row::action(format!("{} {} #{}",crate::language::tr("查看被替换的会话","View replaced chat"),ans.agent,ans.number),from,Command::History(source.key,index,i,true)));
                    continue
                }
                let state=if h.parallel && !ans.text.is_empty() {
                    match h.handed(i) {
                        Some(true)=>crate::language::tr("已交接 · ","Handed off · "),
                        Some(false)=>crate::language::tr("未交接 · ","Not handed off · "),
                        None=>"",
                    }
                } else { "" };
                group.children.push(Row::action(format!("{} · {state}{}",ans.agent,crate::language::tr("查看原文","View reply")),from,Command::History(source.key,index,i,false)));
                group.children.push(Row::action(format!("{} {} #{}",crate::language::tr("打开","Open"),ans.agent,ans.number),from,Command::History(source.key,index,i,true)));
            }
            rows.push(group);
        }
    });
    if !lines.is_empty() {
        if !active && !can { caption=crate::language::tr("协作记录","Team history").into(); }
        rows.extend(lines.iter().map(|line|Row::label(display_log(line))));
    }
    let mut draft=Row::label(crate::language::tr("复制到草稿","Copy to draft"));
    draft.children.push(Row::action(crate::language::tr("复制到另一栏","Copy to other pane"),from,Command::Draft(source,false)));
    draft.children.push(Row::action(crate::language::tr("选择会话和要求…","Choose chat and instructions…"),from,Command::Draft(source,true)));
    rows.insert(0,draft);
    if let Some(enabled)=recover {
        let tr=crate::language::tr;
        let mut item=Row::label(tr("换 AI 接手 · 仅生成草稿","Switch AI · draft only"));
        if enabled {
            for agent in peers(source.agent) {
                item.children.push(Row::action(format!("{} {agent} · {}",tr("新建","New"),source.mode_label()),from,Command::Takeover(source,agent)));
            }
        } else { item.title=tr("缺少完整任务，请选中文字复制到草稿","Select text to copy. Full task unavailable.").into(); }
        // 保留协作失败后查看原成员的位置，接手紧跟查看入口。
        let after=rows.iter().rposition(|r|matches!(r.command,Some(Action(_,Command::Inspect(..))))).map_or(1,|i|i+1);
        rows.insert(after,item);
    }
    if sidebar::menu::relay_menu(from,caption,rows).is_err() { feedback(from,tr("无法打开接力菜单","Could not open the relay menu")); }
}

pub(super) fn control(job:&Shared,state:State,pause:Option<bool>)->Check<()> {
    let j=job.borrow();
    if j.state==State::Ended { return Err(tr("任务已结束","The task has ended")) }
    if state!=j.state { return Err(tr("进度已变化，请重新核对","Progress changed. Check it again.")) }
    let Some(pause)=pause else { drop(j); return questions::cancel(job) };
    if j.state==State::Partial { return Err(tr("请核对已收到的回复","Check the replies received so far")) }
    if j.ordered && j.epoch!=POWER_EPOCH.get() { return Err(tr("系统已休眠，未继续派单","The system slept. Nothing more was sent.")) }
    if pause!=j.awake() { return Err(tr("进度已变化，请重新核对","Progress changed. Check it again.")) }
    if !pause { arm(j.people[0].pane)?; }
    drop(j);
    let mut j=job.borrow_mut();
    j.paused=pause;
    if !pause { j.git_pause=None; }
    j.epoch=POWER_EPOCH.get();
    drop(j);
    repaint(job);
    Ok(())
}

impl Action {
    pub(in crate::window::workspace) fn apply(self) {
        let result=match self.1 {
            Command::Takeover(addr,agent)=>with_app(self.0,|a|takeover(a,addr,agent)).unwrap_or(Err(crate::language::tr("窗口正在切换，请重试","Switching windows. Try again."))),
            Command::Draft(addr,choose)=>{
                if with_app(self.0,|a|Address::at(a,&a.chat))!=Some(addr) { return feedback(self.0,tr("来源会话已变化","The source chat changed")) }
                if choose { handoff::choose(self.0,addr.side); } else { handoff::transfer(self.0,addr.side); }
                Ok(())
            }
            Command::History(key,index,peer,open)=>{
                if open { visit_history(self.0,key,index,peer); }
                else { with_app(self.0,|a|{
                    if a.chat.key!=key { return }
                    let Some(entry)=a.chat.relay.history.get(index) else { return };
                    let h=entry.borrow();
                    let Some(ans)=h.answers.get(peer) else { return };
                    a.reader.show_reply(&ans.agent,&format!("{}\n\n{}",h.task,ans.text));
                }); }
                Ok(())
            }
            Command::Handle(job,addr,key)=>{
                let valid=with_app(addr.pane,|a|addr.locate(a).is_some_and(|i|{
                    let c=a.slot(i);
                    c.relay.job.as_ref().is_some_and(|other|Rc::ptr_eq(&job,other)) &&
                        job.borrow().people.iter().enumerate().any(|(n,p)|*p==addr && job.borrow().request_at(n).is_some_and(|v|v.0==key))
                }));
                if valid!=Some(true) { Err(tr("待办已变化，请重新查看","The request changed. Look again.")) }
                else { sidebar::visit_request(addr.pane,addr.key,addr.turn,key) }
            }
            Command::Inspect(job,addr)=>{
                let valid=with_app(addr.pane,|a|addr.locate(a).is_some_and(|i|a.slot(i).relay.job.as_ref().is_some_and(|other|Rc::ptr_eq(&job,other))));
                if valid!=Some(true) { Err(crate::language::tr("原会话已关闭或有了新一轮，请从会话列表查看","Session closed or changed. Check the session list.")) }
                else { sidebar::visit_step(addr.pane,addr.key,addr.turn) }
            }
            Command::Visit(job,addr)=>{
                if job.borrow().current()!=addr || job.borrow().state==State::Ended { Err(tr("接力已推进，请重新查看","The relay moved on. Look again.")) }
                else { sidebar::visit_step(addr.pane,addr.key,addr.turn) }
            }
            Command::Begin(start,worker,review)=>begin(start,worker,review).map(|_|()),
            Command::Pair(start,target)=>launch(start,Worker::Existing(target),false,None,true).map(|_|()),
            Command::Invite(start,invite)=>launch(start,Worker::Invite(invite),false,None,true).map(|_|()),
            Command::Follow(start,prior,target)=>follow(start,&prior,target).map(|_|()),
            Command::ChooseThird(start,second)=>third_choices(&start,second).and_then(|rows|{
                let caption=format!("{} {} · {}",crate::language::tr("已选","Selected"),second.seat(),crate::language::tr("选择第三个会话","Choose a third chat"));
                sidebar::menu::relay_menu(self.0,caption,rows).map_err(|_|crate::language::tr("无法打开协作菜单","Could not open the team menu"))
            }),
            Command::Chain(start,second,third)=>launch(start,Worker::Chain(second,third),false,None,true).map(|_|()),
            Command::Parallel(start,second,third)=>launch(start,Worker::Parallel(second,third),false,None,true).map(|_|()),
            Command::UseOne(job,index)=>parallel::use_one(&job,index),
            Command::Replace(job,source,old,agent,epoch)=>parallel::replace(&job,source,old,agent,epoch),
            Command::Presets(start)=>{
                let entries=with_app(start.target,|a|presets(a,&start)).unwrap_or_default();
                if entries.is_empty() { return feedback(self.0,tr("会话已变化，请重新选择","The chat changed. Choose again.")) }
                sidebar::menu::relay_menu(self.0,tr("选择分工方式","Choose how to split the work").into(),entries).map_err(|_|tr("无法打开预设流程","Could not open the presets"))
            }
            Command::Develop(start,agent)=>{
                let Some((desk,_))=owner(self.0) else { return };
                let Some(path)=pick_file(self.0,crate::projects::real(&desk.dir)) else { return };
                launch(start,Worker::New(agent),true,Some(path),false).map(|_|())
            }
            Command::Cancel(job,state)=>control(&job,state,None),
            Command::Pause(job,state,pause)=>control(&job,state,Some(pause)),
        };
        if let Err(e)=result { feedback(self.0,shown(e)); }
    }
}

/// 需另开一页接替用户选定的已有成员时，记下原页的 AI、权限和下一条将实发的模型与档位。
pub(super) struct Heir { agent:&'static str, pub(super) access:Permission, settings:crate::codex::usage::Settings, models:Vec<crate::codex::usage::Model>, strict:bool }

pub(super) fn heir(a:&mut App,addr:Address)->Check<Heir> {
    let n=addr.locate(a).ok_or(crate::language::tr("指定会话已切换或关闭，未发送","The selected chat changed or closed. Not sent."))?;
    let settings=a.slot_send_settings(n);
    let c=a.slot(n);
    // 协作自动新建的专用成员原本就按服务端默认规则处理；用户自己的会话一律要确认配置。
    Ok(Heir { agent:addr.agent, access:addr.access(), settings, models:c.meter.models.clone(), strict:!c.relay.dedicated })
}

/// 新页沿用原成员的权限，并原样带上它的模型与档位，再按新页重新核对；用户自己的会话确认不了就不发起。
/// 绝不借换页把只读或询问放宽为完整权限，也不改走服务端默认。
pub(super) fn succeed(dst:&mut App,heir:Heir)->Check<chat::Chat> {
    let mut c=prepare(dst,heir.agent,heir.access)?;
    let known=!heir.settings.model.is_empty() && !heir.settings.model.eq_ignore_ascii_case("default");
    if known { c.meter.next=Some(heir.settings); }
    if c.meter.models.is_empty() { c.meter.models=heir.models; }
    if heir.strict {
        std::mem::swap(&mut dst.chat,&mut c);
        let reason=dst.first_problem();
        std::mem::swap(&mut dst.chat,&mut c);
        if let Some(reason)=reason { return Err(reason) }
    }
    Ok(c)
}

// 新建后台会话不更改对方栏的选择、输入框、焦点和阅读位置。
pub(super) fn prepare(a:&mut App,agent:&str,access:Permission)->Check<chat::Chat> {
    let mut c=a.new_slot();
    c.access=access;
    if agent=="Claude" {
        let mut project=crate::claude::project::Project::new(&a.directory).ok_or(crate::language::tr("无法建立 Claude 会话","Could not create a Claude chat"))?;
        project.access=access;
        let history=History::claude_project(&a.directory,access);
        std::mem::swap(&mut a.chat,&mut c);
        std::mem::swap(&mut a.reader,&mut a.chat.parked);
        a.init_claude(Some(project),history);
        std::mem::swap(&mut a.reader,&mut a.chat.parked);
        std::mem::swap(&mut a.chat,&mut c);
    } else if agent=="Gemini" {
        let session=crate::gemini::Session::with_access(match access {
            Permission::Read=>crate::gemini::Access::Read,Permission::Review=>crate::gemini::Access::Review,Permission::Full=>crate::gemini::Access::Full,
        });
        c.meter.gemini=Some(session.usage());
        c.parked=Reader::new(History::gemini(&session,&a.directory));
        c.gemini=Some(session);
    } else if agent!="Codex" { return Err(tr("无法识别协作对象","Unknown teammate")) }
    else if access==Permission::Review { c.parked=Reader::new(History::review()); }
    else if access==Permission::Full { c.parked=Reader::new(History::full()); }
    Ok(c)
}

pub(super) fn begin(start:Start,worker:Worker,review:bool)->Check<Shared> {
    launch(start,worker,review,None,false)
}

fn pick_file(from:HWND,dir:&Path)->Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut file=vec![0u16;65536];
    let folder=windows::core::HSTRING::from(dir.as_os_str());
    let mut dialog=OPENFILENAMEW {
        lStructSize:std::mem::size_of::<OPENFILENAMEW>() as u32,hwndOwner:unsafe { GetAncestor(from,GA_ROOT) },
        lpstrFile:PWSTR(file.as_mut_ptr()),nMaxFile:file.len() as u32,lpstrInitialDir:windows::core::PCWSTR(folder.as_ptr()),
        lpstrTitle:if crate::language::is_en() { w!("Choose the only file that may be edited, then start the relay · You confirm before anything is written") } else { w!("选择唯一可修改的文件并开始接力 · 写入前需要确认") },
        Flags:OFN_FILEMUSTEXIST|OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_EXPLORER|OFN_NODEREFERENCELINKS,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() { return None }
    Some(std::ffi::OsString::from_wide(&file[..file.iter().position(|&c|c==0)?]).into())
}

pub(super) fn expanded_prompt(a:&App,draft:&str)->Option<Rc<(String,String)>> {
    if draft.len()>chat::MAX_HANDOFF || a.files.empty() || !a.files.relay_text_only() { return None }
    let (prompt,summary)=a.files.prepare(draft).ok()?;
    Some(Rc::new((prompt.text,summary)))
}

pub(super) fn launch(start:Start,worker:Worker,review:bool,file:Option<PathBuf>,direct:bool)->Check<Shared> {
    first_gate(&start,&worker)?;
    let source=start.source;
    let job=reserve(start,worker,review,file,direct)?;
    if let Err(e)=dispatch(&job) { failed(&job,e); return Err(e) }
    // 协作受理后才解除归档。发起会话自己发第一条的，等它的后台确认受理；
    // 自己不发的，等实际发第一步的会话确认受理。拒收、失败都仍留在已归档里。
    unarchive_source(&job,source);
    Ok(job)
}

/// 从协作菜单发起时，由用户主动发出第一条消息的主会话
/// 与普通发送走同一道首发确认：读不到准确的模型或推理档位时不发起，打开该会话的模型面板请用户选定，输入框原样保留。
/// 协作自动新建的成员会话不在此拦截。
fn first_gate(start:&Start,worker:&Worker)->Check<()> {
    let check=|addr:Address|with_app(addr.pane,|a|{
        let n=addr.locate(a)?;
        // 协作自动新建的专用成员页不在这里拦；用户自己打开、直接指派的页不论是否在前台都核对。
        if a.slot(n).relay.background() { return None }
        let reason=a.slot_first_gate(n)?;
        if n==a.sessions.active {
            a.explain_first_problem(reason);
            let hwnd=a.hwnd;
            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
            return Some(reason)
        }
        // 不在前台的已打开页：不替用户切页签，说明是哪一页要先选定，原样不发。
        a.slot_mut(n).status=reason.into();
        Some(crate::language::tr("指定的已打开会话尚未确认首轮模型与推理档位：请先切到该会话在底栏选定，再重新发起，未发送",
            "The chosen chat hasn't confirmed its first-turn model and effort. Switch to it, pick them below, then start again. Not sent."))
    }).flatten();
    // 发起会话自己先发第一条，任何协作方式都核对；用户指派的已有成员同样核对。
    let mut targets=vec![start.source];
    match worker {
        Worker::Existing(addr)=>targets.push(*addr),
        Worker::Chain(second,third)|Worker::Parallel(second,third)=>{ targets.push(*second); targets.push(*third); }
        _=>{}
    }
    match targets.into_iter().find_map(check) { Some(reason)=>Err(reason), None=>Ok(()) }
}

/// 从「已归档」打开的会话发起协作，等同发送新消息，自动回到活跃列表。
fn unarchive_source(job:&Shared,source:Address) {
    let busy=with_app(source.pane,|a|source.locate(a).map(|n|{
        let c=a.slot_mut(n);
        if c.marks.archived && c.busy { c.unarchive_pending=true; }
        c.busy
    })).flatten();
    if busy==Some(false) {
        let sender=job.borrow().current().key;
        hold_archive(job,source,sender);
    }
}

#[cfg(test)]
pub(super) fn unarchive_for_test(job:&Shared,source:Address) { unarchive_source(job,source) }

// 核对发起人和草稿。独立评审只沿用选中的模型。
pub(super) fn reserve(start:Start,worker:Worker,review:bool,file:Option<PathBuf>,direct:bool)->Check<Shared> {
    let from=start.source.pane;
    let Some((desk,side))=owner(from) else { return Err(tr("发起会话已关闭","The starting chat is closed")) };
    let Some(pair)=panes::visible() else { return Err(tr("窗口已关闭","The window is closed")) };
    if start.scope!=crate::guard::Scope::stamp(crate::projects::real(&desk.dir)) { return Err(tr("仓库、分支或远端配置已变化，未派单","Repository, branch or remote changed. Not dispatched.")) }
    if start.epoch!=POWER_EPOCH.get() || pair[side].hwnd!=from || pair[1-side].hwnd!=start.target || desk.panes[1-side].hwnd!=start.target {
        return Err(tr("工作树或系统状态已变，请重新选择","The worktree or the system state changed. Choose again."))
    }
    let mut src=desk.apps[side].try_borrow_mut().map_err(|_|tr("发起栏正在切换","The starting pane is switching"))?;
    let mut dst=desk.apps[1-side].try_borrow_mut().map_err(|_|tr("执行栏正在切换","The other pane is switching"))?;
    if Address::at(&src,&src.chat)!=start.source || !source_available(&src.chat) || src.chat.relay.live() ||
        !handoff::conversation(&src) || src.draft.text()!=*start.draft || start.draft.trim().is_empty() ||
        !src.files.empty() && (!direct || start.expanded.is_none()) || expanded_prompt(&src,&start.draft)!=start.expanded {
        return Err(tr("发起会话或草稿已变化，请重新确认","The starting chat or the draft changed. Confirm again."))
    }
    if direct && (review || matches!(worker,Worker::New(_))) { return Err(tr("请选择已经打开的会话","Choose a chat that is already open")) }
    if !direct && matches!(worker,Worker::Invite(_)) { return Err(tr("请重新选择协作方式","Choose again how to work together")) }
    let parallel=matches!(worker,Worker::Parallel(..)|Worker::Invite(Invite::Parallel));
    let mut fresh=Vec::new();
    let single=file.is_some();
    let access=|agent:&str|if single { Permission::Read } else { start.limit(agent) };
    let (addr,third)=match worker {
        Worker::Chain(second,third)|Worker::Parallel(second,third)=>{
            if !direct || third.key==second.key || third.key==start.source.key { return Err(tr("请选择三个不同的会话","Choose three different chats")) }
            (second,Some(third))
        }
        Worker::Existing(addr)=>(addr,None),
        Worker::New(agent)|Worker::Invite(Invite::One(agent))=>{
            fresh.push(prepare(&mut dst,agent,access(agent))?);
            (Address::at(&dst,&fresh[0]),None)
        }
        Worker::Invite(Invite::Chain|Invite::Parallel)=>{
            let [one,two]=peers(start.source.agent);
            fresh.push(prepare(&mut dst,one,access(one))?);
            fresh.push(prepare(&mut dst,two,access(two))?);
            (Address::at(&dst,&fresh[0]),Some(Address::at(&dst,&fresh[1])))
        }
    };
    let clean=crate::dispatch::independent(start.expanded.as_ref().map_or(&*start.draft,|p|&p.0));
    // 独立评审换成没有上下文的新页时，新页沿用所选成员的权限与模型档位，不放宽为完整权限。
    let check=|a:&App,addr:Address|->Check<()> {
        let n=addr.locate(a).ok_or(crate::language::tr("指定会话已切换或关闭，未发送","The selected chat changed or closed. Not sent."))?;
        let c=a.slot(n);
        if direct && !a.listed(c) { return Err(tr("请先打开指定会话","Open the chosen chat first")) }
        if occupied(a,c).is_some() { return Err(tr("指定会话已被占用，未发送","The chosen chat is in use. Not sent.")) }
        Ok(())
    };
    let (addr,third)=if fresh.is_empty() {
        check(&dst,addr)?;
        if let Some(last)=third { check(if last.pane==from { &src } else { &dst },last)?; }
        let mut member=|p:Address|->Check<Address>{
            let mode=p.access().capped(access(p.agent));
            if !clean && mode==p.access() { return Ok(p) }
            let mut heir=heir(if p.pane==from { &mut src } else { &mut dst },p)?;
            heir.access=mode;
            let c=succeed(&mut dst,heir)?;
            let addr=Address::at(&dst,&c);
            fresh.push(c);
            Ok(addr)
        };
        (member(addr)?,third.map(member).transpose()?)
    } else { (addr,third) };
    if direct {
        // 至少要放得下每位参与者的一字回复。实际交接仍对完整内容逐次核对。
        let prompt=start.expanded.as_ref().map_or(start.draft.as_str(),|p|p.0.as_str());
        let mut text=prompt.to_owned();
        append_reply(&mut text,&start.source.seat(),"x");
        if too_long(addr,&text) { return Err(tr("内容过长，请缩短提示词或移除技能","Too long. Shorten the prompt or remove skills.")) }
        if let Some(last)=third {
            if !parallel { append_reply(&mut text,&addr.seat(),"x"); }
            if too_long(last,&text) { return Err(tr("内容过长，请缩短提示词或移除技能","Too long. Shorten the prompt or remove skills.")) }
        }
        text.truncate(prompt.len());
        let source=|peer:Address,i|if parallel { parallel::source_label(peer,i) } else { peer.seat() };
        append_reply(&mut text,&source(addr,0),"x");
        if let Some(last)=third { append_reply(&mut text,&source(last,1),"x"); }
        if too_long(start.source,&text) { return Err(tr("内容过长，无法附上回复，请缩短提示词或移除技能","Too long to attach the replies. Shorten the prompt or remove skills.")) }
    }
    let dev=if let Some(path)=file {
        if !review || !matches!(worker,Worker::New("Claude"|"Codex")) { return Err(tr("开发接力需要独立执行和复核会话","A development relay needs separate chats for the work and the review")) }
        Some(development::Development::select(crate::projects::real(&desk.dir),path)?)
    } else { None };
    let mut people=vec![start.source,addr];
    if let Some(last)=third { people.push(last); }
    if review {
        let reviewer=if dev.is_some() && addr.agent=="Claude" { "Codex" } else { "Claude" };
        let c=prepare(&mut dst,reviewer,access(reviewer))?;
        people.push(Address::at(&dst,&c));
        fresh.push(c);
    }
    let new_source=if dev.is_some() && src.chat.access!=Permission::Read {
        if src.details.is_some() { return Err(tr("请等待发起栏加载完成","Wait for the starting pane to finish loading")) }
        let mut c=prepare(&mut src,start.source.agent,Permission::Read)?;
        // 真正发出第一条消息的是这张新的只读发起页。把原页底栏显示、已确认的模型与档位原样带过去，
        // 再按这张新页重新核对；仍确认不了就不发起，绝不以待选值或空配置提交。
        c.meter.next=Some(src.send_settings());
        if c.meter.models.is_empty() { c.meter.models=src.chat.meter.models.clone(); }
        std::mem::swap(&mut src.chat,&mut c);
        let reason=src.first_problem();
        std::mem::swap(&mut src.chat,&mut c);
        if let Some(reason)=reason { return Err(reason) }
        Some(c)
    } else { None };
    let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|tr("无法创建接力编号","Could not create a relay number"))?);
    arm(from)?;
    if let Some(c)=new_source {
        people[0]=Address::at(&src,&c);
        src.sessions.others.push(c);
        let slot=src.sessions.others.len();
        src.select_slot(slot);
        if Address::at(&src,&src.chat)!=people[0] || src.chat.access!=Permission::Read { return Err(tr("无法切换到只读发起会话","Could not switch to a read-only starting chat")) }
    }
    let dedicated=fresh.iter().map(|c|c.key).collect::<Vec<_>>();
    dst.sessions.others.extend(fresh);
    let job=Rc::new(RefCell::new(Job::new(id[..8].into(),people,(*start.draft).clone())));
    job.borrow_mut().development=dev;
    job.borrow_mut().direct=direct;
    if parallel { job.borrow_mut().parallel=Some([Branch::Ready,Branch::Ready]); job.borrow_mut().handed=Some(Vec::new()); }
    job.borrow_mut().expanded=start.expanded;
    src.chat.relay.bind(&job,if direct { "协作" } else { "发起" });
    src.chat.task=job.borrow().task.clone();
    src.chat.meter.report=src.chat.task.report.clone();
    src.chat.meter.step=None;
    src.chat.patch_seen=0;
    if !dedicated.is_empty() {
        src.chat.relay.track(&job);
        let src=&mut *src;
        src.chat.relay.markers(&mut src.reader,true);
    }
    for (addr,role) in job.borrow().people.iter().skip(1).zip(["执行","复核"]) {
        let a=if addr.pane==from { &mut src } else { &mut dst };
        let n=addr.locate(a).unwrap();
        let c=a.slot_mut(n);
        c.relay.bind(&job,if direct { "协作" } else { role });
        c.relay.dedicated=dedicated.contains(&c.key);
        if c.relay.dedicated { c.relay.latest=job.borrow().id.clone(); }
    }
    Ok(job)
}

#[test]
fn relay_menu_rows_are_translated_for_the_english_interface() {
    // 协作菜单里直接写成中文字面量的行会在英文界面漏翻。
    let cjk=|s:&str|s.chars().any(|c|('\u{4e00}'..='\u{9fff}').contains(&c));
    for (n,line) in include_str!("menu.rs").lines().enumerate() {
        if line.trim_start().starts_with("//") || line.contains("include_str!") { continue }
        for head in ["Row::label(\"","Row::action(\"","Row::label(format!(\"","Row::action(format!(\"","ok_or(\""] {
            if let Some(at)=line.find(head) {
                let rest=&line[at+head.len()..];
                let literal=rest.split('"').next().unwrap_or_default();
                assert!(!cjk(literal),"relay/menu.rs:{} 未翻译：{}",n+1,line.trim());
            }
        }
    }
}
