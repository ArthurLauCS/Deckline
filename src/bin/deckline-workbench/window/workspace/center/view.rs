//! 设置页的画面。每次重画时把能点的地方一起记下来，点击和悬停都按记下的那份来，不另算一遍位置。
use super::*;
use super::inventory::{Skill,reason};
use super::context::{Usage,short};
use crate::style::Agent;
use windows::Win32::Graphics::{Direct2D::D2D1_ANTIALIAS_MODE_ALIASED,DirectWrite::{DWRITE_TEXT_METRICS,IDWriteTextFormat}};

pub(super) const HEAD:f32=46.;
/// 左边一列分页的宽度。画面和点击都从内容区左上角算起，这一列在负的横坐标里。
pub(super) const NAV:f32=168.;
pub(super) const PAD:f32=16.;
/// 宽到这里，列表和详情左右并排；窄的时候点进去再返回。
const WIDE:f32=780.;
/// 三家各占一列的宽度。
const CELL:f32=56.;

#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) enum Row { Head(usize,usize), Item(usize) }

fn row_height(row:&Row,f:&Fonts)->f32 { let m=f.metrics; if matches!(row,Row::Head(..)) { m.compact+8. } else { m.compact } }

pub(super) fn row_span(rows:&[Row],at:usize,f:&Fonts)->(f32,f32) { (rows[..at].iter().map(|r|row_height(r,f)).sum(),row_height(&rows[at],f)) }

fn passes(s:&Skill,place:&inventory::Place,filter:Filter,team:&[String])->bool {
    match filter {
        Filter::All=>true,
        Filter::Agent(i)=>s.loads[i].usable(),
        Filter::Team=>place.team || team.contains(&s.name),
        Filter::Off=>s.loads.contains(&Load::Off) && !s.loads.iter().any(|l|l.usable() || *l==Load::Asking),
        Filter::Twins=>s.twins>0,
    }
}

/// 按放的位置分组。搜索或筛选时不管折叠，空的组不列。
pub(super) fn rows(all:&Inventory,filter:Filter,query:&str,folded:&HashSet<usize>,team:&[String])->Vec<Row> {
    let words=query.to_lowercase().split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    let mut list=Vec::new();
    for (p,place) in all.places.iter().enumerate() {
        let mut found=(0..all.skills.len()).filter(|&i|{
            let s=&all.skills[i];
            s.place==p && passes(s,place,filter,team) && { let text=format!("{} {}",s.name,s.about).to_lowercase(); words.iter().all(|w|text.contains(w)) }
        }).collect::<Vec<_>>();
        if found.is_empty() { continue }
        // 谁都用不了的排在后面，先看得到能用的。
        found.sort_by_key(|&i|{ let s=&all.skills[i]; (!place.team && s.loads.iter().all(|l|matches!(l,Load::Off|Load::No)),s.name.to_lowercase()) });
        list.push(Row::Head(p,found.len()));
        if !words.is_empty() || !folded.contains(&p) { list.extend(found.into_iter().map(Row::Item)); }
    }
    list
}

/// 今天写时分，今年写月日，更早写年月日。
fn day(at:i64)->String {
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let Some((t,n))=sessions::local_time(at.max(0) as u64).zip(sessions::local_time(now)) else { return String::new() };
    if (t.wYear,t.wMonth,t.wDay)==(n.wYear,n.wMonth,n.wDay) { format!("{:02}:{:02}",t.wHour,t.wMinute) }
    else if t.wYear==n.wYear { format!("{:02}-{:02}",t.wMonth,t.wDay) } else { format!("{:04}-{:02}-{:02}",t.wYear,t.wMonth,t.wDay) }
}

/// 用户目录写成 ~，路径短一截。
fn brief_path(path:&Path,home:&Path)->String { path.strip_prefix(home).map_or_else(|_|path.display().to_string(),|p|format!("~\\{}",p.display())).replace('/',"\\") }

fn measure(fonts:&Fonts,text:&str,fmt:&IDWriteTextFormat,w:f32)->Option<(windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,DWRITE_TEXT_METRICS)> {
    let mut m=DWRITE_TEXT_METRICS::default();
    unsafe { let l=fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,w.max(1.),10000.).ok()?; l.GetMetrics(&mut m).ok()?; Some((l,m)) }
}

/// 边画边记下能点的地方。
pub(super) struct Pen<'a> { pub p:Paint<'a>,hits:Vec<([f32;4],Act)>,bars:Vec<(usize,[f32;4],f32)>,clip:Option<[f32;4]> }

