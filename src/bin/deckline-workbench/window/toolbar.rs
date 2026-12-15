use super::*;

pub(super) const FEEDBACK:f32=34.;

impl App {
    pub(super) fn show_header_info(&mut self) {
        if self.info.is_empty() { return }
        self.header_info=Some((self.chat.key,self.info.clone()));
        unsafe { SetTimer(Some(self.hwnd),HEADER_INFO,3500,None); }
    }

    pub(super) fn draw_header_info(&self,p:&Paint,w:f32)->bool {
        let Some((key,text))=&self.header_info else { return false };
        if *key!=self.chat.key || self.commands_visible() { return false }
        let f=p.fonts;
        let mut metrics=Default::default();
        let layout=unsafe {
            let Ok(layout)=f.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&f.body,w-56.,96.) else { return false };
            if layout.GetMetrics(&mut metrics).is_err() { return false }
            layout
        };
        let width=metrics.width.ceil()+28.;
        let height=metrics.height.ceil()+14.;
        let (x,y)=(w-width-14.,HEADER+5.);
        p.round(x,y,width,height,6.,PAL.edge);
        p.round(x+1.,y+1.,width-2.,height-2.,5.,PAL.popup);
        p.fill(x+5.,y+8.,2.,height-16.,PAL.link);
        p.layout(x+14.,y+7.,&layout,PAL.text);
        true
    }

    pub(super) fn permission_visible(&self)->bool {
        let c=&self.chat;
        c.active && !c.menu && !c.temporary && c.tasks.pending().is_none()
    }

    #[cfg(test)]
    pub(super) fn permission_rect(&self,w:f32)->Option<[f32;4]> {
        self.permission_visible().then(||self.header_layout(w).area(tabs::Hit::Permission))
    }

    pub(super) fn control_tip(&self,p:&Paint,w:f32,h:f32) {
        use tabs::Hit::*;
        use crate::language::tr;
        let Some([x,y,width,height])=self.motion.hovered() else { return };
        if self.commands_visible() { return }
        let (cx,cy)=(x+width*0.5,y+height*0.5);
        let tip=if y<HEADER {
            match self.header_hit(w,cx,cy) {
                Some(Permission)=>self.chat.access.hint(self.chat.agent()),
                Some(Add)=>tr("新建或恢复会话 · Ctrl+Tab 切换","Add or resume · Ctrl+Tab to switch"),
                Some(Back)=>tr("上一工作树","Previous worktree"),
                Some(More)=>tr("协作、复制到草稿和更多操作","Collaboration, drafts and more"),
                Some(Changes) if self.chat.has_diff() && !self.chat.busy && (!self.git || self.chat.patch.len()!=self.chat.patch_seen)=>tr("本轮改动与评论","Turn changes and comments"),
                Some(Changes)=>if self.git { tr("查看改动 · Shift+滚轮横移","Changes · Shift+Wheel to pan") } else { tr("当前目录不是 Git 仓库","Not a Git repository") },
                Some(Search)=>tr("查找 · Ctrl+F · 回车下一处","Find · Ctrl+F · Enter for next"),
                Some(Clear)=>tr("结束搜索 · Esc","Close search · Esc"),
                _=>return,
            }
        } else {
            use composer::Input;
            match self.input_layout(w,h-FOOT-self.composer(h)).hit(cx,cy) {
                Some((Input::Main,_)) if !self.chat.menu && !self.chat.busy && self.chat.tasks.pending().is_none()=>tr("Enter 发送 · Shift+Enter 换行 · / 指令","Enter to send · Shift+Enter newline · / commands"),
                Some((Input::Extras,_))=>tr("附件和技能","Files and skills"),
                Some((Input::Attach,_))=>tr("添加附件 · @","Attach · @"),
                Some((Input::Swap,_))=>tr("取回暂存的草稿","Retrieve held draft"),
                Some((Input::Skills,_))=>tr("查找技能 · $","Skills · $"),
                Some((Input::Answer,_))=>tr("↑ ↓ 选择 · Enter 确认","↑ ↓ select · Enter confirm"),
                _=>return,
            }
        };
        let span=(tip.chars().count() as f32*14.+28.).min(w-20.);
        let l=x.min(w-span-10.).max(10.);
        let t=if y<HEADER { HEADER+3. } else { y-35. };
        p.round(l,t,span,31.,5.,PAL.edge);
        p.paragraph(rect(l+5.,t,span-10.,31.),tip,&p.fonts.caption,PAL.text);
    }

    pub(super) fn feedback_height(&self)->f32 {
        if self.chat.active && !self.chat.menu && !self.chat.tasks.open() && !self.files.open() { FEEDBACK+self.card_height() } else { 0. }
    }

    pub(super) fn toolbar(&self,p:&Paint,w:f32) {
        use tabs::Hit::*;
        let l=self.header_layout(w);
        let f=p.fonts;
        p.fill(0.,0.,w,tabs::TOP,PAL.panel);
        p.fill(0.,tabs::TOP-1.,w,1.,PAL.line);
        p.fill(0.,tabs::TOP,w,HEADER-tabs::TOP,PAL.bg);
        p.fill(0.,HEADER-1.,w,1.,PAL.line);
        self.draw_tabs(p,&l);
        if let Some([x,y,width,height])=self.motion.hovered().filter(|a|a[1]>=tabs::TOP && a[1]<HEADER) {
            p.round(x,y,width,height,4.,PAL.hover);
        }
        workspace::panes::controls(p,self,&l);
        let icon=|hit,text:&str| {
            let [x,y,width,height]=l.area(hit);
            p.paragraph(rect(x,y,width,height),text,&f.icons,PAL.muted);
        };
        if l.search {
            p.fill(12.,67.,l.area(Clear)[0]+12.,1.,PAL.muted);
            icon(Clear,"\u{e711}");
        } else if self.permission_visible() {
            let [x,y,width,height]=l.area(Permission);
            let mode=self.chat.mode();
            let short=if width<89. && !self.chat.temporary { match self.chat.access {
                crate::codex::Access::Review=>crate::language::tr("询问","Ask"),crate::codex::Access::Full=>crate::language::tr("完整","Full"),crate::codex::Access::Read=>crate::language::tr("只读","Read")
            } } else { mode };
            p.paragraph(rect(x,y,width-16.,height),short,&f.caption,PAL.muted);
            p.chevron(x+width-10.,54.,1.,PAL.muted);
        }
        let [x,y,width,height]=l.area(Changes);
        p.paragraph(rect(x,y,width,height),"±",&f.action,if self.git || !self.chat.busy && self.chat.has_diff() { PAL.text } else { PAL.track });
        if self.chat.patch.len()!=self.chat.patch_seen && self.chat.has_diff() { p.round(x+20.,y+3.,5.,5.,2.5,PAL.neg); }
        icon(Search,"\u{e721}");
        icon(More,"\u{e712}");
    }

    pub(super) fn request_target(&self)->Option<u64> {
        let c=&self.chat;
        if c.tasks.pending().is_some() { return None }
        if let Some(v)=c.relay.attention(c.key) { return Some(v.request) }
        if let Some((key,_))=c.relay.interruption(c.key) { return Some(key) }
        (c.relay.live() && self.card_height()==0. && (!c.busy || c.relay.needs_decision(c.key))).then_some(0)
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
        let (text,tone,action)=if let Some(label)=c.tasks.pending() { (label.to_owned(),PAL.accent,"") }
            else if let Some(item)=c.relay.attention(c.key) {
                (if w<500. { item.compact() } else { item.text() },PAL.accent,tr("去处理 ›","Review ›"))
            } else if c.relay.needs_decision(c.key) {
                (c.relay.status().unwrap_or_default(),PAL.accent,tr("选择 ›","Choose ›"))
            }
            else if let Some((_,text))=c.relay.interruption(c.key) { (text,PAL.neg,tr("去查看 ›","View ›")) }
            else if matches!(c.outcome,Some(Change::Partial|Change::Failed|Change::Closed|Change::Interrupted)) || c.disconnected {
                (c.display_status().to_owned(),PAL.neg,tr("查看 ›","View ›"))
            } else if c.busy {
                let elapsed=c.started.map_or(0,|t|t.elapsed().as_secs());
                let mode=if c.stopping { "" } else if c.queued() { tr("已排队 1 条","1 queued") }
                    else if workspace::redirect() { tr("立即调整","Steer") } else { tr("排队","Queue") };
                (format!("{}   {:02}:{:02}   {mode}   {}",c.agent(),elapsed/60,elapsed%60,c.status),PAL.link,"")
            } else if let Some(peers)=c.relay.peers(c.key).filter(|_|self.card_height()==0.) {
                (peers.map(|(agent,state,_)|format!("{agent}  {state}")).join("   ·   "),PAL.link,tr("查看 ›","View ›"))
            } else if let Some(status)=c.relay.status().filter(|_|self.card_height()==0.) {
                let progress=c.relay.stages().map_or(String::new(),|(i,n)|format!("{i}/{n}   "));
                (format!("{progress}{status}"),if c.relay.live() { PAL.link } else { PAL.neg },tr("查看 ›","View ›"))
            } else if c.relay.live() { (tr("草稿保留中","Draft kept").into(),PAL.muted,"") }
            else { (if c.last_time.is_empty() { tr("就绪","Ready").into() } else { c.last_time.clone() },PAL.muted,"") };
        let [l,t,width,height]=Self::action_area(w,y+FEEDBACK);
        if target.is_some() { p.paragraph(rect(l,t,width,height),action,&p.fonts.caption,PAL.link); }
        p.round(17.,y+14.,6.,6.,3.,tone);
        let mut end=if target.is_some() { l-6. } else { w-16. };
        if let Some(agent)=self.reader.history.live_agent() {
            let width=(end-32.).min(257.);
            p.round(end-width,y+5.,width,FEEDBACK-10.,5.,blend(PAL.panel,PAL.link,0.12));
            p.label(end-width+8.,y+6.,width-14.,&format!("子代理运行中：{agent}"),&p.fonts.small,PAL.link);
            end-=width+8.;
        }
        p.label(32.,y+6.,(end-32.).max(0.),&text,&p.fonts.project,if tone==PAL.muted { PAL.muted } else { PAL.text });
    }
}
