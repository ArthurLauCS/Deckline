use super::*;
pub(super) mod icons;


pub(super) const COLORS:[(u32,&str);10]=[
    (0x87c8ed,"天蓝"),(0xa8d489,"草绿"),(0xe9a0af,"粉红"),(0xe7be75,"琥珀"),(0xbbacf6,"浅紫"),
    (0x7cd7c7,"青绿"),(0xe7a880,"橙色"),(0x99b8fa,"靛蓝"),(0xe597d3,"紫红"),(0xb8cc7f,"黄绿")
];

pub(super) fn project_tone(id:&str,custom:Option<&usize>) -> u32 {
    let hash=id.bytes().fold(0u32,|n,v|n.wrapping_mul(16777619)^v as u32);
    shown_tone(COLORS[custom.copied().unwrap_or(hash as usize%COLORS.len())].0)
}

/// 暖纸主题把项目色压深到正文可读的程度。菜单样本与侧栏实际颜色同源。
pub(super) fn shown_tone(tone:u32)->u32 {
    if PAL.light { blend(tone,PAL.text,0.63) } else { tone }
}

fn monogram(name:&str) -> String {
    let mut letters=name.chars().filter(|c|c.is_alphanumeric());
    let first=letters.next().unwrap_or('#');
    if !first.is_ascii() { return first.to_string() }
    let second=letters.clone().find(|c|c.is_ascii_uppercase()).or_else(||letters.next()).filter(char::is_ascii);
    std::iter::once(first).chain(second).map(|c|c.to_ascii_uppercase()).collect()
}

/// 项目名与右侧计数之间的最小留白。
pub(super) const NAME_GAP:f32=6.;

/// 计数列内：状态标记中心、数字左缘、整列占用的左缘。运行列的转圈半径 7.5，比圆点宽，数字随之右移。
pub(super) fn count_slot(x:f32,spinner:bool)->[f32;3] {
    if spinner { [x+5.,x+12.,x-3.] } else { [x+3.,x+6.,x-1.] }
}

/// 选中行底色。暖纸主题用最亮的卡面并另画强调描边，选中项不会比未选更暗。
pub(super) fn chosen_fill(dark:u32)->u32 { if PAL.light { PAL.surface } else { dark } }

pub(super) fn menu_ink(hot:bool)->u32 { if hot { PAL.text } else if PAL.light { PAL.muted } else { PAL.track } }

pub(super) fn stamp_width(stamp:&str,size:f32)->f32 { (super::library::span(stamp,size).ceil()+4.).max(66.) }

/// 画一行卡片；选中时在暖纸主题下补 1px 强调描边。
fn card(p:&Paint,x:f32,y:f32,w:f32,h:f32,r:f32,fill:u32,chosen:bool) {
    if chosen && PAL.light {
        p.round(x,y,w,h,r,PAL.accent_line);
        p.round(x+1.,y+1.,w-2.,h-2.,r-1.,fill);
    } else { p.round(x,y,w,h,r,fill); }
}

fn tinted(rgb:u32) -> u32 {
    blend(PAL.panel,rgb,if PAL.light { 0.10 } else { 0.25 })
}

fn button(p:&Paint,x:f32,y:f32,width:f32,label:&str,accent:bool) {
    p.round(x,y,width,29.,5.,if accent { PAL.accent_soft } else { PAL.surface });
    p.paragraph(rect(x,y,width,29.),label,&p.fonts.caption,if accent { PAL.accent } else { PAL.muted });
}

/// 收起窄边条上第 i 项（待办、未读、运行）的顶边。绘制、悬停与点击共用。
pub(super) fn rail_item(i:usize)->f32 { 100.+i as f32*46. }

/// 进度按钮的提示点：异常红优先，其次待确认金、未读绿。
pub(super) fn progress_dot(issues:usize,asks:usize,unread:usize)->Option<u32> {
    if issues>0 { Some(PAL.neg) } else if asks>0 { Some(PAL.gold) } else if unread>0 { Some(PAL.pos) } else { None }
}

pub(super) fn scrollbar(p:&Paint,right:f32,y:f32,unit:f32,top:usize,cap:usize,count:usize) {
    if count<=cap { return }
    let span=cap as f32*unit;
    let height=(span*cap as f32/count as f32).max(12.);
    p.round(right-5.,y+(span-height)*top as f32/(count-cap) as f32,2.5,height,1.25,PAL.track);
}

