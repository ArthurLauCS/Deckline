use super::*;

#[derive(Clone,Copy)]
pub(super) enum Worker { New(&'static str), Existing(Address), Chain(Address,Address), Parallel(Address,Address), Invite(Invite) }

#[derive(Clone,Copy)]
pub(super) enum Invite { One(&'static str), Chain, Parallel }

fn peers(owner:&str)->[&'static str;2] {
    match owner { "Claude"=>["Codex","Gemini"],"Codex"=>["Claude","Gemini"],_=>["Codex","Claude"] }
}

#[derive(Clone)]
pub(super) struct Start {
    pub source:Address,
    pub target:HWND,
    pub draft:Rc<String>,
    pub expanded:Option<Rc<(String,String)>>,
    pub epoch:u64,
}

pub(in crate::window::workspace) struct Action(HWND,Command);
enum Command {
    Draft(Address,bool),
    Begin(Start,Worker,bool),
    Pair(Start,Address),
    Invite(Start,Invite),
    Follow(Start,Shared,Address),
    ChooseThird(Start,Address),
    Chain(Start,Address,Address),
    Parallel(Start,Address,Address),
    UseOne(Shared,usize),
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
    if c.relay.live() || c.relay.background() { Some("协作中") }
    else if a.slot_draft(c) { Some("有草稿") }
    else { unavailable_reason(c) }
}

pub(super) fn choices(a:&App,start:&Start)->Vec<Row> {
    use crate::language::tr;
    let from=start.source.pane;
    let mut help=Row::label(tr("发给对方并回传","Send and return reply"));
    let mut discuss=Row::label(tr("多方讨论","Group discussion"));
    let mut develop=Row::label(tr("研发协作","Development"));
    let [first,second]=peers(start.source.agent);
    discuss.children.push(Row::label(format!("{} · {first} + {second}",tr("新建两位参与者 · 完整权限","Two new chats · Full access"))));
    discuss.children.push(Row::action(tr("同时回答，收齐后回传","Ask both in parallel"),from,Command::Invite(start.clone(),Invite::Parallel)));
    discuss.children.push(Row::action(format!("{}   {first} → {second}",tr("依次接力","In order")),from,Command::Invite(start.clone(),Invite::Chain)));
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
        let label=format!("{current}{} {} · {title}",target.seat(),c.mode());
        help.children.push(Row::action(format!("{}  {label}",tr("发给","Send to")),from,Command::Pair(start.clone(),target)));
        if let Some(header)=manual.take() { discuss.children.push(header); }
        discuss.children.push(Row::action(label,from,Command::ChooseThird(start.clone(),target)));
    }
    for agent in ["Codex","Claude","Gemini"] {
        help.children.push(Row::action(format!("＋ {} {agent} · {}",tr("新建","New"),Permission::Full.label()),from,Command::Invite(start.clone(),Invite::One(agent))));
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
    let Some((d,side))=owner(from.pane) else { return Err("原会话已关闭") };
    if start.epoch!=POWER_EPOCH.get() || panes::visible().is_none_or(|p|p[side].hwnd!=from.pane || p[1-side].hwnd!=start.target)
        || d.panes[peer.side].hwnd!=peer.pane { return Err("项目或窗口已切换，请重新选择") }
    let index={
        let old=prior.borrow();
        let Some(i)=old.people[1..].iter().position(|a|*a==peer) else { return Err("找不到原答复者") };
        if !old.delivered || old.state!=State::Ended || old.people[0]!=from ||
            old.parallel.as_ref().is_some_and(|p|!matches!(p[i],Branch::Done(_))) { return Err("原协作已变化，请重新选择") }
        i
    };
    let same=|c:&chat::Chat|c.relay.job.as_ref().is_some_and(|p|Rc::ptr_eq(p,prior));
    {
        let a=d.apps[side].try_borrow().map_err(|_|"请稍后重试")?;
        if from!=Address::at(&a,&a.chat) || !same(&a.chat) || !available(&a.chat) || !handoff::conversation(&a) ||
            start.draft.trim().is_empty() || a.draft.text()!=*start.draft || expanded_prompt(&a,&start.draft)!=start.expanded ||
            start.expanded.is_none() && (!a.files.empty() || start.draft.contains(attachments::PREFIX)) { return Err("追问或原会话已变化，请重新选择") }
    }
    let mut combined=start.expanded.as_ref().map_or(&*start.draft,|v|&v.0).clone();
    if too_long(peer,&combined) { return Err("追问内容过长，请缩短后再发") }
    append_reply(&mut combined,&peer.seat(),"x");
    if too_long(from,&combined) { return Err("内容过长，无法附上回复") }
    let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|"无法创建追问编号")?);
    let mut j=Job::new(id[..8].into(),vec![from,peer],(*start.draft).clone());
    j.direct=true;
    j.followup=true;
    j.step=Step::Work;
    j.expanded=start.expanded;
    j.log.push(format!("追问 {} 的第 {} 份回复",prior.borrow().id,index+1));
    let (peer,dedicated,old_archive,old_count,fresh)={
        let mut a=d.apps[peer.side].try_borrow_mut().map_err(|_|"请稍后重试")?;
        let n=peer.locate(&a).ok_or("对方已开始新一轮，未发送")?;
        let c=a.slot(n);
        if !can_follow(&a,c,prior) { return Err("原答复者正在工作或有草稿，未发送") }
        let clean=crate::dispatch::independent(j.expanded.as_ref().map_or(&j.question,|p|&p.0));
        let reason=archive::rollover(c.meter.context(),c.relay.followups,combined.len());
        arm(from.pane)?;
        if clean || reason.is_some() {
            let previous=if clean {None} else {c.last_reply.clone()};
            let next=prepare(&mut a,peer.agent,Permission::Full)?;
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
        let n=peer.locate(&a).ok_or("会话已变化")?;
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
                    c.relay.bind(prior,crate::language::tr("协作","Team"));
                    c.relay.dedicated=dedicated;
                    c.relay.followups=old_count;
                    if dedicated { c.relay.latest=prior.borrow().id.clone(); }
                }
            }
            return Err(other.err().unwrap_or("对方仍在加载，未发送"))
        }
    };
    job.borrow_mut().sent(turn);
    let mut a=d.apps[side].borrow_mut();
    a.chat.relay.bind(&job,"追问");
    let question=job.borrow().message(true);
    a.reader.begin_with_images(&question,&format!("追问 · {}",peer.seat()),vec![]);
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
        Some(format!("{} {} · {}",second.seat(),second.mode,a.slot_title(c).lines().next().unwrap_or("")))
    }).flatten().ok_or("所选会话已变化，请重新选择")?;
    for pane in [start.target,from] {
        with_app(pane,|a|{
            for i in 0..=a.sessions.others.len() {
                let c=a.slot(i);
                if c.key==start.source.key || c.key==second.key || !a.listed(c) || occupied(a,c).is_some() { continue }
                let third=Address::at(a,c);
                let title=a.slot_title(c).lines().next().unwrap_or("");
                let mut row=Row::label(format!("{} {} · {title}",third.seat(),third.mode));
                row.children.push(Row::label(format!("1   {chosen}")));
                row.children.push(Row::label(format!("2   {}",row.title)));
                row.children.push(Row::label(format!("{} {} 发起并接收结果",start.source.seat(),start.source.mode)));
                row.children.push(Row::action("依次处理   ·   先 1 再 2",from,Command::Chain(start.clone(),second,third)));
                row.children.push(Row::action("同时请两位回答   ·   收齐后回传",from,Command::Parallel(start.clone(),second,third)));
                row.children.push(Row::label("共享提示词和技能，避免同时改同一文件"));
                rows.push(row);
            }
        }).ok_or("窗口正在切换，请重新选择")?;
    }
    if rows.is_empty() { rows.push(Row::label("缺少空闲且无草稿的会话")); }
    Ok(rows)
}

