use super::*;
use crate::history::Kind;

/// 行高随字号缩放：标准 29，偏大 32，坐席名底部不被削切。
fn row_height(body:f32)->f32 { ((body*1.55).ceil()+5.).max(29.) }

#[test]
fn card_row_scales_with_font() {
    for (body,large) in [(15.,false),(17.,true)] {
        let row=row_height(body);
        assert!(row>=(body*1.55).ceil()+4.,"{large}");
    }
}

#[derive(PartialEq,Eq)]
pub(in crate::window) struct Stamp {
    id:String,
    owner:u64,
    state:State,
    paused:bool,
    requests:[Option<(u64,&'static str)>;3],
}

impl Job {
    fn stamp(&self)->Stamp {
        Stamp { id:self.id.clone(),owner:self.people[0].key,state:self.state,paused:!self.awake(),requests:self.pending }
    }

    pub(super) fn reply_at(&self,i:usize)->Option<&str> {
        if let Some(pair)=&self.parallel && let Branch::Done(text)=&pair[i-1] && !text.is_empty() { return Some(text) }
        if self.parallel.is_some() {
            let label=parallel::source_label(self.people[i],i-1);
            return self.answers.iter().find(|(seat,_)|*seat==label).map(|(_,s)|s.as_str())
        }
        self.answers.get(i-usize::from(self.ordered || self.followup)).map(|(_,s)|s.as_str())
    }

    fn running(&self,i:usize)->bool {
        self.request_at(i).is_none() && (matches!(self.branch(self.people[i].key),Some(Branch::Pending {..}))
            || self.step.role()==i && matches!(self.state,State::Sent|State::Received))
    }

    /// 有成员正在这一轮里运行（直接协作或分析复核接力），发起栏据此刷新工作提示。
    pub(super) fn members_running(&self)->bool {
        (1..self.people.len()).any(|i|self.running(i))
    }

    /// 阶段 1 规则 8：自动新建、首发时读不到准确默认档位而沿用服务端默认的成员，在协作卡片与详情里注明。
    pub(super) fn default_note(&self,i:usize)->&'static str {
        if self.defaults.contains(&self.people[i].key) { crate::language::tr(" · 服务端默认"," · server default") } else { "" }
    }
}

/// 成员的一行状态：状态字、操作字、颜色，以及是否在等 Git 确认。
pub(super) struct Member { pub(super) state:&'static str, short:&'static str, action:&'static str, tone:u32 }

impl Job {
    pub(super) fn member(&self,i:usize,done:bool)->Member {
        use crate::language::tr;
        if let Some((_,label))=self.request_at(i) {
            return Member { state:label,short:label,action:tr("去处理 ›","Review ›"),tone:if label==chat::git_label() { PAL.gold } else { PAL.link } }
        }
        if self.reply_at(i).is_some_and(|s|s.len()>MAX_REPLY) {
            return Member { state:tr("超过 128 KB","Over 128 KB"),short:tr("超过 128 KB","Over 128 KB"),action:tr("看原文 ›","View ›"),tone:PAL.accent }
        }
        // 并行成员回复已收到但还没交给发起人时，不能写 ✓。
        if let Some(held)=self.held(i) {
            let (state,short,tone)=match held {
                "已收到"=>(tr("已收到 · 待交接","Received · not handed off"),tr("已收到","received"),PAL.link),
                "已收到 · 待选择"=>(tr("已收到 · 待选择","Received · pick one"),tr("待选择","pick"),PAL.gold),
                "已选择"=>(tr("已选择 · 待交到发起会话","Selected · not sent yet"),tr("已选择","selected"),PAL.link),
                "未交接"=>(tr("已收到 · 未交接","Received · not handed off"),tr("未交接","not handed off"),PAL.muted),
                _=>(tr("未选中 · 未交接","Not selected"),tr("未选中","not selected"),PAL.muted),
            };
            return Member { state,short,action:tr("看原文 ›","View ›"),tone }
        }
        if self.reply_at(i).is_some() { return Member { state:tr("已回复 ✓","Replied ✓"),short:"✓",action:tr("看原文 ›","View ›"),tone:PAL.pos } }
        if matches!(self.branch(self.people[i].key),Some(Branch::Failed(_))) || done {
            return Member { state:tr("未交付","Not delivered"),short:tr("未交付","Not delivered"),action:tr("查看 ›","View ›"),tone:PAL.neg }
        }
        if self.running(i) {
            let tone=if motion::enabled() { blend(PAL.track,PAL.link,0.72+0.28*(self.since.elapsed().as_secs_f32()*2.6).sin()) } else { PAL.link };
            return Member { state:tr("运行中","Running"),short:tr("运行中","running"),action:"",tone }
        }
        Member { state:tr("等待中","Waiting"),short:tr("等待","waiting"),action:"",tone:PAL.muted }
    }

