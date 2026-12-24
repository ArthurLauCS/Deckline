//! 窗内右侧轻量详情抽屉。宽窗（≥1040 DIP 且不是双栏）停靠在正文右侧，双栏或窄窗覆盖滑出，点外部或 Esc 收起。
//! 抽屉只负责栏位、标题和一份只读阅读器；内容由调用方按需重建，同一栏位可以承载不同的详情。
use super::*;

/// 停靠所需的最小窗宽。
pub(super) const DOCK:f32=1040.;
/// 抽屉标题行高度。
const HEAD:f32=40.;
const SLIDE:f32=0.14;
/// BTW 分区：家族切换与只读说明两行，底部是 BTW 自己的输入框。
pub(super) const BAR:f32=52.;
pub(super) const INPUT:f32=72.;

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Section { Progress, Task, Btw, Talk }

/// 抽屉内容。signature 不变时不重建，避免打断阅读位置。
pub(super) struct Content {
    pub signature:String,
    pub title:String,
    pub history:History,
    /// 可点的成员行：行号与要打开的会话。
    pub actions:Vec<(usize,u64)>,
    pub task_row:Option<usize>,
}

pub(super) struct Drawer {
    pub owner:u64,
    pub section:Section,
    pub reader:Reader,
    pub title:String,
    signature:String,
    /// 上次核对签名时的协作显示版本。记录、状态、语言或主题没变时不再重拼签名。
    pub(super) checked:Option<u64>,
    actions:Vec<(usize,u64)>,
    task_row:Option<usize>,
    pub(super) opened:Instant,
    /// 是否载入了协作详情。只开 BTW 时为假，标题行只有 BTW 一个分区。
    pub relay:bool,
    /// BTW 记录的只读阅读器，与协作详情分开，切换分区不互相打断阅读位置。
    pub btw:Reader,
    btw_version:u64,
    /// BTW 记录里「带回主对话草稿」所在行与问答序号。
    btw_actions:Vec<(usize,usize)>,
    pub btw_busy:bool,
    /// 当前 BTW 通道是否已报告零工具核对通过。
    pub btw_verified:bool,
    agent:&'static str,
    off:Option<&'static str>,
    caption:String,
    choices:Vec<Option<crate::codex::usage::Settings>>,
    first_choice:usize,
    btw_selection:bool,
    /// 讨论还在进行；已经叫停。
    talking:bool,
    ending:bool,
}

/// 抽屉位置。docked 时正文让出 width；覆盖时画在正文之上。
#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) struct Frame { /// 群聊铺满整栏，标题行和输入框照常能用。
    pub full:bool, pub docked:bool, pub x:f32, pub top:f32, pub width:f32, pub bottom:f32 }

impl Frame {
    pub(super) fn contains(&self,x:f32,y:f32)->bool { (self.x..self.x+self.width).contains(&x) && (self.top..self.bottom).contains(&y) }
    pub(super) fn close(&self)->[f32;4] { [self.x+self.width-38.,self.top+6.,28.,28.] }
    /// 标题行右侧的两个切换：任务原文、进度。
    pub(super) fn tabs(&self)->[[f32;4];2] {
        let right=self.close()[0]-6.;
        let (task,progress)=if crate::language::is_en() { (54.,66.) } else { (64.,40.) };
        [[right-progress-6.-task,self.top+8.,task,24.],[right-progress,self.top+8.,progress,24.]]
    }
    /// 标题行的全部分区：有协作详情时是顺便问、任务原文、进度；只开 BTW 时只有顺便问。
    pub(super) fn sections(&self,relay:bool)->Vec<([f32;4],Section)> {
        let btw=if crate::language::is_en() { 40. } else { 52. };
        if !relay {
            let right=self.close()[0]-6.;
            return vec![([right-btw,self.top+8.,btw,24.],Section::Btw)]
        }
        let [task,progress]=self.tabs();
        vec![([task[0]-6.-btw,self.top+8.,btw,24.],Section::Btw),(task,Section::Task),(progress,Section::Progress)]
    }
    /// 顶栏模型只对当前顺便问生效。
    pub(super) fn families(&self)->[[f32;4];1] {
        [[self.x+14.,self.top+HEAD+4.,(self.width-28.).max(0.),24.]]
    }
    /// 群聊标题行右侧的「到此为止」。
    fn stop(&self)->[f32;4] { let width=if crate::language::is_en() { 96. } else { 84. }; [self.x+self.width-width-14.,self.top+8.,width,24.] }
    /// BTW 输入框所在区域（不含外框留白）。
    pub(super) fn btw_input(&self)->[f32;4] {
        [self.x+18.,self.bottom-INPUT+12.,(self.width-42.).max(60.),INPUT-24.]
    }
}

