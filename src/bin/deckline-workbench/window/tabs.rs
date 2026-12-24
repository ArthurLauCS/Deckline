//! 两行共用同一份布局，点击、悬停和绘制都用逻辑像素。
use super::*;

pub(super) type Area=[f32;4];
pub(super) const TOP:f32=36.;

/// 标签图标的动画定时器。
pub(super) const BEAT:usize=89;

/// 标签上模型图标的中心。
fn icon_at([x,..]:Area)->(f32,f32) { (x+15.,18.) }

#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Hit { Tab(usize),Close(usize),Add,Peer,Prev,Next,Back,View,Solo,Team,Swap,Fold,Search,Clear,More }

/// 「聊天 | CLI」的宽度。
const VIEW:f32=92.;
/// 「单人 | 团队」的宽度。
const MODE:f32=92.;
/// 只放一栏时，标签后面「另有 2 条」这个按钮连同间隔的宽度。
const PEER:f32=88.;

pub(super) fn inside([l,t,w,h]:Area,x:f32,y:f32)->bool { (l..l+w).contains(&x) && (t..t+h).contains(&y) }

pub(super) struct Layout {
    pub(super) slots:Vec<usize>,
    confirm:Option<usize>,
    pub first:usize,
    pub count:usize,
    width:f32,
    pub overflow:bool,
    pub add:f32,
    pub peer:bool,
    /// 「另有 N 条」的宽度，窄栏里只写数字。
    peer_width:f32,
    pub back:bool,
    pub view:f32,
    /// 「单人 | 团队」的左边界和宽度，队友栏和临时会话没有，宽度为 0。
    pub mode:[f32;2],
    /// 队友正在参加讨论，这个开关换成「各自 | 群聊」。
    pub talk:bool,
    /// 团队分栏里「换到右边」或「收起队友」的左边界和宽度，没有时宽度为 0。
    pub seat:[f32;2],
    /// 队友栏的标签行不能新建会话。
    pub member:bool,
    pub tools:f32,
    pub compact:bool,
    pub search:bool,
}

#[cfg(test)]
#[test]
fn tabs_leave_the_agent_name_to_the_icon() {
    let hwnd=create().unwrap();
    let mut a=App::new(hwnd).unwrap();
    a.switch(true);
    a.chat.number=3;
    assert_eq!((a.tab_text(&a.chat,false),a.tab_text(&a.chat,true)),("#3".into(),"Codex #3".into()));
    a.chat.saved_title="查接力为什么停住".into();
    let title=a.slot_title(&a.chat);
    assert_eq!((a.tab_text(&a.chat,false),a.tab_text(&a.chat,true)),(format!("#3 · {title}"),format!("Codex #3 · {title}")));
    a.chat.marks.pinned=true;
    a.chat.marks.name="接力".into();
    assert_eq!((a.tab_text(&a.chat,false),a.tab_text(&a.chat,true)),("★ 接力 · #3".into(),"★ 接力 · Codex #3".into()));
    drop(a);
    unsafe { DestroyWindow(hwnd).unwrap(); }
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
            Peer=>return [self.add+if self.member { 0. } else { 32. },6.,self.peer_width-8.,24.],
            Solo|Team=>return [self.mode[0]+if hit==Team { self.mode[1]*0.5 } else { 0. },if self.compact { 6. } else { 42. },self.mode[1]*0.5,24.],
            Swap|Fold=>return [self.seat[0],if self.compact { 6. } else { 42. },self.seat[1],24.],
            Prev=>return [self.add-54.,4.,25.,28.],Next=>return [self.add-28.,4.,25.,28.],
            Back=>(if self.compact { self.seat[0].min(self.view)-34. } else { 8. },28.),View=>return [self.view,if self.compact { 6. } else { 42. },VIEW,24.],
            Search=>(self.tools,28.),More=>(self.tools+32.,28.),
            Clear=>(self.tools-42.,26.),
        };
        [left,if self.compact { 6. } else { 42. },width,24.]
    }
}

impl App {
    pub(super) fn header_height(&self)->f32 { if self.sessions.compact { TOP } else { HEADER } }