impl Pen<'_> {
    pub(super) fn wide(&self,text:&str,fmt:&IDWriteTextFormat)->f32 { self.p.fonts.width(text,fmt) }

    /// 自动换行的一段字，返回占多高。
    pub(super) fn text(&self,x:f32,y:f32,w:f32,text:&str,fmt:&IDWriteTextFormat,ink:u32)->f32 {
        let Some((layout,m))=measure(self.p.fonts,text,fmt,w) else { return 0. };
        self.p.layout(x,y,&layout,ink);
        m.height.ceil()
    }

    pub(super) fn hit(&mut self,[x,y,w,h]:[f32;4],act:Act) {
        let [cx,cy,cw,ch]=self.clip.unwrap_or([f32::MIN/2.,f32::MIN/2.,f32::MAX,f32::MAX]);
        let (l,t,r,b)=(x.max(cx),y.max(cy),(x+w).min(cx+cw),(y+h).min(cy+ch));
        if r>l && b>t { self.hits.push(([l,t,r-l,b-t],act)); }
    }

    pub(super) fn clip(&mut self,area:[f32;4],run:impl FnOnce(&mut Self)) {
        let [x,y,w,h]=area;
        if w<=0. || h<=0. { return }
        self.clip=Some(area);
        unsafe { self.p.gfx.dc.PushAxisAlignedClip(&rect(x,y,w,h),D2D1_ANTIALIAS_MODE_ALIASED); }
        run(self);
        unsafe { self.p.gfx.dc.PopAxisAlignedClip(); }
        self.clip=None;
    }

    /// 小按钮，返回宽度。选中的底色深一些、字用强调色。
    pub(super) fn chip(&mut self,x:f32,y:f32,text:&str,dot:Option<u32>,on:bool,act:Act)->f32 {
        let lead=if dot.is_some() { 13. } else { 0. };
        let w=self.wide(text,&self.p.fonts.action)+18.+lead;
        self.option(x,y,w,lead,text,on,false,act);
        if let Some(c)=dot { self.p.round(x+9.,y+9.5,7.,7.,3.5,c); }
        w
    }

    /// 小按钮的底和字，左边空出 `lead` 给图形。
    pub(super) fn option(&mut self,x:f32,y:f32,w:f32,lead:f32,text:&str,on:bool,danger:bool,act:Act) {
        self.p.round(x,y,w,26.,5.,if on { PAL.accent_line } else { PAL.edge });
        self.p.round(x+1.,y+1.,w-2.,24.,4.,if on { PAL.accent_soft } else { PAL.surface });
        self.p.paragraph(rect(x+lead,y,w-lead,26.),text,&self.p.fonts.action,if on { PAL.accent } else if danger { PAL.neg } else { PAL.text });
        self.hit([x,y,w,26.],act);
    }

    pub(super) fn link(&mut self,x:f32,y:f32,text:&str,act:Act)->f32 {
        let w=self.wide(text,&self.p.fonts.single);
        self.p.line(x,y,w+2.,text,&self.p.fonts.single,PAL.link);
        self.hit([x-4.,y-1.,w+8.,25.],act);
        w
    }

    fn title(&self,x:f32,y:f32,w:f32,text:&str)->f32 {
        self.p.fill(x,y,w,1.,PAL.line);
        self.p.line(x,y+10.,w,text,&self.p.fonts.single_bold,PAL.muted);
        38.
    }

    /// 右侧细滚动条，内容不满一页时不画。
    pub(super) fn bar(&mut self,slot:usize,area:[f32;4],tall:f32,top:f32) {
        let [x,y,w,h]=area;
        self.bars.push((slot,area,tall));
        if tall<=h { return }
        let size=(h*h/tall).max(28.);
        self.p.round(x+w-5.,y+(h-size)*top/(tall-h),3.,size,1.5,PAL.track);
    }
}

impl Page {
    /// 内容区的宽和高，不含左边那一列。
    fn dimensions(&self)->(f32,f32) { (self.size.0 as f32/self.scale-NAV,self.size.1 as f32/self.scale) }
    pub(super) fn narrow(&self)->bool { self.dimensions().0<WIDE }

    pub(super) fn draw(&mut self)->Result<()> {
        match self.tab { Tab::Context=>self.look(),Tab::Roles|Tab::Prompts=>self.look_flow(),_=>{} }
        self.freshen();
        let mut area=RECT::default();
        unsafe { GetClientRect(self.hwnd,&mut area)?; }
        if area.right<=0 || area.bottom<=0 { return Ok(()) }
        let size=(area.right as u32,area.bottom as u32);
        if size!=self.size { self.gfx.resize(&self.surface.swap,size.0,size.1)?; self.size=size; }
        let dpi=unsafe { GetDpiForWindow(self.hwnd) }.max(1);
        self.scale=dpi as f32/96.;
        let (w,h)=self.dimensions();
        let (gfx,fonts)=(self.gfx.clone(),self.fonts.clone());
        // 输入框是系统控件，先摆好再画，免得画面里先露一下旧位置。
        let list=self.tab==Tab::Skills && !(self.narrow() && self.detail);
        if list { let [x,y,width,_]=self.search_area(w); self.query.place(dpi,NAV+x+10.,y+5.,width-20.,20.)?; } else { self.query.hide(); }
        let cards=if self.tab==Tab::Roles { self.cards(w) } else { vec![] };
        for i in 0..3 {
            match cards.get(i).map(|c|c.note(self.top[2])).filter(|[_,y,_,height]|*y>=HEAD+4. && y+height<=h-4.) {
                Some([x,y,width,height])=>self.notes[i].place(dpi,NAV+x+8.,y+6.,width-16.,height-12.)?,
                None=>self.notes[i].hide(),
            }
        }
        gfx.bind(&self.surface.swap,dpi as f32)?;
        unsafe { gfx.dc.BeginDraw(); gfx.dc.Clear(Some(&color(PAL.bg))); gfx.dc.SetTransform(&windows_numerics::Matrix3x2::translation(NAV,0.)); }
        let mut pen=Pen { p:Paint { gfx:&gfx,fonts:&fonts,press:self.motion.depth() },hits:vec![],bars:vec![],clip:None };
        match self.tab {
            Tab::Skills=>self.draw_skills(&mut pen,w,h),
            Tab::Roles=>self.draw_roles(&mut pen,w,h,&cards),
            Tab::Context=>self.draw_context(&mut pen,w,h),
            _=>self.draw_settings(&mut pen,w,h),
        }
        self.draw_head(&mut pen,w);
        self.draw_nav(&mut pen,h);
        self.motion.paint_hover(&pen.p);
        pen.p.veil(0.,HEAD,w,h-HEAD,0.,PAL.bg,self.motion.page_offset()*0.6);
        let (hits,bars)=(pen.hits,pen.bars);
        unsafe { gfx.dc.SetTransform(&windows_numerics::Matrix3x2::identity()); gfx.dc.EndDraw(None,None)?; }
        (self.hits,self.bars)=(hits,bars);
        for b in &self.bars { let (slot,page)=(b.0,b.1[3]); self.tall[slot]=b.2; self.top[slot]=self.top[slot].clamp(0.,(b.2-page).max(0.)); }
        gfx.present(&self.surface.swap)
    }