fn presets(a:&App,start:&Start)->Vec<Row> {
    let mut rows=Vec::new();
    let mut add=|title:String,worker:Worker,name:&str|{
        let mut row=Row::label(title);
        let from=start.source.pane;
        let owner=start.source.agent;
        let route=if owner==name {
            let (source,target)=if a.side==0 { (crate::language::tr("右栏","Right"),crate::language::tr("左栏","Left")) } else { (crate::language::tr("左栏","Left"),crate::language::tr("右栏","Right")) };
            format!("开始   {source}分析 → {target} {name} 执行 → {source}汇总")
        } else { format!("开始   {owner} 分析 → {name} 执行 → {owner} 汇总") };
        row.children.push(Row::action(route,from,Command::Begin(start.clone(),worker,false)));
        if owner!="Claude" && name=="Codex" {
            let label=if owner=="Codex" {
                if a.side==0 { "开始   右栏发起 → 左栏执行 → Claude 复核".into() }
                else { "开始   左栏发起 → 右栏执行 → Claude 复核".into() }
            } else { format!("开始   {owner} 发起 → Codex 执行 → Claude 复核") };
            row.children.push(Row::action(label,from,Command::Begin(start.clone(),worker,true)));
        }
        rows.push(row);
    };
    for agent in ["Codex","Claude","Gemini"] {
        add(format!("＋ 新建 {agent} · 完整权限"),Worker::New(agent),agent);
    }
    for n in 0..=a.sessions.others.len() {
        let c=a.slot(n);
        if c.relay.background() || !available(c) || c.relay.live() || a.slot_draft(c) { continue }
        let title=a.slot_title(c).chars().take(17).collect::<String>();
        let current=if n==a.sessions.active { "当前 " } else { "" };
        let addr=Address::at(a,c);
        add(format!("{current}{} {} · {title}",addr.seat(),c.mode()),Worker::Existing(addr),c.agent());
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
        if j.parallel.is_none() && !(j.failure.is_some() && j.current().key==key) { return None }
        let addr=j.people[1..].iter().find(|p|p.key==key)?;
        Some(Action(from,Command::Inspect(job.clone(),*addr)))
    }).flatten() else { return };
    action.apply();
}

