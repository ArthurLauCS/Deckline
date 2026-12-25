//! 拉群争论：两位队友先各写各的，再拿证据互相反驳，用户随时能插话。
//! 轮数有上限，谁都拿不出新证据就停。最后由没参加讨论的队长裁决，选方案时只选一个、不拼凑，没被说服的意见原样留着。
use super::*;
use crate::{language::{is_en,tr},relay_text::{Stance,stance,stance_line,stance_text,tail}};

/// 最多几轮。第一轮各写各的，后面两轮用来反驳。
pub(super) const LIMIT:usize=3;

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum End { Agreed, Stuck, Limit, User, Broken, Same }

impl End {
    const ALL:[Self;6]=[Self::Agreed,Self::Stuck,Self::Limit,Self::User,Self::Broken,Self::Same];

    fn line(self)->&'static str {
        match self {
            Self::Agreed=>tr("一方被说服了，讨论结束","One side was persuaded"),
            Self::Same=>tr("两边结论一样，不用再争","Both sides already agree"),
            Self::Stuck=>tr("双方都拿不出新证据，讨论结束","Neither side has new evidence"),
            Self::Limit=>tr("到了轮数上限，讨论结束","Round limit reached"),
            Self::User=>tr("你叫停了讨论","You ended the discussion"),
            Self::Broken=>tr("有一位没答完，按它上一轮的说法结束","One side did not finish, so its last statement stands"),
        }
    }
    /// 写给队长看的结束原因，先中文后英文。过程记录里固定用中文，显示时再换。
    fn reasons(self)->[&'static str;2] {
        match self {
            Self::Agreed=>["一方被说服","one side was persuaded"],Self::Same=>["两边结论本来就一样","both sides agreed from the start"],
            Self::Stuck=>["双方都没有新证据","neither side had new evidence"],Self::Limit=>["到了轮数上限","the round limit was reached"],
            Self::User=>["用户叫停","the user ended it"],Self::Broken=>["有一位中途没答完，用的是它上一轮的说法","one side did not finish, so its statement from the round before was used"],
        }
    }
}

/// 过程记录里讨论的那几句换成英文。
pub(super) fn english_log(line:&str)->Option<String> {
    match line {
        "用户叫停，这一轮说完就裁决"=>return Some("You ended the discussion. Verdict after this round".into()),
        "用户改为继续讨论"=>return Some("You let the discussion go on".into()),
        _=>{}
    }
    if let Some((n,next))=line.strip_prefix("第 ").and_then(|s|s.strip_suffix(" 轮")).and_then(|s|s.split_once(" 轮说完，开始第 ")) { return Some(format!("Round {n} done. Round {next} begins")) }
    let (n,why)=line.strip_prefix("讨论了 ")?.strip_suffix("，交给队长裁决")?.split_once(" 轮 · ")?;
    let why=End::ALL.iter().map(|e|e.reasons()).find(|r|r[0]==why).map_or("",|r|r[1]);
    Some(format!("Discussed for {n} {}{}{why}. The lead decides now",if n=="1" { "round" } else { "rounds" },if why.is_empty() { "" } else { " · " }))
}

#[derive(Default)]
pub(super) struct Debate {
    /// 说完的几轮，每轮两位各一份。
    pub rounds:Vec<[String;2]>,
    /// 用户插的话：(随第几轮转给两位, 原文)。讨论先结束的，只交给队长。
    pub said:Vec<(usize,String)>,
    pub stop:bool,
    pub end:Option<End>,
    /// 正在给哪一位写这一步的内容。
    pub speaker:Cell<usize>,
}

impl Debate {
    /// 正在进行的是第几轮。
    pub fn round(&self)->usize { (self.rounds.len()+usize::from(self.end.is_none())).clamp(1,LIMIT) }

    /// 两位说完一轮后要不要收场。
    fn settle(&self)->Option<End> {
        let n=self.rounds.len();
        if self.stop { return Some(End::User) }
        // 用户刚插的话还没转给两位，先让他们回应。
        let waiting=self.said.iter().any(|s|s.0>n);
        if n>=2 && !waiting {
            let [a,b]=self.rounds[n-1].each_ref().map(|t|stance(t));
            // 两边同时说同意对方，等于互换了立场，还没定下来。一边改了主意、一边同意旧说法也一样，再来一轮。
            if matches!((a.0,b.0),(Stance::Agree,Stance::Hold|Stance::Same)|(Stance::Hold|Stance::Same,Stance::Agree)) { return Some(End::Agreed) }
            if matches!((a.0,b.0),(Stance::Same,Stance::Same|Stance::Hold)|(Stance::Hold,Stance::Same)) { return Some(End::Same) }
            if a==(Stance::Hold,false) && b==(Stance::Hold,false) { return Some(End::Stuck) }
        }
        (n>=LIMIT).then_some(End::Limit)
    }