    fn draw_head(&self,pen:&mut Pen,w:f32) {
        let f=pen.p.fonts;
        pen.p.fill(0.,0.,w,HEAD-1.,PAL.panel);
        pen.p.fill(0.,HEAD-1.,w,1.,PAL.line);
        let title=pen.wide(self.tab.label(),&f.single_bold);
        pen.p.line(PAD,11.,title+4.,self.tab.label(),&f.single_bold,PAL.text);
        let mut right=w-10.;
        if self.tab.reads() {
            right-=32.;
            pen.p.paragraph(rect(right,8.,30.,30.),"\u{e72c}",&f.icons,PAL.muted);
            pen.hit([right,8.,30.,30.],Act::Refresh);
        }
        let busy=(0..3).filter(|&i|self.waiting[i]).map(|i|Agent::ALL[i].name()).collect::<Vec<_>>();
        let state=if !self.hint.is_empty() { self.hint.clone() } else if !self.tab.asks() { return } else if !busy.is_empty() { tr("正在问 {}…","Asking {}…").replace("{}",&busy.join("、")) }
            else if self.failed.contains(&true) { tr("{} 没有回答","{} did not answer").replace("{}",&(0..3).filter(|&i|self.failed[i]).map(|i|Agent::ALL[i].name()).collect::<Vec<_>>().join("、")) }
            else { format!("{} {}",tr("所在目录","Folder"),projects::name(&self.dir)) };
        let width=pen.wide(&state,&f.single).min(right-PAD-title-32.);
        if width>60. { pen.p.line(right-12.-width,12.,width+2.,&state,&f.single,if self.hint.is_empty() { PAL.muted } else { PAL.link }); }
    }

    /// 左边一列：图标加名字，正看着的那页左边有一道色条。
    fn draw_nav(&self,pen:&mut Pen,h:f32) {
        let f=pen.p.fonts;
        pen.p.fill(-NAV,0.,NAV-1.,h,PAL.panel);
        pen.p.fill(-1.,0.,1.,h,PAL.line);
        let mut y=10.;
        for tab in Tab::ALL {
            if tab.leads() { y+=12.; }
            let on=self.tab==tab;
            if on { pen.p.round(8.-NAV,y,NAV-17.,32.,4.,PAL.surface); pen.p.round(8.-NAV,y+8.,3.,16.,1.5,PAL.accent); }
            let ink=if on { PAL.text } else { PAL.muted };
            pen.p.paragraph(rect(18.-NAV,y,24.,32.),tab.glyph(),&f.icons,ink);
            pen.p.line(50.-NAV,y+4.5,NAV-64.,tab.label(),&f.single_body,ink);
            pen.hit([8.-NAV,y,NAV-17.,32.],Act::Tab(tab));
            y+=34.;
        }
    }

    fn list_width(&self,w:f32)->f32 { if self.narrow() { w } else { (w*0.56).clamp(420.,w-360.).min(820.) } }
    fn search_area(&self,w:f32)->[f32;4] { [PAD,HEAD+12.,(self.list_width(w)-2.*PAD).min(320.),30.] }

    /// 筛选按钮。数字就是答案：每家到底能用几个。
    fn filters(&self)->Vec<(Filter,String,Option<u32>)> {
        let count=|f:Filter|self.all.skills.iter().filter(|s|passes(s,&self.all.places[s.place],f,&self.team)).count();
        let mut list=vec![(Filter::All,tr("全部","All"),None)];
        for a in Agent::ALL { list.push((Filter::Agent(a as usize),a.name(),Some(a.tone()))); }
        list.extend([(Filter::Team,tr("团队专用","Team only"),None),(Filter::Off,tr("都关着","Off"),None),(Filter::Twins,tr("同名","Same name"),None)]);
        list.into_iter().map(|(f,label,dot)|(f,format!("{label} {}",count(f)),dot)).filter(|(f,label,_)|!matches!(f,Filter::Team|Filter::Off|Filter::Twins) || !label.ends_with(" 0")).collect()
    }

    fn draw_skills(&self,pen:&mut Pen,w:f32,h:f32) {
        let lw=self.list_width(w);
        if !self.narrow() {
            pen.p.fill(lw,HEAD,1.,h-HEAD,PAL.line);
            self.draw_detail(pen,[lw+1.,HEAD,w-lw-1.,h-HEAD]);
        } else if self.detail { return self.draw_detail(pen,[0.,HEAD,w,h-HEAD]) }
        let f=pen.p.fonts;
        let [x,y,width,height]=self.search_area(w);
        pen.p.field(x,y,width,height,unsafe { GetFocus()==self.query.hwnd });
        let (mut x,mut y)=(PAD,y+height+10.);
        for (filter,label,dot) in self.filters() {
            let need=pen.wide(&label,&f.action)+18.+if dot.is_some() { 13. } else { 0. };
            if x+need>lw-PAD && x>PAD { x=PAD; y+=32.; }
            x+=pen.chip(x,y,&label,dot,self.filter==filter,Act::Filter(filter))+6.;
        }
        y+=36.;
        // 列名固定在列表上方，三家各一列，最右边是最近一次更新。
        let dates=lw>=560.;
        let right=lw-PAD-if dates { 62. } else { 0. };
        let cells=right-3.*CELL;
        for a in Agent::ALL { pen.p.paragraph(rect(cells+a as usize as f32*CELL,y,CELL,24.),a.name(),&f.caption,a.tone()); }
        if dates { pen.p.line_end(lw-PAD,y,56.,tr("更新","Updated"),&f.single,PAL.muted); }
        y+=26.;
        pen.p.fill(0.,y-1.,lw,1.,PAL.line);
        let area=[0.,y,lw,h-y];
        let tall=self.rows.iter().map(|r|row_height(r,f)).sum::<f32>()+12.;
        let top=self.top[0].clamp(0.,(tall-area[3]).max(0.));
        if self.rows.is_empty() {
            pen.p.line(PAD,y+14.,lw-2.*PAD,if !self.loaded { tr("正在读取技能…","Reading skills…") } else { tr("没有符合的技能","No matching skills") },&f.single,PAL.muted);
        }
        let name=((cells-PAD)*0.42).clamp(110.,230.).min((cells-PAD-26.).max(40.));
        pen.clip(area,|pen|{
            let mut at=y-top;
            for row in &self.rows {
                let high=row_height(row,f);
                if at+high>y && at<h {
                    match *row {
                        Row::Head(i,n)=>{
                            let place=&self.all.places[i];
                            let line=at+10.;
                            pen.p.chevron(PAD+4.,line+11.,f32::from(!self.folded.contains(&i)),PAL.muted);
                            let label=format!("{} · {n}",place.label);
                            let open=tr("打开文件夹","Open folder");
                            let end=lw-PAD-if place.path.is_some() { pen.wide(open,&f.single)+12. } else { 0. };
                            let width=pen.wide(&label,&f.single_bold).min((end-PAD-18.).max(0.));
                            pen.p.line(PAD+16.,line,width+2.,&label,&f.single_bold,PAL.text);
                            if let Some(path)=&place.path { pen.p.line(PAD+30.+width,line,end-width-PAD-30.,&brief_path(path,&self.home),&f.single,PAL.muted); }
                            pen.hit([4.,at+4.,lw-PAD-120.,high-6.],Act::Fold(i));
                            if let Some(path)=&place.path { let wide=pen.p.line_end(lw-PAD,line,110.,open,&f.single,PAL.link); pen.hit([lw-PAD-wide-6.,at+6.,wide+6.,high-10.],Act::Folder(path.clone())); }
                        }
                        Row::Item(i)=>{
                            let s=&self.all.skills[i];
                            let on=self.picked==Some(i);
                            if on { pen.p.round(6.,at+1.,lw-14.,high-2.,4.,PAL.hover); pen.p.round(6.,at+7.,3.,high-14.,1.5,PAL.accent); }
                            let line=at+(high-23.)/2.;
                            pen.p.line(PAD+16.,line,name-10.,&s.name,&f.single_body,PAL.text);
                            let mut about=PAD+16.+name;
                            let tag=tr("团队","Team");
                            let wide=pen.wide(tag,&f.single);
                            if self.team.contains(&s.name) && about+wide<cells { pen.p.line(about,line,wide+2.,tag,&f.single,PAL.gold); about+=wide+8.; }
                            pen.p.line(about,line,cells-about-10.,&s.about,&f.single,PAL.muted);
                            for a in Agent::ALL { draw_load(pen,cells+a as usize as f32*CELL,at,high,s.loads[a as usize],a.tone()); }
                            if dates && let Some(t)=s.touched { pen.p.line_end(lw-PAD,line,60.,&day(t),&f.single,PAL.muted); }
                            pen.hit([6.,at+1.,lw-14.,high-2.],Act::Pick(i));
                        }
                    }
                }
                at+=high;
            }
        });
        pen.bar(0,area,tall,top);
    }

