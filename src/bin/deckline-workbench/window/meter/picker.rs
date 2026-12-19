//! 每个模型在自己的行里选档。绘制、点击、拖动共用同一组刻度。
use super::*;

fn track(w:f32)->(f32,f32) {
    let start=(w*0.38).clamp(142.,248.);
    // 右端留出半个刻度标签和滚动条的位置，最后一档的文字不压到滚动条。
    (start,(w-84.-start).min(520.).max(1.))
}

fn level<'a>(levels:&[&'a str],x:f32,w:f32)->Option<&'a str> {
    let (start,length)=track(w);
    let last=levels.len().checked_sub(1)?;
    let n=(((x-start)/length).clamp(0.,1.)*last as f32).round() as usize;
    Some(levels[n])
}

// 一整排放不下时只标当前刻度。两端向内收，避开左侧说明和右侧滚动条。
fn tick_label(w:f32,x:f32,step:f32,width:f32,active:bool)->Option<std::ops::Range<f32>> {
    if !active && step<width+4.+(width/2.-12.).max(0.) { return None }
    let (left,_)=track(w);
    let width=width.min((w-left-8.).max(1.));
    let start=(x-width/2.).max(left-12.).min(w-20.-width);
    Some(start..start+width)
}

/// 右侧「刷新 / 收起」。窄面板从右往左按字宽排开；连同左侧撤销仍放不下时，刷新收成图标，
/// 两组按钮的热区永不相交。第三项是刷新按钮在读取中时的文字。
pub(super) fn right_buttons(w:f32,undo:bool)->[(std::ops::Range<f32>,&'static str);3] {
    use crate::language::tr;
    let (sync,loading)=(tr("刷新","Sync"),tr("读取中","Loading"));
    if w<462. {
        let [_,(usage,_),(reset,_)]=tabs(w);
        let left=if undo { reset.end } else { usage.end }+6.;
        let hide=label_width(&[tr("收起","Hide")]).max(46.);
        let back=w-10.-hide..w-10.;
        let full=label_width(&[sync,loading]).max(56.);
        let end=back.start-6.;
        let (width,sync,loading)=if end-full>=left { (full,sync,loading) } else { (30.,"↻","⋯") };
        let start=(end-width).max(left);
        [(start..end,sync),(back,tr("收起","Hide")),(start..end,loading)]
    } else {
        let full=label_width(&[sync,loading]).max(68.);
        [(w-104.-full..w-104.,sync),(w-96. ..w-16.,tr("收起 ↓","Hide ↓")),(w-104.-full..w-104.,loading)]
    }
}

#[test]
fn current_tick_fits_at_every_stop_without_touching_the_scrollbar() {
    for large in [false,true] {
        let f=Fonts::from_metrics(Metrics::for_size(large)).unwrap();
        for labels in [["Low","Medium","High","Extra high"],["低","中","高","超高"]] {
            let width=labels.iter().map(|s|mono_width(s,f.metrics.small)).fold(0.,f32::max).ceil()+4.;
            for w in [276.,356.,440.,744.] {
                let (left,length)=track(w);
                let step=length/3.;
                let mut end=left-18.;
                for (i,label) in labels.iter().enumerate() {
                    let x=left+i as f32*step;
                    let r=tick_label(w,x,step,width,true).unwrap();
                    let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                    unsafe { f.dw.CreateTextLayout(&label.encode_utf16().collect::<Vec<_>>(),&f.caption,500.,40.).unwrap().GetMetrics(&mut m).unwrap(); }
                    assert!(r.start>=left-12. && r.end<=w-20. && r.end-r.start>=m.width && m.height<=22.,"{w} {label} {r:?}");
                    if tick_label(w,x,step,width,false).is_some() { assert!(r.start>=end); end=r.end; }
                }
            }
        }
    }
}

impl Meter {
    /// 阶段 1 规则 8：滑条上可选的档位。首条消息前，有具体档位的模型不给空的「默认」档，只能选具体档位；
    /// 本身没有档位列表的模型保留唯一的「标准/默认」。之后各轮照旧可选空档（沿用本机会话设置）。
    pub(super) fn levels<'a>(&self,model:&'a Model)->Vec<&'a str> {
        let all=model.efforts.iter().map(String::as_str);
        if self.first && model.efforts.iter().any(|e|!e.is_empty()) { all.filter(|e|!e.is_empty()).collect() } else { all.collect() }
    }

    fn undo_shown(&self,busy:bool)->bool { !busy && self.next.is_some() }

    pub fn dragging(&self)->bool { matches!(self.tab,Tab::Effort(_)) }

    pub fn release(&mut self)->bool {
        if !self.dragging() { return false }
        self.tab=Tab::Models;
        true
    }

    pub fn drag(&mut self,x:f32,w:f32)->bool {
        let Tab::Effort(i)=self.tab else { return false };
        let Some(model)=self.models.get(i) else { return false };
        let levels=self.levels(model);
        let Some(value)=level(&levels,x,w) else { return false };
        if self.next.as_ref().is_some_and(|s|s.model==model.id && s.effort==value) { return false }
        self.next=Some(Settings { model:model.id.clone(),effort:value.into() });
        true
    }

    fn refreshable(&self)->bool {
        self.tab==Tab::Usage || self.claude.is_none() && (self.gemini.is_none() || self.locked.is_none())
    }

    pub fn scroll(&mut self,h:f32,by:isize,_busy:bool) {
        if self.dragging() { return }
        let (len,row)=if self.tab==Tab::Usage { (self.overview().len(),STAT) } else { (self.models.len(),ROW) };
        self.top=self.top.saturating_add_signed(by).min(len.saturating_sub(capacity(h,row)));
    }

    fn model_row(&self,p:&Paint,w:f32,y:f32,model:&Model,busy:bool) {
        let f=p.fonts;
        // 与底栏同一口径：留空的档位按模型目录换成实际生效的具体档位再显示，面板与底栏不会一个写「中」一个写「默认」。
        let current=self.effective(self.next.as_ref().unwrap_or_else(||self.current()));
        let selected=current.model==model.id;
        let value=if selected { &current.effort } else { &model.default };
        let levels=self.levels(model);
        let tone=if busy { PAL.muted } else if selected { PAL.link } else { PAL.text };
        if selected {
            p.round(16.,y+1.,w-32.,ROW-2.,4.,PAL.hover);
            p.fill(16.,y+9.,3.,ROW-18.,tone);
        } else { p.fill(22.,y+ROW-1.,w-44.,1.,PAL.line); }
        let (left,length)=track(w);
        p.line(26.,y+5.,left-44.,&model.name,&f.single_bold,tone);
        let hint=if selected && self.next.is_some() { crate::language::tr("下轮","Next") } else if selected { crate::language::tr("当前","Active") } else { crate::language::tr("推理","Effort") };
        // 首轮该模型有具体档位却还没选：写明待选，不拿「标准/默认」冒充。
        let pending=self.first && value.is_empty() && levels.iter().any(|e|!e.is_empty());
        let shown=if pending { crate::language::tr("请选档位","Pick a level") } else { effort(value) };
        let full=format!("{hint} · {shown}");
        let caption=if mono_width(&full,f.metrics.small)+2.<=left-44. { &full } else { hint };
        p.line(26.,y+28.,left-44.,caption,&f.single,if selected { tone } else { PAL.muted });
        if levels.len()<2 {
            p.line(left,y+16.,w-left-20.,effort(levels.first().copied().unwrap_or("")),&f.single,PAL.muted);
            return
        }
        let step=length/(levels.len()-1) as f32;
        let chosen=levels.iter().position(|s|s==value);
        let width=levels.iter().map(|e|mono_width(effort(e),f.metrics.small)).fold(0.,f32::max).ceil()+4.;
        if chosen.is_none() {
            p.paragraph(rect(left-12.,y+28.,(w-left-8.).max(1.),22.),shown,&f.caption,tone);
        }
        p.round(left,y+17.,length,4.,2.,PAL.track);
        if let Some(i)=chosen { p.round(left,y+17.,i as f32*step,4.,2.,if selected { tone } else { PAL.muted }); }
        for (i,e) in levels.iter().enumerate() {
            let x=left+i as f32*step;
            let active=chosen==Some(i);
            let color=if active { tone } else { PAL.muted };
            let r=if active { 7. } else { 3. };
            p.round(x-r,y+19.-r,2.*r,2.*r,r,color);
            if active { p.round(x-3.,y+16.,6.,6.,3.,PAL.panel); }
            if chosen.is_none() { continue }
            if let Some(r)=tick_label(w,x,step,width,active) {
                p.paragraph(rect(r.start,y+28.,r.end-r.start,22.),effort(e),&f.caption,color);
            }
        }
    }

    pub fn draw(&mut self,p:&Paint,w:f32,h:f32,busy:bool) {
        let f=p.fonts;
        let [(model,models),(usage,stats),(undo,cancel)]=tabs(w);
        let undo_shown=self.undo_shown(busy);
        let [(refresh,reload),(back,close),(_,loading)]=right_buttons(w,undo_shown);
        let reading=self.loading || self.catalog.is_some();
        let usage_tab=self.tab==Tab::Usage;
        let button=|r:std::ops::Range<f32>,label:&str,active:bool| {
            p.round(r.start,HEADER+8.,r.end-r.start,31.,4.,if active { PAL.hover } else { PAL.surface });
            p.paragraph(rect(r.start,HEADER+8.,r.end-r.start,31.),label,&f.action,if active { PAL.link } else { PAL.text });
        };
        button(model,models,!usage_tab);
        button(usage,stats,usage_tab);
        if self.refreshable() { button(refresh.clone(),if reading { loading } else { reload },false); }
        button(back,close,false);
        if undo_shown { button(undo,cancel,false); }
        else if !usage_tab && w>=630. && self.locked.is_none() {
            let note=if busy { crate::language::tr("本轮结束后可切换","Switch after this turn") }
                else if self.gemini.is_some() && self.first && w>=688. { crate::language::tr("有档位的模型选具体档位，无档位的按标准/默认","Pick a level; models without levels use standard/default") }
                else if self.gemini.is_some() && w>=688. { crate::language::tr("标准/默认沿用本机会话设置","Standard/default uses local settings") }
                else { crate::language::tr("拖动选档 · 下轮生效","Drag to set next turn") };
            p.line(248.,HEADER+12.,refresh.start-252.,note,&f.single,PAL.muted);
        }
        if !usage_tab && let Some(reason)=self.locked {
            let name=if !self.routed.is_empty() { self.routed.as_str() } else { self.current().model.as_str() };
            let label=if name.is_empty() { crate::language::tr("等待模型信息","Waiting for model details").into() } else { format!("{name} · {} {}",crate::language::tr("推理","Effort"),effort(&self.current().effort)) };
            p.line(24.,TOP+6.,w-48.,&label,&f.single_bold,PAL.text);
            p.line(24.,TOP+34.,w-48.,reason,&f.single,PAL.muted);
            return
        }
        if !usage_tab && self.models.is_empty() {
            let msg=self.catalog_error.unwrap_or(if reading { crate::language::tr("正在读取可用模型…","Loading models…") } else { crate::language::tr("没有可用模型，请点刷新重试","No models available. Refresh to retry.") });
            p.line(24.,TOP+6.,w-48.,msg,&f.single,PAL.muted);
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
                p.line(24.,y+6.,split-29.,name,&f.single_bold,*color);
                p.line(split,y+6.,w-split-24.,detail,&f.single,*color);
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
        // 按实际顶栏高度计算，紧凑单行顶栏时面板可以多占 36 的高度。
        let room=(bottom-self.header_height()-8.).max(1.);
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
        if !tabs::inside([panel.x,panel.y,panel.width,panel.height],x,y) { return None }
        let [model,usage,undo]=tabs(panel.width);
        let m=&self.chat.meter;
        let undo_shown=m.undo_shown(self.chat.busy);
        let [refresh,back,_]=right_buttons(panel.width,undo_shown);
        if !(panel.y+8. ..panel.y+39.).contains(&y) {
            // 模型行的悬停反馈：只在可选档的模型列表里给出整行。
            if m.tab!=Tab::Models || m.locked.is_some() || self.chat.busy { return None }
            let local=HEADER+y-panel.y;
            if local<TOP { return None }
            let i=((local-TOP)/ROW) as usize;
            if i>=capacity(panel.viewport(),ROW) || m.top+i>=m.models.len() { return None }
            return Some([panel.x+16.,panel.y+TOP-HEADER+i as f32*ROW+1.,panel.width-32.,ROW-2.])
        }
        [model,usage,undo,refresh,back].into_iter().enumerate().find_map(|(i,(r,_))|{
            if i==2 && !undo_shown || i==3 && !m.refreshable() { return None }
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
            let undo_shown=self.chat.meter.undo_shown(self.chat.busy);
            let [(refresh,_),(back,_),_]=right_buttons(w,undo_shown);
            if model.contains(&x) { self.open_meter(hwnd,Tab::Models,false); }
            else if usage.contains(&x) { self.open_meter(hwnd,Tab::Usage,false); }
            else if undo_shown && undo.contains(&x) { self.chat.meter.next=None; }
            else if refresh.contains(&x) && self.chat.meter.refreshable() { self.open_meter(hwnd,tab,true); }
            else if back.contains(&x) { self.chat.meter.close(); self.draft.focus(false); }
            return
        }
        if tab==Tab::Usage && (TOP..TOP+STAT).contains(&y) && self.chat.meter.top==0 {
            self.chat.meter.expanded=!self.chat.meter.expanded;
            return
        }
        if self.chat.busy || tab!=Tab::Models || y<TOP || x<16. || x>w-16. { return }
        let meter=&mut self.chat.meter;
        let pos=((y-TOP)/ROW) as usize;
        if meter.locked.is_some() || meter.loading || meter.catalog.is_some() || pos>=capacity(h,ROW) { return }
        meter.scroll(h,0,false);
        let n=meter.top+pos;
        let Some(m)=meter.models.get(n) else { return };
        let levels=meter.levels(m).into_iter().map(String::from).collect::<Vec<_>>();
        let (left,length)=track(w);
        if levels.len()>1 && x>=left-16. && x<=left+length+60. {
            meter.tab=Tab::Effort(n);
            meter.drag(x,w);
            unsafe { SetCapture(hwnd); }
        } else if x<left-16. || levels.len()<2 {
            // 阶段 1 规则 8：模型没有已知默认档时，首轮不替用户沿用上一个模型的档位（Gemini 无默认档不代选），留给用户在滑条上选定；
            // 之后各轮沿用当前已选的具体档位（该模型支持时），不退回含糊的「默认」。
            let current=meter.effective(meter.next.as_ref().unwrap_or_else(||meter.current())).effort;
            let value=if levels.len()==1 { levels[0].clone() }
                else if !m.default.is_empty() { m.default.clone() }
                else if !meter.first && !current.is_empty() && levels.contains(&current) { current }
                else { String::new() };
            meter.next=Some(Settings { model:m.id.clone(),effort:value });
        }
    }
}