impl Sidebar {
    pub(super) fn draw(&mut self) -> Result<()> {
        let mut r=RECT::default();
        unsafe { GetClientRect(self.hwnd,&mut r)?; }
        if r.right<1 || r.bottom<1 { return Ok(()) }
        self.update_animation();
        let size=(r.right as u32,r.bottom as u32);
        let dpi=unsafe { GetDpiForWindow(self.hwnd) };
        self.scale=dpi as f32/96.;
        let resized=self.size!=size;
        if resized {
            if self.size==(1,1) { self.top=0; self.tree_top=0; }
            self.shift.clear();
            self.gfx.resize(&self.surface.swap,size.0,size.1)?;
            self.size=size;
        }
        if self.expanded() && self.naming.is_some() {
            self.search.hide();
            let [x,width,..]=self.rename_bar();
            self.rename.place(dpi,x,55.,width,21.)?;
        } else if self.expanded() {
            self.rename.hide();
            self.search.place(dpi,58.,55.,self.project_width()-78.,21.)?;
        } else { self.search.hide(); self.rename.hide(); }
        if resized { self.keep_visible(); }
        self.top=self.top.min(self.shelf.rows.len().saturating_sub(self.capacity()));
        if self.tab()==Tab::Trees { self.tree_top=self.tree_top.min(self.found.1.len().saturating_sub(self.tree_capacity())); }
        let mut items=Vec::new();
        let cap=self.item_capacity();
        let count=match self.tab() {
            _ if !self.expanded()=>0,
            Tab::Trees=>0,
            Tab::Inbox|Tab::Chats=>{
                let rows=if self.tab()==Tab::Chats {
                    let rows=self.chats();
                    // 预览期间会话可能收到回复或新请求，跟着同一会话更新，不能跟着行号移动。
                    if let Some(old)=&self.feed.peek {
                        self.feed.peek=rows.iter().find(|r|r.target.session==old.target.session).cloned();
                    }
                    rows
                } else { self.items(true) };
                let n=rows.len();
                self.feed.top=self.feed.top.min(n.saturating_sub(cap));
                items.extend(rows.into_iter().skip(self.feed.top).take(cap));
                n
            }
            Tab::Log=>{
                if self.feed.paused.is_none() && self.expanded() { self.feed.unseen=0; }
                let n=self.feed.history().len();
                self.feed.top=self.feed.top.min(n.saturating_sub(cap));
                items.extend(self.feed.history().iter().skip(self.feed.top).take(cap).cloned());
                n
            }
        };
        self.feed.shown=items;
        self.input_position(dpi)?;
        let (projects,trees)=&self.found;
        self.gfx.bind(&self.surface.swap,dpi as f32)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.panel))); }
        let p=Paint { gfx:&self.gfx,fonts:&self.fonts,press:self.motion.depth() };
        let h=r.bottom as f32/self.scale;
        if self.expanded() {
            let mut shortcuts=HashMap::new();
            let total=self.content(&p,h,projects,trees,&mut shortcuts);
            self.feed.shortcuts=shortcuts;
            let y=self.tab_y()+5.;
            let log=crate::language::tr("动态","Log");
            let pending=match total { 0=>crate::language::tr("待处理","Inbox").into(),1..=99=>format!("{} {total}",crate::language::tr("待办","Ask")),_=>crate::language::tr("待办 99+","99+").into() };
            let chats=if self.tab()==Tab::Chats && count>0 && count<100 { format!("{} {count}",crate::language::tr("会话","Chat")) } else { crate::language::tr("会话","Chats").into() };
            for (x,width,tab) in self.tabs() {
                let label=match tab { Tab::Trees=>crate::language::tr("工作树","Trees"),Tab::Inbox=>&pending,Tab::Chats=>&chats,Tab::Log=>log };
                button(&p,x,y,width,label,self.tab()==tab);
                if tab==Tab::Log && self.feed.unseen>0 { p.round(x+width-9.,y+5.,4.,4.,2.,PAL.muted); }
            }
            if self.tab()!=Tab::Trees { self.feed_rows(&p,&self.feed.shown,count); }
            let transition=self.motion.page_offset();
            if transition>0. {
                p.veil(self.list_left(),y+30.,self.list_width(),h-y-30.-if self.overview() { 0. } else { BOTTOM },0.,PAL.panel,transition*0.72);
            }
            let layout=self.layout();
            self.heat.draw(&p,layout.heatmap,self.project_width(),layout.footer-layout.heatmap);
            if self.docked() {
                let list=std::mem::take(&mut self.monitor);
                self.monitor=monitor::dock(self,&p,self.list_left()+self.list_width(),h,list);
            }
            let pw=self.project_width();
            if !self.overview() {
                let y=self.project_end();
                p.fill(10.,y,pw-20.,1.,PAL.line);
                p.fill(pw*0.5-17.,y-1.,34.,3.,if splitter::active(splitter::Handle::Projects) { PAL.muted } else { PAL.track });
            }
            if self.overview() || !self.detached() && !self.narrow {
                p.fill(pw-3.,h*0.5-18.,2.,36.,if splitter::active(splitter::Handle::Sidebar) { PAL.muted } else { PAL.track });
            }
        }
        else {
            let counts=DESKS.with_borrow(|ds|ds.iter().flat_map(|d|&d.apps).filter_map(|cell|cell.try_borrow().ok().map(|a|activity(&a)))
                .fold([0;3],|s,n|[s[0]+n[0],s[1]+n[1],s[2]+n[2]]));
            p.fill(0.,0.,RAIL,2.,PAL.muted);
            p.paragraph(rect(0.,6.,RAIL,34.),"››",&self.fonts.action,PAL.muted);
            for (i,s) in (if crate::language::is_en(){["Proj",""]}else{["项","目"]}).iter().enumerate() { p.paragraph(rect(0.,46.+i as f32*20.,RAIL,20.),s,&self.fonts.action,PAL.text); }
            for (i,s) in (if crate::language::is_en(){["Use",""]}else{["额","度"]}).iter().enumerate() { p.paragraph(rect(0.,h-54.+i as f32*20.,RAIL,20.),s,&self.fonts.action,PAL.link); }
            for (i,label) in (if crate::language::is_en(){["Ask","New","Run"]}else{["待办","未读","运行"]}).iter().enumerate() {
                let y=rail_item(i);
                if y+42.>h-56. { break }
                // 状态用左缘 3px 色条表示，不压在文字上。
                if i==0 && counts[i]>0 { p.round(1.,y,RAIL-2.,41.,5.,blend(PAL.panel,PAL.gold,0.2)); }
                if counts[i]>0 { p.round(0.,y+4.,3.,34.,1.5,[PAL.gold,PAL.pos,PAL.link][i]); }
                if i==2 && counts[i]>0 { self.runner(&p,5.,y+41.,RAIL-9.); }
                p.paragraph(rect(0.,y,RAIL,19.),label,&self.fonts.caption,PAL.muted);
                p.paragraph(rect(0.,y+18.,RAIL,22.),&counts[i].to_string(),&self.fonts.action,if counts[i]==0 { PAL.muted } else { [PAL.gold,PAL.pos,PAL.link][i] });
            }
        }
        self.motion.paint_hover(&p);
        p.fill(r.right as f32/self.scale-1.,0.,1.,h,PAL.line);
        if screens::dock::locked() {
            for x in [0.,r.right as f32/self.scale-3.] { p.round(x,h*0.5-22.,3.,44.,1.5,PAL.edge); }
        }
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }

    fn content(&self,p:&Paint,h:f32,projects:&[usize],trees:&[(usize,usize)],shortcuts:&mut HashMap<usize,Target>) -> usize {
        let f=&self.fonts;
        let pw=self.project_width();
        let dx=pw-WIDTH;
        if self.overview() { p.fill(pw-1.,0.,1.,h,PAL.line); }
        p.paragraph(rect(10.,9.,dx+85.,29.),crate::language::tr("项目","Projects"),&f.project,PAL.text);
        for (x,width,label,_) in self.header() { button(p,x,9.,width,label,false); }
        p.field(10.,48.,pw-20.,35.,unsafe { GetFocus()==self.search.hwnd || GetFocus()==self.rename.hwnd });
        if self.naming.is_some() {
            let [input,_,ok,ok_w,cancel,cancel_w]=self.rename_bar();
            p.line(17.,55.,input-21.,if matches!(self.naming,Some(Key::Project(_))) { crate::language::tr("简称","Alias") } else { crate::language::tr("分组名","Group") },&f.single,PAL.muted);
            p.paragraph(rect(ok,51.,ok_w,29.),crate::language::tr("确定","OK"),&f.action,PAL.link);
            p.paragraph(rect(cancel,51.,cancel_w,29.),crate::language::tr("取消","Cancel"),&f.caption,PAL.muted);
        } else { p.line(20.,55.,36.,crate::language::tr("搜索","Find"),&f.single,PAL.muted); }
        let (columns,step)=self.columns();
        p.line(13.,93.,60.,&format!("{} {}",crate::language::tr("项目","Proj"),projects.len()),&f.single_bold,PAL.text);
        if self.query.is_empty() && self.shelf.deck.groups().next().is_some() {
            let fold=self.shelf.deck.groups().any(|g|!g.folded);
            p.paragraph(rect(74.,92.,columns-76.,24.),if fold { crate::language::tr("收起","Fold") } else { crate::language::tr("展开","Open") },&f.caption,PAL.muted);
        }
        for (i,s) in [crate::language::tr("待办","Ask"),crate::language::tr("未读","New"),crate::language::tr("运行","Run")].iter().enumerate() { p.paragraph(rect(columns+i as f32*step,92.,step,24.),s,&f.caption,PAL.muted); }
        let active=self.tree_index.get(&key(&self.selected)).copied();
        let mut stats=HashMap::new();
        let mut sessions=HashMap::new();
        let mut summaries=HashMap::new();
        let (mut issues,mut asks,mut unread,mut running)=(0,0,0,0);
        DESKS.with_borrow(|ds|for desk in ds {
            let mut n=[0usize;3];
            let mut opened=0;
            let mut first=None;
            for cell in &desk.apps {
                if let Ok(a)=cell.try_borrow() {
                    for (value,count) in n.iter_mut().zip(activity(&a)) { *value+=count; }
                    for c in std::iter::once(&a.chat).chain(&a.sessions.others) {
                        if self.tab()==Tab::Trees && a.listed(c) && a.filled(c) { opened+=1; }
                        let state=c.display(a.slot_draft(c));
                        let rank=state.priority();
                        if rank==1 { issues+=1; }
                        if rank>=5 { continue }
                        if first.as_ref().is_none_or(|(r,_,_,_)|rank<*r) {
                            let target=Target::display(a.hwnd,c,state);
                            let side=owner(target.pane).map_or(a.side,|(_,i)|i);
                            first=Some((rank,side,state,target));
                        }
                    }
                }
            }
            asks+=n[0];
            unread+=n[1];
            running+=n[2];
            if let Some(&index)=self.tree_index.get(&key(&desk.dir)) {
                if opened>0 { sessions.insert(index,opened); }
                if let Some(info)=first { summaries.insert(index,info); }
                stats.insert(index,n);
            }
        });

        let total=issues+asks+unread;
        let counts=|i,j|stats.get(&(i,j)).copied().unwrap_or_default();
        let mut project_counts=HashMap::new();
        for (&(i,_),counts) in &stats {
            let sum=project_counts.entry(i).or_insert([0usize;3]);
            for (v,n) in sum.iter_mut().zip(counts) { *v+=n; }
        }
        let height=self.row_height();
        let rows=&self.shelf.rows;
        let landing=self.gesture.as_ref().and_then(|g|g.landing.as_ref());
        let mut hovered=None;
        let t=self.motion.ease();
        let progress=self.motion.progress();
        let mut ghost=None;
        unsafe { p.gfx.dc.PushAxisAlignedClip(&rect(0.,TOP,pw,self.project_end()-TOP),D2D1_ANTIALIAS_MODE_ALIASED); }
        // 落下的项目最后画，经过其他行时保持可见。
        let front=self.shift.iter().position(|s|s.release.is_some());
        for slot in (0..self.capacity()).filter(|&i|Some(i)!=front).chain(front) {
            let r=self.row_index(slot);
            let Some(&row)=rows.get(r) else { continue };
            let shift=self.shift.get(slot);
            let end_y=TOP+slot as f32*height;
            let settle=progress*progress*(3.-2.*progress);
            let mut y=end_y+shift.map_or(0.,|s|s.offset)*height*(1.-t);
            if let Some((gx,gy))=shift.and_then(|s|s.release) {
                let (x0,y0,_)=self.ghost_position(gx,gy);
                let amount=1.-settle;
                y=end_y+(y0-end_y)*amount;
                let dx=(x0-10.)*amount;
                unsafe { p.gfx.dc.SetTransform(&windows_numerics::Matrix3x2::translation(dx,0.)); }
                p.veil(7.,y+3.,pw-15.,height,7.,0,0.42*amount);
            }
            let dragging=self.gesture.as_ref().filter(|g|g.dragging && g.source==self.shelf.identity(row));
            let hot=self.hover==Some(r);
            let mut selected=false;
            let mut values=[0usize;3];
            let mut collect=|i:usize| {
                selected|=active.is_some_and(|(p,_)|p==i);
                if let Some(total)=project_counts.get(&i) {
                    for (v,n) in values.iter_mut().zip(total) { *v+=n; }
                }
            };
            let mut indent=0.;
            let mut pinned=false;
            let mut group=None;
            let (title,tone)=match row {
                Row::Group(n)=>{
                    let g=self.shelf.group(n);
                    let mut members=0;
                    for id in &g.members {
                        if let Some(&i)=self.shelf.by_id.get(id) { collect(i); members+=1; }
                    }
                    group=Some((g.folded,members));
                    selected&=g.folded;
                    (shelf::group_label(&g.name),[PAL.accent,PAL.pos,PAL.gold,PAL.link][g.color as usize])
                }
                Row::Project(i)=>{
                    collect(i);
                    let project=&self.list[i];
                    let id=&self.shelf.ids[i];
                    if self.query.is_empty() && self.shelf.deck.group_of(id).is_some() { indent=14.; }
                    pinned=self.shelf.pins.contains(id);
                    let info=(0..project.trees.len()).filter_map(|j|summaries.get(&(i,j))).min_by_key(|s|s.0);
                    if let Some((_,_,_,target))=info { shortcuts.insert(i,*target); }
                    if hot {
                        hovered=Some(if let Some((_,side,state,_))=info {
                            let text=state.hint();
                            format!("{}{text}",screens::seat(*side," · "))
                        } else { format!("{} · {} {}",project.title,project.trees.len(),crate::language::tr("个工作区","workspaces")) });
                    }
                    (self.project_name(i),project_tone(id,self.shelf.colors.get(id)))
                }
            };
            let target=landing.filter(|(index,_)|*index==r).map(|(_,to)|to);
            let merge=matches!(target,Some(DropTo::Merge(_)|DropTo::Into { anchor:None,.. }));
            let base=if selected { chosen_fill(PAL.accent_soft) } else if group.is_some() { PAL.surface } else { PAL.panel };
            let mut bg=if merge { blend(base,PAL.muted,0.12+0.13*t) } else if hot { blend(base,PAL.hover,t) } else { base };
            if values[0]>0 && !merge { bg=blend(bg,PAL.gold,if selected { 0.16 } else { 0.12 }); }
            if self.pulse==Some(r) { bg=blend(bg,tone,0.32*(1.-progress)); }
            card(p,8.,y+1.,pw-17.,height-2.,6.,bg,selected);
            if values[1]>0 { self.marquee(p,8.,y+1.,pw-17.,height-2.); }
            if values[2]>0 { self.runner(p,18.,y+height-5.,pw-37.); }
            if selected || hot || merge {
                let length=if hot && !selected { (height-14.)*t } else { height-14. };
                p.round(8.,y+(height-length)/2.,3.,length,2.,if selected || merge { PAL.accent } else { tone });
            }
            if values[0]>0 { p.round(8.,y+5.,3.,height-10.,1.5,PAL.gold); }
            let center=y+height*0.5;
            let icon_id=match row { Row::Group(n)=>&self.shelf.group(n).id,Row::Project(i)=>&self.shelf.ids[i] };
            let icon=self.shelf.icons.get(icon_id);
            let draw_icon=|x|icon.is_some_and(|name|icons::draw(p,name,tone,x,center,self.scale));
            let name_x=if let Some((folded,n))=group {
                let open=if shift.is_some_and(|s|s.rotate) { t } else { 1. };
                p.chevron(24.,center,if folded { 1.-open } else { open },tone);
                let x=if values==[0;3] { pw-67. } else { columns-30. };
                p.line(x,center-10.,29.,&n.to_string(),&f.single,PAL.muted);
                if draw_icon(34.) { 62. } else { 39. }
            } else {
                if indent>0. { p.fill(23.,y,1.,height,PAL.line); }
                let x=16.+indent;
                if !draw_icon(x) {
                    let initials=monogram(title);
                    p.round(x,center-12.,25.,24.,6.,tinted(tone));
                    p.paragraph(rect(x,center-12.,25.,24.),&initials,&f.action,tone);
                }
                x+33.
            };
            let mut end=pw-37.;
            for (j,c) in [PAL.gold,PAL.pos,PAL.link].into_iter().enumerate() {
                if values[j]==0 { continue }
                let x=columns+j as f32*step+(step-30.)*0.5;
                let [mark,number,left]=count_slot(x,j==2);
                end=end.min(left-NAME_GAP);
                if j==0 {
                    p.round(x-1.,center-11.,32.,22.,5.,PAL.gold);
                    let n=if values[j]>99 { "99+".into() } else { format!("! {}",values[j]) };
                    p.paragraph(rect(x-1.,center-11.,32.,22.),&n,&f.action,PAL.bg);
                    continue
                }
                if j==2 { self.spinner(p,mark,center); }
                else { p.round(mark-2.,center-2.,4.,4.,2.,c); }
                p.paragraph(rect(number,center-10.,x+31.-number,20.),&values[j].to_string(),&f.caption,c);
            }
            if group.is_some() { end=end.min(if values==[0;3] { pw-70. } else { columns-33. }); }
            if pinned {
                p.line(end-15.,center-10.,16.,"★",&f.single,PAL.gold);
                end-=16.;
            }
            let slide=if shift.is_some_and(|s|s.appear) { 14.*(1.-t) } else { 0. };
            p.label(name_x+slide,center-11.,end-name_x-slide,title,&f.project,if selected { PAL.text } else if group.is_some() { tone } else { PAL.text });
            if selected || hot || group.is_some() { p.label(pw-31.,center-12.,24.,"⋯",&f.caption,menu_ink(hot)); }
            if shift.is_some_and(|s|s.appear) { p.veil(8.,y+1.,pw-17.,height-2.,6.,PAL.panel,1.-t); }
            if let Some(g)=dragging {
                p.veil(8.,y+1.,pw-17.,height-2.,6.,PAL.panel,0.62);
                ghost=Some((g.cursor,title,tone));
            }
            if let Some(to)=target {
                if merge {
                    let label=if group.is_some() { crate::language::tr("放入此组","Move here") } else { crate::language::tr("合并成组","Group") };
                    let x=pw-93.+8.*(1.-t);
                    p.round(x-4.,center-14.,80.,28.,6.,bg);
                    p.round(x,center-12.,70.,24.,5.,PAL.muted);
                    p.paragraph(rect(x,center-12.,70.,24.),label,&f.action,PAL.panel);
                } else {
                    let after=matches!(to,DropTo::Root { after:true,.. }|DropTo::Into { anchor:Some((_,true)),.. });
                    p.fill(9.+indent,if after { y+height-2. } else { y },pw-19.-indent,2.,PAL.muted);
                }
            }
            if Some(slot)==front {
                unsafe { p.gfx.dc.SetTransform(&windows_numerics::Matrix3x2::identity()); }
            }
        }
        if let Some(((x,y),title,tone))=ghost && x>=0. && x<pw && y>=TOP && y<self.project_end() {
            let (gx,gy,w)=self.ghost_position(x,y);
            p.veil(gx-2.,gy+3.,w+4.,33.,9.,0,0.36);
            p.round(gx,gy,w,31.,7.,blend(tone,PAL.popup,0.4));
            p.round(gx+1.,gy+1.,w-2.,29.,6.,PAL.popup);
            p.round(gx+10.,gy+11.,8.,8.,4.,tone);
            p.label(gx+26.,gy+4.,w-36.,title,&f.project,PAL.text);
        }
        unsafe { p.gfx.dc.PopAxisAlignedClip(); }
        let fixed=self.fixed();
        scrollbar(p,pw,TOP+fixed as f32*height,height,self.top,self.capacity()-fixed,rows.len()-fixed);
        p.fill(0.,self.layout().footer,pw,BOTTOM,PAL.bg);
        p.fill(10.,self.layout().footer,pw-20.,1.,PAL.line);
        if let Some([left,y,_,_])=self.motion.hovered() {
            if (y-self.tab_y()-5.).abs()<0.1 && self.tabs().iter().any(|(x,_,tab)|*tab==Tab::Inbox && *x==left) {
                hovered=Some(crate::language::tr("下一条待办 · Alt+↓","Next task · Alt+↓").into());
            } else if y>=self.tree_y() && matches!(self.tab(),Tab::Chats|Tab::Inbox)
                && let Some(row)=self.feed.shown.get(((y-self.tree_y())/SIZE.get().item) as usize) && row.kind.priority()<=2 {
                hovered=Some(row.kind.hint());
            }
        }
        let hint=if !self.notice.is_empty() { &self.notice } else if matches!(self.naming,Some(Key::Project(_))) { crate::language::tr("仅修改显示，清空恢复原名","Clear to reset the display name") }
            else if self.naming.is_some() { crate::language::tr("正在改名","Renaming") }
            else if self.tab()!=Tab::Inbox && !self.docked() && let Some((_,label,_))=&self.alert { label.as_str() }
            else if let Some((_,target))=landing { match target {
                DropTo::Merge(_)=>crate::language::tr("松开后将两个项目合并成组","Drop to group projects"),
                DropTo::Into { .. }=>crate::language::tr("松开后放入这个分组","Drop into this group"),
                DropTo::Root { .. }=>crate::language::tr("松开后移到标记位置","Drop to move"),
            } }
            else if self.loading.is_some() && self.list.is_empty() { crate::language::tr("正在读取本地工作树…","Loading worktrees…") }
            else if let Some(text)=&hovered { text.as_str() }
            else { "" };
        let tone=if !self.notice.is_empty() { self.notice_color() }
            else if self.naming.is_none() && self.tab()!=Tab::Inbox && !self.docked() && let Some((_,_,c))=&self.alert && landing.is_none() { *c }
            else { PAL.muted };
        if let Some((_,_,label))=&self.undo {
            p.line(13.,h-73.,pw-92.,label,&f.single,PAL.pos);
            button(p,pw-73.,h-77.,63.,crate::language::tr("撤销","Undo"),true);
        } else if asks>0 && self.notice.is_empty() && self.naming.is_none() && landing.is_none() {
            let w=if self.feed.back.is_some() { dx+148. } else { pw-25. };
            p.round(11.,h-77.,w,29.,5.,blend(PAL.panel,PAL.gold,0.17));
            p.round(11.,h-74.,3.,23.,1.5,PAL.gold);
            let title=if crate::language::is_en() { format!("{asks} to review  ›") } else { format!("{asks} 项待确认  ›") };
            p.paragraph(rect(14.,h-77.,w-4.,29.),&title,&f.action,PAL.gold);
            if self.feed.back.is_some() { button(p,dx+163.,h-77.,105.,crate::language::tr("返回原会话","Back to chat"),true); }
        } else {
            p.paragraph(rect(13.,h-77.,if self.feed.back.is_some() { dx+148. } else { pw-25. },29.),hint,&f.single,tone);
            if self.feed.back.is_some() { button(p,dx+163.,h-77.,105.,crate::language::tr("返回原会话","Back to chat"),true); }
        }
        for (left,width,label,action) in self.footer() {
            let selected=match action {
                Action::Monitor=>self.docked() || monitor::selected(false),
                Action::Quota=>monitor::selected(true),
                _=>false,
            };
            let tone=if selected { PAL.accent } else { PAL.muted };
            let y=self.layout().buttons;
            p.round(left,y,width,29.,5.,if selected { PAL.accent_soft } else { PAL.surface });
            p.paragraph(rect(left,y,width,29.),label,if matches!(action,Action::More) { &f.icons } else { &f.caption },tone);
            if matches!(action,Action::Monitor) {
                if let Some(c)=progress_dot(issues,asks,unread) { p.round(left+width-12.,y+5.,6.,6.,3.,c); }
                if running>0 { self.runner(p,left+8.,y+24.,width-16.); }
            }
        }
        if self.tab()!=Tab::Trees { return total }
        let x=self.list_left();
        let w=self.list_width();
        let y=self.tree_y();
        let caption=if self.query.is_empty() {
            let title=trees.first().map(|&(i,_)|self.project_name(i)).unwrap_or("");
            format!("{} {} / {title}",crate::language::tr("工作树","Trees"),trees.len())
        } else { format!("{} {}",crate::language::tr("匹配的工作树","Matching worktrees"),trees.len()) };
        p.line(x+13.,y-27.,w-26.,&caption,&f.single,PAL.muted);
        if trees.is_empty() { p.line(x+15.,y+14.,w-30.,crate::language::tr("没有匹配的项目或分支","No matching projects or branches"),&f.single_body,PAL.muted); }
        for (row,&(i,j)) in trees.iter().skip(self.tree_top).take(self.tree_capacity()).enumerate() {
            let proj=&self.list[i];
            let t=&proj.trees[j];
            let y=y+row as f32*SIZE.get().tree;
            let selected=active==Some((i,j));
            let highlighted=!self.query.is_empty() && self.highlight==self.tree_top+row;
            let [asks,unread,busy]=counts(i,j);
            let (state,c)=if let Some((_,_,state,_))=summaries.get(&(i,j)) { state.label() }
                else if selected { (crate::language::tr("当前","Active"),PAL.muted) } else { (crate::language::tr("打开","Open"),PAL.muted) };
            card(p,x+10.,y,w-20.,SIZE.get().tree-5.,6.,if highlighted { chosen_fill(PAL.accent_soft) } else if selected { chosen_fill(PAL.hover) } else { PAL.bg },selected || highlighted);
            if unread>0 { self.marquee(p,x+10.,y,w-20.,SIZE.get().tree-5.); }
            if asks>0 || selected || highlighted { p.round(x+10.,y+9.,3.,SIZE.get().tree-23.,2.,if asks>0 { PAL.gold } else if highlighted { PAL.link } else { PAL.muted }); }
            let label=if self.query.is_empty() { t.label() } else { format!("{} / {}",self.project_name(i),t.label()) };
            let span=(state.chars().count() as f32*if crate::language::is_en() { 8.5 } else { 15. }).clamp(50.,w*0.62);
            p.line(x+21.,y+4.,w-span-49.,&label,&f.single_bold,PAL.text);
            if asks>0 {
                p.round(x+w-span-23.,y+3.,span+11.,22.,5.,PAL.gold);
                p.paragraph(rect(x+w-span-23.,y+3.,span+11.,22.),state,&f.action,PAL.bg);
            } else { p.line(x+w-span-17.,y+5.,span,state,&f.single,c); }
            if busy>0 { self.runner(p,x+21.,y+SIZE.get().tree-8.,w-42.); }
            let count=sessions.get(&(i,j));
            let width=w-if count.is_some() { 112. } else { 48. };
            let lost=self.missing.contains(&key(&t.dir));
            let detail=if t.general() && !lost { crate::language::tr("项目根目录 · 独立会话","Repo root · separate chats") }
                else if t.branch.is_empty() { crate::language::tr("本地目录","Folder") } else { &t.branch };
            p.line(x+21.,y+25.,width,detail,&f.single,if lost { PAL.neg } else { PAL.muted });
            if let Some(n)=count { p.line(x+w-82.,y+25.,68.,&format!("{n} {}",crate::language::tr("条会话",if n==&1 { "chat" } else { "chats" })),&f.single,PAL.link); }
        }
        scrollbar(p,x+w,y,SIZE.get().tree,self.tree_top,self.tree_capacity(),trees.len());
        total
    }

    /// 项目/分组改名条：[输入框左缘, 输入框宽, 确定左缘, 确定宽, 取消左缘, 取消宽]。按实际字号和语言留足宽度。
    pub(super) fn rename_bar(&self)->[f32;6] {
        use crate::language::tr;
        let m=SIZE.get();
        let pw=self.project_width();
        let lead=super::library::span(tr("分组名","Group"),m.small).max(super::library::span(tr("简称","Alias"),m.small));
        let cancel_w=(super::library::span(tr("取消","Cancel"),m.small)+12.).ceil();
        let ok_w=(super::library::span(tr("确定","OK"),m.action)+12.).ceil();
        let cancel=pw-13.-cancel_w;
        let ok=cancel-2.-ok_w;
        let input=(17.+lead+6.).ceil();
        [input,(ok-4.-input).max(1.),ok,ok_w,cancel,cancel_w]
    }

    fn ghost_position(&self,x:f32,y:f32)->(f32,f32,f32) {
        let pw=self.project_width();
        let w=(pw*0.58).clamp(134.,210.);
        let gx=(x+12.).clamp(10.,pw-w-10.);
        let gy=if y+64.<self.project_end() { y+24. } else { (y-53.).max(TOP) };
        (gx,gy,w)
    }

    fn feed_rows(&self,p:&Paint,rows:&[feed::Row],count:usize) {
        let f=&self.fonts;
        let x=self.list_left();
        let w=self.feed_width();
        let y=self.tree_y();
        let log=self.tab()==Tab::Log;
        let chats=self.tab()==Tab::Chats;
        if let Some(row)=&self.feed.peek {
            let x=x+w;
            let w=self.list_width()-w;
            let (kind,c)=row.kind.label();
            let [open_w,close_w]=super::library::peek_widths();
            p.line(x+13.,y-27.,w-open_w-close_w-34.,kind,&f.single_bold,c);
            button(p,x+w-10.-close_w-6.-open_w,y-32.,open_w,crate::language::tr("前往会话","Open chat"),true);
            button(p,x+w-10.-close_w,y-32.,close_w,crate::language::tr("收起预览","Close preview"),false);
            let Some((d,side))=owner(row.target.pane) else { return };
            let title=format!("{}{}",screens::seat(side," · "),self.task_title(&d.dir));
            p.fill(x+10.,y,w-20.,self.list_height().max(1.),PAL.bg);
            p.fill(x+10.,y,3.,self.list_height().max(1.),c);
            p.line(x+23.,y+9.,w-44.,&title,&f.single_bold,PAL.text);
            let text=if chats && row.target.request.is_none() {
                d.apps[side].try_borrow().ok().and_then(|a| {
                    let chat=(0..=a.sessions.others.len()).map(|i|a.slot(i)).find(|c|c.key==row.target.session)?;
                    let title=a.slot_title(chat);
                    let mut text=format!("{} #{} · {}\n\n{title}",chat.agent(),chat.number,chat.mode());
                    if let Some(item)=chat.relay.attention(chat.key) { text+=&format!("\n\n{}",item.text()); }
                    if !chat.temporary && !chat.subject.is_empty() && chat.subject!=title {
                        text.push_str(&format!("\n\n{}\n{}",crate::language::tr("最近动态","Recent activity"),chat.subject));
                    }
                    if a.slot_draft(chat) || chat.has_spare() { text.push_str(&format!("\n\n{}",crate::language::tr("有未发送的草稿，打开会话查看","Unsent draft. Open the chat to review."))); }
                    Some(text)
                }).unwrap_or_else(||crate::language::tr("这条会话已关闭或已更换","Chat closed or replaced").into())
            } else if let Some(request)=row.target.request {
                d.apps[side].try_borrow().ok().and_then(|a| {
                    let chat=(0..=a.sessions.others.len()).map(|i|a.slot(i)).find(|c|c.key==row.target.session)?;
                    if chat.temporary { return Some(crate::language::tr("临时对话，请打开会话查看请求","Open the temporary chat to view this request").into()) }
                    if let Some((id,_,summary))=&chat.git_wait && request==*id { return Some(summary.clone()) }
                    chat.tasks.preview(request)
                }).unwrap_or_else(||crate::language::tr("这条请求已处理或撤回","Request resolved or withdrawn").into())
            } else { row.detail.clone() };
            p.paragraph(rect(x+23.,y+39.,w-48.,self.list_height()-45.),&text,&f.body,PAL.text);
        }
        if w==0. { return }
        let (title,action)=if chats {
            let editing=self.editing.is_some();
            let bar=self.chat_bar();
            p.field(bar.field[0],y-32.,bar.field[1],29.,unsafe { GetFocus()==self.chat_input.hwnd });
            if editing { p.line(bar.field[0]+8.,y-27.,bar.input[0]-bar.field[0]-10.,crate::language::tr("名称","Name"),&f.single,PAL.muted); }
            else { p.paragraph(rect(bar.field[0]+4.,y-32.,bar.input[0]-bar.field[0]-4.,29.),"\u{e721}",&f.icons,PAL.muted); }
            for (left,width,b) in bar.buttons { button(p,left,y-32.,width,self.chat_label(b),self.chat_active(b)); }
            ("","")
        } else if log {
            (crate::language::tr("最近变化","Recent activity"),if self.feed.paused.is_some() { crate::language::tr("继续更新","Resume") } else { crate::language::tr("暂停更新","Pause") })
        } else if let Some((root,rank))=&self.feed.filter {
            let name=self.list.iter().find(|p|key(p.root())==*root).map(|p|p.title.as_str()).unwrap_or(crate::language::tr("项目","Projects"));
            p.line(x+13.,y-26.,w-super::library::action_width()-28.,&format!("{} / {name}",[crate::language::tr("待办","Ask"),crate::language::tr("未读","New"),crate::language::tr("运行中","Running")][*rank]),&f.single,PAL.muted);
            ("",crate::language::tr("清除筛选","Clear filter"))
        } else { (crate::language::tr("所有项目 · 待办和未读","Requests and unread replies"),crate::language::tr("下一条","Next")) };
        let aw=super::library::action_width();
        if !title.is_empty() { p.line(x+13.,y-26.,w-aw-28.,title,&f.single,PAL.muted); }
        if !action.is_empty() { button(p,x+w-10.-aw,y-32.,aw,action,false); }
        if count==0 {
            let empty=if self.feed.body.pending { crate::language::tr("正在搜索正文…","Searching messages…") } else if !self.feed.search.is_empty() { crate::language::tr("没有匹配的会话","No matching chats") } else if self.feed.archived { crate::language::tr("还没有归档的会话","No archived chats") } else { crate::language::tr("暂无会话","No chats yet") };
            p.line(x+16.,y+12.,w-38.,if chats { empty } else if log { crate::language::tr("还没有会话动态","No activity yet") } else if self.feed.filter.is_some() { crate::language::tr("没有符合筛选条件的会话","No matching chats") } else { crate::language::tr("暂无待办和未读回复","No pending requests or unread messages") },&f.single_body,PAL.muted);
        }
        for (i,row) in rows.iter().enumerate() {
            // 阶段 1：会话页里已关闭的主会话没有窗格，卡片文字全部取自行本身。
            let owned=owner(row.target.pane);
            if owned.is_none() && !row.closed { continue }
            let side_index=owned.as_ref().map_or(0,|v|v.1);
            let context=match &owned { Some((d,_)) if !chats || row.place.is_empty()=>self.task_title(&d.dir).to_owned(),_=>row.place.clone() };
            let context=context.as_str();
            let top=y+i as f32*SIZE.get().item;
            let chosen=self.feed.peek.as_ref().map_or(Some(row.target)==self.feed.last,|r|r.target==row.target && r.kind==row.kind && r.stamp==row.stamp);
            let (mut label,c)=row.kind.label();
            let slot=owned.as_ref().and_then(|(d,_)|d.apps[side_index].try_borrow().ok()).and_then(|a|{
                let i=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==row.target.session)?;
                if chats && row.kind==Change::Running && a.slot(i).relay.live() {
                    let chat=a.slot(i);
                    label=if chat.busy { chat.relay.phase(chat.key).unwrap_or(label) } else { chat.relay.progress(chat.key) };
                }
                Some(a.slot(i).number)
            });
            let side=screens::seat(side_index," · ");
            let waiting=!log && row.kind.priority()==0;
            card(p,x+10.,top,w-20.,SIZE.get().item-4.,7.,if chosen { chosen_fill(PAL.accent_soft) } else if waiting { blend(PAL.bg,PAL.gold,0.12) } else { PAL.bg },chosen);
            p.round(x+10.,top+10.,3.,SIZE.get().item-24.,2.,c);
            if !log && row.kind==Change::Running { self.runner(p,x+18.,top+SIZE.get().item-7.,w-36.); }
            let request=!log && matches!(row.kind,Change::Request(..));
            let git=request && label==chat::git_label();
            let pin=if chats && row.pinned { p.line(x+19.,top+4.,17.,"★",&f.single,PAL.gold); 18. } else { 0. };
            // 右上状态和右下「预览 ›」按全等宽字宽留位，英文偏大也不截断；标题让出相应宽度。
            let tag=if request { 79. } else { (super::library::span(label,f.metrics.small)+4.).clamp(80.,(w-150.).max(80.)).ceil() };
            p.label(x+19.+pin,top+3.,w-44.-tag-pin,if chats || request { &row.detail } else { context },&f.project,PAL.text);
            if request {
                p.round(x+w-94.,top+3.,79.,21.,5.,PAL.gold);
                p.paragraph(rect(x+w-94.,top+3.,79.,21.),crate::language::tr("去确认 ›","Review ›"),&f.action,PAL.bg);
            } else { p.line(x+w-15.-tag,top+4.,tag,label,&f.single,c); }
            let (view,vw)=view_button();
            let location=if chats && !row.location.is_empty() { row.location.clone() }
                else { slot.map_or_else(||format!("{side}{}",crate::language::tr("已关闭","Closed")),|number|format!("{side}{} #{number}",row.agent)) };
            let stamp=stamp_width(&row.stamp,f.metrics.small);
            p.line(x+19.,top+24.+(f.metrics.item-70.),w-44.-stamp,&location,&f.single,Agent::ALL.into_iter().find(|a|a.name()==row.agent).map_or(PAL.muted,Agent::tone));
            p.line(x+w-15.-stamp,top+24.+(f.metrics.item-70.),stamp,&row.stamp,&f.single,PAL.muted);
            let shift=if chats { 34. } else { 0. };
            // 阶段 1 规则 3/4：待审批与协作子项的提示和所属项目、工作树（含失效目录）排在同一行，归属不被替换掉。
            // 阶段 1 规则 4：窄栏放不下时提示与归属（项目、工作树）分成左右两段各自省略，不把工作树名挤成一串被截掉。
            let third=top+43.+(f.metrics.item-70.);
            let split=|head:&str,room:f32,tone:u32|match third_split(head,context,room,f.metrics.small) {
                None=>p.line(x+19.,third,room,&format!("{head} · {context}"),&f.single,tone),
                Some((lead,tail))=>{
                    p.line(x+19.,third,lead,head,&f.single,tone);
                    p.line(x+19.+lead+8.,third,tail,&fit_place(context,tail,f.metrics.small),&f.single,PAL.muted);
                }
            };
            if request {
                split(label,w-if git { 38. } else { 92. }-shift,PAL.gold);
            } else if row.children>0 {
                let arrow=if self.feed.expanded.contains(&row.target.session) || !self.feed.search.is_empty() { "⌄" } else { "↳" };
                let head=format!("{arrow} {} {}",row.children,crate::language::tr("条协作","tasks"));
                if chats { split(&head,w-46.-vw-shift,PAL.link); } else { p.line(x+19.,third,w-46.-vw-shift,&head,&f.single,PAL.link); }
            } else { p.line(x+19.,top+43.+(f.metrics.item-70.),w-46.-vw-shift,&if chats { fit_place(context,w-46.-vw-shift,f.metrics.small) } else { row.detail.clone() },&f.single,if matches!(row.kind,Change::Request(..)) { PAL.gold } else { PAL.text }); }
            let view=if row.closed { crate::language::tr("打开 ›","Open ›") } else { view };
            if !git { p.line(x+w-14.-vw-shift,top+43.+(f.metrics.item-70.),vw,view,&f.single,PAL.link); }
            if chats { p.paragraph(rect(x+w-40.,top+37.+(f.metrics.item-70.),26.,28.),"⋯",&f.caption,PAL.muted); }
        }
        scrollbar(p,x+w,y,SIZE.get().item,self.feed.top,self.item_capacity(),count);
    }
}