    fn draw_detail(&self,pen:&mut Pen,area:[f32;4]) {
        let [x0,y0,w0,h0]=area;
        let f=pen.p.fonts;
        let mut y0=y0;
        if self.narrow() {
            pen.link(PAD,y0+12.,tr("‹ 返回列表","‹ Back to the list"),Act::Back);
            y0+=40.;
        }
        let area=[x0,y0,w0,h0-(y0-area[1])];
        let Some((i,s))=self.picked.and_then(|i|Some((i,self.all.skills.get(i)?))) else {
            pen.p.line(x0+20.,y0+18.,w0-40.,tr("选一个技能","Pick a skill"),&f.single,PAL.muted);
            return
        };
        let place=&self.all.places[s.place];
        let (x,w)=(x0+20.,w0-44.);
        let mut end=0.;
        pen.clip(area,|pen|{
            let mut y=y0+16.-self.top[1];
            y+=pen.text(x,y,w,&s.name,&f.h2,PAL.text)+4.;
            if !s.about.is_empty() { y+=pen.text(x,y,w,&s.about,&f.small,PAL.muted)+6.; }
            y+=14.;

            y+=pen.title(x,y,w,tr("位置","Location"));
            pen.p.line(x,y,w,&place.label,&f.single_body,PAL.text);
            y+=26.;
            if let Some(path)=&s.path {
                y+=pen.text(x,y,w,&path.display().to_string().replace('/',"\\"),&f.small,PAL.muted)+6.;
                let folder=path.parent().unwrap_or(path).to_owned();
                let wide=pen.chip(x,y,tr("打开文件夹","Open folder"),None,false,Act::Folder(folder));
                pen.chip(x+wide+8.,y,tr("打开 SKILL.md","Open SKILL.md"),None,false,Act::File(path.clone()));
                y+=34.;
            } else { y+=pen.text(x,y,w,tr("客户端自带，随客户端更新","Built in, updates with the client"),&f.small,PAL.muted)+8.; }
            if let Some(link)=&s.link {
                let target=self.home.join(link.trim_start_matches("~/"));
                y+=pen.text(x,y,w,&format!("{}{link}",tr("内容在 ","Content is in ")),&f.small,PAL.gold)+2.;
                let goto=self.all.skills.iter().position(|t|t.path.as_ref().is_some_and(|p|inventory::id(p)==inventory::id(&target)));
                pen.link(x,y,tr("打开它","Open it"),goto.map_or(Act::File(target.clone()),Act::Pick));
                y+=28.;
            }
            if s.twins>0 {
                y+=pen.text(x,y,w,&tr("另有 {} 份同名","{} more with the same name").replace("{}",&s.twins.to_string()),&f.small,PAL.gold)+4.;
                let mine=s.folder().filter(|f|share::own(&self.home,f) && !share::is_link(f));
                for (n,t) in self.all.skills.iter().enumerate().filter(|(n,t)|*n!=i && t.name.eq_ignore_ascii_case(&s.name)) {
                    let wide=pen.link(x+12.,y,&self.all.places[t.place].label,Act::Pick(n));
                    let Some(other)=t.folder() else { y+=26.; continue };
                    // 哪份新一眼看得出，一样的不用管。
                    let same=self.same.get(other).copied();
                    let about=match same { Some(Some(true))=>tr("内容一样","Same content").to_owned(),Some(None)=>tr("太大或有链接，没比","Too large or has links. Not compared").to_owned(),Some(Some(false))=>format!("{}{}",tr("内容不同","Different"),t.touched.map_or(String::new(),|at|format!(" · {} {}",tr("更新于","updated"),day(at)))),None=>String::new() };
                    pen.p.line(x+24.+wide,y,w-wide-24.,&about,&f.single,if same==Some(Some(false)) { PAL.gold } else { PAL.muted });
                    y+=26.;
                    if mine.is_some() && share::own(&self.home,other) {
                        let act=Act::Adopt(other.to_owned());
                        let text=if self.armed.as_ref()==Some(&act) { tr("确认，那份换成链接","Confirm. The other becomes a link") } else { tr("以这份为准","Keep this one") };
                        pen.chip(x+12.,y,text,None,false,act);
                        y+=34.;
                    }
                }
            }
            y+=12.;

            y+=pen.title(x,y,w,tr("谁能用","Who can use it"));
            for a in Agent::ALL {
                draw_load(pen,x-CELL/2.+14.,y-1.,25.,s.loads[a as usize],a.tone());
                pen.p.line(x+36.,y,66.,a.name(),&f.single_body,PAL.text);
                y+=pen.text(x+104.,y+3.,w-104.,&reason(s,place,a as usize),&f.small,PAL.muted).max(23.)+6.;
            }
            if let Some(folder)=s.folder().filter(|f|share::own(&self.home,f)) {
                for at in &s.shared {
                    // 项目和插件里的链接是别处建的，只列出来，不在这里去掉。
                    let text=if share::removable(&self.home,at) { tr("取消共用","Unshare") } else { "" };
                    let wide=pen.wide(text,&f.single);
                    pen.p.line(x+36.,y,w-wide-50.,&format!("{} {}",tr("共用到","Shared to"),brief_path(at.parent().unwrap_or(at),&self.home)),&f.single,PAL.muted);
                    if !text.is_empty() { pen.link(x+w-wide,y,text,Act::Unshare(at.clone())); }
                    y+=26.;
                }
                if s.twins==0 && s.link.is_none() && !share::is_link(folder) && !share::complete(&s.loads) {
                    y+=4.;
                    pen.chip(x,y,tr("让三家都能用","Share with all three"),None,false,Act::Share);
                    y+=34.;
                }
            }
            y+=10.;

            y+=pen.title(x,y,w,tr("哪些会话能用","Available in"));
            if place.team {
                y+=pen.text(x,y,w,tr("只有团队会话的队长会读","Only the lead of a team chat reads it"),&f.small,PAL.muted)+8.;
            } else {
                let team=self.team.contains(&s.name);
                let wide=pen.chip(x,y,tr("全部会话","All chats"),None,!team,Act::Isolate(s.name.clone(),false));
                pen.chip(x+wide+8.,y,tr("仅团队","Team only"),None,team,Act::Isolate(s.name.clone(),true));
                y+=40.;
            }
            if let Some(path)=&s.path {
                pen.p.line(x,y,w,tr("派活给谁时先读它","Read first when delegating to"),&f.single,PAL.text);
                y+=28.;
                let mut at=x;
                for a in Agent::ALL { let on=self.roles[a as usize].skills.iter().any(|r|r.path==*path); at+=pen.chip(at,y,a.name(),Some(a.tone()),on,Act::Lead(a as usize))+8.; }
                y+=34.;
            }
            y+=10.;

            y+=pen.title(x,y,w,tr("上下文占用","Context cost"));
            y+=pen.text(x,y,w,&format!("{} {} Token · {} {} Token",tr("每轮","Every turn"),short(s.intro),tr("用到时","on use"),short(s.body)),&f.small,PAL.text)+22.;

            y=self.draw_log(pen,s,x,y,w);
            end=y+self.top[1]-y0+20.;
        });
        pen.bar(1,area,end,self.top[1].clamp(0.,(end-area[3]).max(0.)));
    }