pub(super) fn frame(w:f32,top:f32,bottom:f32,paired:bool)->Frame {
    let docked=w>=DOCK && !paired;
    let width=if docked { (w*0.32).clamp(360.,440.) } else { (w-24.).min(440.) };
    Frame { full:false,docked,x:w-width,top,width,bottom }
}

#[test]
fn drawer_docks_only_in_wide_single_panes_and_keeps_its_width_range() {
    for w in [1040.,1280.,1600.,2560.] {
        let f=frame(w,72.,600.,false);
        assert!(f.docked && (360. ..=440.).contains(&f.width) && f.x+f.width==w,"{w}");
        assert!(w-f.width>=600.,"正文仍保留阅读宽度 {w}");
        assert!(!frame(w,72.,600.,true).docked,"双栏时覆盖 {w}");
    }
    for w in [300.,420.,640.,1039.] {
        let f=frame(w,72.,600.,false);
        assert!(!f.docked && f.width<=440. && f.x>=24.-0.5,"{w}");
        let [task,progress]=f.tabs();
        assert!(task[0]>f.x+60. && task[0]+task[2]<progress[0] && progress[0]+progress[2]<f.close()[0],"{w}");
    }
}

/// 09：刷新前的阅读位置。过程日志在首个小标题之前，不能只靠小标题定位。
struct Anchor {
    // 顶行原文与行号：日志逐条追加或末行原地改写时，顶行原文通常不变。
    text:String,
    row:usize,
    // 上方最近的小标题和相对行数，顶行本身被改写时用。
    heading:Option<(String,usize)>,
    // 行内偏移，恢复后不跳到行首。
    offset:f32,
}

impl Anchor {
    fn locate(&self,h:&mut History)->usize {
        let rows=h.rows.len();
        let last=rows.saturating_sub(1);
        // 一、同样原文的行，取离原行号最近的一处。
        let mut best:Option<usize>=None;
        for i in 0..rows {
            if h.text(i)==self.text && best.is_none_or(|b|i.abs_diff(self.row)<b.abs_diff(self.row)) { best=Some(i); }
        }
        if let Some(at)=best { return at }
        // 二、顶行被改写：按上方小标题和相对行数。
        if let Some((heading,delta))=&self.heading {
            for i in 0..rows {
                if matches!(h.rows[i].kind,crate::history::Kind::Markdown(_)) && h.text(i)==heading { return (i+delta).min(last) }
            }
        }
        // 三、首个小标题之前（过程日志）：日志只在末尾增长或原地改写，原行号仍指向同一处。
        self.row.min(last)
    }
}

impl Drawer {
    pub(super) fn new(owner:u64,section:Section,content:Content)->Self {
        let mut d=Self { owner,section,reader:Reader::new(History::default()),title:String::new(),signature:String::new(),checked:None,actions:Vec::new(),task_row:None,opened:Instant::now(),
            agent:"",off:None,caption:String::new(),choices:vec![],first_choice:0,relay:true,btw:Reader::new(History::default()),btw_version:0,btw_actions:Vec::new(),btw_busy:false,btw_verified:false,btw_selection:false,talking:false,ending:false };
        d.replace(content);
        d
    }

