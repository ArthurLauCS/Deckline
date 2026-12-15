//! 每个模型在自己的行里选档。绘制、点击、拖动共用同一组刻度。
use super::*;

fn track(w:f32)->(f32,f32) {
    let start=(w*0.38).clamp(142.,248.);
    (start,(w-48.-start).min(520.).max(1.))
}

fn level(model:&Model,x:f32,w:f32)->Option<&str> {
    let (start,length)=track(w);
    let last=model.efforts.len().checked_sub(1)?;
    let n=(((x-start)/length).clamp(0.,1.)*last as f32).round() as usize;
    Some(&model.efforts[n])
}

fn right_buttons(w:f32)->[(std::ops::Range<f32>,&'static str);2] {
    if w<462. { [(w-132. ..w-76.,crate::language::tr("刷新","Sync")),(w-70. ..w-10.,crate::language::tr("收起","Hide"))] }
    else { [(w-172. ..w-104.,crate::language::tr("刷新","Sync")),(w-96. ..w-16.,"收起  ↓")] }
}

impl Meter {
    pub fn dragging(&self)->bool { matches!(self.tab,Tab::Effort(_)) }

    pub fn release(&mut self)->bool {
        if !self.dragging() { return false }
        self.tab=Tab::Models;
        true
    }

    pub fn drag(&mut self,x:f32,w:f32)->bool {
        let Tab::Effort(i)=self.tab else { return false };
        let Some(model)=self.models.get(i) else { return false };
        let Some(value)=level(model,x,w) else { return false };
        if self.next.as_ref().is_some_and(|s|s.model==model.id && s.effort==value) { return false }
        self.next=Some(Settings { model:model.id.clone(),effort:value.into() });
        true
    }

    fn refreshable(&self)->bool {
        self.claude.is_none() && (self.gemini.is_none() || self.tab!=Tab::Usage && self.locked.is_none())
    }

    pub fn scroll(&mut self,h:f32,by:isize,_busy:bool) {
        if self.dragging() { return }
        let (len,row)=if self.tab==Tab::Usage { (self.overview().len(),STAT) } else { (self.models.len(),ROW) };
        self.top=self.top.saturating_add_signed(by).min(len.saturating_sub(capacity(h,row)));
    }

    fn model_row(&self,p:&Paint,w:f32,y:f32,model:&Model,busy:bool) {
        let f=p.fonts;
        let current=self.next.as_ref().unwrap_or_else(||self.current());
        let selected=current.model==model.id;
        let value=if selected { &current.effort } else { &model.default };
        let tone=if busy { PAL.muted } else if selected { PAL.link } else { PAL.text };
        if selected {
            p.round(16.,y+1.,w-32.,ROW-2.,4.,PAL.hover);
            p.fill(16.,y+9.,3.,ROW-18.,tone);
        } else { p.fill(22.,y+ROW-1.,w-44.,1.,PAL.line); }
        let (left,length)=track(w);
        p.label(26.,y+5.,left-44.,&model.name,&f.bold,tone);
        let hint=if selected && self.next.is_some() { "下轮" } else if selected { crate::language::tr("当前","Active") } else { "推理" };
        p.label(26.,y+28.,left-44.,&format!("{hint} · {}",effort(value)),&f.small,if selected { tone } else { PAL.muted });
        if model.efforts.len()<2 {
            p.label(left,y+16.,length,if let Some(v)=model.efforts.first() { effort(v) } else { crate::language::tr("跟随模型","Model default") },&f.small,PAL.muted);
            return
        }
        let step=length/(model.efforts.len()-1) as f32;
        let chosen=model.efforts.iter().position(|s|s==value);
        p.round(left,y+17.,length,4.,2.,PAL.track);
        if let Some(i)=chosen { p.round(left,y+17.,i as f32*step,4.,2.,if selected { tone } else { PAL.muted }); }
        for (i,e) in model.efforts.iter().enumerate() {
            let x=left+i as f32*step;
            let active=chosen==Some(i);
            let color=if active { tone } else { PAL.muted };
            let r=if active { 7. } else { 3. };
            p.round(x-r,y+19.-r,2.*r,2.*r,r,color);
            if active { p.round(x-3.,y+16.,6.,6.,3.,PAL.panel); }
            let label=effort(e);
            let width=(step-2.).clamp(24.,88.);
            if step>=32. || active {
                p.paragraph(rect(x-width*0.5,y+28.,width,20.),label,&f.caption,color);
            }
        }
    }

    pub fn draw(&mut self,p:&Paint,w:f32,h:f32,busy:bool) {
        let f=p.fonts;
        let [(model,models),(usage,stats),(undo,cancel)]=tabs(w);
        let [(refresh,reload),(back,close)]=right_buttons(w);
        let reading=self.loading || self.catalog.is_some();
        let usage_tab=self.tab==Tab::Usage;
        let button=|r:std::ops::Range<f32>,label:&str,active:bool| {
            p.round(r.start,HEADER+8.,r.end-r.start,31.,4.,if active { PAL.hover } else { PAL.surface });
            p.paragraph(rect(r.start,HEADER+8.,r.end-r.start,31.),label,&f.action,if active { PAL.link } else { PAL.text });
        };
        button(model,models,!usage_tab);
        button(usage,stats,usage_tab);
        if self.refreshable() { button(refresh.clone(),if reading { "读取中" } else { reload },false); }
        button(back,close,false);
        if !busy && self.next.is_some() { button(undo,cancel,false); }
        else if !usage_tab && w>=630. && self.locked.is_none() {
            let note=if busy { "本轮结束后可切换" } else if self.gemini.is_some() && w>=688. { "默认档沿用本机会话设置" } else { "拖动选档 · 下轮生效" };
            p.label(248.,HEADER+13.,refresh.start-252.,note,&f.small,PAL.muted);
        }
        if !usage_tab && let Some(reason)=self.locked {
            let name=if !self.routed.is_empty() { self.routed.as_str() } else { self.current().model.as_str() };
            let label=if name.is_empty() { "等待模型信息".into() } else { format!("{name} · 推理 {}",effort(&self.current().effort)) };
            p.label(24.,TOP+8.,w-48.,&label,&f.bold,PAL.text);
            p.label(24.,TOP+36.,w-48.,reason,&f.small,PAL.muted);
            return
        }
        if !usage_tab && self.models.is_empty() {
            let msg=self.catalog_error.unwrap_or(if reading { "正在读取可用模型…" } else { "没有可用模型，请点刷新重试" });
            p.label(24.,TOP+8.,w-48.,msg,&f.small,PAL.muted);
            return
        }
        let rows=if usage_tab { self.overview() } else { Vec::new() };
        let (len,row)=if usage_tab { (rows.len(),STAT) } else { (self.models.len(),ROW) };
        let cap=capacity(h,row);
        self.top=self.top.min(len.saturating_sub(cap));
        for (i,n) in (self.top..len).take(cap).enumerate() {
            let y=TOP+i as f32*row;
            if usage_tab {
                let (name,detail,color,fraction)=&rows[n];
                let split=if w<560. { 120. } else { 148. };
                p.label(24.,y+6.,split-29.,name,&f.bold,*color);
                p.label(split,y+6.,w-split-24.,detail,&f.small,*color);
                if let Some(fraction)=fraction {
                    p.round(split,y+32.,w-split-24.,4.,2.,PAL.edge);
                    p.round(split,y+32.,(w-split-24.)*fraction.clamp(0.,1.),4.,2.,*color);
                } else { p.fill(24.,y+row-1.,w-48.,1.,PAL.line); }
            } else { self.model_row(p,w,y,&self.models[n],busy || reading); }
        }
        if len>cap {
            let span=cap as f32*row;
            p.fill(w-9.,TOP+span*self.top as f32/len as f32,5.,span*cap as f32/len as f32,PAL.track);
        }
    }
}

pub(in crate::window) struct Panel {
    pub x:f32,pub y:f32,pub width:f32,pub height:f32,
}

impl Panel {
    pub fn viewport(&self)->f32 { HEADER+self.height-8.+COMPOSER+FOOT }
}

impl App {
    pub(in crate::window) fn meter_panel(&self,w:f32,h:f32)->Panel {
        let bottom=h-FOOT-self.composer(h)-8.;
        let width=(w-24.).min(768.).max(1.);
        let usage=self.chat.meter.tab==Tab::Usage;
        let x=if usage { w-12.-width } else { 12. };
        let room=(bottom-HEADER-8.).max(1.);
        let row=if usage { STAT } else { ROW };
        let m=&self.chat.meter;
        let limit=if usage { m.overview().len().clamp(1,8) }
            else if m.locked.is_some() { 2 } else { m.models.len().clamp(1,6) };
        let rows=((room*0.74-56.)/row).floor().clamp(1.,limit as f32);
        let height=(56.+row*rows).min(room);
        Panel { x,y:bottom-height,width,height }
    }

    pub(in crate::window) fn meter_control(&self,w:f32,h:f32,x:f32,y:f32)->Option<[f32;4]> {
        let panel=self.meter_panel(w,h);
        let [model,usage,undo]=tabs(panel.width);
        let [refresh,back]=right_buttons(panel.width);
        if !(panel.y+8. ..panel.y+39.).contains(&y) { return None }
        [model,usage,undo,refresh,back].into_iter().enumerate().find_map(|(i,(r,_))|{
            if i==2 && (self.chat.busy || self.chat.meter.next.is_none()) || i==3 && !self.chat.meter.refreshable() { return None }
            r.contains(&(x-panel.x)).then_some([panel.x+r.start,panel.y+8.,r.end-r.start,31.])
        })
    }

    pub(in crate::window) fn panel_click(&mut self,hwnd:HWND,w:f32,h:f32,x:f32,y:f32) {
        let panel=self.meter_panel(w,h);
        if (panel.x..panel.x+panel.width).contains(&x) && (panel.y..panel.y+panel.height).contains(&y) {
            // 还在滑入时只完成展开，避免把上一帧的位置当成模型行。
            if self.motion.page_offset()>0.04 { self.motion.start(hwnd); return }
            self.pick_meter(hwnd,x-panel.x,HEADER+y-panel.y,panel.width,panel.viewport());
            return
        }
        if y>=h-FOOT {
            let target=if (12. ..model_end(w)).contains(&x) { Tab::Models }
                else if (w-usage_width(w)..w-12.).contains(&x) { Tab::Usage } else { Tab::Closed };
            if target!=Tab::Closed && self.chat.meter.tab!=target { self.open_meter(hwnd,target,false); return }
        }
        self.chat.meter.close();
        self.draft.focus(false);
    }

    pub(in crate::window) fn pick_meter(&mut self,hwnd:HWND,x:f32,y:f32,w:f32,h:f32) {
        let tab=self.chat.meter.tab;
        if (HEADER+8. ..HEADER+39.).contains(&y) {
            let [(model,_),(usage,_),(undo,_)]=tabs(w);
            let [(refresh,_),(back,_)]=right_buttons(w);
            if model.contains(&x) { self.open_meter(hwnd,Tab::Models,false); }
            else if usage.contains(&x) { self.open_meter(hwnd,Tab::Usage,false); }
            else if !self.chat.busy && undo.contains(&x) { self.chat.meter.next=None; }
            else if refresh.contains(&x) && self.chat.meter.refreshable() { self.open_meter(hwnd,tab,true); }
            else if back.contains(&x) { self.chat.meter.close(); self.draft.focus(false); }
            return
        }
        if self.chat.busy || tab!=Tab::Models || y<TOP || x<16. || x>w-16. { return }
        let meter=&mut self.chat.meter;
        let pos=((y-TOP)/ROW) as usize;
        if meter.locked.is_some() || meter.loading || meter.catalog.is_some() || pos>=capacity(h,ROW) { return }
        meter.scroll(h,0,false);
        let n=meter.top+pos;
        let Some(m)=meter.models.get(n) else { return };
        let (left,length)=track(w);
        if m.efforts.len()>1 && x>=left-16. && x<=left+length+24. {
            meter.tab=Tab::Effort(n);
            meter.drag(x,w);
            unsafe { SetCapture(hwnd); }
        } else if x<left-16. || m.efforts.len()<2 {
            let value=if m.efforts.len()==1 { m.efforts[0].clone() } else { m.default.clone() };
            meter.next=Some(Settings { model:m.id.clone(),effort:value });
        }
    }
}