    /// 每次更新是为什么。写了原因的先列，自动同步的收成一行。
    fn draw_log(&self,pen:&mut Pen,s:&Skill,x:f32,mut y:f32,w:f32)->f32 {
        let f=pen.p.fonts;
        let Some(folder)=s.folder() else { return y };
        y+=pen.title(x,y,w,tr("更新记录","History"));
        let Some(log)=self.logs.get(folder) else { pen.p.line(x,y,w,tr("正在读更新记录…","Reading history…"),&f.single,PAL.muted); return y+28. };
        let (quiet,told):(Vec<_>,Vec<_>)=log.items.iter().enumerate().partition(|(_,r)|r.silent());
        let told=told.into_iter().filter(|(_,r)|!history::first(r)).collect::<Vec<_>>();
        let since=log.items.iter().rev().find(|r|history::first(r)).map(|r|day(r.at));
        let head=match &log.repo {
            Some(repo)=>tr("{r} · 更新 {n} 次，写了原因的 {m} 次","{r} · {n} updates, {m} with a reason").replace("{r}",&brief_path(repo,&self.home)).replace("{n}",&(told.len()+quiet.len()).to_string()).replace("{m}",&told.len().to_string()),
            None=>match since {
                Some(day)=>tr("从 {} 起记录","Recorded since {}").replace("{}",&day),
                None=>tr("还没有更新记录","No updates yet").into(),
            },
        };
        y+=pen.text(x,y,w,&head,&f.small,PAL.muted)+4.;
        if log.dirty>0 { y+=pen.text(x,y,w,&crate::language::many(log.dirty,"{} 个文件没提交","{} file not committed","{} files not committed").replace("{}",&log.dirty.to_string()),&f.small,PAL.gold)+4.; }
        y+=6.;
        if told.is_empty() && log.repo.is_some() { y+=pen.text(x,y,w,tr("还没有写了原因的更新。","No update with a reason yet."),&f.small,PAL.muted)+6.; }
        let list=if self.quiet { log.items.iter().enumerate().filter(|(_,r)|!history::first(r)).collect() } else { told };
        for (i,r) in list {
            let from=y;
            let stat=format!("+{} −{}",r.plus,r.minus);
            let wide=pen.wide(&stat,&f.single);
            pen.p.line(x+8.,y+4.,70.,&day(r.at),&f.single,PAL.muted);
            pen.p.line(x+w-wide-6.,y+4.,wide+2.,&stat,&f.single,PAL.muted);
            let left=x+82.;
            let room=w-82.-wide-18.;
            let why=if r.silent() && r.store==history::Store::Git { tr("自动同步","Auto sync") } else { &r.why };
            let on=self.shown==Some(i);
            y+=pen.text(left,y+6.,room,why,&f.small,if on { PAL.accent } else if r.silent() { PAL.muted } else { PAL.text }).max(19.)+8.;
            if on && !r.detail.is_empty() { y+=pen.text(left,y,room,&r.detail.chars().take(1200).collect::<String>(),&f.small,PAL.muted)+4.; }
            else if r.store==history::Store::Ours && !r.detail.is_empty() { y+=pen.text(left,y-2.,room,&r.detail,&f.small,PAL.muted)+2.; }
            pen.hit([x,from,w,y-from],Act::Diff(i));
            if on { y+=self.draw_patch(pen,s,x+8.,y,w-8.); }
            pen.p.fill(x,y+1.,w,1.,PAL.line);
            y+=4.;
        }
        if !quiet.is_empty() {
            let text=if self.quiet { tr("收起自动同步","Hide auto syncs").to_owned() } else { tr("展开 {} 次自动同步","Show {} auto syncs").replace("{}",&quiet.len().to_string()) };
            pen.link(x+8.,y+6.,&text,Act::Quiet);
            y+=34.;
        }
        y
    }
}