pub(in crate::window) fn open(from:HWND) {
    let Some((source,job,lines,draft,expanded,can,unread,blocked))=with_app(from,|a|{
        let c=&a.chat;
        let draft=a.draft.text();
        let expanded=expanded_prompt(a,&draft);
        let blocked=draft.len()>chat::MAX_HANDOFF || (expanded.is_none() && (!a.files.empty() || draft.contains(attachments::PREFIX)));
        let can=handoff::conversation(a) && available(c) && !blocked && !draft.trim().is_empty();
        let job=c.relay.job.clone();
        (Address::at(a,c),job,c.relay.lines(),draft,expanded,can,c.unread,blocked)
    }) else { return };
    let mut rows=Vec::new();
    let active=job.as_ref().is_some_and(|j|j.borrow().state!=State::Ended);
    let mut caption=format!("{}   ·   {}",source.agent,crate::language::tr("协作","Team"));
    if active {
        let job=job.as_ref().unwrap();
        caption=format!("协作   ·   {}",job.borrow().stage());
        let pause=job.borrow().awake();
        let state=job.borrow().state;
        {
            let j=job.borrow();
            for (i,&addr) in j.people.iter().enumerate() {
                if let Some((key,label))=j.request_at(i) {
                    rows.push(Row::action(format!("处理   {} · {label}",addr.seat()),from,Command::Handle(job.clone(),addr,key)));
                }
            }
        }
        if state==State::Partial {
            let j=job.borrow();
            rows.push(Row::label(j.decision_hint()));
            for (i,&addr) in j.people[1..].iter().enumerate() {
                if j.fits(Some(i)) {
                    rows.push(Row::action(format!("只回传第 {} 份   ·   {}",i+1,addr.seat()),from,Command::UseOne(job.clone(),i)));
                } else if matches!(j.branch(addr.key),Some(Branch::Done(_))) {
                    rows.push(Row::label(format!("第 {} 份过长，请查看原文后手动选取",i+1)));
                }
            }
        } else {
            rows.push(Row::action(if pause { "暂停后续步骤" } else { "继续后续步骤" },from,Command::Pause(job.clone(),state,pause)));
        }
        if matches!(state,State::Waiting(_)) {
            let mut cancel=Row::label("取消接力 · 放弃本次待办");
            cancel.children.push(Row::label("已完成的修改会保留"));
            cancel.children.push(Row::action("确认取消后续接力",from,Command::Cancel(job.clone(),state)));
            rows.push(cancel);
        } else if state==State::Writing {
            rows.push(Row::label("写入中，暂不可取消"));
        } else {
            rows.push(Row::action("取消后续步骤 · 当前操作仍可完成",from,Command::Cancel(job.clone(),state)));
        }
        let j=job.borrow();
        if matches!(state,State::Parallel|State::Partial) {
            for (i,&addr) in j.people[1..].iter().enumerate() {
                let status=j.request_at(i+1).map_or_else(||j.branch(addr.key).unwrap().label(),|v|v.1);
                rows.push(Row::action(format!("查看 {}   ·   {}   {status}",i+1,addr.seat()),from,Command::Inspect(job.clone(),addr)));
            }
        } else {
            let addr=j.current();
            rows.push(Row::action(format!("查看当前步骤   ·   {} {}",addr.seat(),j.action_name()),from,Command::Visit(job.clone(),addr)));
        }
    } else if can {
        let Some((d,side))=owner(from) else { return };
        let target=d.panes[1-side].hwnd;
        if panes::visible().is_some_and(|pair|pair[side].hwnd==from && pair[1-side].hwnd==target) {
            let start=Start {source,target,draft:Rc::new(draft),expanded,epoch:POWER_EPOCH.get()};
            rows=with_app(target,|a|choices(a,&start)).unwrap_or_default();
            if let Some(prior)=&job {
                let j=prior.borrow();
                if j.delivered && j.people[0]==source {
                    let mut group=Row::label("追问上次的答复者…");
                    group.children.push(Row::label("发送当前输入和技能"));
                    for (i,&peer) in j.people[1..].iter().enumerate() {
                        if j.parallel.as_ref().is_some_and(|p|!matches!(p[i],Branch::Done(_))) { continue }
                        let title=with_app(peer.pane,|a|{
                            let c=a.slot(peer.locate(a)?);
                            if !can_follow(a,c,prior) { return None }
                            Some(a.slot_title(c).lines().next().unwrap_or("").to_owned())
                        }).flatten();
                        if let Some(title)=title {
                            group.children.push(Row::action(format!("第 {} 份 · {} {}   {title}",i+1,peer.seat(),peer.mode),from,Command::Follow(start.clone(),prior.clone(),peer)));
                        }
                    }
                if group.children.len()>1 { rows.push(group); }
                }
            }
        } else { rows.push(Row::label("两栏工作树不同")); }
    } else if unread {
        rows.push(Row::label("请先查看新回复"));
    } else if blocked {
        rows.push(Row::label("仅文字和技能 · 64 KB 内"));
    } else if lines.is_empty() {
        rows.push(Row::label("请先输入任务"));
    }
    if !active && let Some(job)=job.as_ref() {
        let j=job.borrow();
        let origin=j.people[0];
        if j.both_failed() {
            for &addr in &j.people[1..] {
                if source.key!=addr.key {
                    rows.push(Row::action(format!("查看中断位置   ·   {}",addr.seat()),from,Command::Inspect(job.clone(),addr)));
                }
            }
        } else if j.failure.is_some() && source.key!=j.current().key {
            let addr=j.current();
            let label=if j.failure==Some(LONG_REPLY) { "查看超长回复原文" } else { "查看未交付的会话" };
            rows.push(Row::action(format!("{label}   ·   {}",addr.seat()),from,Command::Inspect(job.clone(),addr)));
        }
        if source.key!=origin.key {
            rows.push(Row::action(format!("回到发起会话   ·   {}",origin.seat()),from,Command::Inspect(job.clone(),origin)));
        }
        if j.delivered && source.key==origin.key {
            for (i,&addr) in j.people[1..].iter().enumerate() {
                let title=if j.parallel.as_ref().is_some_and(|p|matches!(p[i],Branch::Failed(_))) { "查看中断的会话".into() } else { format!("查看第 {} 份原文",i+1) };
                rows.push(Row::action(format!("{title}   ·   {}",addr.seat()),from,Command::Inspect(job.clone(),addr)));
            }
        }
    }
    with_app(from,|a|{
        for (index,entry) in a.chat.relay.history.iter().enumerate().rev() {
            let h=entry.borrow();
            let mut group=Row::label(format!("任务 {} · {}",h.id,h.task.lines().next().unwrap_or("").chars().take(30).collect::<String>()));
            for (i,ans) in h.answers.iter().enumerate() {
                group.children.push(Row::action(format!("{} · 查看原文",ans.agent),from,Command::History(source.key,index,i,false)));
                group.children.push(Row::action(format!("打开 {} #{}",ans.agent,ans.number),from,Command::History(source.key,index,i,true)));
            }
            rows.push(group);
        }
    });
    if !lines.is_empty() {
        if !active && !can { caption="协作记录".into(); }
        rows.extend(lines.into_iter().map(Row::label));
    }
    let mut draft=Row::label(crate::language::tr("复制到草稿，不发送","Copy to draft without sending"));
    draft.children.push(Row::action(crate::language::tr("复制到另一栏","Copy to other pane"),from,Command::Draft(source,false)));
    draft.children.push(Row::action(crate::language::tr("选择会话和要求…","Choose chat and instructions…"),from,Command::Draft(source,true)));
    rows.insert(0,draft);
    if sidebar::menu::relay_menu(from,caption,rows).is_err() { feedback(from,"无法打开接力菜单"); }
}

