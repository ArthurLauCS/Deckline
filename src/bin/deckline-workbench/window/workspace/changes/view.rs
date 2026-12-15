use super::*;

const TOP:f32=42.;
const ITEM:f32=26.;
const FOOTER:f32=140.;

pub(super) enum Action { Close, Toggle, Back, Resize, Paint }

#[derive(Clone,Copy,PartialEq)]
enum Tool { Tree, Unified, Split, Zen, Refresh, Close, Fold }

impl Panel {
    fn tools(&self)->impl Iterator<Item=(Tool,[f32;4])> {
        use Tool::*;
        let w=self.dimensions().0;
        let zen=self.zen();
        let extra=if zen { 18. } else { 0. };
        [(Tree,w-394.-extra,62.,zen),(Unified,w-328.-extra,74.,zen),(Split,w-252.-extra,74.,zen),
         (Zen,w-176.-extra,76.+extra,true),(Refresh,w-98.,44.,self.source.is_none()),(Close,w-52.,46.,true),(Fold,8.,24.,!zen)]
            .into_iter().filter(|v|v.3).map(|(tool,x,width,_)|(tool,[x,5.,width,31.]))
    }

    pub(super) fn dimensions(&self)->(f32,f32) { (self.size.0 as f32/self.scale,self.size.1 as f32/self.scale) }
    fn zen(&self)->bool { self.mode==Display::Zen }
    pub(super) fn is_split(&self)->bool { self.zen() && self.split }
    fn code_x(&self)->f32 {
        if !self.zen() { return 7. }
        let w=self.dimensions().0;
        self.file_width.min((w-330.).max(0.))
    }
    pub(super) fn divider(&self,x:f32,y:f32)->bool {
        if self.zen() { y>=TOP && (x-self.code_x()).abs()<=4. } else { x<=7. && !self.collapsed }
    }
    fn item(&self)->f32 { (if self.zen() { 46. } else { ITEM })+self.fonts.metrics.diff_row()-24. }
    fn tree_visible(&self)->bool { self.zen() && !self.flat }
    fn file_rows(&self)->usize { if self.tree_visible() { self.tree.len() } else { self.files.len() } }
    fn count(&self)->usize {
        let h=self.dimensions().1;
        if self.zen() { (((h-TOP)/self.item()) as usize).min(self.file_rows()) }
        else { ((h/136.) as usize).clamp(2,6).min(self.files.len()) }
    }
    fn code_y(&self)->f32 { TOP+if self.zen() { 0. } else { self.item()*self.count() as f32 }+32. }
    fn page(&self)->usize { (((self.dimensions().1-FOOTER-self.code_y())/self.fonts.metrics.diff_row()) as usize).max(1) }
    fn total(&self)->usize { if self.is_split() { self.pairs.len() } else { self.lines.len() } }
    fn max_top(&self)->usize { self.total().saturating_sub(self.page()) }
    pub(super) fn remap_top(&mut self,was_split:bool) {
        if self.is_split()==was_split { return }
        self.top=if was_split {
            self.pairs.get(self.top).and_then(|r|r[0].or(r[1])).unwrap_or_default()
        } else { self.pairs.iter().position(|r|r.contains(&Some(self.top))).unwrap_or_default() };
    }
    fn line_at(&self,visual:usize,lane:Lane)->Option<usize> {
        let i=if lane==Lane::Both { visual } else { self.pairs.get(visual)?[usize::from(lane==Lane::New)]? };
        lane.accepts(self.lines.get(i)?).then_some(i)
    }
    fn file_hit(&self,x:f32,y:f32)->Option<usize> {
        let w=if self.zen() { self.code_x() } else { self.dimensions().0 };
        if x>=w || y<TOP { return None }
        let n=((y-TOP)/self.item()) as usize;
        (n<self.count()).then_some(n)
    }
    fn thumb(&self)->(f32,f32) {
        let track=self.page() as f32*self.fonts.metrics.diff_row();
        let h=(track*self.page() as f32/self.total().max(1) as f32).clamp(20.,track);
        (self.code_y()+(track-h)*self.top as f32/self.max_top().max(1) as f32,h)
    }