/// 展开一条更新记录时最多显示多少行。
const LINES:usize=400;

impl Page {
    /// 这一次改了哪几行：加的绿、删的红，每个文件前写名字。
    fn draw_patch(&self,pen:&mut Pen,s:&Skill,x:f32,mut y:f32,w:f32)->f32 {
        let f=pen.p.fonts;
        let from=y;
        let Some(patch)=&self.patch else { return 0. };
        y+=4.;
        let lines=patch.lines().filter(|l|!["diff --git","index ","--- ","new file","deleted file","similarity","rename ","old mode","new mode","\\ No newline"].iter().any(|h|l.starts_with(h)));
        let total=lines.clone().count();
        for line in lines.take(LINES) {
            if let Some(name)=line.strip_prefix("+++ ") { y+=6.; pen.p.line(x,y,w,name.strip_prefix("b/").unwrap_or(name),&f.single,PAL.muted); y+=24.; continue }
            if line.starts_with("@@") { pen.p.fill(x,y+4.,40.,1.,PAL.edge); y+=9.; continue }
            let (ink,back)=match line.as_bytes().first() { Some(b'+')=>(PAL.pos,PAL.pos),Some(b'-')=>(PAL.neg,PAL.neg),_=>(PAL.muted,0) };
            let (layout,m)=match measure(f,line.get(1..).unwrap_or(""),&f.small,w-14.) { Some(v)=>v,None=>continue };
            let high=m.height.ceil().max(16.);
            if back!=0 { pen.p.fill(x,y,2.,high,back); }
            pen.p.layout(x+10.,y,&layout,ink);
            y+=high;
        }
        if total>LINES && let Some(path)=&s.path {
            y+=4.;
            pen.link(x,y,&tr("还有 {} 行，打开文件看","{} more lines. Open the file").replace("{}",&(total-LINES).to_string()),Act::File(path.clone()));
            y+=26.;
        }
        y+8.-from
    }
}

/// 能用是实心点；打折扣的和关着的写字，不只靠颜色区分。
fn draw_load(pen:&Pen,x:f32,y:f32,h:f32,load:Load,tone:u32) {
    let f=&pen.p.fonts.caption;
    let word=|text:&str,ink|pen.p.paragraph(rect(x,y,CELL,h),text,f,ink);
    match load {
        Load::Yes=>pen.p.round(x+CELL/2.-4.,y+h/2.-4.,8.,8.,4.,tone),
        Load::No=>pen.p.fill(x+CELL/2.-4.,y+h/2.-0.5,8.,1.,PAL.track),
        Load::Name=>word(tr("名字","Name"),tone),
        Load::Manual=>word(tr("点名","Ask"),tone),
        Load::Off=>word(tr("关","Off"),PAL.muted),
        Load::Asking=>word("…",PAL.muted),
    }
}

/// 卡片上「参加 / 暂停」那一行占的高度。
const JOIN:f32=36.;

/// 「团队」标签里一家占的一块。
pub(super) struct Card { x:f32,pub(super) y:f32,w:f32,h:f32,duties:Vec<(Duty,f32,f32)>,note:f32,skills:f32 }
impl Card { fn note(&self,top:f32)->[f32;4] { [self.x,self.y+self.note-top,self.w,76.] } }

impl Page {
    /// 「单人」和六种流程的按钮从哪里开始，一行放不下就往下折。
    pub(super) fn modes(&self,w:f32)->Vec<(Option<Flow>,f32,f32)> {
        let (mut x,mut y)=(PAD,0.);
        std::iter::once(None).chain(Flow::ALL.map(Some)).map(|flow|{
            let need=self.fonts.width(flow.map_or(tr("单人","Solo"),|f|f.label()),&self.fonts.action)+18.;
            if x+need>w-PAD && x>PAD { x=PAD; y+=32.; }
            let at=(flow,x,y);
            // 「单人」后面留出一条分隔线。
            x+=need+if flow.is_none() { 19. } else { 6. };
            at
        }).collect()
    }

    /// 三家的职责并排或上下排开。先算好位置，输入框和画面用同一份。
    pub(super) fn cards(&self,w:f32)->Vec<Card> {
        let f=&self.fonts;
        let columns=if w>=860. { 3 } else if w>=600. { 2 } else { 1 };
        let gap=28.;
        let width=((w-2.*PAD-gap*(columns as f32-1.))/columns as f32).min(if columns==1 { f32::MAX } else { 460. });
        let mut cards=Vec::<Card>::new();
        let mut top=HEAD+156.+self.modes(w).last().map_or(0.,|m|m.2);
        for i in 0..3 {
            let column=i%columns;
            if column==0 && i>0 { top=cards.iter().map(|c|c.y+c.h).fold(0.,f32::max)+26.; }
            let (mut x,mut y)=(0.,42.+JOIN);
            let duties=Duty::ALL.map(|d|{
                let need=f.width(d.label(),&f.action)+18.;
                if x+need>width { x=0.; y+=32.; }
                let at=(d,x,y);
                x+=need+6.;
                at
            }).to_vec();
            let note=y+32.+42.;
            let skills=note+76.+40.;
            let height=skills+30.+26.*self.roles[i].skills.len() as f32+8.;
            cards.push(Card { x:PAD+column as f32*(width+gap),y:top,w:width,h:height,duties,note,skills });
        }
        cards
    }