pub(super) fn control(job:&Shared,state:State,pause:Option<bool>)->Check<()> {
    let j=job.borrow();
    if j.state==State::Ended { return Err("任务已结束") }
    if state!=j.state { return Err("进度已变化，请重新核对") }
    let Some(pause)=pause else { drop(j); return questions::cancel(job) };
    if j.state==State::Partial { return Err("请核对已收到的回复") }
    if j.ordered && j.epoch!=POWER_EPOCH.get() { return Err("系统已休眠，未继续派单") }
    if pause!=j.awake() { return Err("进度已变化，请重新核对") }
    if !pause { arm(j.people[0].pane)?; }
    drop(j);
    let mut j=job.borrow_mut();
    j.paused=pause;
    j.epoch=POWER_EPOCH.get();
    drop(j);
    repaint(job);
    Ok(())
}

impl Action {
    pub(in crate::window::workspace) fn apply(self) {
        let result=match self.1 {
            Command::Draft(addr,choose)=>{
                if with_app(self.0,|a|Address::at(a,&a.chat))!=Some(addr) { return feedback(self.0,"来源会话已变化") }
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
                if valid!=Some(true) { Err("待办已变化，请重新查看") }
                else { sidebar::visit_request(addr.pane,addr.key,addr.turn,key) }
            }
            Command::Inspect(job,addr)=>{
                let valid=with_app(addr.pane,|a|addr.locate(a).is_some_and(|i|a.slot(i).relay.job.as_ref().is_some_and(|other|Rc::ptr_eq(&job,other))));
                if valid!=Some(true) { Err("原会话已关闭或有了新一轮，请从会话列表查看") }
                else { sidebar::visit_step(addr.pane,addr.key,addr.turn) }
            }
            Command::Visit(job,addr)=>{
                if job.borrow().current()!=addr || job.borrow().state==State::Ended { Err("接力已推进，请重新查看") }
                else { sidebar::visit_step(addr.pane,addr.key,addr.turn) }
            }
            Command::Begin(start,worker,review)=>begin(start,worker,review).map(|_|()),
            Command::Pair(start,target)=>launch(start,Worker::Existing(target),false,None,true).map(|_|()),
            Command::Invite(start,invite)=>launch(start,Worker::Invite(invite),false,None,true).map(|_|()),
            Command::Follow(start,prior,target)=>follow(start,&prior,target).map(|_|()),
            Command::ChooseThird(start,second)=>third_choices(&start,second).and_then(|rows|{
                sidebar::menu::relay_menu(self.0,format!("已选 {}   ·   选择第三个会话",second.seat()),rows).map_err(|_|"无法打开协作菜单")
            }),
            Command::Chain(start,second,third)=>launch(start,Worker::Chain(second,third),false,None,true).map(|_|()),
            Command::Parallel(start,second,third)=>launch(start,Worker::Parallel(second,third),false,None,true).map(|_|()),
            Command::UseOne(job,index)=>parallel::use_one(&job,index),
            Command::Presets(start)=>{
                let entries=with_app(start.target,|a|presets(a,&start)).unwrap_or_default();
                if entries.is_empty() { return feedback(self.0,"会话已变化，请重新选择") }
                sidebar::menu::relay_menu(self.0,"选择分工方式".into(),entries).map_err(|_|"无法打开预设流程")
            }
            Command::Develop(start,agent)=>{
                let Some((desk,_))=owner(self.0) else { return };
                let Some(path)=pick_file(self.0,&desk.dir) else { return };
                launch(start,Worker::New(agent),true,Some(path),false).map(|_|())
            }
            Command::Cancel(job,state)=>control(&job,state,None),
            Command::Pause(job,state,pause)=>control(&job,state,Some(pause)),
        };
        if let Err(e)=result { feedback(self.0,e); }
    }
}