    /// 标签上有模型图标，只写编号和标题。旁边没有图标的地方用 `named` 连模型名一起写。
    pub(super) fn tab_text(&self,c:&chat::Chat,named:bool)->String {
        let title=self.slot_title(c);
        let part=c.relay.part(c.key).filter(|_|c.relay.background());
        let id=format!("{}{}#{}",if c.relay.background() { "↳ " } else { "" },if named { format!("{} ",c.agent()) } else { String::new() },c.number);
        if let Some(part)=part && c.marks.name.is_empty() { return format!("{id} · {part}") }
        let label=if !c.marks.name.is_empty() { format!("{} · {id}",c.marks.name) }
            else if title!=crate::language::tr("新对话","New chat") { format!("{id} · {title}") } else { id };
        if c.marks.pinned { format!("★ {label}") } else { label }
    }

    fn fit_header(&mut self,w:f32) {
        let l=self.header_layout(w);
        let fits=w>=600. && !l.overflow && self.one_row(w,&l);
        if std::mem::replace(&mut self.sessions.fits,fits)!=fits && workspace::splitter::paired() { workspace::panes::redraw_peer(self.hwnd); }
        // 两栏并排时标题行一样高：两边都放得下才合成一行。查找和历史列表只在自己这栏临时占第二行。
        self.sessions.compact=fits && !l.search && !self.chat.menu && (!workspace::splitter::paired() || workspace::other_pane(self.hwnd,|a|a.sessions.fits)!=Some(false));
    }