    fn draw_roles(&self,pen:&mut Pen,w:f32,h:f32,cards:&[Card]) {
        let f=pen.p.fonts;
        let area=[0.,HEAD,w,h-HEAD];
        let top=self.top[2];
        let mut end=0.;
        pen.clip(area,|pen|{
            let mut y=HEAD+16.-top;
            pen.p.line(PAD,y,w-2.*PAD,tr("这条会话的模式","Mode of this chat"),&f.single_bold,PAL.text);
            let edit=tr("改分工约定和流程","Edit rules and flows");
            let wide=pen.wide(edit,&f.single);
            pen.link(w-PAD-wide,y,edit,Act::Tab(Tab::Prompts));
            y+=30.;
            for (flow,x,down) in self.modes(w) {
                let wide=pen.chip(x,y+down,flow.map_or(tr("单人","Solo"),|f|f.label()),None,self.flow==flow,Act::Flow(flow));
                if flow.is_none() { pen.p.fill(x+wide+9.,y+5.,1.,16.,PAL.edge); }
            }
            y+=self.modes(w).last().map_or(0.,|m|m.2);
            y+=34.;
            let about=self.flow.map_or(tr("只用这一个 AI，不派活","This AI only, no delegation"),|v|v.about());
            pen.p.line(PAD,y,w-2.*PAD,about,&f.single,PAL.muted);
            y+=36.;
            let title=tr("职责","Roles");
            pen.p.line(PAD,y,w-2.*PAD,title,&f.single_bold,PAL.text);
            // 有一家用不了时，写清现在怎么协作。
            let troubles=self.crew;
            if troubles.iter().any(Option::is_some) { let at=PAD+pen.wide(title,&f.single_bold)+16.; pen.p.line(at,y,w-PAD-at,&self.lineup,&f.single,PAL.gold); }
            for (i,c) in cards.iter().enumerate() {
                let (a,role)=(Agent::ALL[i],&self.roles[i]);
                let y=c.y-top;
                pen.p.fill(c.x,y,c.w,2.,a.tone());
                pen.p.line(c.x,y+10.,100.,a.name(),&f.single_bold,PAL.text);
                let usable=self.all.skills.iter().filter(|s|s.loads[i].usable()).count();
                let text=crate::language::many(usable,"{} 个技能 ›","{} skill ›","{} skills ›").replace("{}",&usable.to_string());
                let wide=pen.wide(&text,&f.single);
                pen.link(c.x+c.w-wide,y+10.,&text,Act::Skills(i));
                let trouble=troubles[i];
                let join=pen.chip(c.x,y+42.,tr("参加","In"),None,!role.paused,Act::Join(i,true))+6.;
                let join=join+pen.chip(c.x+join,y+42.,tr("暂停","Paused"),None,role.paused,Act::Join(i,false))+10.;
                if let Some(t)=trouble.filter(|t|*t!=crate::members::Trouble::Paused) { pen.p.line(c.x+join,y+43.5,c.w-join,&t.label(),&f.single,PAL.gold); }
                for &(d,dx,dy) in &c.duties { pen.chip(c.x+dx,y+dy,d.label(),None,role.duty==d,Act::Duty(i,d)); }
                let brief=if role.duty==Duty::Any { "" } else { role.duty.brief() };
                pen.p.paragraph(rect(c.x,y+c.note-40.,c.w,38.),brief,&f.small,PAL.muted);
                let [x,ny,width,height]=c.note(top);
                pen.p.field(x,ny,width,height,unsafe { GetFocus()==self.notes[i].hwnd });
                // 只读是硬限制：派给它的会话直接用只读权限打开。
                let by=ny+height+10.;
                pen.p.round(c.x,by+4.,15.,15.,3.,if role.read_only { PAL.accent } else { PAL.edge });
                if !role.read_only { pen.p.round(c.x+1.,by+5.,13.,13.,2.,PAL.surface); } else { pen.p.paragraph(rect(c.x,by+3.,15.,16.),"✓",&f.caption,PAL.bg); }
                pen.p.line(c.x+22.,by,c.w-22.,tr("只读，不许改文件","Read only, no edits"),&f.single,PAL.text);
                pen.hit([c.x-4.,by-1.,c.w,26.],Act::ReadOnly(i));
                let mut sy=y+c.skills+6.;
                pen.p.line(c.x,sy,c.w,if role.skills.is_empty() { tr("先读的技能：在「技能」里选","Read first: choose on the Skills tab") } else { tr("先读的技能","Read first") },&f.single,PAL.muted);
                sy+=26.;
                for (n,s) in role.skills.iter().enumerate() {
                    pen.p.line(c.x+12.,sy,c.w-60.,&s.name,&f.single_body,PAL.text);
                    let text=tr("去掉","Remove");
                    let wide=pen.wide(text,&f.single);
                    pen.link(c.x+c.w-wide,sy,text,Act::Unread(i,n));
                    sy+=26.;
                }
            }
            end=cards.iter().map(|c|c.y+c.h).fold(0.,f32::max)-HEAD+20.;
        });
        pen.bar(2,area,end,top);
    }

    fn draw_context(&self,pen:&mut Pen,w:f32,h:f32) {
        let f=pen.p.fonts;
        let area=[0.,HEAD,w,h-HEAD];
        let top=self.top[3];
        let mut end=0.;
        pen.clip(area,|pen|{
            let mut y=HEAD+16.-top;
            let width=w-2.*PAD-6.;
            if !self.chats.is_empty() {
                pen.p.line(PAD,y,width,tr("打开的会话","Open chats"),&f.single_bold,PAL.text);
                y+=30.;
                for (a,name,used) in &self.chats {
                    pen.p.round(PAD+2.,y+8.,7.,7.,3.5,a.tone());
                    let text=used.map_or(tr("发消息后显示","After the first message").into(),|(n,max,pct)|format!("{} / {} · {pct}%",short(n as usize),short(max as usize)));
                    let wide=pen.wide(&text,&f.single);
                    // 窄到放不下时省掉进度条，百分比还在。
                    let bar=width-wide-190.>=60.;
                    let room=if bar { width-wide-190. } else { (width-wide-30.).max(0.) };
                    pen.p.line(PAD+18.,y,room,name,&f.single_body,PAL.text);
                    pen.p.line(PAD+width-wide,y,wide+2.,&text,&f.single,PAL.muted);
                    if let Some((_,_,pct))=used.as_ref().filter(|_|bar) {
                        let x=PAD+width-wide-140.;
                        pen.p.round(x,y+9.,126.,5.,2.5,PAL.line);
                        pen.p.round(x,y+9.,126.*(*pct as f32/100.).clamp(0.03,1.),5.,2.5,if *pct>=80 { PAL.neg } else { a.tone() });
                    }
                    y+=27.;
                }
                y+=18.;
            }
            for a in Agent::ALL { y=self.draw_usage(pen,a,&self.used[a as usize],PAD,y,width); }
            end=y+top-HEAD+20.;
        });
        pen.bar(3,area,end,top);
    }