    /// 内容变化时重建。首次打开按分区定位；之后的进度刷新按所在小标题和相对行保留阅读位置，只有主动切换分区才跳转。
    pub(super) fn replace(&mut self,content:Content) {
        if content.signature==self.signature && !self.signature.is_empty() { return }
        if !content.signature.is_empty() { self.relay=true; }
        let fresh=self.signature.is_empty();
        // 群聊停在最下面时跟着新发言走。
        let tail=self.section==Section::Talk && (fresh || self.reader.following());
        let anchor=self.anchor();
        self.signature=content.signature;
        self.title=content.title;
        self.actions=content.actions;
        self.task_row=content.task_row;
        self.reader=Reader::new(content.history);
        for &(row,_) in &self.actions { self.reader.receipts.insert(row,(0,row)); }
        if tail { self.reader.tail(); return }
        if fresh {
            if let (Section::Task,Some(row))=(self.section,self.task_row) { self.reader.jump(row); }
            return
        }
        let Some(anchor)=anchor else { return };
        let row=anchor.locate(&mut self.reader.history);
        self.reader.place(row,anchor.offset);
    }

    /// 当前顶行的位置。停在最上面时不记，刷新后仍从头看。
    fn anchor(&mut self)->Option<Anchor> {
        let top=self.reader.top_row()?;
        let offset=self.reader.top_offset();
        let h=&mut self.reader.history;
        let heading=(0..=top).rev().find(|&i|matches!(h.rows[i].kind,crate::history::Kind::Markdown(_))).map(|i|(i,top-i));
        let heading=heading.map(|(i,delta)|(h.text(i).to_owned(),delta));
        Some(Anchor { text:h.text(top).to_owned(),row:top,heading,offset })
    }

    #[cfg(test)]
    pub(super) fn top(&self)->Option<usize> { self.reader.top_row() }
    /// 测试用：跳过滑入动画。
    #[cfg(test)]
    pub(super) fn settle(&mut self) { self.opened=Instant::now()-std::time::Duration::from_secs(1); }

    pub(super) fn show(&mut self,section:Section) {
        self.section=section;
        match (section,self.task_row) {
            (Section::Btw,_)=>{}
            (Section::Task,Some(row))=>self.reader.jump(row),
            _=>self.reader.jump(0),
        }
    }

    /// BTW 记录变化时重建并停在末尾。
    pub(super) fn sync_btw(&mut self,log:&super::btw::Log) {
        self.btw_busy=log.busy();
        self.btw_verified=log.verified;
        self.agent=log.agent;
        self.off=log.unavailable;
        self.caption=btw_caption(&log.settings,log.choice.is_none());
        if self.btw_busy { self.choices.clear(); }
        self.btw_selection=log.selection.is_some();
        if self.btw_version==log.version { return }
        self.btw_version=log.version;
        let (history,actions)=super::btw::transcript(log);
        self.btw=Reader::new(history);
        for &(row,_) in &actions { self.btw.receipts.insert(row,(0,row)); }
        self.btw_actions=actions;
        self.btw.tail();
    }

    /// 覆盖模式下从右侧滑入；关闭动效或系统减少动画时直接出现。
    pub(super) fn offset(&self,f:&Frame)->f32 {
        if f.docked || f.full || !motion::enabled() { return 0. }
        let t=(self.opened.elapsed().as_secs_f32()/SLIDE).min(1.);
        (24.*(1.-t).powi(3)).round()
    }

    pub(super) fn sliding(&self)->bool { self.opened.elapsed().as_secs_f32()<SLIDE && motion::enabled() }