    pub(super) fn headline<'a>(&'a self,app:&App)->(&'a str,u32) {
        use crate::language::tr;
        let done=self.state==State::Ended;
        let title=if done {
            if self.delivered && self.parallel.is_some() && self.handed.as_ref().is_some_and(|h|h.len()==1) {
                tr("已汇总 1/2 份 · 可查看原文","1/2 summarized · View replies")
            } else if self.delivered { tr("协作已完成","Team task complete") } else { tr("协作已停止","Team task stopped") }
        } else if !self.awake() { tr("已暂停后续步骤","Next steps paused") } else if self.state==State::Partial { tr("待选择回传内容","Select a reply") }
            else if self.step==Step::Report { tr("正在汇总","Summarizing") } else { tr("协作进度","Team progress") };
        let state=app.chat.display(app.slot_draft(&app.chat));
        let status=if let Some(reason)=self.failure { reason } else if state.priority()<=2 { state.label().0 } else if done { title } else { self.git_pause.map(shown).or(self.renewal.as_deref()).unwrap_or(title) };
        (status,if self.failure.is_some() { PAL.neg } else if self.git_pause.is_some() || self.pending.iter().any(Option::is_some) { PAL.gold } else if done && self.delivered { PAL.pos } else { PAL.text })
    }

    /// 显示所依赖的全部原始状态，只做哈希不拼字符串。回执、操作行和抽屉据此判断是否需要重算。
    fn view_key(&self,h:&mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (self.id.as_str(),self.state,self.step as u8,self.awake(),self.git_pause,self.failure,self.delivered,self.ended,self.warned).hash(h);
        // 末行可能被原地改写（已发出 → 已接收 → 已回复），行数不变也要算变化。
        (self.log.len(),self.log.last(),self.pending,self.renewal.as_deref(),self.direct,self.ordered,self.confirming.is_some(),self.development.as_ref().map(|d|d.pending.is_some())).hash(h);
        for (seat,text) in &self.answers { (seat.len(),text.len()).hash(h); }
        for p in &self.people { (p.key,p.turn).hash(h); }
        if let Some(d)=&self.debate { (d.rounds.len(),d.said.len(),d.stop,d.end.is_some()).hash(h); }
        for b in self.parallel.iter().flatten() {
            match b {
                Branch::Ready=>0usize.hash(h),
                Branch::Pending { accepted,warned,.. }=>(1usize,accepted,warned).hash(h),
                Branch::Done(text)=>(2usize,text.len()).hash(h),
                Branch::Failed(reason)=>(3usize,reason).hash(h),
            }
        }
    }