    fn draw_usage(&self,pen:&mut Pen,a:Agent,u:&Usage,x:f32,mut y:f32,w:f32)->f32 {
        let f=pen.p.fonts;
        pen.p.fill(x,y,w,1.,PAL.line);
        y+=12.;
        pen.p.round(x+2.,y+8.,7.,7.,3.5,a.tone());
        pen.p.line(x+18.,y,90.,a.name(),&f.single_bold,PAL.text);
        let total=u.total();
        let text=if u.real { format!("{} {} / {}",tr("开场占用","At start:"),short(total),short(u.max)) } else { format!("{} {}{}",tr("规则和技能约","Rules and skills, about"),short(total),if self.waiting[a as usize] { tr(" · 正在问"," · asking") } else { tr(" · 按文件估算"," · estimated") }) };
        pen.p.line_end(x+w,y,w-pen.wide(a.name(),&f.single_bold)-30.,&text,&f.single,PAL.text);
        y+=30.;
        // 分段条：各段宽度是占比，下面同样颜色的小方块写明是什么。
        let inks=[1,4,3,5,2,6,0].map(|i|PAL.syntax[i]);
        let mut at=x;
        for (i,(_,n)) in u.parts.iter().enumerate() {
            let width=(w*(*n as f32)/total.max(1) as f32).max(2.);
            pen.p.fill(at,y,(width-1.).max(1.).min(x+w-at),8.,inks[i%inks.len()]);
            at+=width;
        }
        if u.parts.is_empty() { pen.p.fill(x,y,w,8.,PAL.line); }
        y+=16.;
        let mut at=x;
        for (i,(label,n)) in u.parts.iter().enumerate() {
            let text=format!("{label} {}",short(*n));
            let wide=pen.wide(&text,&f.single)+14.;
            if at+wide>x+w && at>x { at=x; y+=24.; }
            pen.p.fill(at,y+8.,8.,8.,inks[i%inks.len()]);
            pen.p.line(at+13.,y,wide,&text,&f.single,PAL.muted);
            at+=wide+16.;
        }
        y+=30.;
        if u.compact>0 { pen.p.line(x,y,w,&tr("到 {} 自动压缩","Compacts at {}").replace("{}",&short(u.compact)),&f.single,PAL.muted); y+=26.; }
        for r in &u.rules {
            let tail=format!("{} · {}",r.scope,short(r.tokens));
            let wide=pen.wide(&tail,&f.single);
            pen.p.line(x,y,w-wide-18.,&brief_path(&r.path,&self.home),&f.single,PAL.link);
            pen.p.line(x+w-wide,y,wide+2.,&tail,&f.single,PAL.muted);
            pen.hit([x-6.,y-1.,w+6.,25.],Act::Shared(r.path.clone()));
            y+=25.;
        }
        if u.rules.is_empty() { pen.p.line(x,y,w,tr("没有读到规则文件","No rule files"),&f.single,PAL.muted); y+=25.; }
        y+22.
    }

    fn at(&self,lp:LPARAM)->(f32,f32) { (lp.0 as i16 as f32/self.scale-NAV,(lp.0>>16) as i16 as f32/self.scale) }
    /// 后画的在上面，从后往前找。
    fn find(&self,x:f32,y:f32)->Option<&([f32;4],Act)> { self.hits.iter().rev().find(|h|tabs::inside(h.0,x,y)) }
    fn slot_at(&self,x:f32,y:f32)->Option<(usize,[f32;4],f32)> { self.bars.iter().find(|b|tabs::inside(b.1,x,y)).copied() }

    pub(super) fn mouse_down(&mut self,lp:LPARAM) {
        let (x,y)=self.at(lp);
        unsafe { SetCapture(self.hwnd); }
        if let Some((slot,[bx,_,w,h],tall))=self.slot_at(x,y) && tall>h && x>=bx+w-12. { self.drag=Some((slot,y,self.top[slot])); return }
        let Some((area,act))=self.find(x,y).cloned() else { return };
        self.press=Some(act);
        self.motion.push(self.hwnd,Some(area));
    }

    pub(super) fn mouse_move(&mut self,msg:u32,lp:LPARAM)->bool {
        if msg!=WM_MOUSEMOVE { return self.motion.hover(self.hwnd,None) }
        let (x,y)=self.at(lp);
        if let Some((slot,from,top))=self.drag {
            let Some(b)=self.bars.iter().find(|b|b.0==slot) else { return false };
            let (h,tall)=(b.1[3],b.2);
            self.top[slot]=(top+(y-from)*(tall-h)/(h-(h*h/tall).max(28.)).max(1.)).clamp(0.,(tall-h).max(0.));
            return true
        }
        let area=self.find(x,y).map(|h|h.0);
        self.motion.hover(self.hwnd,area)
    }

    pub(super) fn mouse_up(&mut self,lp:LPARAM)->Option<Act> {
        let (x,y)=self.at(lp);
        self.motion.release();
        if self.drag.take().is_some() { return None }
        let pressed=self.press.take()?;
        self.find(x,y).filter(|h|h.1==pressed).map(|h|h.1.clone())
    }

    pub(super) fn wheel(&mut self,x:f32,y:f32,delta:i16) {
        let slot=self.slot_at(x,y).map_or(self.tab.slot(),|b|b.0);
        self.motion.hover(self.hwnd,None);
        let page=self.bars.iter().find(|b|b.0==slot).map_or(0.,|b|b.1[3]);
        self.top[slot]=(self.top[slot]-delta as f32/120.*84.).clamp(0.,(self.tall[slot]-page).max(0.));
    }
}
