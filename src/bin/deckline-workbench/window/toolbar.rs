use super::*;

/// 底栏权限按钮的宽度，窄栏只写两个字。
pub(super) fn access_width(w:f32)->f32 { if w>=640. { 92. } else { 42. } }

/// 底栏权限按钮，紧跟在模型后面：两者都决定下一条消息怎么执行。
pub(super) fn access_area(w:f32,h:f32)->[f32;4] { [meter::model_end(w)+6.,h-FOOT+4.,access_width(w),24.] }

/// 中断影响说明每行的行高（DIP）。
pub(super) const NOTICE_LINE:f32=22.;

pub(super) const FEEDBACK:f32=34.;

// 先保留主状态的阅读宽度，剩余空间依次放子任务详情、数量或一个点。
fn agent_width(space:f32,urgent:bool)->f32 {
    let free=space-if urgent { 260. } else { 204. };
    if free>=265. { 257. } else if free>=108. { 100. } else { 8. }
}

#[test]
fn compact_status_keeps_the_action_and_reason_visible() {
    for w in [424.,428.,456.,520.,720.,944.] {
        let space=w-104.-6.-32.;
        assert!(space-agent_width(space,true)-8.>=260.);
    }
    assert_eq!(agent_width(286.,true),8.);
    assert_eq!(agent_width(380.,true),100.);
    assert_eq!(agent_width(640.,true),257.);
}

/// 搜索框底线只画在输入框下方，不穿过右侧计数和关闭按钮；大字号时输入框向下扩，底线随之下移。
pub(super) fn search_underline(clear:f32,project:f32)->(f32,f32,f32) {
    let extra=(project-METRICS.project)*2.;
    (12.,clear-154.,68.+extra/2.)
}

#[test]
fn search_underline_stays_under_the_field_in_both_sizes() {
    for large in [false,true] {
        let m=Metrics::for_size(large);
        let w=640.;
        let clear=w-142.;
        let (left,right,line)=search_underline(clear,m.project);
        let field_bottom=44.+21.+(m.project-METRICS.project);
        assert!(line>=field_bottom+2. && line<HEADER-1.,"{large}");
        let (counter,_)=super::search_area(w,true);
        assert!(left<16. && right<=counter && right>=16.+(clear-174.));
    }
}

/// 有排队消息时仍保留运行中的助手和计时，排队摘要接在后面。
pub(super) fn queued_status(agent:&str,elapsed:u64,summary:&str)->String {
    format!("{agent} · {:02}:{:02} · {summary}",elapsed/60,elapsed%60)
}

#[test]
fn queued_message_keeps_the_running_agent_and_timer() {
    let text=queued_status("Claude",75,"排队 · 0 附件 下一条");
    assert!(text.starts_with("Claude · 01:15 · ") && text.ends_with("下一条"));
}

/// 集中确认条的位置：说明按实测宽度换行完整显示，不截断风险类型。
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct PendingLayout { pub bar:[f32;4], pub text:[f32;4], pub close:[f32;4], pub keep:[f32;4] }

/// 宽于 560 时说明在左、按钮在右；更窄时说明独占整行，按钮排在说明下面。measure 给出指定宽度下说明的实际高度。
pub(super) fn pending_layout(w:f32,top:f32,close_w:f32,keep_w:f32,measure:impl Fn(f32)->f32)->PendingLayout {
    let side=w>=560.;
    let buttons=keep_w+8.+close_w+12.;
    let text_w=if side { w-16.-buttons-16. } else { w-32. }.max(40.);
    let text_h=measure(text_w).max(20.);
    let close_x=w-12.-keep_w-8.-close_w;
    if side {
        let height=(text_h+18.).max(42.);
        PendingLayout { bar:[0.,top,w,height],text:[16.,top+9.,text_w,text_h],close:[close_x,top+8.,close_w,26.],keep:[w-12.-keep_w,top+8.,keep_w,26.] }
    } else {
        let row=top+9.+text_h+6.;
        PendingLayout { bar:[0.,top,w,row+26.+8.-top],text:[16.,top+9.,text_w,text_h],close:[close_x.max(16.),row,close_w,26.],keep:[w-12.-keep_w,row,keep_w,26.] }
    }
}