    /// 抽屉内容是否需要重建：过程记录的实际文字（含末行原地改写和进行中摘要的待接收 / 处理中 / 等待响应）、
    /// 成员状态、回复与汇总长度、语言任一变化时才重建。只在显示版本变化时计算，不逐帧拼接。
    fn signature(&self)->String {
        use std::hash::{Hash,Hasher};
        let done=self.state==State::Ended;
        let mut h=std::collections::hash_map::DefaultHasher::new();
        for line in self.lines() { self.display_log(&line).hash(&mut h); }
        for i in 1..self.people.len() { (self.member(i,done).state,self.reply_at(i).map(str::len),self.default_note(i)).hash(&mut h); }
        self.entry.as_ref().map(|e|(e.borrow().summary.len(),e.borrow().task.len())).hash(&mut h);
        format!("{}|{:x}|{}",self.id,h.finish(),crate::language::is_en())
    }
}

/// 派出过的一位队友。
pub(in crate::window) struct Mate { pub name:String,pub task:String,pub state:(&'static str,u32),pub index:usize,pub peer:usize }

impl Ticket {
    /// 最近派出过的队友，新的在前。
    pub(in crate::window) fn roster(&self)->Vec<Mate> {
        let all=self.history.iter().enumerate().rev().flat_map(|(index,h)|(0..h.borrow().answers.len().min(2)).map(move |peer|(index,peer))).take(8).collect::<Vec<_>>();
        let states=self.receipt_states(&all.iter().copied().enumerate().collect());
        all.iter().enumerate().map(|(row,&(index,peer))|{
            let h=self.history[index].borrow();
            let a=&h.answers[peer];
            Mate { name:format!("{} #{}",a.agent,a.number),task:h.task.trim().lines().next().unwrap_or_default().chars().take(60).collect(),state:states.get(&row).copied().unwrap_or(("",PAL.muted)),index,peer }
        }).collect()
    }

    /// 这位队友在本次协作里的位置：第几步，或并行里的第几位。只有一位时不用说。
    pub(in crate::window) fn part(&self,key:u64)->Option<String> {
        use crate::language::tr;
        let j=self.job.as_ref()?.try_borrow().ok()?;
        let i=j.people.iter().skip(1).position(|p|p.key==key)?+1;
        if j.people.len()<3 { return None }
        if j.debate.is_some() { return Some(tr("讨论","Debate").into()) }
        Some(match (j.parallel.is_some(),crate::language::is_en()) {
            (true,_)=>format!("{} {i}",tr("并行","Parallel")),(_,true)=>format!("Step {i}"),_=>format!("第 {i} 步"),
        })
    }

    /// 正文里协作回执行的实时状态：已回复、超过 128 KB、进行中、等待或未交付，与协作条和详情抽屉同一口径。
    pub(in crate::window) fn receipt_states(&self,receipts:&std::collections::BTreeMap<usize,(usize,usize)>)->std::collections::HashMap<usize,(&'static str,u32)> {
        use crate::language::tr;
        let live=self.job.as_ref().and_then(|job|job.try_borrow().ok());
        receipts.iter().filter_map(|(&row,&(index,peer))|{
            let entry=self.history.get(index)?;
            if let Some(j)=&live && j.entry.as_ref().is_some_and(|e|Rc::ptr_eq(e,entry)) && peer+1<j.people.len() && j.state!=State::Ended {
                let m=j.member(peer+1,false);
                // 进行中只用静态链接色，回执不必每帧重算动画色。
                let tone=if j.running(peer+1) { PAL.link } else { m.tone };
                return Some((row,(m.state,tone)))
            }
            let record=entry.borrow();
            let text=record.answers.get(peer)?.text.len();
            // 被 128 KB 限制拦下的回复保留原文可查，但没有交接，不能写成已回复。
            if text>MAX_REPLY { return Some((row,(tr("超过 128 KB","Over 128 KB"),PAL.accent))) }
            match record.handed(peer) {
                Some(true)=>return Some((row,(tr("已回复 ✓","Replied ✓"),PAL.pos))),
                // 旧存档缺交接名单：只说收到了，不打勾也不断言未交接。
                None=>return Some((row,(tr("已收到 · 交接未记录","Received · handoff not recorded"),PAL.muted))),
                Some(false)=>{}
            }
            // 并行里没有被合并或选中的回复：原文可查，但从未交给发起人。
            if text>0 { return Some((row,(tr("已收到 · 未交接","Received · not handed off"),PAL.muted))) }
            (entry.borrow().ended>0).then_some((row,(tr("未交付","Not delivered"),PAL.neg)))
        }).collect()
    }

    /// 下游这一步已交接、等待其他成员或汇总：侧栏与标签显示「已交接」，不再显示运行中。
    pub(in crate::window) fn handed_off(&self,key:u64)->bool {
        let Some(j)=self.job.as_ref().and_then(|j|j.try_borrow().ok()) else { return false };
        if j.state==State::Ended || !j.direct { return false }
        let Some(i)=j.people.iter().skip(1).position(|p|p.key==key).map(|i|i+1) else { return false };
        j.request_at(i).is_none() && !j.running(i) && j.reply_at(i).is_some_and(|s|s.len()<=MAX_REPLY)
            && (j.parallel.is_none() || j.handed(i))
    }

    /// 并行成员已回复、还没交给发起人时的状态：「已收到」「已收到 · 待选择」或「未选中」。
    pub(in crate::window) fn held(&self,key:u64)->Option<&'static str> {
        let j=self.job.as_ref()?.try_borrow().ok()?;
        // 结束后标签和侧栏回到普通状态，交接结果只在回执、协作条和抽屉里写明。
        if !j.direct || j.state==State::Ended { return None }
        let i=j.people.iter().skip(1).position(|p|p.key==key)?+1;
        j.held(i)
    }

    /// 回执、操作行与协作详情的显示版本：协作记录、成员状态、语言或主题实际变化时才变。
    /// 绘制时据此决定是否重算，不再每帧遍历历史、收集映射或重拼抽屉签名。
    pub(in crate::window) fn display_key(&self)->u64 {
        use std::hash::{Hash,Hasher};
        let mut h=std::collections::hash_map::DefaultHasher::new();
        (self.history.len(),self.title.len(),crate::language::is_en(),[PAL.link,PAL.pos,PAL.neg,PAL.accent,PAL.muted,PAL.gold]).hash(&mut h);
        for entry in &self.history {
            let r=entry.borrow();
            (r.ended,r.delivered,r.summary.len(),r.task.len(),r.handed.as_ref().map(Vec::len)).hash(&mut h);
            for a in &r.answers { a.text.len().hash(&mut h); }
        }
        if let Some(job)=&self.job {
            (Rc::as_ptr(job) as usize).hash(&mut h);
            // 正在被修改时无法读取，当作已变化，下次再算。
            match job.try_borrow() { Ok(j)=>j.view_key(&mut h), Err(_)=>crate::protocol::next_key().hash(&mut h) }
        }
        h.finish()
    }

    /// 内联操作行的可用状态：(协作仍在进行, 后续已暂停)。
    pub(in crate::window) fn action_states(&self,actions:&std::collections::BTreeMap<usize,usize>)->std::collections::HashMap<usize,(bool,bool)> {
        let live=self.job.as_ref().and_then(|job|job.try_borrow().ok());
        actions.iter().map(|(&row,&index)|{
            let current=live.as_ref().filter(|j|j.state!=State::Ended && j.entry.as_ref().zip(self.history.get(index)).is_some_and(|(a,b)|Rc::ptr_eq(a,b)));
            (row,current.map_or((false,false),|j|(true,!j.awake())))
        }).collect()
    }
}

/// 底部单行协作条的布局：左侧状态区（点开进度），右侧「原文 / 进度」与两个按钮。
pub(in crate::window) struct Bar { pub status:[f32;4], pub task:Option<[f32;4]>, pub progress:Option<[f32;4]>, pub pause:Option<[f32;4]>, pub cancel:Option<[f32;4]> }

/// widths 依次为「原文」「进度」「暂停」「取消后续」按实测字宽加内边距。
/// 窄栏按「进度 → 原文 → 取消后续 → 暂停」的顺序保留入口：原文和进度在任何宽度都可达，暂停另可在正文协作块里操作。
pub(in crate::window) fn bar_layout(w:f32,top:f32,row:f32,done:bool,widths:[f32;4])->Bar {
    let y=top+3.+(row-24.)/2.;
    let mut free=w-24.-28.;
    let mut keep=[false;4];
    for i in [1,0,3,2] {
        if i==2 && done { continue }
        if widths[i]+6.<=free { keep[i]=true; free-=widths[i]+6.; }
    }
    let mut right=w-12.;
    let mut place=|i:usize|keep[i].then(||{ let r=[right-widths[i],y,widths[i],24.]; right-=widths[i]+6.; r });
    let (cancel,pause,progress,task)=(place(3),place(2),place(1),place(0));
    Bar { status:[12.,top+3.,(right-12.).max(24.),row-2.],task,progress,pause,cancel }
}

#[test]
fn single_line_bar_fits_buttons_and_status_in_every_width() {
    // 中文标准、英文偏大两组实测字宽附近的取值。
    for widths in [[48.,58.,48.,76.],[54.,104.,82.,112.]] {
        for large in [false,true] {
            let row=row_height(crate::style::Metrics::for_size(large).body);
            for w in [300.,360.,519.,520.,700.,1280.] {
                for done in [false,true] {
                    let b=bar_layout(w,100.,row,done,widths);
                    let task=b.task.expect("原文入口在窄栏也可达");
                    let progress=b.progress.expect("进度入口在窄栏也可达");
                    assert!(b.status[2]>=24. && b.status[0]+b.status[2]<=task[0],"{w}");
                    let mut spans=[Some(task),Some(progress),b.pause,b.cancel].into_iter().flatten().collect::<Vec<_>>();
                    spans.sort_by(|a,b|a[0].total_cmp(&b[0]));
                    for pair in spans.windows(2) { assert!(pair[0][0]+pair[0][2]<=pair[1][0],"{w} {widths:?}"); }
                    assert!(spans.last().unwrap()[0]+spans.last().unwrap()[2]<=w-8.);
                    if w>=520. { assert!(b.cancel.is_some() && (done || b.pause.is_some()),"{w}"); }
                }
            }
        }
    }
}

impl App {
    fn card(&self)->Option<Shared> {
        let job=self.chat.relay.job.as_ref()?;
        let j=job.borrow();
        if !j.direct || j.people[0].key!=self.chat.key || self.chat.relay.title.is_empty() ||
            j.state==State::Ended && !j.ordered { return None }
        Some(job.clone())
    }

