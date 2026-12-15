//! 两行共用同一份布局，点击、悬停和绘制都用逻辑像素。
use super::*;

pub(super) type Area=[f32;4];
pub(super) const TOP:f32=36.;

fn status_dot(pending:bool,unread:bool,busy:bool,animated:bool,pulse:u128)->u32 {
    if pending || unread { PAL.accent }
    else if busy && animated { blend(PAL.track,PAL.link,0.72+0.28*(pulse as f32*0.26).sin()) }
    else if busy { PAL.link } else { PAL.track }
}

#[test]
fn only_running_tabs_pulse() {
    for (pending,unread,busy,animated) in [(true,false,true,true),(false,true,true,true),(false,false,false,true),(false,false,true,false)] {
        assert_eq!(status_dot(pending,unread,busy,animated,0),status_dot(pending,unread,busy,animated,6));
    }
    assert_ne!(status_dot(false,false,true,true,0),status_dot(false,false,true,true,6));
}
#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Hit { Tab(usize),Close(usize),Add,Prev,Next,Back,Permission,Changes,Search,Clear,More }

pub(super) fn inside([l,t,w,h]:Area,x:f32,y:f32)->bool { (l..l+w).contains(&x) && (t..t+h).contains(&y) }

pub(super) struct Layout {
    slots:Vec<usize>,
    confirm:Option<usize>,
    pub first:usize,
    pub count:usize,
    width:f32,
    pub overflow:bool,
    pub add:f32,
    pub back:bool,
    pub permission:f32,
    pub tools:f32,
    pub search:bool,
}

impl Layout {
    fn visible(&self)->impl Iterator<Item=usize>+'_ { self.slots[self.first..self.first+self.count].iter().copied() }
    pub fn tab(&self,i:usize)->Area {
        let col=self.slots.partition_point(|&n|n<i).saturating_sub(self.first);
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
            Back=>(6.,28.),Permission=>(self.permission,(self.tools-self.permission-14.).min(106.)),
            Changes=>(self.tools,28.),Search=>(self.tools+32.,28.),More=>(self.tools+64.,28.),
            Clear=>(self.tools-42.,26.),
        };
        [left,40.,width,28.]
    }
}

impl App {
    pub(super) fn header_layout(&self,w:f32)->Layout {
        let slots=(0..=self.sessions.others.len()).filter(|&i|i==self.sessions.active || if self.slot(i).relay.background() { self.sessions.previews.contains(&self.slot(i).key) } else { !self.slot(i).marks.archived }).collect::<Vec<_>>();
        let len=slots.len();
        let overflow=(w-46.)<108.*len as f32;
        let available=(w-if overflow { 100. } else { 46. }).max(1.);
        let count=((available/108.).floor() as usize).clamp(1,len.max(1)).min(len);
        let width=(available/count.max(1) as f32).min(180.);
        let first=self.sessions.first_tab.min(len-count);
        let tools=w-100.;
        let back=workspace::panes::has_back();
        let permission=if back { 40. } else { 16. };
        let confirm=slots.iter().copied().find(|&i|self.confirming(self.slot(i).key));
        Layout { confirm,slots,first,count,width,overflow,add:if overflow { w-36. } else { 10.+width*count as f32 },
            back,permission,tools,search:self.sessions.search_open }
    }