    pub(super) fn draw(&mut self)->Result<()> {
        let mut area=RECT::default();
        unsafe { GetClientRect(self.hwnd,&mut area)?; }
        if area.right<=0 || area.bottom<=0 { return Ok(()) }
        let size=(area.right as u32,area.bottom as u32);
        if size!=self.size {
            self.gfx.resize(&self.surface.swap,size.0,size.1)?;
            self.size=size;
        }
        let dpi=unsafe { GetDpiForWindow(self.hwnd) }.max(1);
        self.scale=dpi as f32/96.;
        let (w,h)=self.dimensions();
        let bottom=h-FOOTER;
        self.top=self.top.min(self.max_top());
        if !self.files.is_empty() { self.first=self.first.min(self.file_rows().saturating_sub(self.count())); }
        if self.collapsed { self.edit.hide(); }
        else { self.edit.place(dpi,self.code_x()+15.,bottom+38.,w-self.code_x()-35.,48.)?; }
        self.gfx.bind(&self.surface.swap,dpi as f32)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.panel))); }
        let f=&self.fonts;
        let p=Paint { gfx:&self.gfx,fonts:f,press:self.motion.depth() };
        p.fill(0.,0.,2.,h,if matches!(self.drag,Some(Drag::Width(..))) { PAL.muted } else { PAL.edge });
        if self.collapsed {
            p.chevron(18.,20.,2.,PAL.muted);
            for (i,label) in ["改","动"].iter().enumerate() { p.paragraph(rect(0.,36.+20.*i as f32,RAIL,20.),label,&f.action,PAL.text); }
            if !self.notes.is_empty() { p.paragraph(rect(0.,80.,RAIL,20.),&self.notes.len().to_string(),&f.caption,PAL.muted); }
            unsafe { dc.EndDraw(None,None)?; }
            return self.gfx.present(&self.surface.swap)
        }
        let source=if self.source.is_some() { crate::language::tr("本轮改动","Turn diff") } else { crate::language::tr("工作区改动","Changes") };
        let side=if self.side==0 { crate::language::tr("左栏","Left") } else { crate::language::tr("右栏","Right") };
        let zen=self.zen();
        let split=self.is_split();
        let left=self.code_x();
        let fw=if zen { left } else { w };
        let item=self.item();
        use crate::language::tr;
        use Tool::*;
        p.fill(0.,TOP-1.,w,1.,PAL.line);
        let end=if zen { w-420. } else { w-180. };
        let title=if end>=235. { format!("{source} · {side} · {}",self.files.len()) } else { format!("{source} · {}",self.files.len()) };
        let x=if zen { 14. } else { 36. };
        if end>x+65. { p.label(x,10.,end-x,&title,&f.project,PAL.text); }
        for (tool,[x,y,width,height]) in self.tools() {
            let label=match tool {
                Tree=>if self.flat { tr("树形","Tree") } else { tr("平铺","Flat") },
                Unified=>tr("统一","Unified"),Split=>tr("并排","Split"),
                Zen=>if zen { tr("退出禅模式","Exit Zen") } else { tr("禅模式","Zen") },
                Refresh=>tr("刷新","Sync"),Close=>tr("关闭","Close"),Fold=>"›",
            };
            let selected=tool==Unified && !split || tool==Split && split;
            if selected { p.round(x,y,width,height,5.,PAL.hover); }
            p.paragraph(rect(x,y,width,height),label,&f.caption,if selected { PAL.text } else { PAL.muted });
        }
        for slot in 0..self.count() {
            let y=TOP+slot as f32*item;
            let mut i=self.first+slot;
            let mut x=18.;
            if self.tree_visible() {
                let row=&self.tree[i];
                x+=(row.depth as f32*14.).min((fw-156.).max(0.));
                let Some(index)=row.file else {
                    p.chevron(x+5.,y+23.,if self.closed.contains(&row.folder) {0.} else {1.},PAL.link);
                    p.label(x+18.,y+12.,fw-x-26.,&row.name,&f.project,PAL.text);
                    continue
                };
                i=index;
            }
            let file=&self.files[i];
            let active=self.index==i;
            if active {
                p.fill(7.,y,fw-12.,item,PAL.surface);
                p.fill(7.,y+4.,3.,item-8.,PAL.muted);
            }
            let count=self.notes.iter().filter(|n|n.file==*file).count()+usize::from(active && self.editing.is_none() && unsafe { GetWindowTextLengthW(self.edit.hwnd) }>0);
            let reserve=if count>0 {
                p.label(fw-74.,y+if zen {23.} else {3.},68.,&format!("评论 {count}"),&f.small,PAL.link);
                72.
            } else { 0. };
            let kind=file.label();
            let tone=match file.kind { "已暂存"=>PAL.pos,"未跟踪"=>PAL.link,"冲突"=>PAL.neg,_=>PAL.muted };
            let (dir,name)=file.path.rsplit_once('/').unwrap_or(("",&file.path));
            if zen {
                p.paragraph(rect(x,y+2.,(fw-x-70.).max(1.),item-24.),name,&f.project,PAL.text);
                p.paragraph(rect(fw-66.,y+2.,59.,22.),kind,&f.caption,tone);
                if self.flat { p.label(x,y+23.,(fw-x-111.-reserve).max(1.),dir,&f.single,PAL.muted); }
                if let Some((add,del))=self.counts[i] && fw-x>=100.+reserve {
                    let at=if self.flat { fw-100.-reserve } else { x };
                    p.label(at,y+23.,48.,&format!("+{add}"),&f.caption,PAL.pos);
                    p.label(at+48.,y+23.,48.,&format!("−{del}"),&f.caption,PAL.neg);
                }
            } else {
                p.label(16.,y+3.,46.,kind,&f.small,tone);
                p.label(64.,y+3.,fw-76.-reserve,&format!("{name}    {dir}"),&f.project,PAL.text);
            }
        }
        if self.file_rows()>self.count() {
            let k=item*self.count() as f32/self.file_rows() as f32;
            p.fill(fw-6.,TOP+k*self.first as f32,3.,(k*self.count() as f32).max(4.),PAL.track);
        }
        if zen { p.fill(left-1.,TOP,1.,h-TOP,if matches!(self.drag,Some(Drag::Divider(_))) { PAL.muted } else { PAL.edge }); }
        let start=self.code_y();
        let mid=left+(w-left-7.)/2.;
        p.fill(left,start-31.,w-left,30.,PAL.surface);
        p.label(left+8.,start-26.,48.,crate::language::tr("旧行","Old"),&f.small,PAL.muted);
        p.label(if split {mid+8.} else {left+56.},start-26.,48.,crate::language::tr("新行","New"),&f.small,PAL.muted);
        let hint=if split { left+58. } else { left+108. };
        let end=if split { mid-6. } else { w-68. };
        let name=self.files.get(self.index).map_or("",|v|v.path.as_str());
        p.paragraph(rect(hint,start-31.,(end-hint).max(1.),30.),name,&f.single,PAL.text);
        p.label(w-60.,start-26.,22.,"←",&f.bold,PAL.link);
        p.label(w-30.,start-26.,22.,"→",&f.bold,PAL.link);
        p.fill(left,start,w-left,(bottom-start).max(0.),PAL.code);
        if !self.status.is_empty() { p.label(left+12.,start+12.,w-left-24.,&self.status,&f.bold,PAL.muted); }
        for visual in self.top..(self.top+self.page()).min(self.total()) {
            let y=start+(visual-self.top) as f32*self.fonts.metrics.diff_row();
            let cell=|i:usize,x:f32,right:f32,lane:Lane| {
                let line=&self.lines[i];
                let selected=self.selection.is_some_and(|(a,b)|(a.min(b)..=a.max(b)).contains(&i)) && self.lane.accepts(line)
                    && (lane==Lane::Both || self.lane==Lane::Both || self.lane==lane);
                let (bg,tone)=match (line.old,line.new) {
                    (Some(_),None)=>(PAL.minus,PAL.neg),(None,Some(_))=>(PAL.plus,PAL.pos),(None,None)=>(PAL.surface,PAL.link),_=>(PAL.code,PAL.text),
                };
                if selected || bg!=PAL.code { p.fill(x,y,right-x,self.fonts.metrics.diff_row(),if selected { PAL.select } else { bg }); }
                if self.markers.iter().any(|&(first,side)|first==i && (lane==Lane::Both || side==Lane::Both || lane==side)) {
                    p.round(x+1.,y+8.,6.,6.,3.,PAL.link);
                }
                let mut col=x+10.;
                for (side,n) in [(Lane::Old,line.old),(Lane::New,line.new)] {
                    if lane!=Lane::Both && lane!=side { continue }
                    if let Some(n)=n { p.label(col,y+2.,48.,&n.to_string(),&f.small,if selected { PAL.text } else { PAL.muted }); }
                    col+=50.;
                }
                let text=line.slice(self.column,((right-col)/6.) as usize+2);
                p.paragraph(rect(col,y+1.,right-col-3.,f.metrics.diff_row()-2.),&text,&f.diff,if selected { PAL.text } else { tone });
            };
            if split {
                let [a,b]=self.pairs[visual];
                if let Some(i)=a { cell(i,left,mid,Lane::Old); }
                if let Some(i)=b { cell(i,mid,w-7.,Lane::New); }
            } else { cell(visual,left,w-7.,Lane::Both); }
        }
        if split { p.fill(mid,start-31.,1.,bottom-start+31.,PAL.line); }
        if self.max_top()>0 {
            let (y,bar)=self.thumb();
            p.fill(w-6.,y,4.,bar,PAL.track);
        }
        let hover=self.motion.hovered().and_then(|[x,y,_,_]|self.file_hit(x,y)).and_then(|n|{
            let i=n+self.first;
            self.files.get(if self.tree_visible() { self.tree.get(i)?.file? } else { i })
        });
        let label=if let Some(i)=self.editing.filter(|&i|self.selection.is_none() && !self.notes[i].anchor.is_empty()) {
            format!("原行已变 · {}",self.notes[i].range)
        } else if let Some(file)=hover { file.path.clone() } else if !self.hint.is_empty() { self.hint.clone() }
            else if self.selection.is_some() {
                let n=self.selected().iter().filter(|r|self.lane.accepts(r)).take(101).count();
                if n>100 { crate::language::tr("已超过 100 行，请分段评论","Select up to 100 lines").into() }
                else { format!("{} {n}   {}",crate::language::tr("已选行数","Selected"),data::location(self.selected(),self.lane)) }
            }
            else if self.motion.hovered().is_some_and(|r|r==self.buttons()[0]) { tr("拖选代码 · Enter 保存 · Esc 返回","Drag to select · Enter save · Esc back").into() }
            else { String::new() };
        p.label(left+8.,bottom+6.,w-left-20.,&label,&f.small,PAL.muted);
        p.field(left+6.,bottom+30.,w-left-18.,64.,unsafe { GetFocus()==self.edit.hwnd });
        let editing=unsafe { GetWindowTextLengthW(self.edit.hwnd) }>0;
        let count=self.notes.len()+usize::from(editing && self.editing.is_none());
        let all=format!("{} ({count})",tr("全部入草稿","Draft all"));
        for (i,[x,y,width,height]) in self.buttons().into_iter().enumerate() {
            let main=i==1 && count>0;
            p.round(x,y,width,height,5.,if main { PAL.accent } else { PAL.surface });
            p.paragraph(rect(x,y,width,height),if i==0 { tr("存下本条","Save note") } else { &all },&f.caption,
                if main { PAL.panel } else if i==0 && editing { PAL.text } else { PAL.muted });
        }
        self.edit.scroll_mark(&p);
        self.motion.paint_hover(&p);
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }

    fn buttons(&self)->[[f32;4];2] {
        let (w,h)=self.dimensions();
        [[w-256.,h-38.,92.,29.],[w-156.,h-38.,144.,29.]]
    }

    fn horizontal(&mut self,steps:isize) {
        let max=self.longest.saturating_sub(4);
        self.column=self.column.saturating_add_signed(steps*10).min(max);
    }

    fn click(&mut self,x:f32,y:f32)->Option<Action> {
        let (w,h)=self.dimensions();
        let start=self.code_y();
        if self.collapsed {
            self.collapsed=!self.collapsed;
            return Some(Action::Resize)
        }
        self.hint.clear();
        if self.zen() && self.divider(x,y) {
            self.drag=Some(Drag::Divider(x-self.code_x()));
        } else if !self.zen() && x<=7. {
            let mut pt=POINT::default();
            unsafe { GetCursorPos(&mut pt).ok()?; }
            self.drag=Some(Drag::Width(pt.x,w));
        } else if y<TOP {
            use Tool::*;
            let (tool,_)=self.tools().find(|&(_,r)|tabs::inside(r,x,y))?;
            match tool {
                Close=>return Some(Action::Close),
                Refresh=>self.reload(),
                Zen=>return Some(Action::Toggle),
                Fold=>{ self.collapsed=true; return Some(Action::Resize) }
                Unified|Split=>{ let old=self.split; self.split=tool==Split; self.remap_top(old); }
                Tree=>{ self.flat=!self.flat; self.first=0; }
            }
        } else if let Some(slot)=self.file_hit(x,y) {
            let mut i=self.first+slot;
            if self.tree_visible() {
                let row=&self.tree[i];
                let Some(file)=row.file else {
                    if !self.closed.remove(&row.folder) { self.closed.insert(row.folder.clone()); }
                    self.tree=tree::rows(&self.files,&self.closed);
                    return Some(Action::Paint)
                };
                i=file;
            }
            let edge=if self.zen() {self.code_x()} else {w};
            if x>=edge-80. && (self.notes.iter().any(|n|n.file==self.files[i]) || i==self.index && !self.edit.text().trim().is_empty()) { if self.comments(i) { return Some(Action::Back) } }
            else if i!=self.index { self.choose(i); }
        } else if x<self.code_x() { return None }
        else if y<start {
            if x>w-68. { self.horizontal(if x<w-36. { -1 } else { 1 }); }
        } else if y<h-FOOTER {
            if x>w-12. && self.max_top()>0 {
                let (at,bar)=self.thumb();
                if (at..at+bar).contains(&y) { self.drag=Some(Drag::Scroll(y-at)); }
                else { self.top=if y<at { self.top.saturating_sub(self.page()) } else { (self.top+self.page()).min(self.max_top()) }; }
            } else {
                let i=self.top+((y-start)/self.fonts.metrics.diff_row()) as usize;
                if (self.selection.is_some() || self.editing.is_some_and(|i|!self.notes[i].anchor.is_empty())) && !self.edit.text().trim().is_empty() {
                    self.hint=crate::language::tr("请先存下评论","Save the note before selecting more lines").into();
                } else {
                    let lane=if !self.is_split() { Lane::Both } else if x<(self.code_x()+w-7.)/2. { Lane::Old } else { Lane::New };
                    if let Some(raw)=self.line_at(i,lane) {
                        self.lane=lane;
                        self.selection=Some((raw,raw));
                        self.drag=Some(Drag::Lines);
                    }
                }
            }
        } else if let Some(n)=self.buttons().iter().position(|&r|tabs::inside(r,x,y)) {
            let result=if n==0 { self.save() } else { self.draft(true) };
            if let Err(e)=result { self.hint=e.into(); }
            else if n!=0 { return Some(Action::Back) }
        }
        if self.drag.is_some() { unsafe { SetCapture(self.hwnd); } }
        Some(Action::Paint)
    }

    pub(super) fn event(&mut self,msg:u32,wp:WPARAM,lp:LPARAM)->Option<Action> {
        let x=lp.0 as i16 as f32/self.scale;
        let y=(lp.0>>16) as i16 as f32/self.scale;
        match msg {
            0x02a3|WM_SIZE=>{ self.motion.hover(self.hwnd,None); }
            WM_MOUSEMOVE if self.drag.is_none() && !self.collapsed=>{
                let w=self.dimensions().0;
                let hit=self.buttons().into_iter().chain(self.tools().map(|v|v.1)).find(|&r|tabs::inside(r,x,y));
                let hit=hit.or_else(||self.file_hit(x,y).map(|n|[7.,TOP+n as f32*self.item(),if self.zen(){self.code_x()-12.}else{w-12.},self.item()]));
                if !self.motion.hover(self.hwnd,hit) { return None }
            }
            READY=>self.update(),
            WM_LBUTTONDOWN=>{
                self.motion.push(self.hwnd,self.motion.hovered().filter(|&[l,t,w,h]|(l..l+w).contains(&x) && (t..t+h).contains(&y)));
                return self.click(x,y)
            }
            WM_LBUTTONUP|WM_CAPTURECHANGED=>{
                self.motion.release();
                let drag=self.drag.take()?;
                unsafe {
                    if GetCapture()==self.hwnd { let _=ReleaseCapture(); }
                    if matches!(drag,Drag::Lines) && msg==WM_LBUTTONUP { self.edit.focus(false); }
                }
            }
            WM_MOUSEMOVE=>match self.drag.as_ref()? {
                Drag::Width(at,start)=>{
                    let mut pt=POINT::default();
                    unsafe { GetCursorPos(&mut pt).ok()?; }
                    self.preferred=(start+(*at-pt.x) as f32/self.scale).max(MIN);
                    return Some(Action::Resize)
                }
                Drag::Divider(offset)=>{ self.file_width=(x-offset).clamp(240.,320.); }
                Drag::Lines=>{
                    let start=self.code_y();
                    if y<start { self.top=self.top.saturating_sub(1); }
                    if y>start+self.fonts.metrics.diff_row()*self.page() as f32 { self.top=(self.top+1).min(self.max_top()); }
                    let end=(self.top+((y-start)/self.fonts.metrics.diff_row()) as usize).min(self.total().saturating_sub(1));
                    if let Some(raw)=self.line_at(end,self.lane) { self.selection.as_mut()?.1=raw; }
                }
                Drag::Scroll(offset)=>{
                    let span=self.fonts.metrics.diff_row()*self.page() as f32-self.thumb().1;
                    self.top=(((y-self.code_y()-offset)/span*self.max_top() as f32).round() as usize).min(self.max_top());
                }
            }
            WM_MOUSEWHEEL=>{
                let steps=-((wp.0>>16) as i16 as isize).signum();
                let mut pt=POINT { x:lp.0 as i16 as i32,y:(lp.0>>16) as i16 as i32 };
                unsafe { let _=ScreenToClient(self.hwnd,&mut pt); }
                let files=if self.zen() { pt.x as f32/self.scale<self.code_x() } else { (pt.y as f32/self.scale)<self.code_y()-32. };
                if wp.0 & 4!=0 { self.horizontal(steps); }
                else if files {
                    self.first=self.first.saturating_add_signed(steps*self.count().min(3) as isize).min(self.file_rows().saturating_sub(self.count()));
                } else { self.top=self.top.saturating_add_signed(steps*3).min(self.max_top()); }
            }
            WM_KEYDOWN=>match wp.0 {
                13=>if let Err(e)=self.save() { self.hint=e.into(); }
                37|39=>self.horizontal(if wp.0==37 { -1 } else { 1 }),
                33|34|38|40=>{
                    let step=if wp.0<38 { self.page() as isize } else { 1 };
                    self.top=self.top.saturating_add_signed(if wp.0==33 || wp.0==38 { -step } else { step }).min(self.max_top());
                }
                _=>return None,
            }
            WM_COMMAND if wp.0>>16==0x300=>self.hint.clear(),
            _=>{}
        }
        Some(Action::Paint)
    }
}