    /// f 已含滑入偏移，绘制、悬停和点击都用同一个位置。
    pub(super) fn draw(&mut self,p:&Paint,f:&Frame,hover:Option<[f32;4]>)->Result<()> {
        let (x,top,width,height)=(f.x,f.top,f.width,f.bottom-f.top);
        if f.full {
            p.fill(x,top,width,height,PAL.bg);
            let fonts=p.fonts;
            let stop=f.stop();
            p.line(x+16.,top+9.,if self.talking { stop[0]-x-24. } else { width-32. },&self.title,&fonts.single_bold,PAL.text);
            if self.talking {
                p.round(stop[0],stop[1],stop[2],stop[3],4.,if hover==Some(stop) { PAL.hover } else { PAL.surface });
                p.paragraph(rect(stop[0],stop[1],stop[2],stop[3]),if self.ending { crate::language::tr("继续讨论","Keep going") } else { crate::language::tr("到此为止","End here") },&fonts.caption,PAL.text);
            }
            p.fill(x+12.,top+HEAD-1.,width-24.,1.,PAL.line);
            self.reader.header=top+HEAD;
            self.reader.single=true;
            return self.reader.draw_rows(p,width,f.bottom+FOOT)
        }
        if f.docked {
            p.fill(x,top,width,height,PAL.panel);
            p.fill(x,top,1.,height,PAL.line);
        } else {
            p.bubble(x,top+4.,width-6.,height-8.,4.);
        }
        use crate::language::tr;
        let fonts=p.fonts;
        let close=f.close();
        let sections=f.sections(self.relay);
        let title_width=sections[0].0[0]-x-20.;
        let title=if self.section==Section::Btw { tr("顺便问 BTW","Ask BTW") } else { self.title.as_str() };
        p.line(x+16.,top+9.,title_width,title,&fonts.single_bold,PAL.text);
        for (area,section) in sections {
            let label=match section { Section::Talk=>"",Section::Btw=>tr("顺便问","BTW"),Section::Task=>tr("任务原文","Task"),Section::Progress=>tr("进度","Progress") };
            if hover==Some(area) { p.round(area[0],area[1],area[2],area[3],4.,PAL.hover); }
            p.paragraph(rect(area[0],area[1],area[2],area[3]),label,&fonts.caption,if self.section==section { PAL.text } else { PAL.link });
            if self.section==section { p.fill(area[0]+8.,area[1]+area[3]-2.,area[2]-16.,2.,PAL.link); }
        }
        if hover==Some(close) { p.round(close[0],close[1],close[2],close[3],4.,PAL.hover); }
        p.paragraph(rect(close[0],close[1],close[2],close[3]),"×",&fonts.action,PAL.muted);
        p.fill(x+12.,top+HEAD-1.,width-24.,1.,PAL.line);
        if self.section==Section::Btw { return self.draw_btw(p,f,hover) }
        self.reader.header=top+HEAD;
        unsafe { p.gfx.dc.SetTransform(&windows_numerics::Matrix3x2::translation(x-8.,0.)); }
        // 阅读器自己扣掉底栏高度，这里补回，让正文画到抽屉底边。
        let result=self.reader.draw_rows(p,width-6.,f.bottom+FOOT);
        unsafe { p.gfx.dc.SetTransform(&windows_numerics::Matrix3x2::identity()); }
        result
    }

    /// BTW 分区：通道名（只有已确认零工具的 Claude 临时通道；未安装时写明原因并置灰）、只读说明、记录与输入框外框。
    /// 输入框本身是原生子窗口，由 App 摆放。
    fn draw_btw(&mut self,p:&Paint,f:&Frame,_hover:Option<[f32;4]>)->Result<()> {
        let fonts=p.fonts;
        let (x,width)=(f.x,f.width);
        let off=self.off;
        let [area]=f.families();
        if _hover==Some(area) { p.fill(area[0],area[1],area[2],area[3],PAL.hover); }
        p.line(area[0]+2.,area[1]+2.,area[2]-22.,&self.caption,&fonts.single,if self.btw_busy { PAL.muted } else { PAL.link });
        if !self.btw_busy { p.line(area[0]+area[2]-16.,area[1]+2.,16.,"▾",&fonts.single,PAL.link); }
        let mode=match self.agent {
            "Claude"=>super::btw::note(self.btw_verified),
            "Gemini"=>crate::language::tr("Gemini 只读拦截模式 · 调用工具即停止","Gemini · Read-only · Stop on tools"),
            _=>crate::language::tr("Codex 只读拦截模式 · 调用工具即停止","Codex · Read-only · Stop on tools"),
        };
        let base=off.unwrap_or(mode);
        let note=if self.btw_busy { format!("{} · {base}",crate::language::tr("正在回答","Answering")) } else { base.to_string() };
        p.line(x+16.,f.top+HEAD+30.,width-32.,&note,&fonts.caption,PAL.muted);
        p.fill(x+12.,f.top+HEAD+BAR-1.,width-24.,1.,PAL.line);
        // 输入框外框：1px 细线，不用大圆角。
        let input_top=f.bottom-INPUT;
        p.fill(x+12.,input_top,width-24.,1.,PAL.line);
        let [ix,iy,iw,ih]=f.btw_input();
        p.round(ix-6.,iy-6.,iw+12.,ih+12.,4.,PAL.edge);
        p.round(ix-5.,iy-5.,iw+10.,ih+10.,3.,PAL.bg);
        self.btw.header=f.top+HEAD+BAR;
        if !self.choices.is_empty() {
            let n=choice_count(f);
            for (i,v) in self.choices.iter().skip(self.first_choice).take(n).enumerate() {
                let label=v.as_ref().map_or_else(||crate::language::tr("跟随主会话","Follow chat").to_string(),|s|btw_caption(s,false));
                p.line(x+16.,self.btw.header+6.+i as f32*32.,width-38.,&label,&fonts.single,if v.is_none() { PAL.link } else { PAL.text });
            }
            if n<self.choices.len() {
                let unit=n as f32*32./self.choices.len() as f32;
                p.fill(x+width-8.,self.btw.header+unit*self.first_choice as f32,3.,unit*n as f32,PAL.muted);
            }
            return Ok(())
        }
        unsafe { p.gfx.dc.SetTransform(&windows_numerics::Matrix3x2::translation(x-8.,0.)); }
        let result=self.btw.draw_rows(p,width-6.,input_top+FOOT);
        unsafe { p.gfx.dc.SetTransform(&windows_numerics::Matrix3x2::identity()); }
        result
    }