#[test]
fn pending_bar_keeps_both_buttons_inside_narrow_and_wide_panes() {
    // 每 120 DIP 一行，模拟长说明在窄栏里折成多行。
    let measure=|width:f32|(900./width).ceil()*20.;
    for w in [300.,420.,559.,560.,900.,1280.] {
        let l=pending_layout(w,72.,132.,60.,measure);
        assert!(l.close[0]>=8. && l.keep[0]+l.keep[2]<=w-8.,"{w}");
        assert!(l.close[0]+l.close[2]<l.keep[0]);
        for r in [l.text,l.close,l.keep] { assert!(r[1]>=l.bar[1] && r[1]+r[3]<=l.bar[1]+l.bar[3],"{w} {r:?}"); }
        assert!(l.text[0]+l.text[2]<=if w<560. { w-16. } else { l.close[0]-8. },"{w}");
        assert!(l.text[3]>=measure(l.text[2]),"说明完整显示 {w}");
        if w<560. { assert!(l.close[1]>=l.text[1]+l.text[3]); }
    }
}

impl App {
    fn pending_geometry(&self,w:f32)->Option<(PendingLayout,String)> {
        let pending=self.sessions.pending.as_ref()?;
        if self.chat.menu { return None }
        let f=&self.fonts;
        let measure=|text:&str,fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat,width:f32|{
            let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
            unsafe { f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,width,10000.).and_then(|l|l.GetMetrics(&mut m)).map_or((width,80.),|_|(m.widthIncludingTrailingWhitespace.ceil(),m.height.ceil())) }
        };
        let text=pending.text();
        let close_w=(measure(&pending.confirm_label(),&f.caption,1000.).0+24.).max(96.);
        let keep_w=(measure(crate::language::tr("保留","Keep"),&f.caption,1000.).0+24.).max(60.);
        Some((pending_layout(w,self.header_height(),close_w,keep_w,|width|measure(&text,&f.body,width).1),text))
    }

    pub(super) fn pending_layout(&self,w:f32)->Option<PendingLayout> { self.pending_geometry(w).map(|v|v.0) }

    pub(super) fn pending_height(&self)->f32 {
        self.pending_layout(self.size.0 as f32/self.scale).map_or(0.,|l|l.bar[3])
    }

    pub(super) fn draw_pending(&self,p:&Paint,w:f32) {
        let Some((l,text))=self.pending_geometry(w) else { return };
        let Some(pending)=&self.sessions.pending else { return };
        let f=p.fonts;
        let [bar,close,keep]=[l.bar,l.close,l.keep];
        p.fill(bar[0],bar[1],bar[2],bar[3],PAL.panel);
        p.fill(bar[0],bar[1]+bar[3]-1.,bar[2],1.,PAL.line);
        p.fill(0.,bar[1]+6.,3.,bar[3]-12.,PAL.gold);
        if let Ok(layout)=unsafe { f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&f.body,l.text[2],l.text[3]+40.) } {
            p.layout(l.text[0],l.text[1],&layout,PAL.text);
        }
        let hot=|r:[f32;4]|self.motion.hovered()==Some(r);
        p.round(close[0],close[1],close[2],close[3],4.,if hot(close) { PAL.hover } else { PAL.minus });
        p.paragraph(rect(close[0],close[1],close[2],close[3]),&pending.confirm_label(),&f.caption,PAL.neg);
        p.round(keep[0],keep[1],keep[2],keep[3],4.,if hot(keep) { PAL.hover } else { PAL.surface });
        p.paragraph(rect(keep[0],keep[1],keep[2],keep[3]),crate::language::tr("保留","Keep"),&f.caption,PAL.text);
    }

    /// 命中确认条时返回按钮区和「是否一并关闭」；点在条内空白处返回整条，吞掉点击。
    pub(super) fn pending_hit(&self,w:f32,x:f32,y:f32)->Option<([f32;4],Option<bool>)> {
        let l=self.pending_layout(w)?;
        if tabs::inside(l.close,x,y) { return Some((l.close,Some(true))) }
        if tabs::inside(l.keep,x,y) { return Some((l.keep,Some(false))) }
        tabs::inside(l.bar,x,y).then_some((l.bar,None))
    }

    pub(super) fn show_header_info(&mut self) {
        if self.info.is_empty() { return }
        self.header_info=Some((self.chat.key,self.info.clone()));
        unsafe { SetTimer(Some(self.hwnd),HEADER_INFO,3500,None); }
    }

    /// 顶部提示的位置：排在集中确认条下面，不压住危险按钮。绘制与点击拦截共用。
    pub(super) fn header_info_layout(&self,w:f32)->Option<(windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,[f32;4])> {
        let (key,text)=self.header_info.as_ref()?;
        if *key!=self.chat.key || self.commands_visible() { return None }
        let f=&self.fonts;
        let mut metrics=Default::default();
        let layout=unsafe {
            let layout=f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&f.body,(w-56.).max(40.),96.).ok()?;
            layout.GetMetrics(&mut metrics).ok()?;
            layout
        };
        let width=metrics.width.ceil()+28.;
        let height=metrics.height.ceil()+14.;
        Some((layout,[w-width-14.,self.header_height()+self.pending_height()+5.,width,height]))
    }

    /// 提示盖住的区域截住这次点击，只收起提示，不传给下面的按钮或正文。
    pub(super) fn header_info_hit(&self,x:f32,y:f32)->bool {
        self.header_info_layout(self.size.0 as f32/self.scale).is_some_and(|(_,r)|tabs::inside(r,x,y))
    }

    pub(super) fn draw_header_info(&self,p:&Paint,w:f32)->bool {
        let Some((layout,[x,y,width,height]))=self.header_info_layout(w) else { return false };
        p.bubble(x,y,width,height,6.);
        p.fill(x+5.,y+8.,2.,height-16.,PAL.link);
        p.layout(x+14.,y+7.,&layout,PAL.text);
        true
    }

    /// 临时会话没有可续接的记录，只有聊天一种看法。
    pub(super) fn view_switch(&self)->bool { self.chat.active && !self.chat.menu && !self.chat.temporary }

    pub(super) fn draw_access(&self,p:&Paint,w:f32,h:f32) {
        let [x,y,width,height]=access_area(w,h);
        let c=&self.chat;
        let short=match c.access {
            crate::codex::Access::Review=>crate::language::tr("询问","Ask"),crate::codex::Access::Full=>crate::language::tr("完整","Full"),crate::codex::Access::Read=>crate::language::tr("只读","Read"),
        };
        if c.temporary { p.paragraph(rect(x,y,width,height),crate::language::tr("临时","Temp"),&p.fonts.action,PAL.muted); return }
        p.button(x,y,width,height,false);
        let name=if width>=80. { format!("{} ▾",c.mode()) } else { short.into() };
        p.paragraph(rect(x,y,width,height),&name,&p.fonts.action,PAL.text);
    }

    pub(super) fn control_tip(&self,p:&Paint,w:f32,h:f32) {
        use tabs::Hit::*;
        use crate::language::tr;
        let Some([x,y,width,height])=self.motion.hovered() else { return };
        if self.commands_visible() { return }
        let (cx,cy)=(x+width*0.5,y+height*0.5);
        if cy>=h-FOOT && x>=meter::model_end(w) && x<w-meter::usage_width(w) {
            let text=if [x,y,width,height]==access_area(w,h) {
                let hint=self.chat.access.hint(self.chat.agent());
                format!("{} · {hint}{}",self.chat.mode(),self.rules_notice().map(|n|format!("\n{n}")).unwrap_or_default())
            } else if let Some(f)=self.chat.flow && [x,y,width,height]==self.team_area(w,h) {
                format!("{} {} · {}",tr("团队流程","Team flow"),f.label(),f.about())
            } else {
                let branch=workspace::branch(&self.directory);
                let branch=if branch.is_empty() { tr("分支未知","Branch unknown") } else { &branch };
                format!("{} #{} · {} · {branch}\n{}",self.chat.agent(),self.chat.number,self.chat.mode(),self.directory.display())
            };
            let mut metrics=Default::default();
            unsafe {
                let bottom=h-FOOT-self.composer(h)-self.file_bar()-self.task_bar()-self.feedback_height()-4.;
                let limit=bottom-HEADER-16.;
                if limit<=0. { return }
                let Ok(layout)=p.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&p.fonts.body,w-48.,limit) else { return };
                if layout.GetMetrics(&mut metrics).is_err() { return }
                let height=metrics.height.ceil().min(limit)+16.;
                let top=bottom-height;
                p.bubble(12.,top,w-24.,height,6.);
                p.gfx.dc.PushAxisAlignedClip(&rect(12.,top,w-24.,height),windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
                p.layout(24.,top+8.,&layout,PAL.text);
                p.gfx.dc.PopAxisAlignedClip();
            }
            return
        }
        let status=h-FOOT-self.composer(h)-self.file_bar()-self.task_bar();
        if self.feedback_height()>0. && (status-FEEDBACK..status).contains(&cy) {
            let c=&self.chat;
            let mut text=c.display(self.slot_draft(c)).hint();
            if let Some((_,ctl,_))=self.send_controls(w,status).into_iter().find(|v|tabs::inside(v.0,cx,cy)) {
                use super::steer::{Ctl,Mode};
                text=match ctl {
                    Ctl::View=>tr("查看排队正文和附件","View queued message and attachments"),
                    Ctl::Mode(Mode::Steer)=>tr("立即调整：Codex 运行中追加不中断，Claude 视后台能力追加或中断改发，Gemini 中断后改发。只影响此会话","Steer now: Codex steers without stopping; Claude steers or restarts per host; Gemini restarts. This chat only"),
                    Ctl::Mode(Mode::Later)=>if c.relay.live() { tr("稍后发送：本步完成后随交接送达，发起人的补充在汇总时送达","Send later: delivered with the next hand-off; owner notes arrive with the summary") }
                        else { tr("稍后发送：本轮结束后自动发出","Send later: sent after this turn") },
                    Ctl::Mode(Mode::Btw)=>tr("顺便问：单独回答，不改变任务，不写入本会话","Ask BTW: answered separately; the task and this chat are unchanged"),
                    Ctl::Target=>tr("切换接收对象：发起人 / 当前执行人 / 后续执行人（只列可达的）","Switch recipient: Owner / Current / Next (reachable only)"),
                    Ctl::Confirm=>tr("中止对方当前未完成的生成和工具调用，已产生的改动保留，然后改发这段调整","Stop the unfinished reply and tools there, keep changes made, then resend this adjustment"),
                    Ctl::Defer=>tr("不打断，本步完成后把这段文字附到下一阶段","Do not interrupt; attach this to the next stage after this step"),
                    Ctl::Dismiss=>tr("不中断，草稿保留 · Esc","Keep running; draft kept · Esc"),
                }.into();
            }
            if !c.status.is_empty() { text+=&format!("\n{}",c.display_status()); }
            let mut agents=self.reader.history.agents.values().collect::<Vec<_>>();
            agents.sort_by_key(|v|v.0);
            for (_,role,since) in agents { text+=&format!("\n{role} ({}s)",since.elapsed().as_secs()); }
            let mut metrics=Default::default();
            let span=w-32.;
            let limit=(status-FEEDBACK-HEADER-20.).max(24.);
            unsafe {
                let Ok(layout)=p.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&p.fonts.body,span-20.,limit) else { return };
                if layout.GetMetrics(&mut metrics).is_err() { return }
                let height=metrics.height.ceil().min(limit)+14.;
                let top=status-FEEDBACK-height;
                p.bubble(16.,top,span,height,5.);
                p.gfx.dc.PushAxisAlignedClip(&rect(16.,top,span,height),windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
                p.layout(26.,top+6.,&layout,PAL.text);
                p.gfx.dc.PopAxisAlignedClip();
            }
            return
        }
        let tip=if y<self.header_height() {
            match self.header_hit(w,cx,cy) {
                Some(View)=>tr("聊天和 CLI 是同一条会话的两种看法 · Ctrl+` 切换","Chat and CLI show the same session · Ctrl+`"),
                Some(Solo) if self.chat.relay.in_talk(self.chat.key)=>tr("只看这一位自己的会话","This AI's own chat"),
                Some(Team) if self.chat.relay.in_talk(self.chat.key)=>tr("两位的发言排在一起看，写的话转给两位","Both sides in one view. What you type goes to both"),
                Some(Solo)=>tr("单人：这一个 AI 原生的用法，不带分工约定","Solo: this AI in its native mode"),
                Some(Team) if self.chat.flow.is_some()=>tr("看三家各自的职责和技能","Roles and skills of the three"),
                Some(Team)=>tr("团队：这个 AI 当队长，可以把活派给另外两家","Team: this AI leads and can delegate to the other two"),
                Some(Swap)=>tr("主对话放哪一边由你定，下次也这样分","Pick the side for the lead chat; remembered"),
                Some(Fold)=>tr("收起队友栏，队友照常干活","Hide this column. Teammates keep working."),
                Some(Peer) if self.sessions.role==workspace::columns::Role::Main=>tr("打开队友栏 · Ctrl+1 / Ctrl+2","Open the team column · Ctrl+1 / Ctrl+2"),
                Some(Peer) if self.sessions.role==workspace::columns::Role::Member=>tr("回到主对话 · Ctrl+1 / Ctrl+2","Back to the lead chat · Ctrl+1 / Ctrl+2"),
                Some(Peer)=>tr("这个项目还有一组会话，点击切过去 · Ctrl+1 / Ctrl+2","Another group of chats in this project · Ctrl+1 / Ctrl+2"),
                Some(Add)=>tr("新建或恢复会话 · Ctrl+Tab 切换","Add or resume · Ctrl+Tab to switch"),
                Some(Back)=>tr("上一工作树","Previous worktree"),
                Some(More)=>tr("协作、复制到草稿和更多操作","Collaboration, drafts and more"),
                Some(Search)=>tr("查找 · Ctrl+F · 回车下一处","Find · Ctrl+F · Enter for next"),
                Some(Clear)=>tr("结束搜索 · Esc","Close search · Esc"),
                _=>return,
            }
        } else {
            use composer::Input;
            match self.input_layout(w,h-FOOT-self.composer(h)).hit(cx,cy) {
                Some((Input::Main,_)) if self.chat.tasks.pending().is_some()=>tr("去处理 · Alt+↓","Review · Alt+↓"),
                Some((Input::Main,_)) if !self.chat.menu && !self.chat.busy && self.chat.tasks.pending().is_none()=>tr("Enter 发送 · Shift+Enter 换行 · / 指令","Enter to send · Shift+Enter newline · / commands"),
                Some((Input::Extras,_))=>tr("附件和技能","Files and skills"),
                Some((Input::Attach,_))=>tr("添加附件 · @","Attach · @"),
                Some((Input::Swap,_))=>tr("取回暂存的草稿","Retrieve held draft"),
                Some((Input::Skills,_))=>tr("查找技能 · $","Skills · $"),
                Some((Input::Answer,_))=>tr("↑ ↓ 选择 · Enter 确认 · Alt+↓ 下一项","↑ ↓ select · Enter confirm · Alt+↓ next"),
                _=>return,
            }
        };
        use windows::Win32::Graphics::DirectWrite::{IDWriteTextLayout,DWRITE_TEXT_METRICS};
        thread_local! { static TIP:RefCell<Option<(String,f32,f32,IDWriteTextLayout,f32)>>=const {RefCell::new(None)}; }
        let Some((layout,span))=TIP.with_borrow_mut(|cache|{
            if let Some((text,size,width,layout,span))=cache && text==tip && *size==p.fonts.metrics.body && *width==w { return Some((layout.clone(),*span)) }
            let mut metrics=DWRITE_TEXT_METRICS::default();
            let layout=unsafe { p.fonts.dw.CreateTextLayout(&tip.encode_utf16().collect::<Vec<_>>(),&p.fonts.caption,4096.,31.).ok()? };
            unsafe { layout.GetMetrics(&mut metrics).ok()?; }
            let span=(metrics.width.ceil()+28.).min(w-20.);
            unsafe { layout.SetMaxWidth((span-10.).max(1.)).ok()?; }
            *cache=Some((tip.into(),p.fonts.metrics.body,w,layout.clone(),span));
            Some((layout,span))
        }) else { return };
        let l=x.min(w-span-10.).max(10.);
        let t=if y<self.header_height() { self.header_height()+3. } else { y-35. };
        p.bubble(l,t,span,31.,5.);
        p.layout(l+5.,t,&layout,PAL.text);
    }

    pub(super) fn feedback_height(&self)->f32 {
        if self.chat.active && !self.chat.menu && !self.chat.tasks.open() && !self.files.open() { FEEDBACK+self.card_height() } else { 0. }
    }

    pub(super) fn prefers_turn(&self)->bool {
        !self.chat.busy && self.chat.has_diff() && (!self.git || self.chat.review_len()!=self.chat.patch_seen)
    }

    pub(super) fn toolbar(&self,p:&Paint,w:f32) {
        use tabs::Hit::*;
        let l=self.header_layout(w);
        let f=p.fonts;
        p.fill(0.,0.,w,tabs::TOP,PAL.panel);
        p.fill(0.,tabs::TOP-1.,w,1.,PAL.line);
        if !l.compact {
            p.fill(0.,tabs::TOP,w,HEADER-tabs::TOP,PAL.bg);
            p.fill(0.,HEADER-1.,w,1.,PAL.line);
        }
        self.draw_tabs(p,&l);
        if let Some([x,y,width,height])=self.motion.hovered().filter(|a|a[1]<self.header_height() && (a[1]>=tabs::TOP || l.compact && a[0]>l.add)) {
            p.round(x,y,width,height,4.,PAL.hover);
        }
        workspace::panes::controls(p,self,&l);
        let icon=|hit,text:&str| {
            let [x,y,width,height]=l.area(hit);
            p.paragraph(rect(x,y,width,height),text,&f.icons,PAL.muted);
        };
        if l.search {
            let (left,right,line)=search_underline(l.area(Clear)[0],f.metrics.project);
            p.fill(left,line,right-left,1.,PAL.muted);
            icon(Clear,"\u{e711}");
        } else if self.view_switch() && !self.board() { terminal::draw_switch(p,l.area(View),[crate::language::tr("聊天","Chat"),"CLI"],self.cli_visible(),PAL.text); }
        if l.mode[1]>0. {
            use crate::language::tr;
            let on=if l.talk { self.talk_open() } else { self.chat.flow.is_some() };
            let [x,y,_,height]=l.area(Solo);
            let names=if l.talk { [tr("各自","Each"),tr("群聊","Group")] } else { [tr("单人","Solo"),tr("团队","Team")] };
            terminal::draw_switch(p,[x,y,l.mode[1],height],names,on,if on { PAL.link } else { PAL.text });
        }
        if l.seat[1]>0. {
            use crate::language::tr;
            let [x,y,width,height]=l.area(Swap);
            let text=if l.member { if width<60. { tr("收起","Hide") } else { tr("收起队友","Hide team") } } else if width<40. { "⇄" } else if workspace::columns::right(self.side) { tr("⇄ 换到左边","⇄ Move left") } else { tr("⇄ 换到右边","⇄ Move right") };
            p.paragraph(rect(x,y,width,height),text,&f.action,PAL.muted);
        }
        if self.board() { return }
        icon(Search,"\u{e721}");
        icon(More,"\u{e712}");
    }

    /// 规则 27：审批模式 Codex 会话的本机放行规则提示（只提示，不拦截）。
    pub(super) fn rules_notice(&self)->Option<&'static str> {
        let c=&self.chat;
        (c.active && !c.menu && c.agent()=="Codex" && c.access==Permission::Review).then(||crate::codex::rules::cached_notice(&self.directory)).flatten()
    }

    pub(super) fn request_target(&self)->Option<u64> {
        let c=&self.chat;
        match c.display(false) {
            workspace::Change::Request(key,_)=>Some(key),
            workspace::Change::RelayDecision=>Some(0),
            workspace::Change::Failed if c.relay.can_resend()=>Some(c.turn),
            workspace::Change::Failed=>c.relay.interruption(c.key).map(|(key,_)|key),
            workspace::Change::Running if c.relay.live() && self.card_height()==0. && !c.busy=>Some(0),
            _=>None,
        }
    }

    fn action_area(w:f32,bottom:f32)->[f32;4] { [w-104.,bottom-30.,88.,26.] }

    pub(super) fn peer_hit(&self,w:f32,bottom:f32,x:f32,y:f32)->Option<([f32;4],u64)> {
        let r=Self::action_area(w,bottom);
        tabs::inside(r,x,y).then(||self.request_target().map(|key|(r,key))).flatten()
    }


    pub(super) fn status_line(&self,p:&Paint,w:f32,y:f32) {
        use crate::language::tr;
        use workspace::Change;
        let c=&self.chat;
        let target=self.request_target();
        self.shown_request.set(target);
        p.fill(0.,y,w,FEEDBACK,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        let state=c.display(self.slot_draft(c));
        let controls=self.send_controls(w,y+FEEDBACK);
        let left=controls.iter().map(|v|v.0[0]).fold(f32::INFINITY,f32::min);
        let control=left.is_finite().then_some(([left,0.,0.,0.],""));
        // 正文末尾的工作提示完整可见时，状态条只留简短静态状态；滚离底部或正文没画出时由状态条接管动态提示。
        let current=self.work_now(std::time::Instant::now());
        let work=current.clone().filter(|_|!self.work_shown.get());
        let room=(control.map_or(if self.request_target().is_some() { Self::action_area(w,y+FEEDBACK)[0]-6. } else { w-16. },|(r,_)|r[0]-6.)-32.).max(0.);
        let fits=|s:&str|mono_width(s,p.fonts.metrics.project)<=room;
        let (text,tone,action)=if let Some(notice)=self.interrupt_notice() {
                // 规则 13：中断前的影响说明完整换行显示在状态条上方，状态条本身只留简短提示，不截断后果。
                let lines=Self::wrap_notice(&notice,(w-48.).max(80.),|s|mono_width(s,p.fonts.metrics.project));
                let height=lines.len() as f32*NOTICE_LINE+12.;
                let top=y-height-4.;
                p.bubble(12.,top,w-24.,height,6.);
                for (i,line) in lines.iter().enumerate() {
                    p.label(24.,top+6.+i as f32*NOTICE_LINE,w-48.,line,&p.fonts.project,PAL.text);
                }
                let short=crate::language::tr("确认中断？影响见上方","Interrupt? See above").to_string();
                (if fits(&short) { short } else { "?".into() },PAL.gold,"")
            } else if control.is_some() && let Some(summary)=c.queue_summary() {
                (queued_status(c.agent(),c.started.map_or(0,|t|t.elapsed().as_secs()),&summary),PAL.link,"")
            } else if let Change::Request(key,label)=state {
                let text=c.relay.attention(c.key).filter(|a|a.request==key).map_or_else(||label.into(),|item|if w<500. { item.compact() } else { item.text() });
                (text,PAL.gold,tr("去处理 ›","Review ›"))
            } else if state==Change::RelayDecision {
                (c.relay.status().unwrap_or_default(),PAL.gold,tr("选择 ›","Choose ›"))
            } else if state==Change::Asking {
                (c.cli_note().into(),PAL.gold,"")
            } else if state==Change::Failed && let Some(reason)=c.relay.dispatch_error() {
                (reason.into(),PAL.neg,if c.relay.can_resend() { tr("补发派单","Resend") } else { "" })
            } else if state==Change::Failed && let Some((_,text))=c.relay.interruption(c.key) { (text,PAL.neg,tr("去查看 ›","View ›")) }
            else if state==Change::Failed && let Some(reason)=c.relay.problem(c.key) { (reason.into(),PAL.neg,"") }
            else if state.priority()==1 {
                (format!("{} · {}",state.label().0,c.display_status()),PAL.neg,"")
            } else if state==Change::Unread || state.priority()==4 || c.asleep() || c.stopping {
                (state.label().0.into(),state.label().1,"")
            } else if c.busy && let Some(work)=&work {
                let full=format!("{} · {}",c.agent(),work.text());
                (if fits(&full) { full } else { super::working::fit(work,fits) },if work.attention() { PAL.gold } else { PAL.link },"")
            } else if c.busy {
                let elapsed=c.started.map_or(0,|t|t.elapsed().as_secs());
                let text=if self.work_shown.get() { format!("{} · {:02}:{:02}",c.agent(),elapsed/60,elapsed%60) }
                    else { format!("{} · {:02}:{:02} · {}",c.agent(),elapsed/60,elapsed%60,c.status).trim_end_matches(" · ").to_owned() };
                (text,PAL.link,"")
            } else if !c.busy && let Some(work)=work.as_ref().filter(|w|matches!(w,super::working::Work::Relay(_,Some(_)))) {
                // 规则 19–20：协作条收起、正文工作行看不见时，有成员静默也要在底栏写明是谁、多久没有新进度，优先于普通协作状态。
                (super::working::fit(work,fits),PAL.gold,tr("查看 ›","View ›"))
            } else if let Some(peers)=c.relay.peers(c.key).filter(|_|self.card_height()==0.) {
                (peers.map(|(agent,state,_)|format!("{agent} {state}")).join(" · "),PAL.link,tr("查看 ›","View ›"))
            } else if let Some(status)=c.relay.status().filter(|_|self.card_height()==0.) {
                let progress=c.relay.stages().map_or(String::new(),|(i,n)|format!("{i}/{n} · "));
                (format!("{progress}{status}"),if c.relay.live() { PAL.link } else { PAL.neg },tr("查看 ›","View ›"))
            } else if state==Change::Running && let Some(work)=&work { (super::working::fit(work,fits),PAL.link,"") }
            // 正文已显示完整工作行（例如协作条展开、发起会话等成员）：底栏只留会话名加最窄写法和静止圆点，不出现裸状态名。
            else if state==Change::Running && let Some(shown)=&current { (format!("{} · {}",c.agent(),shown.tiny()),PAL.link,"") }
            else if state==Change::Running { (state.label().0.into(),PAL.link,"") }
            // 规则 27：审批模式的 Codex 会话在空闲时常驻提示本机放行规则。
            else if let Some(notice)=self.rules_notice() { (notice.into(),PAL.gold,"") }
            else { (if c.last_time.is_empty() { tr("就绪","Ready").into() } else { c.last_time.clone() },PAL.muted,"") };
        let [l,t,width,height]=Self::action_area(w,y+FEEDBACK);
        if target.is_some() { p.paragraph(rect(l,t,width,height),action,&p.fonts.caption,PAL.link); }
        // 接管时用与正文同一份旋转点环；正文已显示时只画静止圆点，不出现第二份动效。
        if let Some(work)=work.as_ref().filter(|_|tone!=PAL.muted && tone!=PAL.neg) {
            super::working::spinner(p,20.,y+17.,4.5,super::working::phase(super::working::clock() as u128,super::motion::enabled() && work.moving()),tone);
        } else { p.round(17.,y+14.,6.,6.,3.,tone); }
        let mut end=if target.is_some() { l-6. } else { w-16. };
        if !controls.is_empty() {
            use super::steer::Ctl;
            let mode=c.send_mode();
            for ([x,t,width,height],ctl,label) in &controls {
                let area=[*x,*t,*width,*height];
                let on=matches!(ctl,Ctl::Mode(m) if *m==mode) || *ctl==Ctl::Confirm;
                let (bg,fg)=if on { (PAL.accent,PAL.panel) } else { (PAL.surface,if *ctl==Ctl::Target || *ctl==Ctl::View || *ctl==Ctl::Defer { PAL.link } else { PAL.text }) };
                let bg=if self.motion.hovered()==Some(area) { blend(bg,if PAL.light { PAL.shade } else { PAL.text },0.12) } else { bg };
                p.round(*x,*t,*width,*height,5.,bg);
                p.paragraph(rect(*x,*t,*width,*height),label,&p.fonts.caption,fg);
            }
            end=left-6.;
        }
        if let Some(agent)=self.reader.history.live_agent() {
            let width=agent_width(end-32.,state.priority()<=2);
            if width<=8. { p.round(end-width,y+13.,8.,8.,4.,PAL.link); }
            else {
                let label=if width==257. { format!("{} · {agent}",tr("子代理运行中","Running")) }
                    else { format!("{} {}",tr("子任务","Subtasks"),self.reader.history.agents.len()) };
                p.round(end-width,y+5.,width,FEEDBACK-10.,5.,blend(PAL.panel,PAL.link,0.12));
                p.line(end-width+8.,y+5.,width-14.,&label,&p.fonts.single,PAL.text);
            }
            end-=width+8.;
        }
        p.label(32.,y+6.,(end-32.).max(0.),&text,&p.fonts.project,if tone==PAL.muted { PAL.muted } else { PAL.text });
    }
}