    /// 发给两位的规则。跟在职责后面，中间不留空行，重开历史时一起收起。
    fn rule(&self)->String {
        let n=self.rounds.len()+1;
        if is_en() {
            if n==1 {
                return format!("This is round 1 of a discussion with at most {LIMIT} rounds. You and another AI each write your own answer and can't see each other's yet.\nState your position in one or two sentences first, then the evidence: code locations, commands you actually ran and their results, documentation sources. Mark anything you have not verified as unverified. End with where this position is most likely to be wrong.\nDiscuss only. Do not change any file in the project. If you need to try something, write it to the system temp folder and run it there.")
            }
            return format!("This is round {n} of a discussion with at most {LIMIT} rounds. The other side's latest statement is above.\nRespond point by point. Where the other side is right, say that you agree and improve your own position. Where you disagree, you must bring new evidence: code locations, commands you actually ran and their results, documentation sources. Without new evidence, do not repeat what was already said.\nGo by the evidence only. Do not give in just to reach agreement, and do not hold on just to win. Discuss only. Do not change any file in the project. If you need to try something, write it to the system temp folder and run it there.\nWrite out your complete current position, so that someone who has not read the earlier rounds can act on it.\nFinish with one separate line that picks one option from each group: {}hold my position / changed my mind / agree with the other side / same view all along, new evidence / no new evidence. If you both choose the same thing and differ only in details, write same view all along. Write agree with the other side only when you give up your own position and take over theirs",tail())
        }
        if n==1 {
            return format!("这是讨论的第 1 轮，共最多 {LIMIT} 轮。你和另一位 AI 各写各的，现在互相看不到。\n先用一两句写出你的主张，再写依据：代码位置、实际运行的命令和结果、文档出处，没有核实的写明没核实。最后写这个方案最可能错在哪里。\n只讨论，不改项目里的文件；要试就写到系统临时目录里跑。")
        }
        format!("这是讨论的第 {n} 轮，共最多 {LIMIT} 轮，上面是另一位的最新说法。\n逐条回应。对方说得对的，直接写同意并改进自己的主张。不同意的，必须拿出新证据：代码位置、实际运行的命令和结果、文档出处。没有新证据就不重复说过的话。\n只看证据。不要为了达成一致而让步，也不要为了赢而坚持。只讨论，不改项目里的文件；要试就写到系统临时目录里跑。\n写出你现在完整的主张，让没看过前几轮的人也能照着做。\n最后单独写一行，两项各选一个：{}坚持 或 改主意 或 同意对方 或 本来就一致，有新证据 或 没有新证据。两边选的一样、只差细节，写本来就一致；放弃自己的、改用对方的，才写同意对方",tail())
    }

    /// 给队长的裁决规则。
    fn verdict(&self)->String {
        let (n,end)=(self.rounds.len().max(1),self.end.map(End::reasons));
        if is_en() {
            return format!("Two teammates discussed this for {n} {}. Why it ended: {}. You did not take part in the discussion, and now you decide.\nFirst work out what has to be decided:\n- To choose between several options, pick exactly one and do not blend the two sides into one. If someone changed their mind during the discussion, count their final position.\n- To find everything, such as hunting for bugs or making a list, you do not need to pick a side. Check every point raised by both sides in the first and the last round, keep all that hold, and say why you dropped the rest.\n- If both sides reached the same conclusion, just write that conclusion. Do not judge who wrote it better, and mention only differences that change what to do.\nDecide by the evidence, not by tone, length or who held on harder. A claim without evidence does not count. Where a point affects the conclusion and you are not sure of it, check the code or run it yourself before you decide. If the later positions of both sides are worse than the original ones, you may go back to an original one and say why.\nWrite the conclusion and a one-sentence reason first, then the evidence that decides it. If someone was not persuaded, list the opinion they still hold and its basis in their own words. If nobody was, leave this part out. End with what would overturn this conclusion.",if n==1 { "round" } else { "rounds" },end.map_or("the discussion ended",|r|r[1]))
        }
        format!("两位队友讨论了 {n} 轮，结束原因：{}。你没有参加讨论，现在由你裁决。\n先看要定的是什么：\n- 要在几个方案里挑的，只选一个，不把两边拼成一个；讨论中有人自己改了主意的，按他最后的主张算。\n- 要找全的，例如查错、列清单，不用选边。把两边第一轮和最后一轮提过的逐条核实，成立的都收，去掉的写明理由。\n- 两边结论一样的，直接写这个结论，不评谁写得更好，只提会影响做法的差别。\n按证据判，不看语气、篇幅和谁更坚持。没有证据的说法不算数，影响结论又拿不准的地方，自己查代码或跑一下再定。如果两边后来的主张都比最初的差，可以退回最初的方案，写明原因。\n先写结论和一句话理由，再列决定它的证据。有人没被说服的，原样列出他还坚持的意见和依据，没有就不写这一段。最后写出现什么情况要推翻这个结论。",end.map_or("讨论结束",|r|r[0]))
    }