    /// 协作条只占一行，完整成员进度、派单原文和各步回复放进右侧详情抽屉。
    pub(in crate::window) fn card_height(&self)->f32 {
        self.card().map_or(0.,|_|row_height(self.fonts.metrics.body)+6.)
    }

    /// 底部条四个入口按当前语言与字号实测字宽。固定文字只在语言或字体变化时重新测量。
    fn bar_widths(&self)->[f32;4] {
        use crate::language::tr;
        let key=(Rc::as_ptr(&self.fonts) as usize,self.fonts.metrics.body.to_bits(),crate::language::is_en());
        if let Some((k,widths))=self.bar_cache.get() && k==key { return widths }
        let f=&self.fonts;
        let fit=|labels:&[&str]|labels.iter().map(|s|text_width(f,&f.caption,s)).fold(0.,f32::max)+20.;
        let widths=[fit(&[tr("原文","Task")]),fit(&[tr("进度 ›","Progress ›")]),fit(&[tr("选择","Choose"),tr("暂停","Pause"),tr("继续","Resume")]),fit(&[tr("收起","Hide"),tr("取消后续","Cancel next")])];
        self.bar_cache.set(Some((key,widths)));
        widths
    }

    fn bar(&self,w:f32,bottom:f32,j:&Job)->Bar {
        let row=row_height(self.fonts.metrics.body);
        let mut widths=self.bar_widths();
        // 讨论中这个按钮写的是「到此为止」，和「取消后续」一样长。
        if j.debating() { widths[2]=widths[3]; }
        bar_layout(w,bottom-row-6.,row,j.state==State::Ended,widths)
    }