    /// 抽屉标题行的悬停区域。成员行以「打开会话 ›」「去处理 ›」文字提示可点，不另画悬停底色。
    pub(super) fn control(&self,f:&Frame,x:f32,y:f32)->Option<[f32;4]> {
        if f.full { return Some(f.stop()).filter(|r|self.talking && tabs::inside(*r,x,y)) }
        if self.section==Section::Btw && !self.btw_busy && tabs::inside(f.families()[0],x,y) { return Some(f.families()[0]) }
        std::iter::once(f.close()).chain(f.sections(self.relay).into_iter().map(|s|s.0)).find(|r|tabs::inside(*r,x,y))
    }

    fn member(&self,f:&Frame,x:f32,y:f32)->Option<(usize,u64)> {
        let (_,row)=self.reader.receipt_at(x-(f.x-8.),y)?;
        self.actions.iter().find(|a|a.0==row).copied()
    }

    /// 抽屉内的点击：关闭、切换分区、打开成员会话，其余只吞掉点击。
    pub(super) fn click(&mut self,f:&Frame,x:f32,y:f32)->Click {
        if f.full { return if self.talking && tabs::inside(f.stop(),x,y) { Click::End } else { Click::Handled } }
        if tabs::inside(f.close(),x,y) { return Click::Dismiss }
        if let Some((_,section))=f.sections(self.relay).into_iter().find(|(r,_)|tabs::inside(*r,x,y)) {
            if section==Section::Btw { self.show(section); return Click::Btw }
            if !self.relay { return Click::Load(section) }
            self.show(section);
            return Click::Handled
        }
        if self.section==Section::Btw {
            if !self.btw_busy && tabs::inside(f.families()[0],x,y) {
                if self.choices.is_empty() { return Click::Choose }
                self.choices.clear();
                return Click::Handled
            }
            if !self.choices.is_empty() {
                let offset=y-f.top-HEAD-BAR;
                if offset>=0. && offset<choice_count(f) as f32*32. {
                    let i=self.first_choice+(offset/32.) as usize;
                    if let Some(value)=self.choices.get(i).cloned() {
                        self.choices.clear();
                        return Click::Pick(value)
                    }
                }
                return Click::Handled
            }
            if let Some((_,row))=self.btw.receipt_at(x-(f.x-8.),y) && let Some(&(_,index))=self.btw_actions.iter().find(|a|a.0==row) { return Click::Back(index) }
            return Click::Handled
        }
        if let Some((_,key))=self.member(f,x,y) && key!=0 { return Click::Visit(key) }
        Click::Handled
    }

    pub(super) fn scroll(&mut self,dy:f32) {
        if self.section==Section::Btw && !self.choices.is_empty() {
            self.first_choice=self.first_choice.saturating_add_signed(dy.signum() as isize).min(self.choices.len()-1);
            return
        }
        if self.section==Section::Btw { self.btw.scroll(dy); } else { self.reader.scroll(dy); }
    }
}