    /// 标签和按钮能不能放进一行。已经是一行时多留一点余量才换回两行，不来回跳。
    fn one_row(&mut self,w:f32,l:&Layout)->bool {
        let mut width=118f32;
        let mut cache=std::mem::take(&mut self.sessions.measured);
        if cache.len()>128 { cache.clear(); }
        for &i in &l.slots {
            let text=self.tab_text(self.slot(i),false);
            let key=format!("{}:{text}",self.fonts.metrics.body);
            let measured=*cache.entry(key).or_insert_with(||unsafe {
                let mut m=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                if self.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&self.fonts.single,100000.,40.)
                    .and_then(|layout|layout.GetMetrics(&mut m)).is_ok() { m.width.ceil() } else { 180. }
            });
            width=width.max((measured+56.).min(150.));
        }
        self.sessions.measured=cache;
        self.sessions.tab_width=width;
        let need=width*l.slots.len() as f32+54.+VIEW+l.mode[1]+if l.mode[1]>0. { 8. } else { 0. }+28.+68.+if l.back { 34. } else { 0. }+if self.sessions.peer.is_some() { PEER } else { 0. }+if l.seat[1]>0. { l.seat[1]+8. } else { 0. };
        w>=need.max(600.)+if self.sessions.fits { 0. } else { 20. }
    }

    /// 这条会话在不在标签行上。队友栏只放这位主对话的队友，主对话栏只放用户自己开的会话。
    pub(super) fn on_strip(&self,i:usize)->bool {
        use workspace::columns::Role::*;
        let c=self.slot(i);
        match self.sessions.role {
            // 用户自己开的会话没能搬走时，标签照样留着，不会没了入口。
            Member=>self.sessions.team.contains(&c.key) || !c.relay.background() && !c.marks.archived && self.filled(c),
            _ if i==self.sessions.active=>true,
            Main if c.relay.background()=>false,
            _ if c.relay.background()=>self.sessions.previews.contains(&c.key),
            _=>!c.marks.archived,
        }
    }

    pub(super) fn header_layout(&self,w:f32)->Layout {
        let mut slots=(0..=self.sessions.others.len()).filter(|&i|self.on_strip(i)).collect::<Vec<_>>();
        slots.sort_by_key(|&i|!self.slot(i).marks.pinned);
        let len=slots.len();
        // 另一栏的入口先占好位置，标签再多也挤不掉它。
        let peer_width=if w<440. { 48. } else { PEER };
        let room=w-if self.sessions.peer.is_some() { peer_width } else { 0. };
        let overflow=(room-46.)<108.*len as f32;
        let available=(room-if overflow { 100. } else { 46. }).max(1.);
        let count=((available/108.).floor() as usize).clamp(1,len.max(1)).min(len);
        // 标签少时放宽单个标签，整行有空就多显示标题。
        let width=(available/count.max(1) as f32).min(match count { 0..=2=>280.,3=>220.,_=>180. });
        let first=self.sessions.first_tab.min(len-count);
        let tools=w-68.;
        // 返回上一棵工作树是整个窗口的事，只放在最左边一栏。
        let back=workspace::panes::has_back() && (!workspace::splitter::paired() || !workspace::columns::right(self.side));
        let compact=self.sessions.compact && !self.sessions.search_open && !overflow && w>=600.;
        let view=if compact { tools-VIEW-14. } else if back { 40. } else { 16. };
        let width=if compact { self.sessions.tab_width } else { width };
        // 团队分栏展开时，主对话能换边，队友栏能收起。只放一栏时两边都用「队友 / 主对话」来回切。
        let member=self.sessions.role==workspace::columns::Role::Member;
        let span=if self.sessions.role==workspace::columns::Role::Plain || self.sessions.search_open || self.sessions.peer.is_some() { 0. } else { 28. };
        // 队友听队长的，没有自己的单人和团队。
        let faces=self.view_switch() && !self.board();
        let talk=self.chat.relay.in_talk(self.chat.key);
        let mode=if faces && !self.sessions.search_open && (talk || !member && !self.chat.relay.background()) { MODE } else { 0. };
        let next=if faces { view+VIEW+8. } else { view-6. };
        let mode=[if compact { view-mode-8. } else { next },mode];
        let next=if mode[1]>0. { mode[0]+MODE+8. } else { next };
        let span=if compact || next+span<=tools-4. { span } else { 0. };
        let seat=[if compact { if mode[1]>0. { mode[0]-span-8. } else { view-span-8. } } else { next },span];
        let confirm=slots.iter().copied().find(|&i|self.confirming(self.slot(i).key));
        let add=if overflow { room-36. } else { 10.+width*count as f32 }.max(if member && count==0 { 64. } else { 0. });
        let peer=self.sessions.peer.is_some() && (!compact || add+32.+PEER<=seat[0]+8.-if back { 34. } else { 0. });
        Layout { confirm,slots,first,count,width,overflow,add,peer,peer_width,back,view,mode,talk,seat,member,tools,compact,search:self.sessions.search_open }
    }

    pub(super) fn header_hit(&self,w:f32,x:f32,y:f32)->Option<Hit> {
        use Hit::*;
        let layout=self.header_layout(w);
        let has=|hit|inside(layout.area(hit),x,y);
        if layout.peer && has(Peer) { return Some(Peer) }
        if y<TOP && (!layout.compact || x<layout.add+30.) {
            if !layout.member && has(Add) { return Some(Add) }
            if layout.overflow { for hit in [Prev,Next] { if has(hit) { return Some(hit) } } }
            return layout.visible().find(|&i|has(Tab(i))).map(|i|{
                if has(Close(i)) && (layout.confirm==Some(i) || i==self.sessions.active || self.tab_hovered(&layout,i)) { Close(i) } else { Tab(i) }
            })
        }
        if layout.search {
            if has(Clear) { return Some(Clear) }
        } else {
            if layout.back && has(Back) { return Some(Back) }
            if self.view_switch() && !self.board() && has(View) { return Some(View) }
            if layout.mode[1]>0. && let Some(hit)=[Solo,Team].into_iter().find(|&h|has(h)) { return Some(hit) }
            if layout.seat[1]>0. && has(Swap) { return Some(if layout.member { Fold } else { Swap }) }
        }
        if self.board() { return None }
        [Search,More].into_iter().find(|&h|has(h))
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
        self.sessions.peer=workspace::panes::other_chats(self.hwnd);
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
        self.search.place(dpi,16.+shift,44.,(super::search_area(w).0-20.-shift).max(32.),21.)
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
        if let Some(t)=&mut self.chat.terminal { t.find("",0); }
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

    /// 正文的接收节拍已经在带着整个标签行重画。
    fn strip_follows_chat(&self)->bool { self.chat.active && self.chat.ticking() && workspace::shown(self.hwnd) }

    /// 图标换到下一格。只重画在动的那几个图标，窗口在后台但看得见时也照常动。
    pub(super) fn beat(&mut self) {
        let Some(drawn)=self.sessions.beat.get() else { return };
        // 看不见时一秒看一眼就够，露出来再恢复快的。
        if !workspace::in_sight(self.hwnd) { unsafe { SetTimer(Some(self.hwnd),BEAT,1000,None); } return }
        if drawn==working::clock() || self.strip_follows_chat() { return }
        if drawn.abs_diff(working::clock())>3 { unsafe { SetTimer(Some(self.hwnd),BEAT,33,None); } }
        let l=self.header_layout(self.size.0 as f32/self.scale);
        let mut moving=false;
        for i in l.visible() {
            let c=self.slot(i);
            if c.display(self.slot_draft(c))!=workspace::Change::Running { continue }
            let (x,y)=icon_at(l.tab(i));
            let half=agent_icon::SPAN*0.5;
            let px=|n:f32|(n*self.scale) as i32;
            let area=RECT { left:px(x-half)-1,top:px(y-half)-1,right:px(x+half)+2,bottom:px(y+half)+2 };
            unsafe { let _=InvalidateRect(Some(self.hwnd),Some(&area),false); }
            moving=true;
        }
        if moving { self.pulse.mark(); } else { self.keep_beat(None); }
    }

    /// 记下图标画到了哪一格，有图标在动才留着定时器。
    fn keep_beat(&self,beat:Option<u64>) {
        unsafe {
            match (self.sessions.beat.replace(beat),beat) {
                (None,Some(_))=>{ SetTimer(Some(self.hwnd),BEAT,33,None); }
                (Some(_),None)=>{ let _=KillTimer(Some(self.hwnd),BEAT); }
                _=>{}
            }
        }
    }

    pub(super) fn draw_tabs(&self,p:&Paint,l:&Layout) {
        let f=p.fonts;
        let beat=motion::enabled().then(working::clock);
        let mut moving=false;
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
            let mut look=agent_icon::Look::of(state,beat);
            if beat.is_some() {
                if let Some((since,ask))=self.sessions.pulses.get(&c.key) {
                    let (period,cycles)=if *ask { (0.8,3.) } else { (0.4,1.) };
                    look=look.bounce(((since.elapsed().as_secs_f32()/period).min(cycles)*std::f32::consts::PI).sin().powi(2));
                }
                // 批量关闭时没关掉的标签闪一下红底。
                if self.sessions.skipped.contains(&c.key) && let Some(at)=self.sessions.skipped_at {
                    p.veil(x,3.,width,30.,4.,PAL.neg,0.4*(1.-at.elapsed().as_secs_f32()/0.16));
                }
            }
            moving|=look.moving();
            let (cx,cy)=icon_at(l.tab(i));
            agent_icon::draw(p,c.provider(),look,cx,cy,self.scale);
            let label=self.tab_text(c,false);
            let confirm=l.confirm==Some(i);
            let show=active || hover || confirm;
            let [a,b,c,d]=l.close(i);
            p.paragraph(rect(x+28.,2.,if show { a-x-30. } else { width-33. },32.),&label,&f.single,if active || hover { PAL.text } else { PAL.muted });
            if show {
                if confirm { p.round(a,b,c,d,4.,PAL.minus); }
                p.paragraph(rect(a,b,c,d),if confirm { crate::language::tr("关闭?","Close?") } else { "×" },&f.action,if confirm { PAL.neg } else { PAL.muted });
            }
        }
        self.keep_beat(beat.filter(|_|moving));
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
                    p.round(x+17.,y+3.,6.,6.,3.,state.label().1);
                }
            }
        }
        if l.member { if l.count==0 { p.line(16.,7.,48.,crate::language::tr("队友","Team"),&f.single_bold,PAL.muted); } } else { icon(Hit::Add,"＋",true); }
        if l.peer && let Some((n,state))=self.sessions.peer {
            let [x,y,w,h]=l.area(Hit::Peer);
            if self.motion.hovered()==Some([x,y,w,h]) { p.round(x,y,w,h,4.,PAL.hover); }
            if state.priority()<5 { p.round(x+4.,y+9.,6.,6.,3.,state.label().1); }
            p.paragraph(rect(x+8.,y,w-8.,h),&self.peer_text(n,l.peer_width<PEER),&f.caption,PAL.muted);
        }
    }

    /// 只放一栏时，标签后面那个按钮上的字。
    fn peer_text(&self,n:usize,short:bool)->String {
        use crate::language::tr;
        use workspace::columns::Role::*;
        match self.sessions.role {
            Main if short=>format!("{n} ›"),
            Member if short=>"‹".into(),
            Plain if short=>format!("+{n}"),
            Main if n==0=>format!("{} ›",tr("队友","Team")),
            Main=>format!("{} {n} ›",tr("队友","Team")),
            Member=>format!("‹ {}",tr("主对话","Lead")),
            Plain if crate::language::is_en()=>format!("{n} more"),
            Plain=>format!("另有 {n} 条"),
        }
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
                format!("{}\n{} #{} · {}",self.slot_title(c),c.agent(),c.number,c.display(draft).hint())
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