    pub(super) fn header_hit(&self,w:f32,x:f32,y:f32)->Option<Hit> {
        use Hit::*;
        let layout=self.header_layout(w);
        let has=|hit|inside(layout.area(hit),x,y);
        if y<TOP {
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

    fn tab_hovered(&self,l:&Layout,i:usize)->bool {
        self.motion.hovered().is_some_and(|r|r==l.tab(i) || r==l.close(i))
    }

    pub(super) fn scroll_tabs(&mut self,w:f32,steps:isize) {
        self.sessions.confirm=None;
        let l=self.header_layout(w);
        self.sessions.first_tab=l.first.saturating_add_signed(steps).min(l.slots.len()-l.count);
        self.motion.hover(self.hwnd,None);
    }

    pub(super) fn place_header(&mut self,w:f32,dpi:u32)->Result<()> {
        let l=self.header_layout(w);
        if self.sessions.visible_key!=self.chat.key || self.sessions.visible_count!=l.count {
            let active=l.slots.partition_point(|&n|n<self.sessions.active);
            self.sessions.first_tab=l.first.min(active).max((active+1).saturating_sub(l.count));
            self.sessions.visible_key=self.chat.key;
            self.sessions.visible_count=l.count;
        }
        if !l.search { self.search.hide(); return Ok(()) }
        let t=self.sessions.search_start.map_or(1.,|at|(at.elapsed().as_secs_f32()/0.12).min(1.));
        let shift=if motion::enabled() && self.motion.progress()<1. { 48.*(1.-t).powi(3) } else { 0. };
        self.search.place(dpi,16.+shift,44.,l.area(Hit::Clear)[0]-20.-shift,21.)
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
            else { p.fill(x+width,10.,1.,16.,PAL.line); }
            let pending=c.tasks.pending().is_some() || c.relay.needs_decision(c.key);
            let color=status_dot(pending,c.unread,c.busy || c.agents>0,motion::enabled(),c.pulse);
            let mut radius=3.;
            let mut tone=if pending || c.unread || c.busy || c.agents>0 { color } else { c.provider().tone() };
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
            p.round(x+11.-radius,18.-radius,radius*2.,radius*2.,radius,tone);
            let title=self.slot_title(c);
            let id=format!("{}{} #{}",if c.relay.background() { "↳ " } else { "" },c.agent(),c.number);
            let label=if !c.marks.name.is_empty() { format!("{} · {id}",c.marks.name) }
                else if title!=crate::language::tr("新对话","New chat") && width>=136. { format!("{id} · {title}") } else { id };
            let confirm=l.confirm==Some(i);
            let show=active || hover || confirm;
            let [a,b,c,d]=l.close(i);
            p.paragraph(rect(x+20.,2.,if show { a-x-22. } else { width-25. },32.),&label,&f.single,if active || hover { PAL.text } else { PAL.muted });
            if show {
                if confirm { p.round(a,b,c,d,4.,PAL.minus); }
                p.paragraph(rect(a,b,c,d),if confirm { "关闭?" } else { "×" },&f.action,if confirm { PAL.neg } else { PAL.muted });
            }
        }
        let icon=|hit,text:&str,enabled| {
            let [x,y,w,h]=l.area(hit);
            p.paragraph(rect(x,y,w,h),text,&f.action,if enabled { PAL.text } else { PAL.track });
        };
        if l.overflow {
            icon(Hit::Prev,"‹",l.first>0);
            icon(Hit::Next,"›",l.first+l.count<l.slots.len());
        }
        icon(Hit::Add,"＋",true);
    }

    pub(super) fn tab_tip(&self,p:&Paint,w:f32) {
        let Some(area)=self.motion.hovered() else { return };
        if area[1]>=TOP || self.commands_visible() { return }
        let l=self.header_layout(w);
        let Some(i)=l.visible().find(|&i|self.tab_hovered(&l,i)) else { return };
        let c=self.slot(i);
        if self.confirming(c.key) { return }
        let tip=if area==l.close(i) { crate::language::tr("关闭对话","Close chat").into() }
            else { format!("{} #{}    {}\n{}",c.agent(),c.number,c.mode(),self.slot_title(c)) };
        let width=(w-24.).min(410.);
        let x=area[0].min(w-width-10.);
        let wide=tip.encode_utf16().collect::<Vec<_>>();
        unsafe {
            let Ok(layout)=p.fonts.dw.CreateTextLayout(&wide,&p.fonts.body,width-20.,380.) else { return };
            let mut metrics=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_err() { return }
            p.round(x,HEADER+2.,width,metrics.height+16.,5.,PAL.edge);
            p.round(x+1.,HEADER+3.,width-2.,metrics.height+14.,4.,PAL.popup);
            p.layout(x+10.,HEADER+9.,&layout,PAL.text);
        }
    }
}