    pub fn park(&self)->String {
        format!("[{},{},[{}],[{}]]",self.stop,self.end.map_or(0,|e|End::ALL.iter().position(|v|*v==e).unwrap()+1),
            self.rounds.iter().map(|[a,b]|format!("[{},{}]",quote(a),quote(b))).collect::<Vec<_>>().join(","),self.said.iter().map(|(n,s)|format!("[{n},{}]",quote(s))).collect::<Vec<_>>().join(","))
    }
    pub fn resume(v:&Json)->Option<Self> {
        let [stop,end,rounds,said]=v.arr() else { return None };
        Some(Self { stop:stop.bool(),end:(end.u64() as usize).checked_sub(1).and_then(|i|End::ALL.get(i).copied()),speaker:Cell::new(0),
            rounds:rounds.arr().iter().map(|r|if let [a,b]=r.arr() { Some([a.str()?.into(),b.str()?.into()]) } else { None }).collect::<Option<_>>()?,
            said:said.arr().iter().map(|r|if let [n,s]=r.arr() { Some((n.u64() as usize,s.str()?.into())) } else { None }).collect::<Option<_>>()? })
    }
}

impl Job {
    /// 第二轮起这一步收到的内容：一句标题，和对方上一轮的原话。
    pub(super) fn debate_turn(&self)->Option<(String,Vec<(String,String)>)> {
        let d=self.debate.as_ref().filter(|_|self.step!=Step::Report)?;
        let last=d.rounds.last()?;
        let other=1-d.speaker.get();
        let seat=self.people[other+1].seat();
        let n=d.rounds.len()+1;
        Some((if is_en() { format!("Round {n} · Reply to {seat}") } else { format!("第 {n} 轮讨论 · 回应 {seat}") },vec![(seat,last[other].clone())]))
    }

    /// 接在职责后面的讨论规则或裁决规则。
    pub(super) fn debate_rule(&self,duty:&str)->String {
        let Some(d)=&self.debate else { return duty.into() };
        let rule=if self.step==Step::Report { d.verdict() } else { d.rule() };
        if duty.is_empty() || self.step==Step::Report { format!("{}{rule}",crate::roles::mark()) } else { format!("{duty}\n{rule}") }
    }

    /// 除了两份最后的主张，还要一起交给队长的：最初各自的方案，用户插的话。
    pub(super) fn debate_extra(&self)->String {
        let Some(d)=&self.debate else { return String::new() };
        let mut text=String::new();
        if self.step==Step::Report || matches!(self.state,State::Parallel|State::Partial) && d.end.is_some() {
            if d.rounds.len()>1 { for i in 0..2 { append_reply(&mut text,&format!("{} · {}",self.people[i+1].seat(),tr("第 1 轮的方案","position in round 1")),&d.rounds[0][i]); } }
            for (_,s) in &d.said { text.push_str(&note_section(s)); }
        } else {
            for (_,s) in d.said.iter().filter(|s|s.0==d.rounds.len()+1) { text.push_str(&note_section(s)); }
        }
        text
    }

