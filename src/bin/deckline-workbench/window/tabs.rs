//! 两行共用同一份布局，点击、悬停和绘制都用逻辑像素。
use super::*;

pub(super) type Area=[f32;4];
pub(super) const TOP:f32=36.;

fn status_dot(state:workspace::Change,animated:bool,pulse:u128)->u32 {
    if state==workspace::Change::Running && animated { blend(PAL.track,PAL.link,0.72+0.28*(pulse as f32*0.26).sin()) }
    else { state.label().1 }
}

#[test]
fn only_running_tabs_pulse() {
    use workspace::Change::*;
    for state in [Request(1,""),Unread,Failed,Interrupted,Session("有草稿")] {
        assert_eq!(status_dot(state,true,0),status_dot(state,true,6));
    }
    assert_ne!(status_dot(Running,true,0),status_dot(Running,true,6));
}
#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Hit { Tab(usize),Close(usize),Add,Prev,Next,Back,Permission,Changes,Search,Clear,More }

/// 紧凑单行顶栏在 760 以下把「± 工作区」收成「±」，常见 600–700 的双栏也能合成一行。
fn compact_extra(w:f32)->f32 { if w>=760. { 94. } else { 0. } }

pub(super) fn inside([l,t,w,h]:Area,x:f32,y:f32)->bool { (l..l+w).contains(&x) && (t..t+h).contains(&y) }

pub(super) struct Layout {
    pub(super) slots:Vec<usize>,
    confirm:Option<usize>,
    pub first:usize,
    pub count:usize,
    width:f32,
    pub overflow:bool,
    pub add:f32,
    pub back:bool,
    pub permission:f32,
    pub tools:f32,
    pub compact:bool,
    pub extra:f32,
    pub search:bool,
}

#[cfg(test)]
#[test]
fn pin_order_drives_hit_testing_and_cycle_skips_archived_tabs() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    assert!(a.create_slot() && a.create_slot());
    a.slot_mut(1).marks.archived=true;
    a.slot_mut(2).marks.pinned=true;
    let l=a.header_layout(820.);
    assert_eq!(l.slots,[2,0]);
    assert!(l.tab(2)[0]<l.tab(0)[0]);
    a.cycle(true);
    assert_eq!(a.sessions.active,0);
    a.cycle(false);
    assert_eq!(a.sessions.active,2);
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

impl Layout {
    pub(super) fn visible(&self)->impl Iterator<Item=usize>+'_ { self.slots[self.first..self.first+self.count].iter().copied() }
    pub fn tab(&self,i:usize)->Area {
        let col=self.slots.iter().position(|&n|n==i).unwrap_or(0).saturating_sub(self.first);
        [8.+col as f32*self.width,1.,self.width-2.,34.]
    }
    pub fn close(&self,i:usize)->Area {
        let [x,_,w,_]=self.tab(i);
        let width=if self.confirm==Some(i) { 52. } else { 22. };
        [x+w-width-2.,6.,width,24.]
    }
    pub fn area(&self,hit:Hit)->Area {
        use Hit::*;
        let (left,width)=match hit {
            Tab(i)=>return self.tab(i),Close(i)=>return self.close(i),
            Add=>return [self.add,4.,28.,28.],
            Prev=>return [self.add-54.,4.,25.,28.],Next=>return [self.add-28.,4.,25.,28.],
            Back=>(if self.compact { self.permission-34. } else { 6. },28.),Permission=>(self.permission,(self.tools-self.extra-self.permission-14.).min(106.)),
            Changes=>(self.tools-self.extra,28.+self.extra),Search=>(self.tools+32.,28.),More=>(self.tools+64.,28.),
            Clear=>(self.tools-42.,26.),
        };
        [left,if self.compact { 4. } else { 40. },width,28.]
    }
}

impl App {
    pub(super) fn header_height(&self)->f32 { if self.sessions.compact { TOP } else { HEADER } }

    pub(super) fn tab_text(&self,c:&chat::Chat,width:f32)->String {
        let title=self.slot_title(c);
        let id=format!("{}{} #{}",if c.relay.background() { "↳ " } else { "" },c.agent(),c.number);
        let label=if !c.marks.name.is_empty() { format!("{} · {id}",c.marks.name) }
            else if title!=crate::language::tr("新对话","New chat") && width>=136. { format!("{id} · {title}") } else { id };
        if c.marks.pinned { format!("★ {label}") } else { label }
    }