#[derive(Debug,PartialEq)]
pub(super) enum Click { End, Dismiss, Choose, Pick(Option<crate::codex::usage::Settings>), Handled, Visit(u64), Btw, Load(Section), Back(usize) }

fn choice_count(f:&Frame)->usize { ((f.bottom-INPUT-f.top-HEAD-BAR)/32.).floor() as usize }

fn btw_caption(s:&crate::codex::usage::Settings,follow:bool)->String {
    let label=if follow { crate::language::tr("跟随主会话","Follow chat") } else { "" };
    if s.model.is_empty() { return crate::language::tr("选择模型与档位","Choose model and effort").into() }
    [label,&s.model,meter::effort(&s.effort)].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join(" · ")
}

impl App {
    /// 抽屉只在当前会话、正文可见时出现；切走后保留，切回来继续看。滑入时位置含偏移，命中与绘制一致。
    pub(super) fn drawer_frame(&self,w:f32,bottom:f32)->Option<Frame> {
        let d=self.drawer.as_ref()?;
        if d.owner!=self.chat.key || !self.chat.active || !self.body_visible() { return None }
        if d.section!=Section::Btw && self.starter(w,self.size.1 as f32/self.scale).is_some() { return None }
        let mut f=frame(w,self.header_height()+self.pending_height(),bottom,workspace::splitter::paired());
        if d.section==Section::Talk { (f.full,f.docked,f.x,f.width)=(true,false,0.,w); }
        f.x+=d.offset(&f);
        Some(f)
    }

    /// 抽屉下沿：底部协作条、状态行、附件条和输入框之上。
    pub(super) fn drawer_bottom(&self,h:f32)->f32 {
        h-FOOT-self.composer(h)-self.file_bar()-self.task_bar()-self.feedback_height()
    }

    /// 统一的指针入口：抽屉区域内的悬停、左右键、双击和中键都只给抽屉，不穿透到背后的正文链接；
    /// 覆盖模式下按在抽屉外任何位置（正文、顶栏、底栏、输入框）都收起抽屉。返回 true 表示这次消息已处理。
    pub(super) fn drawer_pointer(&mut self,hwnd:HWND,msg:u32,lp:LPARAM)->bool {
        if !matches!(msg,WM_MOUSEMOVE|WM_LBUTTONDOWN|WM_LBUTTONUP|WM_LBUTTONDBLCLK|WM_RBUTTONDOWN|WM_RBUTTONUP|WM_MBUTTONDOWN|WM_MBUTTONUP) { return false }
        if self.selecting || self.seeking.is_some() || self.nav_drag || self.chat.meter.dragging() { return false }
        let (x,y)=((lp.0 as i16) as f32/self.scale,((lp.0>>16) as i16) as f32/self.scale);
        let (w,h)=(self.size.0 as f32/self.scale,self.size.1 as f32/self.scale);
        let Some(frame)=self.drawer_frame(w,self.drawer_bottom(h)) else { return false };
        let repaint=||unsafe { let _=InvalidateRect(Some(hwnd),None,false); };
        if !frame.contains(x,y) {
            // 底部协作条的「原文 / 进度」自己负责切换，先收起会让它马上又打开。
            if !frame.docked && !frame.full && matches!(msg,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_MBUTTONDOWN) && !self.card_toggle_at(w,h,x,y) {
                self.close_drawer();
                repaint();
                // 正文区内的这一下只用来收起；顶栏、底栏和输入框照常响应，不抢输入焦点。
                return y>=frame.top && y<frame.bottom
            }
            return false
        }
        match msg {
            WM_MOUSEMOVE=>{
                self.link_tip=None;
                self.reader.scroll_hot=false;
                let hit=self.drawer.as_ref().and_then(|d|d.control(&frame,x,y));
                unsafe { SetCursor(LoadCursorW(None,IDC_ARROW).ok()); }
                if self.motion.hover(hwnd,hit) { repaint(); }
            }
            WM_LBUTTONDOWN=>{
                self.link_tip=None;
                self.link_press=None;
                let hit=self.drawer.as_ref().and_then(|d|d.control(&frame,x,y));
                self.motion.push(hwnd,hit);
                match self.drawer.as_mut().map(|d|d.click(&frame,x,y)) {
                    Some(Click::Dismiss)=>{ self.close_drawer(); }
                    Some(Click::End)=>{ self.chat.relay.stop_talk(); }
                    Some(Click::Visit(key))=>unsafe { let _=PostMessageW(Some(hwnd),RELAY_MENU,WPARAM(self.chat.key as usize),LPARAM(key as isize)); },
                    Some(Click::Btw)=>{ self.sync_btw(); self.btw_focus=true; }
                    Some(Click::Load(section))=>self.open_drawer(section),
                    Some(Click::Choose)=>{
                        let models=self.chat.meter.models.clone();
                        let d=self.drawer.as_mut().unwrap();
                        d.first_choice=0;
                        d.choices=vec![None];
                        for model in models {
                            let levels=if model.efforts.is_empty() { vec![model.default] } else { model.efforts };
                            for effort in levels {
                                if !effort.is_empty() || self.chat.gemini.is_some() {
                                    d.choices.push(Some(crate::codex::usage::Settings { model:model.id.clone(),effort }));
                                }
                            }
                        }
                    }
                    Some(Click::Pick(value))=>{
                        if let Some(log)=self.btw.get_mut(&self.chat.key) { log.choice=value; }
                        self.sync_btw();
                    }
                    Some(Click::Back(index))=>self.btw_bring_back(index),
                    _=>{}
                }
                repaint();
            }
            WM_LBUTTONUP=>self.motion.release(),
            _=>{}
        }
        true
    }