    /// 两位都说完这一轮。返回真表示接着下一轮。
    pub(super) fn debate_next(&mut self)->bool {
        let (Some(d),Some(pair))=(&mut self.debate,&mut self.parallel) else { return false };
        if d.end.is_some() { return false }
        let said=pair.each_ref().map(|b|if let Branch::Done(t)=b && t.len()<=MAX_REPLY { Some(t.clone()) } else { None });
        let more=if let [Some(a),Some(b)]=said {
            d.rounds.push([a,b]);
            d.end=d.settle();
            d.end.is_none()
        } else {
            // 第一轮就没答完，照普通并行处理。后面几轮用它上一轮的说法。
            let Some(last)=d.rounds.last() else { return false };
            for (i,(b,s)) in pair.iter_mut().zip(said).enumerate() { if s.is_none() { *b=Branch::Done(last[i].clone()); } }
            d.end=Some(End::Broken);
            false
        };
        if let Some(entry)=&self.entry { entry.borrow_mut().rounds=d.rounds.clone(); }
        if more {
            *pair=[Branch::Ready,Branch::Ready];
            self.branch_received=[false;2];
            self.since=Instant::now();
            self.warned=false;
            self.log.push(format!("第 {} 轮说完，开始第 {} 轮",d.rounds.len(),d.rounds.len()+1));
        } else { self.log.push(format!("讨论了 {} 轮 · {}，交给队长裁决",d.rounds.len(),d.end.map_or("",|e|e.reasons()[0]))); }
        more
    }

    pub(super) fn debating(&self)->bool { self.state==State::Parallel && self.debate.as_ref().is_some_and(|d|d.end.is_none()) }

    /// 状态行前面的「第 2/3 轮 · 」。
    pub(super) fn debate_label(&self)->String {
        self.debate.as_ref().filter(|_|self.debating()).map_or_else(String::new,|d|if is_en() { format!("Round {}/{LIMIT} · ",d.round()) } else { format!("第 {}/{LIMIT} 轮 · ",d.round()) })
    }

    /// 群聊画面的内容：按轮排好的发言，和用户插的话。
    fn talk(&self)->Option<(String,History)> {
        use crate::history::Kind;
        let d=self.debate.as_ref()?;
        let mut h=History::default();
        let say=|h:&mut History,seat:&str,text:&str|{
            h.line(Kind::Answer,seat);
            // 表态那一行换成一句话，不照抄格式。
            let mut lines=text.lines().collect::<Vec<_>>();
            let said=lines.iter().rposition(|l|stance_line(l)).map(|at|lines.remove(at));
            h.append(lines.join("\n").trim());
            h.finish(false);
            if let Some(line)=said { h.line(Kind::Label,&stance_text(line).unwrap_or_else(||line.into())); }
        };
        let task=self.entry.as_ref().map_or_else(||self.question.clone(),|e|e.borrow().task.clone());
        h.line(Kind::Markdown(3),tr("要定的事","The question"));
        h.append(&task);
        h.finish(false);
        let live=self.debating();
        for n in 1..=(d.rounds.len()+usize::from(live)) {
            h.line(Kind::Markdown(3),&match n {
                1 if is_en()=>"Round 1 · Written separately".to_owned(),1=>"第 1 轮 · 各写各的，互相看不到".into(),
                n if is_en()=>format!("Round {n} · Rebuttal"),n=>format!("第 {n} 轮 · 互相反驳"),
            });
            for (_,s) in d.said.iter().filter(|s|s.0==n) { you(&mut h,s); }
            for i in 0..2 {
                let seat=self.people[i+1].seat();
                if let Some(r)=d.rounds.get(n-1) { say(&mut h,&seat,&r[i]); continue }
                match self.parallel.as_ref().map(|p|&p[i]) {
                    Some(Branch::Done(t))=>say(&mut h,&seat,t),
                    Some(b)=>h.line(Kind::Label,&format!("{seat} · {}",if matches!(b,Branch::Failed(_)) { b.display_label() } else { tr("正在写…","writing…") })),
                    None=>{}
                }
            }
        }
        let late=d.said.iter().filter(|s|s.0>d.rounds.len()+usize::from(live)).collect::<Vec<_>>();
        if !late.is_empty() {
            h.line(Kind::Label,if live && d.rounds.len()+1<LIMIT && !d.stop { tr("下一轮转给两位","Goes to both next round") } else { tr("裁决时交给队长","Goes to the lead with the verdict") });
            for (_,s) in late { you(&mut h,s); }
        }
        if let Some(end)=d.end {
            h.line(Kind::Markdown(3),tr("裁决","Verdict"));
            h.line(Kind::Label,end.line());
            let summary=self.entry.as_ref().map(|e|e.borrow().summary.clone()).unwrap_or_default();
            // CLI 里的队长把裁决写在自己那边。
            if self.ask && self.delivered { h.line(Kind::Label,&format!("{} · {}",self.people[0].seat(),tr("已经收到，裁决写在它的 CLI 里","has it, the verdict is in its CLI"))); }
            else if summary.is_empty() { if self.state!=State::Ended { h.line(Kind::Label,&format!("{} · {}",self.people[0].seat(),tr("正在裁决…","deciding…"))); } }
            else { h.line(Kind::Answer,&self.people[0].seat()); h.append(&summary); h.finish(false); }
        }
        Some((if live { format!("{}{}",self.debate_label(),if d.stop { tr("说完这轮就裁决","verdict after this round") } else { tr("拉群讨论","Discussion") }) } else { tr("拉群讨论","Discussion").into() },h))
    }