    fn fit_header(&mut self,w:f32) {
        let l=self.header_layout(w);
        // 切到附件或任务视图时保持当前顶栏高度，不在 36 与 72 之间来回跳。
        if w<600. || l.search || self.chat.menu || l.overflow {
            self.sessions.compact=false;
            return
        }
        let mut width=118f32;
        let mut cache=std::mem::take(&mut self.sessions.measured);
        if cache.len()>128 { cache.clear(); }
        for &i in &l.slots {
            let text=self.tab_text(self.slot(i),180.);
            let key=format!("{}:{text}",self.fonts.metrics.body);
            let measured=*cache.entry(key).or_insert_with(||unsafe {
                let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                if self.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&self.fonts.single,100000.,40.)
                    .and_then(|layout|layout.GetMetrics(&mut m)).is_ok() { m.width.ceil() } else { 180. }
            });
            width=width.max((measured+48.).min(150.));
        }
        self.sessions.measured=cache;
        self.sessions.tab_width=width;
        let need=width*l.slots.len() as f32+54.+120.+100.+compact_extra(w)+if l.back { 34. } else { 0. };
        let margin=if self.sessions.compact { 0. } else { 20. };
        self.sessions.compact=w>=need.max(600.)+margin;
    }

    pub(super) fn header_layout(&self,w:f32)->Layout {
        let mut slots=(0..=self.sessions.others.len()).filter(|&i|i==self.sessions.active || if self.slot(i).relay.background() { self.sessions.previews.contains(&self.slot(i).key) } else { !self.slot(i).marks.archived }).collect::<Vec<_>>();
        slots.sort_by_key(|&i|!self.slot(i).marks.pinned);
        let len=slots.len();
        let overflow=(w-46.)<108.*len as f32;
        let available=(w-if overflow { 100. } else { 46. }).max(1.);
        let count=((available/108.).floor() as usize).clamp(1,len.max(1)).min(len);
        // 标签少时放宽单个标签，整行有空就多显示标题。
        let width=(available/count.max(1) as f32).min(match count { 0..=2=>280.,3=>220.,_=>180. });
        let first=self.sessions.first_tab.min(len-count);
        let tools=w-100.;
        let back=workspace::panes::has_back();
        let compact=self.sessions.compact && !self.sessions.search_open && !overflow && w>=600.;
        let extra=if self.sessions.search_open || w<520. { 0. } else if compact { compact_extra(w) } else { 94. };
        let permission=if compact { tools-extra-120. } else if back { 40. } else { 16. };
        let width=if compact { self.sessions.tab_width } else { width };
        let confirm=slots.iter().copied().find(|&i|self.confirming(self.slot(i).key));
        Layout { confirm,slots,first,count,width,overflow,add:if overflow { w-36. } else { 10.+width*count as f32 },
            back,permission,tools,compact,extra,search:self.sessions.search_open }
    }

    pub(super) fn header_hit(&self,w:f32,x:f32,y:f32)->Option<Hit> {
        use Hit::*;
        let layout=self.header_layout(w);
        let has=|hit|inside(layout.area(hit),x,y);
        if y<TOP && (!layout.compact || x<layout.add+30.) {
            if has(Add) { return Some(Add) }
            if layout.overflow { for hit in [Prev,Next] { if has(hit) { return Some(hit) } } }
            return layout.visible().find(|&i|has(Tab(i))).map(|i|{
                if has(Close(i)) && (layout.confirm==Some(i) || i==self.sessions.active || self.tab_hovered(&layout,i)) { Close(i) } else { Tab(i) }
            })
        }
        if layout.search {
            if has(Clear) { return Some(Clear) }
        } else {
            if layout.back && has(Back) { return Some(Back) }
            if self.permission_visible() && has(Permission) { return Some(Permission) }
        }
        [Changes,Search,More].into_iter().find(|&h|has(h))
    }

    /// 竖线只分隔两个都处于静止态的相邻标签，最后一个标签后和选中、悬停的标签旁不画。
    fn tab_separator(&self,l:&Layout,i:usize)->bool {
        let mut visible=l.visible();
        let Some(next)=visible.by_ref().skip_while(|&n|n!=i).nth(1) else { return false };
        next!=self.sessions.active && !self.tab_hovered(l,next)
    }

    fn tab_hovered(&self,l:&Layout,i:usize)->bool {
        self.motion.hovered().is_some_and(|r|r==l.tab(i) || r==l.close(i))
    }

    pub(super) fn reveal_tabs(&mut self,first_key:u64,last_key:u64) {
        let layout=self.header_layout(self.size.0 as f32/self.scale);
        let mut indices=layout.slots.iter().enumerate().filter_map(|(i,&n)|[first_key,last_key].contains(&self.slot(n).key).then_some(i));
        if let Some(first)=indices.next() {
            let last=indices.last().unwrap_or(first);
            self.sessions.first_tab=layout.first.min(first).max((last+1).saturating_sub(layout.count));
        }
    }

    pub(super) fn scroll_tabs(&mut self,w:f32,steps:isize) {
        self.sessions.confirm=None;
        let l=self.header_layout(w);
        self.sessions.first_tab=l.first.saturating_add_signed(steps).min(l.slots.len()-l.count);
        self.motion.hover(self.hwnd,None);
    }

    pub(super) fn place_header(&mut self,w:f32,dpi:u32)->Result<()> {
        self.fit_header(w);
        let l=self.header_layout(w);
        if self.sessions.visible_key!=self.chat.key || self.sessions.visible_count!=l.count {
            let active=l.slots.iter().position(|&n|n==self.sessions.active).unwrap_or(0);
            self.sessions.first_tab=l.first.min(active).max((active+1).saturating_sub(l.count));
            self.sessions.visible_key=self.chat.key;
            self.sessions.visible_count=l.count;
        }
        if !l.search { self.search.hide(); return Ok(()) }
        let t=self.sessions.search_start.map_or(1.,|at|(at.elapsed().as_secs_f32()/0.12).min(1.));
        let shift=if motion::enabled() && self.motion.progress()<1. { 48.*(1.-t).powi(3) } else { 0. };
        self.search.place(dpi,16.+shift,44.,(l.area(Hit::Clear)[0]-174.-shift).max(32.),21.)
    }

    pub(super) fn show_search(&mut self) {
        self.chat.meter.close();
        if self.chat.menu { self.browse(self.hwnd,None); }
        if !self.sessions.search_open {
            self.sessions.search_open=true;
            self.sessions.search_start=Some(Instant::now());
            self.motion.start(self.hwnd);
        }
        let _=self.place_header(self.size.0 as f32/self.scale,unsafe { GetDpiForWindow(self.hwnd) }.max(1));
        self.search.focus(true);
    }

    pub(super) fn hide_search(&mut self) {
        self.sessions.search_open=false;
        if let Some(r)=self.reading() { r.start_search(String::new()); }
        self.search.clear();
        self.search.hide();
        unsafe { let _=SetFocus(Some(self.hwnd)); }
    }

    pub(super) fn indicated_tab(&self,w:f32,hit:Hit)->Option<(usize,workspace::Change)> {
        let l=self.header_layout(w);
        let (i,state)=match hit {
            Hit::Prev=>self.hidden_status(&l.slots[..l.first])?,
            Hit::Next=>self.hidden_status(&l.slots[l.first+l.count..])?,
            Hit::Tab(i)=>{
                let c=self.slot(i);
                (i,c.display(self.slot_draft(c)))
            }
            _=>return None,
        };
        (state.priority()<=2).then_some((i,state))
    }

    fn hidden_status(&self,slots:&[usize])->Option<(usize,workspace::Change)> {
        slots.iter().map(|&i|{
            let c=self.slot(i);
            (i,c.display(self.slot_draft(c)))
        }).min_by_key(|(_,s)|s.priority()).filter(|(_,s)|s.priority()<5)
    }

    pub(super) fn draw_tabs(&self,p:&Paint,l:&Layout) {
        let f=p.fonts;
        for i in l.visible() {
            let c=self.slot(i);
            let active=i==self.sessions.active;
            let hover=self.tab_hovered(l,i);
            let [x,_,width,_]=l.tab(i);
            if active {
                p.fill(x,0.,width,TOP,PAL.bg);
                let slide=self.sessions.slide.filter(|_|motion::enabled()).map_or(0.,|(from,t)|{
                    (from-x)*(1.-(t.elapsed().as_secs_f32()/0.14).min(1.)).powi(3)
                });
                p.fill(x+slide,0.,width,2.,c.provider().tone());
            } else if hover { p.round(x,3.,width,30.,4.,PAL.hover); }
            else if self.tab_separator(l,i) { p.fill(x+width,10.,1.,16.,PAL.line); }
            let state=c.display(self.slot_draft(c));
            let color=status_dot(state,motion::enabled(),c.pulse);
            let mut radius=3.;
            let mut tone=if state.priority()<5 { color } else { c.provider().tone() };
            if motion::enabled() {
                if let Some((since,ask))=self.sessions.pulses.get(&c.key) {
                    let t=since.elapsed().as_secs_f32();
                    let (period,cycles)=if *ask { (0.8,3.) } else { (0.4,1.) };
                    let wave=((t/period).min(cycles)*std::f32::consts::PI).sin().powi(2);
                    radius+=1.4*wave;
                    tone=blend(color,PAL.accent,wave);
                }
                if self.sessions.skipped.contains(&c.key) && let Some(at)=self.sessions.skipped_at {
                    tone=blend(tone,PAL.neg,1.-at.elapsed().as_secs_f32()/0.16);
                }
            }
            if !active && state==workspace::Change::Session("有草稿") {
                p.round(x+7.,14.,8.,8.,4.,PAL.link);
                p.round(x+9.,16.,4.,4.,2.,if hover { PAL.hover } else { PAL.panel });
            } else { p.round(x+11.-radius,18.-radius,radius*2.,radius*2.,radius,tone); }
            let label=self.tab_text(c,width);
            let confirm=l.confirm==Some(i);
            let show=active || hover || confirm;
            let [a,b,c,d]=l.close(i);
            p.paragraph(rect(x+20.,2.,if show { a-x-22. } else { width-25. },32.),&label,&f.single,if active || hover { PAL.text } else { PAL.muted });
            if show {
                if confirm { p.round(a,b,c,d,4.,PAL.minus); }
                p.paragraph(rect(a,b,c,d),if confirm { crate::language::tr("关闭?","Close?") } else { "×" },&f.action,if confirm { PAL.neg } else { PAL.muted });
            }
        }
        let icon=|hit,text:&str,enabled| {
            let [x,y,w,h]=l.area(hit);
            if enabled && self.motion.hovered()==Some([x,y,w,h]) { p.round(x,y,w,h,4.,PAL.hover); }
            p.paragraph(rect(x,y,w,h),text,&f.action,if enabled { PAL.text } else { PAL.track });
        };
        if l.overflow {
            icon(Hit::Prev,"‹",l.first>0);
            icon(Hit::Next,"›",l.first+l.count<l.slots.len());
            for (hit,hidden) in [(Hit::Prev,&l.slots[..l.first]),(Hit::Next,&l.slots[l.first+l.count..])] {
                if let Some((_,state))=self.hidden_status(hidden) {
                    let [x,y,..]=l.area(hit);
                    p.round(x+17.,y+3.,6.,6.,3.,status_dot(state,false,0));
                }
            }
        }
        icon(Hit::Add,"＋",true);
    }

    pub(super) fn tab_tip(&self,p:&Paint,w:f32) {
        let Some(area)=self.motion.hovered() else { return };
        if area[1]>=TOP || self.commands_visible() { return }
        let l=self.header_layout(w);
        let i=if let Some(i)=l.visible().find(|&i|self.tab_hovered(&l,i)) { i }
            else if l.overflow && area==l.area(Hit::Prev) {
                let Some((i,_))=self.hidden_status(&l.slots[..l.first]) else { return }; i
            } else if l.overflow && area==l.area(Hit::Next) {
                let Some((i,_))=self.hidden_status(&l.slots[l.first+l.count..]) else { return }; i
            } else { return };
        let c=self.slot(i);
        if self.confirming(c.key) { return }
        let tip=if area==l.close(i) { crate::language::tr("关闭对话","Close chat").into() }
            else {
                let draft=self.slot_draft(c);
                let hint=if draft { crate::language::tr(" · 有未发文字或附件"," · Unsent text or attachments") } else { "" };
                format!("{} #{} · {}\n{}{hint}\n{}",c.agent(),c.number,c.mode(),c.display(draft).hint(),self.slot_title(c))
            };
        let width=(w-24.).min(410.);
        let x=area[0].min(w-width-10.);
        let wide=tip.encode_utf16().collect::<Vec<_>>();
        unsafe {
            let Ok(layout)=p.fonts.dw.CreateTextLayout(&wide,&p.fonts.body,width-20.,380.) else { return };
            let mut metrics=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_err() { return }
            p.bubble(x,self.header_height()+2.,width,metrics.height+16.,5.);
            p.layout(x+10.,self.header_height()+9.,&layout,PAL.text);
        }
    }
}