    /// 底部协作条的「原文 / 进度」：同一分区再点一次收起。
    pub(super) fn toggle_drawer(&mut self,section:Section) {
        if let Some(d)=&mut self.drawer && d.owner==self.chat.key && d.relay {
            if d.section==section { self.close_drawer(); } else { d.show(section); }
            return
        }
        if self.drawer.as_ref().is_some_and(|d|d.owner==self.chat.key) {
            let Some(content)=self.relay_details() else { return };
            if let Some(d)=&mut self.drawer { d.replace(content); d.show(section); }
            return
        }
        let Some(content)=self.relay_details() else { return };
        self.drawer=Some(Drawer::new(self.chat.key,section,content));
        self.motion.start(self.hwnd);
    }

    /// 正文协作块的「查看任务原文 / 查看进度」：打开或切到对应分区，不因再点一次而收起。
    pub(super) fn open_drawer(&mut self,section:Section) {
        if let Some(d)=&mut self.drawer && d.owner==self.chat.key && d.relay {
            if d.section!=section { d.show(section); }
            return
        }
        if self.drawer.as_ref().is_some_and(|d|d.owner==self.chat.key) {
            let Some(content)=self.relay_details() else { return };
            if let Some(d)=&mut self.drawer { d.replace(content); d.show(section); }
            return
        }
        let Some(content)=self.relay_details() else { return };
        self.drawer=Some(Drawer::new(self.chat.key,section,content));
        self.motion.start(self.hwnd);
    }

    /// 正看着群聊。
    pub(super) fn talk_open(&self)->bool { self.drawer.as_ref().is_some_and(|d|d.section==Section::Talk && d.owner==self.chat.key) && self.chat.relay.in_talk(self.chat.key) }

    /// 正看着群聊，讨论还没完，写的话转给两位。
    pub(super) fn speaking(&self)->bool { self.talk_open() && self.chat.relay.talk_live(self.chat.key) }

    /// 换到群聊：两位的发言排在一起看，输入框里写的话转给两位。
    pub(super) fn open_talk(&mut self) {
        let key=self.chat.key;
        let Some((title,history))=self.chat.relay.talk_view(key) else { return };
        self.close_drawer();
        self.chat.compose.confirm=None;
        let signature=self.chat.relay.talk_mark(key).unwrap_or_default();
        self.drawer=Some(Drawer::new(key,Section::Talk,Content { signature,title,history,actions:Vec::new(),task_row:None }));
        self.sync_drawer();
        unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
    }