    /// 群聊画面要不要重画。
    fn talk_mark(&self)->String {
        let d=self.debate.as_ref();
        let live=self.parallel.iter().flatten().map(|b|match b { Branch::Ready=>0,Branch::Pending {..}=>1,Branch::Done(t)=>t.len()+3,Branch::Failed(_)=>2 }).collect::<Vec<_>>();
        format!("{}|{:?}|{live:?}|{}|{}|{}",self.id,d.map(|d|(d.rounds.len(),d.said.len(),d.stop,d.end)),self.state==State::Ended,self.entry.as_ref().map_or(0,|e|e.borrow().summary.len()),is_en())
    }
}

fn you(h:&mut History,text:&str) {
    h.line(crate::history::Kind::Answer,tr("你","You"));
    h.append(text);
    h.finish(false);
}

/// 协作进行中用户补的话，附在任务后面。
pub(super) fn note_section(text:&str)->String { format!("\n\n{}\n{text}",tr("〔用户补充 · 协作中追加〕","〔User's note · added while the work was going on〕")) }

impl Ticket {
    fn debate(&self,key:u64)->Option<&Shared> {
        self.job.as_ref().filter(|j|j.try_borrow().is_ok_and(|j|j.debate.is_some() && j.people[1..].iter().any(|p|p.key==key)))
    }

    /// 这条会话是讨论里的一位，标题行可以在「各自」和「群聊」之间换。
    pub(in crate::window) fn in_talk(&self,key:u64)->bool { self.debate(key).is_some() }

    /// 讨论还在进行，能插话、能叫停。
    pub(in crate::window) fn talk_live(&self,key:u64)->bool { self.debate(key).is_some_and(|j|j.borrow().debating()) }

    /// 已经叫停，正等这一轮说完。
    pub(in crate::window) fn talk_stopping(&self)->bool { self.job.as_ref().is_some_and(|j|j.borrow().debate.as_ref().is_some_and(|d|d.stop)) }

    pub(in crate::window) fn talk_mark(&self,key:u64)->Option<String> { Some(self.debate(key)?.borrow().talk_mark()) }

    pub(in crate::window) fn talk_view(&self,key:u64)->Option<(String,History)> { self.debate(key)?.borrow().talk() }

    /// 用户在群聊里说的话：下一轮转给两位，没有下一轮就在裁决时交给队长。返回会不会转给两位。
    pub(in crate::window) fn speak(&self,key:u64,text:String)->Option<bool> {
        let job=self.debate(key)?;
        let mut j=job.borrow_mut();
        if !j.debating() { return None }
        // 这一轮还没发出去，就随这一轮走。
        let fresh=j.parallel.as_ref().is_some_and(|p|p.iter().all(|b|matches!(b,Branch::Ready)));
        let d=j.debate.as_mut().unwrap();
        let n=d.rounds.len()+if fresh { 1 } else { 2 };
        d.said.push((n,text));
        let both=n<=LIMIT && !d.stop;
        drop(j);
        repaint(job);
        Some(both)
    }

    /// 到此为止：这一轮说完就裁决，不再开新的一轮。再点一次继续讨论。
    pub(in crate::window) fn stop_talk(&self)->bool {
        let Some(job)=&self.job else { return false };
        let mut j=job.borrow_mut();
        if !j.debating() { return false }
        let d=j.debate.as_mut().unwrap();
        d.stop=!d.stop;
        let line=if d.stop { "用户叫停，这一轮说完就裁决" } else { "用户改为继续讨论" };
        j.log.push(line.into());
        drop(j);
        repaint(job);
        true
    }
}