// 新建后台会话不更改对方栏的选择、输入框、焦点和阅读位置。
pub(super) fn prepare(a:&mut App,agent:&str,access:Permission)->Check<chat::Chat> {
    let mut c=a.new_slot();
    c.access=access;
    if agent=="Claude" {
        let mut project=crate::claude::project::Project::new(&a.directory).ok_or("无法建立 Claude 会话")?;
        project.access=access;
        let history=History::claude_project(&a.directory,access);
        std::mem::swap(&mut a.chat,&mut c);
        std::mem::swap(&mut a.reader,&mut a.chat.parked);
        a.init_claude(Some(project),history);
        std::mem::swap(&mut a.reader,&mut a.chat.parked);
        std::mem::swap(&mut a.chat,&mut c);
    } else if agent=="Gemini" {
        let session=crate::gemini::Session::with_access(if access==Permission::Full { crate::gemini::Access::Full } else { crate::gemini::Access::Read });
        c.meter.gemini=Some(session.usage());
        c.parked=Reader::new(session.history(&a.directory));
        c.gemini=Some(session);
    } else if agent!="Codex" { return Err("无法识别协作对象") }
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
        lpstrTitle:w!("选择唯一可修改的文件并开始接力 · 写入前需要确认"),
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
    let job=reserve(start,worker,review,file,direct)?;
    if let Err(e)=dispatch(&job) { failed(&job,e); return Err(e) }
    Ok(job)
}