    pub(in crate::window) fn draw_card(&self,p:&Paint,w:f32,bottom:f32) {
        let Some(job)=self.card() else { self.card_stamp.take(); return };
        let j=job.borrow();
        self.card_stamp.set(Some(j.stamp()));
        let row=row_height(p.fonts.metrics.body);
        let y=bottom-row-6.;
        p.fill(0.,y,w,row+6.,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        use crate::language::tr;
        let done=j.state==State::Ended;
        let bar=self.bar(w,bottom,&j);
        let hot=|r:[f32;4]|self.motion.hovered()==Some(r);
        if hot(bar.status) { p.round(bar.status[0],bar.status[1],bar.status[2],bar.status[3],4.,PAL.hover); }
        let middle=|fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat|y+3.+(row-(unsafe { fmt.GetFontSize() }*1.55).ceil().max(23.))/2.;
        let (status,tone)=j.headline(self);
        let running=(1..j.people.len()).find(|&i|j.running(i)).map(|i|j.member(i,done).tone);
        p.round(17.,y+3.+row/2.-4.,6.,6.,3.,running.unwrap_or(if tone==PAL.text { PAL.muted } else { tone }));
        let space=bar.status[0]+bar.status[2]-32.;
        if space>=24. {
            let status_width=text_width(p.fonts,&p.fonts.single_bold,status).min(space*0.55);
            p.line(32.,middle(&p.fonts.single_bold),status_width,status,&p.fonts.single_bold,tone);
            let members=(1..j.people.len()).map(|i|format!("{} #{} {}{}",j.people[i].agent,j.people[i].number,j.member(i,done).short,j.default_note(i))).collect::<Vec<_>>().join("  ");
            if space-status_width-10.>=24. { p.line(32.+status_width+10.,middle(&p.fonts.single),space-status_width-10.,&members,&p.fonts.single,PAL.muted); }
        }
        let open=self.drawer.as_ref().filter(|d|d.owner==self.chat.key).map(|d|d.section);
        for (area,label,section) in [(bar.task,tr("原文","Task"),crate::window::drawer::Section::Task),(bar.progress,tr("进度 ›","Progress ›"),crate::window::drawer::Section::Progress)] {
            let Some(r)=area else { continue };
            if hot(r) || open==Some(section) { p.round(r[0],r[1],r[2],r[3],5.,PAL.hover); }
            p.paragraph(rect(r[0],r[1],r[2],r[3]),label,&p.fonts.caption,PAL.link);
        }
        if let Some(r)=bar.pause {
            p.round(r[0],r[1],r[2],r[3],5.,if hot(r) { PAL.hover } else { PAL.surface });
            p.paragraph(rect(r[0],r[1],r[2],r[3]),if j.debating() && j.awake() { if self.chat.relay.talk_stopping() { tr("继续讨论","Keep going") } else { tr("到此为止","End here") } } else if j.state==State::Partial { tr("选择","Choose") } else if j.awake() { tr("暂停","Pause") } else { tr("继续","Resume") },&p.fonts.caption,PAL.text);
        }
        if let Some(r)=bar.cancel {
            p.round(r[0],r[1],r[2],r[3],5.,if hot(r) { PAL.hover } else { PAL.surface });
            p.paragraph(rect(r[0],r[1],r[2],r[3]),if done { tr("收起","Hide") } else { tr("取消后续","Cancel next") },&p.fonts.caption,PAL.muted);
        }
    }

    /// 协作条上可点的区域，用于悬停反馈。
    pub(in crate::window) fn card_control(&self,w:f32,bottom:f32,x:f32,y:f32)->Option<[f32;4]> {
        let job=self.card()?;
        let j=job.borrow();
        let bar=self.bar(w,bottom,&j);
        [bar.cancel,bar.pause,bar.progress,bar.task,Some(bar.status)].into_iter().flatten().find(|r|tabs::inside(*r,x,y))
    }

    /// 指针是否落在底部协作条的「原文」「进度」上。这两个入口自己切换抽屉，外部点击收起时跳过。
    pub(in crate::window) fn card_toggle_at(&self,w:f32,h:f32,x:f32,y:f32)->bool {
        let Some(job)=self.card() else { return false };
        let j=job.borrow();
        let bottom=h-FOOT-self.composer(h)-self.file_bar()-self.task_bar()-toolbar::FEEDBACK;
        let bar=self.bar(w,bottom,&j);
        [bar.task,bar.progress].into_iter().flatten().any(|r|tabs::inside(r,x,y))
    }

    #[cfg(test)]
    pub(in crate::window) fn card_bar(&self,w:f32,bottom:f32)->Option<Bar> {
        let job=self.card()?;
        let j=job.borrow();
        Some(self.bar(w,bottom,&j))
    }

    pub(in crate::window) fn click_card(&mut self,w:f32,bottom:f32,x:f32,y:f32) {
        let Some(job)=self.card() else { return };
        let j=job.borrow();
        let stamp=self.card_stamp.take();
        if stamp!=Some(j.stamp()) { self.info=crate::language::tr("进度已变化，请核对后再点","Progress changed. Check before clicking.").into(); return }
        self.card_stamp.set(stamp);
        let bar=self.bar(w,bottom,&j);
        let visit=|key:u64|unsafe { let _=PostMessageW(Some(self.hwnd),RELAY_MENU,WPARAM(self.chat.key as usize),LPARAM(key as isize)); };
        use crate::window::drawer::Section;
        if bar.cancel.is_some_and(|r|tabs::inside(r,x,y)) {
            if j.state==State::Ended { drop(j); self.chat.relay.manual(); self.close_drawer(); return }
            let state=j.state;
            drop(j);
            if let Err(e)=menu::control(&job,state,None) { self.info=e.into(); }
            return
        }
        if let Some(r)=bar.pause && tabs::inside(r,x,y) {
            if j.state==State::Partial { visit(0); return }
            if j.debating() && j.awake() { drop(j); self.chat.relay.stop_talk(); return }
            let (state,pause)=(j.state,Some(j.awake()));
            drop(j);
            if let Err(e)=menu::control(&job,state,pause) { self.info=e.into(); }
            return
        }
        let section=if bar.task.is_some_and(|r|tabs::inside(r,x,y)) { Section::Task } else { Section::Progress };
        // 有待处理事项时，点状态区直接去处理，与原来成员行上的「去处理」一致；「原文」「进度」始终打开抽屉。
        if tabs::inside(bar.status,x,y) && let Some(i)=(1..j.people.len()).find(|&i|j.request_at(i).is_some()) {
            visit(j.request_at(i).unwrap().0);
            return
        }
        if !tabs::inside(bar.status,x,y) && !bar.task.is_some_and(|r|tabs::inside(r,x,y)) && !bar.progress.is_some_and(|r|tabs::inside(r,x,y)) { return }
        drop(j);
        self.toggle_drawer(section);
    }

    /// 正文内联协作块的操作：查看任务原文、查看进度、暂停或继续、取消后续。
    /// 当前协作在抽屉里打开；已结束的记录在正文浮层查看原文，进度改看协作记录菜单。
    pub(in crate::window) fn relay_action(&mut self,index:usize,action:usize) {
        use crate::window::drawer::Section;
        use crate::language::tr;
        let Some(entry)=self.chat.relay.history.get(index).cloned() else { return };
        let job=self.chat.relay.job.clone().filter(|job|job.borrow().entry.as_ref().is_some_and(|e|Rc::ptr_eq(e,&entry)));
        let current=job.is_some() && self.card().is_some();
        match action {
            0|1 if current=>self.open_drawer(if action==0 { Section::Task } else { Section::Progress }),
            0=>{
                let task=entry.borrow().task.clone();
                if task.trim().is_empty() { self.info=tr("任务已结束，原文未保留","Task ended. The original was not kept.").into(); }
                else { self.reader.show_reply(tr("任务原文","Task"),&task); }
            }
            1=>unsafe { let _=PostMessageW(Some(self.hwnd),RELAY_MENU,WPARAM(self.chat.key as usize),LPARAM(0)); },
            _=>{
                let Some(job)=job.filter(|j|j.borrow().state!=State::Ended) else {
                    self.info=tr("这次协作已结束","This team task has ended").into();
                    return
                };
                let (state,awake)=(job.borrow().state,job.borrow().awake());
                if action==2 && state==State::Partial {
                    unsafe { let _=PostMessageW(Some(self.hwnd),RELAY_MENU,WPARAM(self.chat.key as usize),LPARAM(0)); }
                    return
                }
                if let Err(e)=menu::control(&job,state,(action==2).then_some(awake)) { self.info=e.into(); }
            }
        }
    }

    /// 当前会话有正在显示的协作条（抽屉可继续打开）。
    pub(in crate::window) fn relay_card_open(&self)->bool { self.card().is_some() }

    /// 协作详情抽屉的签名，内容不变时不必重建。
    pub(in crate::window) fn relay_signature(&self)->Option<String> {
        Some(self.card()?.borrow().signature())
    }

    /// 协作详情：路线与记录、成员进度（可点去处理或打开会话）、任务原文、各步原始回复和汇总。
    pub(in crate::window) fn relay_details(&self)->Option<crate::window::drawer::Content> {
        use crate::language::tr;
        let job=self.card()?;
        let j=job.borrow();
        let done=j.state==State::Ended;
        let mut h=History::default();
        // 工作台自产的过程记录按当前语言显示；模型回复原文不翻译。
        for line in j.lines() { h.line(Kind::Label,&j.display_log(&line)); }
        h.line(Kind::Markdown(2),tr("成员进度","Members"));
        let mut actions=Vec::new();
        for (i,addr) in j.people.iter().enumerate().skip(1) {
            let m=j.member(i,done);
            let action=if m.action.is_empty() { tr("打开会话 ›","Open chat ›") } else { m.action };
            h.line(Kind::Text,&format!("{}{} · {} · {action}",addr.seat(),j.default_note(i),m.state));
            let target=j.request_at(i).map_or(addr.key,|(key,_)|key);
            actions.push((h.rows.len()-1,target));
        }
        let record=j.entry.as_ref().map(|e|e.borrow());
        let task=record.as_ref().map_or(j.question.as_str(),|r|r.task.as_str());
        h.line(Kind::Markdown(2),tr("任务原文","Task"));
        let task_row=h.rows.len()-1;
        if task.trim().is_empty() { h.line(Kind::Label,tr("任务已结束，原文未保留","Task ended. The original was not kept.")); }
        else { h.append(task); h.finish(false); }
        let replies=(1..j.people.len()).filter_map(|i|{
            let text=record.as_ref().and_then(|r|r.answers.get(i-1)).map(|a|a.text.as_str()).filter(|s|!s.is_empty()).or_else(||j.reply_at(i))?;
            Some((j.people[i].seat(),text))
        }).collect::<Vec<_>>();
        if !replies.is_empty() {
            h.line(Kind::Markdown(2),tr("各步原始回复","Step replies"));
            for (seat,text) in replies {
                h.line(Kind::Markdown(3),&seat);
                h.append(text);
                h.finish(false);
            }
        }
        if let Some(summary)=record.as_ref().map(|r|r.summary.as_str()).filter(|s|!s.is_empty()) {
            h.line(Kind::Markdown(2),tr("汇总","Summary"));
            h.append(summary);
            h.finish(false);
        }
        let title=format!("{} · {}",tr("协作详情","Team details"),j.id);
        Some(crate::window::drawer::Content { signature:j.signature(),title,history:h,actions,task_row:Some(task_row) })
    }
}

fn text_width(fonts:&crate::style::Fonts,fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,text:&str)->f32 {
    let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
    unsafe {
        fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,100000.,40.).and_then(|l|l.GetMetrics(&mut m)).map_or(160.,|_|m.width.ceil())
    }
}