#[test]
fn a_discussion_always_ends_and_never_on_swapped_sides() {
    let say=|a:&str,b:&str|[format!("主张 A\n{}{a}",tail()),format!("主张 B\n**{}{b}**",tail())];
    let run=|rounds:Vec<[String;2]>|Debate { rounds,..Default::default() }.settle();
    let first=||["甲".to_owned(),"乙".to_owned()];
    assert_eq!(run(vec![first()]),None,"各写各的之后一定有一轮反驳");
    assert_eq!(run(vec![first(),say("坚持，没有新证据","坚持，没有新证据")]),Some(End::Stuck));
    assert_eq!(run(vec![first(),say("坚持，有新证据","坚持，没有新证据")]),None);
    assert_eq!(run(vec![first(),say("同意对方，没有新证据","坚持，没有新证据")]),Some(End::Agreed));
    // 同时改投对方，等于互换立场。
    assert_eq!(run(vec![first(),say("同意对方，没有新证据","同意对方，没有新证据")]),None);
    assert_eq!(run(vec![first(),say("改主意，有新证据","同意对方，没有新证据")]),None);
    // 两边选的一样就不用再吵一轮，一边还在改就等它改完。
    assert_eq!(run(vec![first(),say("本来就一致，有新证据","本来就一致，没有新证据")]),Some(End::Same));
    assert_eq!(run(vec![first(),say("坚持，有新证据","本来就一致，没有新证据")]),Some(End::Same));
    assert_eq!(run(vec![first(),say("本来就一致，没有新证据","改主意，有新证据")]),None);
    assert_eq!(run(vec![first(),first()]),Some(End::Stuck),"不按格式写也不会一直争");
    assert_eq!(stance(&format!("{}坚持 或 改主意 或 同意对方 或 本来就一致，有新证据 或 没有新证据",tail())).0,Stance::Hold,"照抄格式不算表态");
    assert_eq!(run(vec![first(),say("坚持，没有新证据","坚持，没有新证据").map(|s|s.replace("〔讨论〕坚持，没有新证据","〔Debate〕hold my position, no new evidence"))]),Some(End::Stuck),"英文界面里的写法一样认");
    let busy=||say("坚持，有新证据","改主意，有新证据");
    assert_eq!(run(vec![first(),busy()]),None);
    assert_eq!(run(vec![first(),busy(),busy()]),Some(End::Limit));
    assert_eq!(Debate { rounds:vec![first()],stop:true,..Default::default() }.settle(),Some(End::User));
    // 用户刚插了话，先让两位回应一轮。
    let quiet=||say("坚持，没有新证据","坚持，没有新证据");
    assert_eq!(Debate { rounds:vec![first(),quiet()],said:vec![(3,"看看线上数据".into())],..Default::default() }.settle(),None);
    let d=Debate { rounds:vec![first(),quiet()],said:vec![(2,"话\n二".into())],stop:true,end:Some(End::User),speaker:Cell::new(0) };
    let back=Debate::resume(&Json::parse(&d.park()).unwrap()).unwrap();
    assert_eq!((back.rounds,back.said,back.stop,back.end),(d.rounds,d.said,true,Some(End::User)));
}

#[test]
fn discussion_rules_and_records_follow_the_interface_language() {
    let han=|s:&str|s.contains(|c:char|('\u{4e00}'..='\u{9fff}').contains(&c));
    let mut d=Debate::default();
    for en in [false,true] {
        crate::language::set(en);
        d.rounds.clear();
        assert_eq!(han(&d.rule()),!en);
        d.rounds.push(["甲".into(),"乙".into()]);
        for end in [None].into_iter().chain(End::ALL.map(Some)) {
            d.end=end;
            assert!(han(&d.rule())!=en || en && d.rule().replace(tail(),"").chars().all(|c|!('\u{4e00}'..='\u{9fff}').contains(&c)));
            assert_eq!(han(&d.verdict()),!en);
            // 规则里不留空行，重开历史时才能和职责一起收起。
            assert!(!d.rule().contains("\n\n") && !d.verdict().contains("\n\n"));
        }
        assert!(d.rule().contains(tail()));
    }
    crate::language::set(false);
    for line in ["第 1 轮说完，开始第 2 轮","讨论了 2 轮 · 双方都没有新证据，交给队长裁决","用户叫停，这一轮说完就裁决","用户改为继续讨论"] { assert!(english_log(line).is_some_and(|s|!han(&s)),"{line}"); }
}