    fn sync_talk(&mut self) {
        let key=self.chat.key;
        let relay=&self.chat.relay;
        let (mark,live,ending)=(relay.talk_mark(key),relay.talk_live(key),relay.talk_stopping());
        let Some(mark)=mark else { self.close_drawer(); return };
        let stale=self.drawer.as_ref().is_some_and(|d|d.signature!=mark);
        let content=if stale { self.chat.relay.talk_view(key) } else { None };
        let Some(d)=&mut self.drawer else { return };
        (d.talking,d.ending)=(live,ending);
        if let Some((title,history))=content { d.replace(Content { signature:mark,title,history,actions:Vec::new(),task_row:None }); }
    }

    /// 收起抽屉。BTW 输入框的文字留给该会话下次打开；焦点在 BTW 输入框时还给主输入框，主草稿与排队都不动。
    pub(super) fn close_drawer(&mut self)->bool {
        let Some(d)=self.drawer.take() else { return false };
        if let Some(log)=self.btw.get_mut(&d.owner) && self.btw_bound==d.owner { log.draft=self.btw_edit.text(); }
        self.btw_edit.hide();
        self.btw_focus=false;
        if unsafe { GetFocus() }==self.btw_edit.hwnd && self.chat.active { self.draft.focus(false); }
        true
    }

    /// 协作结束收起后抽屉随之关闭；内容变化时按签名重建。
    pub(super) fn sync_drawer(&mut self) {
        let Some(d)=&self.drawer else { return };
        if d.owner!=self.chat.key { return }
        if d.section==Section::Talk { return self.sync_talk() }
        if d.section==Section::Btw { self.sync_btw(); }
        let Some(d)=&self.drawer else { return };
        let key=self.chat.relay.display_key();
        if d.checked==Some(key) && self.relay_card_open() { return }
        match self.relay_signature() {
            // 只剩 BTW 时保留抽屉，协作分区随之隐藏。
            None if d.section==Section::Btw=>{ if let Some(d)=&mut self.drawer { d.relay=false; } return }
            None=>{ self.close_drawer(); return }
            Some(signature) if signature!=d.signature=>{
                if let Some(content)=self.relay_details() && let Some(d)=&mut self.drawer { d.replace(content); }
            }
            _=>{}
        }
        if let Some(d)=&mut self.drawer { d.checked=Some(key); }
    }
}

// 09：读到首个小标题之前的过程日志中部，刷新（日志末尾追加、末行原地改写、成员状态变化）不跳回顶部，行内偏移也保留；
// 顶行本身被改写时退回按小标题定位。
#[test]
fn refresh_keeps_the_reading_place_inside_the_log_before_any_heading() {
    use crate::history::Kind;
    let content=|log:usize,last:&str,member:&str,sig:&str|{
        let mut h=History::default();
        for i in 0..log { h.line(Kind::Label,&format!("第 {i} 条过程记录")); }
        h.line(Kind::Label,last);
        h.line(Kind::Markdown(2),"成员进度");
        for i in 0..30 { h.line(Kind::Text,&format!("成员 {i} · {member}")); }
        Content { signature:sig.into(),title:"协作".into(),history:h,actions:Vec::new(),task_row:None }
    };
    let mut d=Drawer::new(1,Section::Progress,content(80,"第 1 步 · 已发出，等待接收","处理中","a"));
    d.reader.place(37,-6.5);
    d.replace(content(82,"第 1 步 · 已接收，处理中","处理中","b"));
    assert_eq!((d.top(),d.reader.top_offset()),(Some(37),-6.5),"日志中部原位，行内偏移不清零");
    assert_eq!(d.reader.history.text(37),"第 37 条过程记录");
    // 读到成员进度里：成员状态改写了，按小标题和相对行保持。
    let at=d.reader.history.rows.iter().position(|r|r.text=="成员进度").unwrap();
    d.reader.place(at+5,-3.);
    d.replace(content(83,"第 1 步 · 已回复","已回复","c"));
    let heading=d.reader.history.rows.iter().position(|r|r.text=="成员进度").unwrap();
    assert_eq!((d.top(),d.reader.top_offset()),(Some(heading+5),-3.),"顶行被改写时按小标题定位");
    // 停在最上面时刷新仍从头看。
    d.reader.jump(0);
    d.replace(content(84,"第 1 步 · 已回复","已回复","d"));
    assert_eq!(d.top(),None);
}