/// 阶段 1 规则 4：会话卡第三行「提示 · 归属」放不下时左右两段的宽度（提示，归属），两段之间留 8 像素。
/// 归属（项目、工作树）至少留 40 像素、最多占四成半，各自省略；放得下或没有归属时为 None，整行照常画。
pub(super) fn third_split(head:&str,context:&str,room:f32,size:f32)->Option<(f32,f32)> {
    if context.is_empty() || super::library::span(&format!("{head} · {context}"),size)<=room { return None }
    let tail=(super::library::span(context,size)+4.).min((room*0.45).max(40.)).ceil();
    Some(((room-tail-8.).max(1.),tail))
}

/// 阶段 1 规则 4：第三行的归属（项目 / 工作树 · 分支）放不下时，先省略项目名的末段，工作树名保留在后面仍可辨认；
/// 只剩工作树也放不下时，再由绘制按末尾省略。
pub(super) fn fit_place(context:&str,room:f32,size:f32)->String {
    let span=|s:&str|super::library::span(s,size);
    if span(context)<=room { return context.into() }
    let Some((i,_))=[" / "," · "].iter().filter_map(|sep|context.find(sep).map(|i|(i,sep.len()))).min_by_key(|(i,_)|*i) else { return context.into() };
    let (head,rest)=(&context[..i],&context[i..]);
    let mut chars=head.chars().collect::<Vec<_>>();
    while chars.pop().is_some() {
        let s=format!("{}…{rest}",chars.iter().collect::<String>());
        if span(&s)<=room { return s }
    }
    format!("…{rest}")
}

/// 会话卡右下「预览 ›」的文字与宽度，绘制与点击共用。
pub(super) fn view_button()->(&'static str,f32) {
    let view=crate::language::tr("预览 ›","View ›");
    (view,(super::library::span(view,SIZE.get().small)+2.).max(46.).ceil())
}