// 核对发起人和草稿。独立评审只沿用选中的模型。
pub(super) fn reserve(start:Start,worker:Worker,review:bool,file:Option<PathBuf>,direct:bool)->Check<Shared> {
    let from=start.source.pane;
    let Some((desk,side))=owner(from) else { return Err("发起会话已关闭") };
    let Some(pair)=panes::visible() else { return Err("窗口已关闭") };
    if start.epoch!=POWER_EPOCH.get() || pair[side].hwnd!=from || pair[1-side].hwnd!=start.target || desk.panes[1-side].hwnd!=start.target {
        return Err("工作树或系统状态已变，请重新选择")
    }
    let mut src=desk.apps[side].try_borrow_mut().map_err(|_|"发起栏正在切换")?;
    let mut dst=desk.apps[1-side].try_borrow_mut().map_err(|_|"执行栏正在切换")?;
    if Address::at(&src,&src.chat)!=start.source || !available(&src.chat) || src.chat.relay.live() ||
        !handoff::conversation(&src) || src.draft.text()!=*start.draft || start.draft.trim().is_empty() ||
        !src.files.empty() && (!direct || start.expanded.is_none()) || expanded_prompt(&src,&start.draft)!=start.expanded {
        return Err("发起会话或草稿已变化，请重新确认")
    }
    if direct && (review || matches!(worker,Worker::New(_))) { return Err("请选择已经打开的会话") }
    if !direct && matches!(worker,Worker::Invite(_)) { return Err("请重新选择协作方式") }
    let parallel=matches!(worker,Worker::Parallel(..)|Worker::Invite(Invite::Parallel));
    let mut fresh=Vec::new();
    let access=if file.is_some() { Permission::Read } else { Permission::Full };
    let (addr,third)=match worker {
        Worker::Chain(second,third)|Worker::Parallel(second,third)=>{
            if !direct || third.key==second.key || third.key==start.source.key { return Err("请选择三个不同的会话") }
            (second,Some(third))
        }
        Worker::Existing(addr)=>(addr,None),
        Worker::New(agent)|Worker::Invite(Invite::One(agent))=>{
            fresh.push(prepare(&mut dst,agent,access)?);
            (Address::at(&dst,&fresh[0]),None)
        }
        Worker::Invite(Invite::Chain|Invite::Parallel)=>{
            let [one,two]=peers(start.source.agent);
            fresh.push(prepare(&mut dst,one,Permission::Full)?);
            fresh.push(prepare(&mut dst,two,Permission::Full)?);
            (Address::at(&dst,&fresh[0]),Some(Address::at(&dst,&fresh[1])))
        }
    };
    let clean=crate::dispatch::independent(start.expanded.as_ref().map_or(&*start.draft,|p|&p.0));
    let (addr,third)=if clean && fresh.is_empty() {
        let mut new=|p:Address|->Check<Address>{
            let c=prepare(&mut dst,p.agent,Permission::Full)?;
            let addr=Address::at(&dst,&c);
            fresh.push(c);
            Ok(addr)
        };
        (new(addr)?,third.map(new).transpose()?)
    } else { (addr,third) };
    let check=|a:&App,addr:Address|->Check<()> {
        let n=addr.locate(a).ok_or("指定会话已切换或关闭，未发送")?;
        let c=a.slot(n);
        if direct && !a.listed(c) { return Err("请先打开指定会话") }
        if occupied(a,c).is_some() { return Err("指定会话已被占用，未发送") }
        Ok(())
    };
    if fresh.is_empty() {
        check(&dst,addr)?;
        if let Some(last)=third { check(if last.pane==from { &src } else { &dst },last)?; }
    }
    if direct {
        // 至少要放得下每位参与者的一字回复。实际交接仍对完整内容逐次核对。
        let prompt=start.expanded.as_ref().map_or(start.draft.as_str(),|p|p.0.as_str());
        let mut text=prompt.to_owned();
        append_reply(&mut text,&start.source.seat(),"x");
        if too_long(addr,&text) { return Err("内容过长，请缩短提示词或移除技能") }
        if let Some(last)=third {
            if !parallel { append_reply(&mut text,&addr.seat(),"x"); }
            if too_long(last,&text) { return Err("内容过长，请缩短提示词或移除技能") }
        }
        text.truncate(prompt.len());
        let source=|peer:Address,i|if parallel { parallel::source_label(peer,i) } else { peer.seat() };
        append_reply(&mut text,&source(addr,0),"x");
        if let Some(last)=third { append_reply(&mut text,&source(last,1),"x"); }
        if too_long(start.source,&text) { return Err("内容过长，无法附上回复，请缩短提示词或移除技能") }
    }
    let dev=if let Some(path)=file {
        if !review || !matches!(worker,Worker::New("Claude"|"Codex")) { return Err("开发接力需要独立执行和复核会话") }
        Some(development::Development::select(&desk.dir,path)?)
    } else { None };
    let mut people=vec![start.source,addr];
    if let Some(last)=third { people.push(last); }
    if review {
        let reviewer=if dev.is_some() && addr.agent=="Claude" { "Codex" } else { "Claude" };
        let c=prepare(&mut dst,reviewer,access)?;
        people.push(Address::at(&dst,&c));
        fresh.push(c);
    }
    let new_source=if dev.is_some() && src.chat.access!=Permission::Read {
        if src.details.is_some() { return Err("请等待发起栏加载完成") }
        Some(prepare(&mut src,start.source.agent,Permission::Read)?)
    } else { None };
    let id=format!("{:?}",unsafe { CoCreateGuid() }.map_err(|_|"无法创建接力编号")?);
    arm(from)?;
    if let Some(c)=new_source {
        people[0]=Address::at(&src,&c);
        src.sessions.others.push(c);
        let slot=src.sessions.others.len();
        src.select_slot(slot);
        if Address::at(&src,&src.chat)!=people[0] || src.chat.access!=Permission::Read { return Err("无法切换到只读发起会话") }
    }
    let dedicated=fresh.iter().map(|c|c.key).collect::<Vec<_>>();
    dst.sessions.others.extend(fresh);
    let job=Rc::new(RefCell::new(Job::new(id[..8].into(),people,(*start.draft).clone())));
    job.borrow_mut().development=dev;
    job.borrow_mut().direct=direct;
    if parallel { job.borrow_mut().parallel=Some([Branch::Ready,Branch::Ready]); }
    job.borrow_mut().expanded=start.expanded;
    src.chat.relay.bind(&job,if direct { crate::language::tr("协作","Team") } else { "发起" });
    if !dedicated.is_empty() {
        src.chat.relay.track(&job);
        let src=&mut *src;
        src.chat.relay.markers(&mut src.reader,true);
    }
    for (addr,role) in job.borrow().people.iter().skip(1).zip(["执行","复核"]) {
        let a=if addr.pane==from { &mut src } else { &mut dst };
        let n=addr.locate(a).unwrap();
        let c=a.slot_mut(n);
        c.relay.bind(&job,if direct { crate::language::tr("协作","Team") } else { role });
        c.relay.dedicated=dedicated.contains(&c.key);
        if c.relay.dedicated { c.relay.latest=job.borrow().id.clone(); }
    }
    Ok(job)
}
