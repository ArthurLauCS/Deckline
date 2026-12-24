use super::*;
use crate::highlight::Lang;
use std::collections::HashMap;
mod rows;
pub(super) use rows::Quick;

pub(super) const TOP:f32=42.;
const ITEM:f32=26.;
const FOOTER:f32=140.;
const COMPACT:f32=68.;
/// 左边专门用来拖的那一条。
const GRIP:f32=10.;
/// 栏宽到这里，文件列表就从代码上面挪到左边单独一列。
const WIDE:f32=820.;
/// 代码区窄过这个宽度时只留一列行号。
const SLIM:f32=620.;
/// 并排时代码区至少这么宽，两边才都看得清；不够就先按统一视图显示。
const SPLIT:f32=700.;

pub(super) enum Action { Source, Close, Toggle, Chat, Back, Resize, Paint, Confirm, Context(usize), Shortcut(Quick,usize), Find(bool) }

#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Tool { Tree, Unified, Split, Wrap, Chat, Zen, Refresh, Close, Fold, Find, Files }

/// 拖动条拖过头时，松手会做的事。
#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Pull { Fold, Expand, Restore, HideChat }
impl Pull {
    fn label(self)->&'static str {
        use crate::language::tr;
        match self {
            Self::Fold=>tr("松手：折起改动栏","Release to fold"),
            Self::Expand=>tr("松手：放大看改动","Release to expand"),
            Self::Restore=>tr("松手：还原成右侧栏","Release to restore"),
            Self::HideChat=>tr("松手：收起会话","Release to hide the chat"),
        }
    }
}

/// 可见代码行的排版缓存。只在内容、横向位置、选中状态或主题变化时重排，离开视口即释放。
#[derive(Default)]
pub(in crate::window::workspace::changes) struct Cells { owner:(usize,usize,u8), frame:u64, map:std::collections::HashMap<(usize,usize,usize,bool),Cell> }
struct Cell { layout:windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, marks:Vec<(f32,f32)>, indent:f32, frame:u64 }

/// 文件列表每帧要用的测量结果：名称宽度按字体缓存，重名路径在列表换新时算一次。
#[derive(Default)]
pub(in crate::window::workspace::changes) struct Measure {
    widths:RefCell<(usize,HashMap<(usize,String),f32>)>,
    dups:RefCell<(usize,usize,Vec<bool>)>,
}

impl Panel {
    /// 单行文字的自然宽度，同一字体下只测一次。
    pub(super) fn text_width(&self,text:&str,fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat)->f32 {
        use windows::core::Interface;
        let mut cache=self.measure.widths.borrow_mut();
        let owner=Rc::as_ptr(&self.fonts) as usize;
        if cache.0!=owner || cache.1.len()>1024 { *cache=(owner,HashMap::new()); }
        let key=(fmt.as_raw() as usize,text.to_owned());
        if let Some(&w)=cache.1.get(&key) { return w }
        let mut metrics=windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        let w=unsafe {
            self.fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),fmt,100000.,64.)
                .and_then(|l|l.GetMetrics(&mut metrics)).map_or(f32::NAN,|_|metrics.widthIncludingTrailingWhitespace)
        };
        if w.is_finite() { cache.1.insert(key,w); }
        w
    }

    /// 同一路径是否同时有暂存和未暂存两行。列表换新时整表重算一次，绘制时只查表。
    pub(super) fn duplicated(&self,i:usize)->bool {
        let mut dups=self.measure.dups.borrow_mut();
        let key=(Arc::as_ptr(&self.files) as *const File as usize,self.files.len());
        if (dups.0,dups.1)!=key {
            let mut counts:HashMap<&str,usize>=HashMap::new();
            for f in self.files.iter() { *counts.entry(f.path.as_str()).or_default()+=1; }
            *dups=(key.0,key.1,self.files.iter().map(|f|counts[f.path.as_str()]>1).collect());
        }
        dups.2.get(i).copied().unwrap_or(false)
    }

    /// 一列行号的宽度，按这个文件最大的行号留位。
    fn gutter(&self)->f32 { self.digits as f32*(self.fonts.metrics.small*0.64)+12. }

    /// 窄的时候只留一列行号：删掉的行写旧行号，其余写新行号。
    fn slim(&self)->bool { self.dimensions().0-7.-self.code_x()<SLIM }

    /// 半角一格多宽，用当前字体实测。
    fn cell_width(&self)->f32 {
        let measured=self.text_width("0000000000",&self.fonts.diff)/10.;
        if measured>0. { measured } else { self.fonts.metrics.project*0.6 }
    }

    /// 与正文裁剪框共用行号和右侧留白。
    pub(super) fn visible_columns(&self)->usize {
        let room=self.dimensions().0-7.-self.code_x();
        let lane=if self.is_split() { room/2.-self.gutter() } else { room-self.gutter()*if self.slim() { 1. } else { 2. } };
        ((lane-10.-3.)/self.cell_width()).floor().max(1.) as usize
    }

    pub(super) fn max_column(&self)->usize { if HABIT.get().wrap { 0 } else { self.longest.saturating_sub(self.visible_columns()) } }

    /// 宽度、并排或换行变了就重新折行，最上面那一行代码留在原处。
    pub(super) fn relayout(&mut self) {
        let shape=(self.is_split(),if HABIT.get().wrap { self.visible_columns() } else { 0 });
        if self.shape==shape { return }
        let raw=self.top_line();
        self.shape=shape;
        self.fold();
        self.top=self.visual(raw);
    }

    /// 算出每一行从第几个可视行开始。内容或样子变了才重算。
    pub(super) fn fold(&mut self) {
        self.starts.clear();
        let (split,cols)=self.shape;
        if cols==0 || self.lines.iter().all(|l|l.width<=cols) { return }
        let high=|i:Option<usize>|i.map_or(1,|i|self.lines[i].folds(cols).1.len()) as u32;
        let mut sum=0;
        self.starts=if split { self.pairs.iter().map(|&[a,b]|{ sum+=high(a).max(if a==b { 0 } else { high(b) }); sum }).collect() }
            else { (0..self.lines.len()).map(|i|{ sum+=high(Some(i)); sum }).collect() };
        self.starts.insert(0,0);
    }

    /// 可视行对应第几行（并排时第几对），以及是它折出来的第几段。
    fn unit(&self,visual:usize)->(usize,usize) {
        if self.starts.is_empty() { return (visual,0) }
        let i=self.starts.partition_point(|&s|s as usize<=visual)-1;
        (i,visual-self.starts[i] as usize)
    }

    /// 最上面正显示的是哪一行原始代码。
    pub(super) fn top_line(&self)->usize {
        let i=self.unit(self.top).0;
        if self.shape.0 { self.pairs.get(i).and_then(|r|r[0].or(r[1])).unwrap_or_default() } else { i.min(self.lines.len().saturating_sub(1)) }
    }

    /// 这一行原始代码从第几个可视行开始。
    pub(super) fn visual(&self,raw:usize)->usize {
        let i=if self.shape.0 { self.pairs.iter().position(|r|r.contains(&Some(raw))).unwrap_or_default() } else { raw.min(self.lines.len().saturating_sub(1)) };
        self.starts.get(i).map_or(i,|&s|s as usize)
    }
}
impl Cells {
    pub(super) fn clear(&mut self) { self.map.clear(); }
    #[cfg(test)]
    pub(super) fn len(&self)->usize { self.map.len() }
    #[cfg(test)]
    pub(super) fn marks(&self,i:usize)->Vec<Vec<(f32,f32)>> { self.map.iter().filter(|(k,_)|k.0==i).map(|(_,c)|c.marks.clone()).collect() }
    #[cfg(test)]
    pub(super) fn layout(&self,i:usize)->Option<windows::Win32::Graphics::DirectWrite::IDWriteTextLayout> { self.map.iter().find(|(k,_)|k.0==i).map(|(_,c)|c.layout.clone()) }
}

impl Panel {
    /// 工具从右往左排，放不下的先省掉次要的几个。
    pub(super) fn tools(&self)->impl Iterator<Item=(Tool,[f32;4])> {
        use Tool::*;
        let w=self.dimensions().0;
        let (zen,wide)=(self.zen(),self.wide());
        let en=if crate::language::is_en() { 8. } else { 0. };
        let mut right=w-6.;
        let mut out=vec![];
        for (tool,width,shown,gap) in [(Close,30.,true,0.),(Refresh,30.,self.source.is_none(),2.),(Zen,48.+2.*en,true,2.),
            (Chat,78.,zen && screens::mode()==screens::Mode::Joined && w>=520.,4.),(Wrap,46.+en,w>=500.,4.),
            (Split,46.+en,wide && w>=640.,12.),(Unified,46.+3.*en,wide && w>=640.,1.),(Tree,46.,wide && w>=720. && self.code_x()>=180.,14.),(Files,32.,w>=400.,8.),(Find,32.,w>=400.,2.)] {
            if !shown { continue }
            right-=width+gap;
            out.push((tool,[right,5.,width,31.]));
        }
        if !zen { out.push((Fold,[self.grip()+2.,5.,24.,31.])); }
        out.into_iter()
    }

    fn tool_tip(tool:Tool)->&'static str {
        use crate::language::tr;
        match tool {
            Tool::Find=>tr("查找改动内容 · Ctrl+F","Find in diff · Ctrl+F"),
            Tool::Files=>tr("筛选文件 · Ctrl+P","Filter files · Ctrl+P"),
            Tool::Tree=>tr("切换树形 / 平铺文件列表","Toggle tree / flat file list"),
            Tool::Unified=>tr("新旧代码合在一列看","Unified diff"),
            Tool::Split=>tr("左边旧代码，右边新代码","Side-by-side diff"),
            Tool::Wrap=>tr("长行自动折到下一行 / 单行横向滚动","Wrap long lines / scroll sideways"),
            Tool::Chat=>tr("会话留在旁边 / 收起会话","Keep the chat beside / hide it"),
            Tool::Zen=>tr("改动占大部分窗口 / 还原成右侧栏","Expand the diff / back to the side panel"),
            Tool::Refresh=>tr("重新读取改动","Reload changes"),
            Tool::Close=>tr("关闭改动栏","Close"),
            Tool::Fold=>tr("折起改动栏","Fold the panel"),
        }
    }

    // 左端：查找框或来源按钮；右端让给第一组工具按钮。
    fn bar_end(&self)->f32 {
        let w=self.dimensions().0;
        self.tools().filter(|(t,_)|*t!=Tool::Fold).map(|(_,r)|r[0]).fold(w,f32::min)-8.
    }

    pub(super) fn dimensions(&self)->(f32,f32) { (self.size.0 as f32/self.scale,self.size.1 as f32/self.scale) }
    fn zen(&self)->bool { self.mode==Display::Zen }
    /// 文件列表单独放在左边一列。放大看时总是这样，右侧栏拖得够宽也是。
    pub(super) fn wide(&self)->bool { self.zen() || self.dimensions().0>=WIDE }
    pub(super) fn is_split(&self)->bool { self.split && self.wide() && self.dimensions().0-self.code_x()>=SPLIT }
    #[cfg(test)]
    pub(super) fn zen_beside(&self)->bool { self.zen() && self.docked.is_some() }
    /// 左边拖动条的宽度。改动独占窗口时没有东西可拖。
    pub(super) fn grip(&self)->f32 { if self.mode==Display::Drawer || self.docked.is_some() { GRIP } else { 0. } }
    // 禅模式窄到放不下文件列时直接收起左栏，不留空壳；Ctrl+P 和 F6 仍可切换文件。
    pub(super) fn code_x(&self)->f32 {
        let grip=self.grip();
        if !self.wide() { return grip }
        let x=self.file_width.min((self.dimensions().0-grip-330.).max(0.));
        if x<180. { grip } else { grip+x }
    }
    pub(super) fn divider(&self,x:f32,y:f32)->bool {
        self.on_grip(x) || self.wide() && self.code_x()>self.grip() && y>=TOP && (x-self.code_x()).abs()<=4.
    }
    pub(super) fn on_grip(&self,x:f32)->bool { !self.collapsed && x<self.grip() }
    pub(super) fn item(&self)->f32 { if self.wide() { 28.+self.fonts.metrics.project-METRICS.project } else { ITEM+self.fonts.metrics.diff_row()-24. } }
    pub(super) fn tree_visible(&self)->bool { self.filtered.is_none() && self.wide() && !self.flat }
    /// 工具行里折起按钮右边，来源和查找框从这里开始。
    fn bar_x(&self)->f32 { if self.zen() { self.grip()+14. } else { self.grip()+28. } }
    fn source_button(&self)->Option<[f32;4]> {
        let x=self.bar_x();
        let end=self.bar_end();
        (!self.find_open && end>x+65.).then_some([x,5.,end-x,31.])
    }

    /// 查找条：外框、命中数和 ↑ ↓ × 按钮。窄时依次省掉命中数和上下按钮，只留关闭。
    pub(super) fn find_bar(&self)->Option<([f32;4],Vec<(usize,[f32;4])>,Option<[f32;4]>)> {
        if !self.find_open || self.collapsed { return None }
        let x=self.bar_x();
        let end=self.bar_end();
        let room=end-x;
        if room<60. { return Some(([x,7.,room.max(24.),28.],vec![],None)) }
        let full=room>=260.;
        let buttons=if full { 3 } else { 1 };
        let count=full.then_some(66.).unwrap_or(0.);
        let field=room-buttons as f32*28.-count-4.;
        let mut right=x+field+4.;
        let counter=full.then(||{ let r=[right,7.,count,28.]; right+=count; r });
        let keys=(0..3).filter(|&k|full || k==2).map(|k|{ let r=[right,7.,26.,28.]; right+=28.; (k,r) }).collect();
        Some(([x,7.,field,28.],keys,counter))
    }

    fn query_empty(&self)->bool { unsafe { GetWindowTextLengthW(self.query.hwnd)==0 } }

    /// 底部批注区：空改动时不画；没有批注也没在写时收成一行引导框。
    pub(super) fn footer(&self)->f32 {
        if self.files.is_empty() && self.notes.is_empty() { return 0. }
        if self.compact_notes() { COMPACT } else { FOOTER }
    }

    pub(super) fn compact_notes(&self)->bool {
        !self.composing && self.notes.is_empty() && self.editing.is_none() && self.selection.is_none()
            && unsafe { GetWindowTextLengthW(self.edit.hwnd)==0 && GetFocus()!=self.edit.hwnd }
    }

    pub(super) fn guide(&self)->[f32;4] {
        let (w,h)=self.dimensions();
        [self.code_x()+6.,h-COMPACT+30.,w-self.code_x()-18.,30.]
    }
    fn file_rows(&self)->usize { if self.tree_visible() { self.tree.len() } else { self.visible_files() } }
    fn count(&self)->usize {
        let h=self.dimensions().1;
        if self.wide() { (((h-TOP)/self.item()) as usize).max(1).min(self.file_rows()) }
        else { ((h/136.) as usize).clamp(2,6).min(self.file_rows()) }
    }
    pub(super) fn code_y(&self)->f32 { TOP+if self.wide() { 0. } else { self.item()*self.count() as f32 }+if self.files.is_empty() { 0. } else { 32. } }
    pub(super) fn page(&self)->usize { (((self.dimensions().1-self.footer()-self.code_y())/self.fonts.metrics.diff_row()) as usize).max(1) }
    fn total(&self)->usize { self.starts.last().map_or(if self.shape.0 { self.pairs.len() } else { self.lines.len() },|&n|n as usize) }
    fn max_top(&self)->usize { self.total().saturating_sub(self.page()) }
    fn line_at(&self,visual:usize,lane:Lane)->Option<usize> {
        let at=self.unit(visual).0;
        let i=if lane==Lane::Both { at } else { self.pairs.get(at)?[usize::from(lane==Lane::New)]? };
        lane.accepts(self.lines.get(i)?).then_some(i)
    }
    pub(super) fn file_hit(&self,x:f32,y:f32)->Option<usize> {
        let w=if self.wide() { self.code_x() } else { self.dimensions().0 };
        if x>=w || x<self.grip() || y<TOP { return None }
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
        self.relayout();
        let (w,h)=self.dimensions();
        let footer=self.footer();
        let bottom=h-footer;
        self.top=self.top.min(self.max_top());
        self.first=self.first.min(self.file_rows().saturating_sub(self.count()));
        let find=self.find_bar();
        let popup=self.popup.is_some();
        // 查询框为空时只留插入点那一小段，后面露出面板上画的占位提示。
        if let Some(([x,y,width,_],..))=find && !popup {
            let inner=if self.query_empty() { 10f32.min(width-12.) } else { width-12. };
            self.query.place(dpi,x+6.,y+3.,inner.max(1.),22.)?;
        } else { self.query.hide(); }
        if self.collapsed || popup || footer<=0. || self.compact_notes() { self.edit.hide(); }
        else { self.edit.place(dpi,self.code_x()+15.,bottom+38.,w-self.code_x()-35.,48.)?; }
        self.gfx.bind(&self.surface.swap,dpi as f32)?;
        let dc=&self.gfx.dc;
        unsafe { dc.BeginDraw(); dc.Clear(Some(&color(PAL.panel))); }
        let f=&self.fonts;
        let p=Paint { gfx:&self.gfx,fonts:f,press:self.motion.depth() };
        if self.collapsed {
            p.fill(0.,0.,1.,h,PAL.edge);
            p.chevron(18.,20.,2.,PAL.muted);
            for (i,label) in [crate::language::tr("改","±"),crate::language::tr("动","")].iter().enumerate() { p.paragraph(rect(0.,36.+20.*i as f32,RAIL,20.),label,&f.action,PAL.text); }
            if !self.notes.is_empty() { p.paragraph(rect(0.,80.,RAIL,20.),&self.notes.len().to_string(),&f.caption,PAL.muted); }
            unsafe { dc.EndDraw(None,None)?; }
            return self.gfx.present(&self.surface.swap)
        }
        self.column=self.column.min(self.max_column());
        let source=if self.update { crate::language::tr("技能更新","Skill update") } else if self.source.is_some() { crate::language::tr("任务改动","Task diff") } else { crate::language::tr("工作区改动","Workspace") };
        let (zen,wide)=(self.zen(),self.wide());
        let split=self.is_split();
        let left=self.code_x();
        let fw=if wide { left } else { w };
        let grip=self.grip();
        let item=self.item();
        use crate::language::tr;
        use Tool::*;
        p.fill(0.,TOP-1.,w,1.,PAL.line);
        if let Some([x,y,width,_])=self.source_button() {
            let n=self.visible_files();
            let source=if width>=145. { source } else if self.source.is_some() { tr("任务","Task") } else { tr("工作区","Worktree") };
            let title=if width>=208. { format!("⇄ {source} · {}{n}",screens::seat(self.side," · ")) } else { format!("⇄ {source} · {n}") };
            p.label(x,y+5.,width,&title,&f.project,PAL.link);
        }
        if let Some(([x,y,width,height],keys,counter))=&find {
            p.field(*x,*y,*width,*height,unsafe { GetFocus()==self.query.hwnd });
            if self.query_empty() {
                let tip=if self.find_files { tr("筛选文件名… Enter 切换","Filter files… Enter to switch") } else { tr("查找改动内容… Enter 下一处","Find in diff… Enter for next") };
                p.line(x+18.,*y+2.,width-24.,tip,&f.single,PAL.muted);
            }
            if let Some([cx,cy,cw,ch])=counter {
                let text=self.find_count().map_or_else(String::new,|(a,b)|format!("{a} / {b}"));
                p.paragraph(rect(*cx,*cy,*cw,*ch),&text,&f.caption,if text.starts_with("0 /") { PAL.neg } else { PAL.muted });
            }
            for (k,[bx,by,bw,bh]) in keys {
                p.paragraph(rect(*bx,*by,*bw,*bh),["↑","↓","×"][*k],&f.action,PAL.text);
            }
        }
        let tools:Vec<_>=self.tools().collect();
        if let (Some((_,a)),Some((_,b)))=(tools.iter().find(|t|t.0==Unified),tools.iter().find(|t|t.0==Split)) {
            p.round(a[0]-2.,a[1]-1.,b[0]+b[2]-a[0]+4.,a[3]+2.,7.,PAL.line);
            p.round(a[0]-1.,a[1],b[0]+b[2]-a[0]+2.,a[3],6.,PAL.panel);
        }
        if let Some((_,t))=tools.iter().find(|t|t.0==Tree) { p.fill(t[0]+t[2]+7.,12.,1.,17.,PAL.line); }
        for &(tool,[x,y,width,height]) in &tools {
            let selected=tool==Unified && !split || tool==Split && split || tool==Wrap && HABIT.get().wrap || tool==Chat && self.docked.is_some() || matches!(tool,Find|Files) && self.find_open && self.find_files==(tool==Files);
            if selected { p.round(x,y,width,height,5.,PAL.hover); }
            if let Some(icon)=match tool { Find=>Some("\u{e721}"),Files=>Some("\u{e71c}"),Refresh=>Some("\u{e72c}"),Close=>Some("\u{e711}"),_=>None } {
                p.paragraph(rect(x,y,width,height),icon,&f.icons,if selected { PAL.text } else { PAL.muted });
                continue
            }
            let label=match tool {
                Tree=>if self.flat { tr("树形","Tree") } else { tr("平铺","Flat") },
                Unified=>tr("统一","Unified"),Split=>tr("并排","Split"),
                Wrap=>tr("换行","Wrap"),
                Chat=>if self.docked.is_some() { tr("收起会话","Hide chat") } else { tr("显示会话","Show chat") },
                Zen=>if zen { tr("还原","Restore") } else { tr("放大","Expand") },_=>"›",
            };
            p.paragraph(rect(x,y,width,height),label,&f.caption,if selected { PAL.text } else { PAL.muted });
        }
        let kind_width=self.kind_width();
        for slot in 0..self.count() {
            if wide { self.draw_row(&p,slot); continue }
            let y=TOP+slot as f32*item;
            let Some(i)=self.row_file(slot) else { continue };
            let file=&self.files[i];
            let active=self.index==i;
            if active {
                p.fill(grip,y,fw-grip-5.,item,PAL.surface);
                p.fill(grip,y+4.,3.,item-8.,PAL.muted);
            }
            let count=self.notes.iter().filter(|n|n.file==*file).count()+usize::from(active && self.editing.is_none() && unsafe { GetWindowTextLengthW(self.edit.hwnd) }>0);
            let reserve=if count>0 {
                p.paragraph(rect(fw-80.,y,74.,item),&format!("{} {count}",crate::language::tr("评论","Notes")),&f.single,PAL.link);
                78.
            } else { 0. };
            let kind=if self.source.is_some() { match self.states.get(i).map(|v|v.code) {
                Some('A')=>tr("新增","New"),Some('D')=>tr("删除","Deleted"),Some('M')=>tr("修改","Edited"),_=>file.label()
            } } else { file.label() };
            let tone=match file.kind { "已暂存"=>PAL.pos,"未跟踪"=>PAL.link,"冲突"=>PAL.neg,_=>PAL.muted };
            p.paragraph(rect(grip+9.,y,kind_width,item),kind,&f.single,tone);
            self.name_and_dir(&p,grip+11.+kind_width,y,fw-grip-kind_width-24.-reserve,item,&file.path,&f.single_bold);
        }
        if self.file_rows()>self.count() {
            let k=item*self.count() as f32/self.file_rows() as f32;
            p.fill(fw-6.,TOP+k*self.first as f32,3.,(k*self.count() as f32).max(4.),PAL.track);
        }
        if wide && left>grip { p.fill(left-1.,TOP,1.,h-TOP,if matches!(self.drag,Some(Drag::Divider(_))) { PAL.muted } else { PAL.edge }); }
        let start=self.code_y();
        let mid=left+(w-left-7.)/2.;
        let row=self.fonts.metrics.diff_row();
        if !self.files.is_empty() {
            p.fill(left,start-31.,w-left,30.,PAL.surface);
            let slim=self.slim();
            let step=self.gutter();
            if !slim {
                p.line(left+8.,start-26.,46.,tr("旧行","Old"),&f.single,PAL.muted);
                p.line(if split { mid+8. } else { left+8.+step },start-26.,46.,tr("新行","New"),&f.single,PAL.muted);
            }
            let hint=if slim { left+10. } else { left+14.+step*if split { 1. } else { 2. } }.max(left+if slim { 0. } else if split { 58. } else { 100. });
            let name=self.files.get(self.index).map_or("",|v|v.path.as_str());
            let filtered;
            let name=if let Some(files)=&self.filtered {
                let position=files.iter().position(|&i|i==self.index).map_or(0,|i|i+1);
                filtered=format!("{position}/{} · {name}",files.len());
                &filtered
            } else { name };
            let mut end=if split { mid-6. } else { w-68. };
            // 本文件增删多少行，写在文件名右边。
            if let Some((plus,minus))=self.counts.get(self.index).copied().flatten() {
                for (text,tone) in [(format!("-{minus}"),PAL.neg),(format!("+{plus}"),PAL.pos)] {
                    let width=self.text_width(&text,&f.single)+8.;
                    if width.is_finite() && end-width>hint+90. { end-=width; p.paragraph(rect(end,start-31.,width,30.),&text,&f.single,tone); }
                }
            }
            p.paragraph(rect(hint,start-31.,(end-hint).max(1.),30.),name,&f.single,PAL.text);
            p.label(w-60.,start-26.,22.,"↑",&f.bold,PAL.link);
            p.label(w-30.,start-26.,22.,"↓",&f.bold,PAL.link);
            if split { p.fill(mid,start-31.,1.,30.,PAL.line); }
        }
        p.fill(left,start,w-left,(bottom-start).max(0.),PAL.code);
        if !self.status.is_empty() { p.line(left+12.,start+12.,w-left-24.,&self.status,&f.single_bold,PAL.muted); }
        let mut cells=std::mem::take(&mut self.cells);
        let owner=(Rc::as_ptr(&self.gfx) as usize,Rc::as_ptr(&self.fonts) as usize,PAL.theme() as u8);
        if cells.owner!=owner { cells.map.clear(); cells.owner=owner; }
        cells.frame=cells.frame.wrapping_add(1);
        let lang=Lang::of_path(self.files.get(self.index).map_or("",|f|f.path.as_str()));
        let cols=self.shape.1;
        let slim=self.slim() && !split;
        let band=blend(PAL.code,PAL.link,if PAL.light { 0.07 } else { 0.1 });
        let empty=blend(PAL.code,PAL.line,if PAL.light { 0.45 } else { 0.5 });
        for visual in self.top..(self.top+self.page()).min(self.total()) {
            let y=start+(visual-self.top) as f32*row;
            let (unit,part)=self.unit(visual);
            let mut cell=|i:usize,x:f32,right:f32,lane:Lane| {
                let line=&self.lines[i];
                let selected=self.match_row==Some(i) || self.selection.is_some_and(|(a,b)|(a.min(b)..=a.max(b)).contains(&i)) && self.lane.accepts(line)
                    && (lane==Lane::Both || self.lane==Lane::Both || self.lane==lane);
                let (bg,tone)=match (line.old,line.new) {
                    (Some(_),None)=>(PAL.minus,PAL.neg),(None,Some(_))=>(PAL.plus,PAL.pos),(None,None)=>(band,PAL.link),_=>(PAL.code,PAL.text),
                };
                if selected || bg!=PAL.code { p.fill(x,y,right-x,row,if selected { PAL.select } else { bg }); }
                if part==0 && self.markers.iter().any(|&(first,side)|first==i && (lane==Lane::Both || side==Lane::Both || lane==side)) {
                    p.round(x+1.,y+8.,6.,6.,3.,PAL.link);
                }
                let mut col=x+10.;
                let gutter=self.gutter();
                for (side,n) in [(Lane::Old,if slim { line.new.or(line.old) } else { line.old }),(Lane::New,line.new)] {
                    if lane!=Lane::Both && lane!=side || slim && side==Lane::New { continue }
                    if let Some(n)=n.filter(|_|part==0) { p.line(col,y+2.,gutter-2.,&n.to_string(),&f.single,if selected { PAL.text } else { PAL.muted }); }
                    col+=gutter;
                }
                let limit=((right-col)/6.) as usize+2;
                // 换行时按第几段缓存，横向滚动时按列缓存。
                let key=if cols>0 { (i,part,usize::MAX-cols,selected) } else { (i,self.column,limit,selected) };
                if !cells.map.contains_key(&key) {
                    let made=if cols>0 {
                        let (indent,parts)=line.folds(cols);
                        parts.get(part).and_then(|&(first,count)|self.build_cell(i,first,0,count,selected,lang,tone)).map(|mut c|{ if part>0 { c.indent=indent as f32*self.cell_width(); } c })
                    } else {
                        let (first,pad)=line.start(self.column);
                        self.build_cell(i,first,pad,limit,selected,lang,tone)
                    };
                    if let Some(made)=made { cells.map.insert(key,made); }
                }
                let Some(c)=cells.map.get_mut(&key) else { return };
                c.frame=cells.frame;
                let col=col+c.indent;
                for &(a,b) in &c.marks {
                    if col+a<right { p.fill(col+a,y+1.,(b-a).min(right-col-a),row-2.,blend(bg,tone,0.3)); }
                }
                unsafe {
                    p.gfx.dc.PushAxisAlignedClip(&rect(col,y,(right-col-3.).max(0.),row),windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
                    p.layout(col,y+1.,&c.layout,if selected { PAL.text } else if line.old.is_none() && line.new.is_none() { PAL.link } else { PAL.text });
                    p.gfx.dc.PopAxisAlignedClip();
                }
            };
            if split {
                let [a,b]=self.pairs[unit];
                // 改动块标题只画一次，横跨两栏。
                if a.is_some() && a==b && a.is_some_and(|i|self.lines[i].old.is_none() && self.lines[i].new.is_none()) {
                    cell(a.unwrap_or_default(),left,w-7.,Lane::Both);
                    continue
                }
                match a { Some(i)=>cell(i,left,mid,Lane::Old),None=>p.fill(left,y,mid-left,row,empty) }
                match b { Some(i)=>cell(i,mid,w-7.,Lane::New),None=>p.fill(mid,y,w-7.-mid,row,empty) }
                p.fill(mid,y,1.,row,PAL.line);
            } else { cell(unit,left,w-7.,Lane::Both); }
        }
        let frame=cells.frame;
        cells.map.retain(|_,c|c.frame==frame);
        self.cells=cells;
        if let Some([x,y,width,height])=self.hbar() { p.fill(x,y,width,height,PAL.muted); }
        if split && self.total()<self.page() { p.fill(mid,start+self.total() as f32*row,1.,(bottom-start-self.total() as f32*row).max(0.),PAL.line); }
        if self.max_top()>0 {
            let (y,bar)=self.thumb();
            p.fill(w-6.,y,4.,bar,PAL.track);
        }
        if footer>0. { self.draw_footer(&p,w,h,bottom); }
        self.motion.paint_hover(&p);
        self.draw_grip(&p,h);
        if popup {
            let cover=if PAL.light { PAL.track } else { 0 };
            p.veil(0.,0.,w,h,0.,cover,if PAL.light { 0.12 } else { 0.28 });
            self.draw_popup(&p);
        }
        unsafe { dc.EndDraw(None,None)?; }
        self.gfx.present(&self.surface.swap)
    }

    fn hover_tip(&self)->Option<String> {
        let at=self.motion.hovered()?;
        if let Some((tool,_))=self.tools().find(|(_,r)|*r==at) { let tip=Self::tool_tip(tool); return (!tip.is_empty()).then(||tip.into()) }
        let slot=self.file_hit(at[0],at[1])?;
        let file=self.files.get(self.row_file(slot)?)?;
        Some(self.quick_hit(slot,at[0],at[1]).map_or_else(||file.path.clone(),|(q,_)|q.label(file).into()))
    }

    // 底部批注区。提示行之下是引导框或展开后的输入框，抬头写明批注落在哪个文件和哪几行。
    fn draw_footer(&self,p:&Paint,w:f32,h:f32,bottom:f32) {
        use crate::language::tr;
        let f=&self.fonts;
        let left=self.code_x();
        let file=self.files.get(self.index).map(|v|v.path.rsplit('/').next().unwrap_or(&v.path)).unwrap_or("");
        let label=if let Some(i)=self.editing.filter(|&i|self.selection.is_none() && !self.notes[i].anchor.is_empty()) {
            format!("{} · {}",tr("原行已变","Lines changed"),self.notes[i].range)
        } else if !self.hint.is_empty() { self.hint.clone() } else if let Some(label)=self.hover_tip() { label }
            else if self.selection.is_some() {
                let n=self.selected().iter().filter(|r|self.lane.accepts(r)).take(101).count();
                if n>100 { tr("已超过 100 行，请分段评论","Select up to 100 lines").into() }
                else { format!("{} · {file} · {} · {n} {}",tr("批注","Note"),data::location(self.selected(),self.lane),tr("行","lines")) }
            }
            else if let Some(n)=self.editing.and_then(|i|self.notes.get(i)) { format!("{} · {} · {}",tr("修改批注","Editing note"),n.file.path,n.range) }
            else if self.motion.hovered().is_some_and(|r|r==self.buttons()[0]) { tr("拖选代码 · Enter 保存 · Esc 返回","Drag to select · Enter save · Esc back").into() }
            else if self.source.is_none() { tr("Ctrl+F 查找 · Ctrl+P 文件 · Ctrl+Shift+S 暂存/取消","Ctrl+F Find · Ctrl+P Files · Ctrl+Shift+S Stage/unstage").into() }
            else if let Some(s)=self.states.get(self.index).filter(|s|!s.origin.is_empty()) { s.origin.clone() }
            else { tr("F6 文件 · F7 改动块 · Ctrl+C 复制","F6 Files · F7 Hunks · Ctrl+C Copy").into() };
        p.line(left+8.,bottom+6.,w-left-20.,&label,&f.single,PAL.muted);
        if self.compact_notes() {
            let [x,y,gw,gh]=self.guide();
            p.round(x,y,gw,gh,6.,PAL.edge);
            p.round(x+1.,y+1.,gw-2.,gh-2.,5.,PAL.draft);
            p.line(x+12.,y+(gh-23.)/2.,gw-24.,tr("选中代码行后在此写批注…","Select lines, then write a note here…"),&f.single,PAL.muted);
            return
        }
        p.field(left+6.,bottom+30.,w-left-18.,64.,unsafe { GetFocus()==self.edit.hwnd });
        let editing=unsafe { GetWindowTextLengthW(self.edit.hwnd) }>0;
        let count=self.notes.len()+usize::from(editing && self.editing.is_none());
        // 会话正开着 CLI 时评论进 CLI 的输入框，按钮上写明去处。
        let cli=with_app(self.parent,|a|a.chat.key==self.key && a.cli_visible())==Some(true);
        let all=format!("{} ({count})",if cli { tr("全部放进 CLI","Send to CLI") } else { tr("全部入草稿","Draft all") });
        for (i,[x,y,width,height]) in self.buttons().into_iter().enumerate() {
            let main=i==1 && count>0;
            if main { p.round(x,y,width,height,5.,PAL.accent); }
            else { p.round(x,y,width,height,5.,PAL.edge); p.round(x+1.,y+1.,width-2.,height-2.,4.,PAL.surface); }
            p.paragraph(rect(x,y,width,height),if i==0 { tr("存下本条","Save note") } else { &all },&f.caption,
                if main { PAL.panel } else if i==0 && editing { PAL.text } else { PAL.muted });
        }
        self.edit.scroll_mark(p);
        let _=h;
    }

    pub(super) fn kind_width(&self)->f32 {
        let label=crate::language::tr("未暂存","Conflict");
        self.text_width(label,&self.fonts.single).max(mono_width(label,self.fonts.metrics.small)).ceil()+4.
    }

    // 文件名在前、目录弱显在后，超宽时目录先被省略。
    pub(super) fn name_and_dir(&self,p:&Paint,x:f32,y:f32,width:f32,h:f32,path:&str,fmt:&windows::Win32::Graphics::DirectWrite::IDWriteTextFormat) {
        let f=&self.fonts;
        let (dir,name)=path.rsplit_once('/').unwrap_or(("",path));
        let wide=self.text_width(name,fmt);
        let wide=if wide.is_finite() { wide.ceil() } else { width };
        p.paragraph(rect(x,y,width.max(0.),h),name,fmt,PAL.text);
        if !dir.is_empty() && wide+40.<width { p.paragraph(rect(x+wide+10.,y,width-wide-10.,h),dir,&f.single,PAL.muted); }
    }

    // 左边的拖动条：平时是一条底色带和中间的抓手，悬停和拖动时亮起来。拖过头时写明松手会怎样。
    fn draw_grip(&self,p:&Paint,h:f32) {
        let grip=self.grip();
        if grip<=0. { return }
        let drag=matches!(self.drag,Some(Drag::Width { .. }));
        let hot=drag || self.motion.hovered()==Some([0.,0.,grip,h]);
        p.fill(0.,0.,grip,h,if hot { PAL.hover } else { PAL.panel });
        let line=if drag { PAL.link } else { PAL.line };
        p.fill(0.,0.,1.,h,line);
        p.fill(grip-1.,0.,1.,h,line);
        let tall=if hot { 64. } else { 44. };
        p.fill((grip-2.)/2.,(h-tall)/2.,2.,tall,if hot { PAL.link } else { PAL.muted });
        let Some(tip)=self.pull().map(|p|p.label()) else { return };
        let f=&self.fonts;
        let width=self.text_width(tip,&f.single_bold)+28.;
        let (x,y)=(grip+12.,(h-34.)/2.);
        p.round(x,y,width,34.,6.,PAL.frame);
        p.round(x+1.,y+1.,width-2.,32.,5.,PAL.popup);
        p.paragraph(rect(x+14.,y,width-20.,34.),tip,&f.single_bold,PAL.text);
    }

    /// 拖动条拖过了头，松手时要做的事。
    fn pull(&self)->Option<Pull> {
        let Some(Drag::Width { want,.. })=self.drag else { return None };
        let (total,zen)=(self.host_width()?,self.zen());
        if zen {
            let chat=total-sidebar::RAIL-want;
            return if chat<CHAT-90. { Some(Pull::HideChat) } else if want<ZOOM-60. { Some(Pull::Restore) } else { None }
        }
        if want<MIN-80. { Some(Pull::Fold) } else if want>(total-keep_width()).max(MIN)+60. { Some(Pull::Expand) } else { None }
    }

    // 拖的时候栏的左边也在动，按屏幕上的位置算才不会抖。
    fn screen_x(&self,x:f32)->Option<i32> {
        let mut pt=POINT { x:(x*self.scale).round() as i32,y:0 };
        unsafe { ClientToScreen(self.hwnd,&mut pt) }.as_bool().then_some(pt.x)
    }

    fn host_width(&self)->Option<f32> {
        let mut area=RECT::default();
        unsafe { GetClientRect(if self.zen() { screens::diff_host() } else { screens::host(self.side) },&mut area).ok()?; }
        Some(area.right as f32/self.scale)
    }

    // 代码行排版：语法着色写进排版，词级差异按排版实测的横坐标存下，横向滚动只换缓存键。
    fn build_cell(&self,i:usize,first:usize,pad:usize,limit:usize,selected:bool,lang:Lang,tone:u32)->Option<Cell> {
        use windows::Win32::Graphics::DirectWrite::*;
        let f=&self.fonts;
        let line=self.lines.get(i)?;
        if let Some((range,place))=line.head() { return self.build_head(&range,place) }
        let mut text=line.slice(first,limit);
        if pad>0 { text.insert_str(0,&" ".repeat(pad)); }
        let wide:Vec<u16>=text.encode_utf16().collect();
        let layout=unsafe { f.dw.CreateTextLayout(&wide,&f.diff,8192.,f.metrics.diff_row()-2.).ok()? };
        let code=line.old.is_some() || line.new.is_some();
        let mut stops=words::stops(line.chars_from(first),limit);
        if pad>0 { for stop in &mut stops { *stop+=pad as u32; } }
        if !selected && code {
            let mut ranges:Vec<(std::ops::Range<usize>,u32)>=crate::highlight::scan(line.text.get(1..).unwrap_or(""),lang,&mut line.open.clone()).into_iter()
                .map(|(r,t)|(r.start+1..r.end+1,t.ink())).collect();
            if line.old.is_some()!=line.new.is_some() { ranges.push((0..1,tone)); }
            // 字符位置表每格只建一次；同色片段共用一个画刷。
            let mut brushes:Vec<(u32,windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush)>=Vec::new();
            for (r,ink) in ranges {
                for span in words::spans(&stops,std::slice::from_ref(&r),first) {
                    let brush=match brushes.iter().find(|(c,_)|*c==ink) {
                        Some((_,b))=>Some(b.clone()),
                        None=>unsafe { self.gfx.dc.CreateSolidColorBrush(&color(ink),None) }.ok().inspect(|b|brushes.push((ink,b.clone()))),
                    };
                    if let Some(brush)=brush {
                        unsafe { let _=layout.SetDrawingEffect(&brush,DWRITE_TEXT_RANGE { startPosition:span.start,length:span.end-span.start }); }
                    }
                }
            }
        }
        let mut marks=Vec::new();
        if !selected && line.old.is_some()!=line.new.is_some()
            && let Some(other)=self.counterparts.get(i).copied().flatten().and_then(|n|self.lines.get(n)) {
            let changed=words::word_changes(&line.text,&other.text);
            for span in words::spans(&stops,&changed,first) {
                let at=|pos:u32|{
                    let (mut x,mut y,mut m)=(0.,0.,DWRITE_HIT_TEST_METRICS::default());
                    unsafe { layout.HitTestTextPosition(pos,false,&mut x,&mut y,&mut m).ok().map(|_|x) }
                };
                if let (Some(a),Some(b))=(at(span.start),at(span.end)) && b>a { marks.push((a,b)); }
            }
        }
        Some(Cell { layout,marks,indent:0.,frame:0 })
    }

    /// 改动块的标题：第几行到第几行，后面淡淡地写所在的函数。
    fn build_head(&self,range:&str,place:&str)->Option<Cell> {
        use windows::Win32::Graphics::DirectWrite::*;
        let f=&self.fonts;
        let wide:Vec<u16>=format!("{range}   {place}").encode_utf16().collect();
        let layout=unsafe { f.dw.CreateTextLayout(&wide,&f.diff,8192.,f.metrics.diff_row()-2.).ok()? };
        let from=range.encode_utf16().count() as u32;
        unsafe {
            let brush=self.gfx.dc.CreateSolidColorBrush(&color(PAL.muted),None).ok()?;
            let _=layout.SetDrawingEffect(&brush,DWRITE_TEXT_RANGE { startPosition:from,length:wide.len() as u32-from });
        }
        Some(Cell { layout,marks:vec![],indent:0.,frame:0 })
    }

    /// 当前查找命中位置与总数，查找条右侧显示。
    pub(super) fn find_count(&self)->Option<(usize,usize)> {
        let (a,b)=self.hint.split_once(" / ")?;
        Some((a.trim().parse().ok()?,b.trim().parse().ok()?))
    }

    fn buttons(&self)->[[f32;4];2] {
        let (w,h)=self.dimensions();
        [[w-256.,h-38.,92.,29.],[w-156.,h-38.,144.,29.]]
    }

    /// 底部水平滚动条：按实际单栏可见宽度判断是否需要、算滑块长度与位置。
    pub(super) fn hbar(&self)->Option<[f32;4]> {
        let max=self.max_column();
        if max==0 { return None }
        let (w,h)=self.dimensions();
        let bottom=h-self.footer();
        let left=self.code_x();
        let track=(w-left-22.).max(1.);
        let thumb=(track*(self.longest-max) as f32/self.longest as f32).clamp(8.,track.max(8.));
        let x=left+8.+(track-thumb)*self.column.min(max) as f32/max as f32;
        Some([x,bottom-5.,thumb,4.])
    }

    fn horizontal(&mut self,steps:isize) {
        let max=self.max_column();
        self.column=self.column.min(max).saturating_add_signed(steps*10).min(max);
    }

    fn click(&mut self,x:f32,y:f32)->Option<Action> {
        let (w,h)=self.dimensions();
        let start=self.code_y();
        if self.collapsed {
            let host=screens::host(self.side);
            let mut area=RECT::default();
            unsafe { GetClientRect(host,&mut area).ok()?; }
            if !fits(host,area.right) { return Some(Action::Toggle) }
            self.collapsed=false;
            return Some(Action::Resize)
        }
        self.hint.clear();
        if self.on_grip(x) {
            self.drag=Some(Drag::Width { at:self.screen_x(x)?,start:w,want:w });
        } else if self.divider(x,y) {
            self.drag=Some(Drag::Divider(x-self.code_x()));
        } else if y<TOP {
            if self.source_button().is_some_and(|r|tabs::inside(r,x,y)) { return Some(Action::Source) }
            if let Some((field,keys,_))=self.find_bar() {
                if let Some(&(k,_))=keys.iter().find(|(_,r)|tabs::inside(*r,x,y)) {
                    if k==2 { self.query_key(27,false); } else { self.find(if k==0 { -1 } else { 1 }); }
                    return Some(Action::Paint)
                }
                if tabs::inside(field,x,y) { self.query.focus(false); return Some(Action::Paint) }
            }
            use Tool::*;
            let (tool,_)=self.tools().find(|&(_,r)|tabs::inside(r,x,y))?;
            match tool {
                // 面板此刻正被借用，打开查找条要等事件返回后再做。
                Find|Files=>return Some(Action::Find(tool==Files)),
                Close=>return Some(Action::Close),
                Refresh=>self.reload(),
                Zen=>return Some(Action::Toggle),
                Chat=>return Some(Action::Chat),
                Wrap=>{ let h=HABIT.get(); HABIT.set(Habit { wrap:!h.wrap,..h }); self.column=0; self.relayout(); }
                Fold=>{ self.collapsed=true; return Some(Action::Resize) }
                Unified|Split=>{
                    self.split=tool==Split;
                    self.relayout();
                    if self.split && !self.is_split() { self.hint=crate::language::tr("现在的宽度放不下两边，拉宽一些就会并排","Too narrow for two sides. Widen the panel to see them side by side.").into(); }
                }
                Tree=>{ self.flat=!self.flat; self.first=0; }
            }
        } else if let Some(slot)=self.file_hit(x,y) {
            let Some(i)=self.row_file(slot) else {
                let row=self.tree.get(self.first+slot)?;
                if !self.closed.remove(&row.folder) { self.closed.insert(row.folder.clone()); }
                self.tree=tree::rows(&self.files,&self.closed);
                return Some(Action::Paint)
            };
            if let Some((q,_))=self.quick_hit(slot,x,y) && self.motion.hovered().is_some_and(|[l,t,_,_]|self.file_hit(l,t)==Some(slot)) { return Some(Action::Shortcut(q,i)) }
            let notes=if self.wide() { self.badge(i,slot).is_some_and(|r|tabs::inside(r,x,y)) }
                else { x>=w-80. && (self.notes.iter().any(|n|n.file==self.files[i]) || i==self.index && !self.edit.text().trim().is_empty()) };
            if notes { self.open_notes(i,(x,y+6.)); return Some(Action::Paint) }
            else if i!=self.index { self.choose(i); }
        } else if x<self.code_x() { return None }
        else if y<start {
            if x>w-68. { self.step_block(x<w-36.); }
        } else if y<h-self.footer() {
            if let Some([at,top,width,height])=self.hbar() && (top..top+height).contains(&y) && (at..at+width).contains(&x) {
                self.drag=Some(Drag::Horizontal(x-at));
            } else if x>w-12. && self.max_top()>0 {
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
                        let left=if lane==Lane::New { (self.code_x()+w-7.)/2. } else { self.code_x() };
                        if x-left<=12. && let Some(n)=self.notes.iter().position(|n|self.files.get(self.index)==Some(&n.file)
                            && (lane==Lane::Both || n.lane==Lane::Both || n.lane==lane) && n.locate(&self.lines).is_some_and(|r|r.0==raw)) {
                            self.revisit(n,false);
                            self.edit.focus(false);
                            return Some(Action::Paint)
                        }
                        self.lane=lane;
                        self.selection=Some((raw,raw));
                        self.drag=Some(Drag::Lines);
                    }
                }
            }
        } else if self.compact_notes() {
            if tabs::inside(self.guide(),x,y) {
                self.composing=true;
                let _=self.draw();
                self.edit.focus(false);
            }
        } else if let Some(n)=self.buttons().iter().position(|&r|tabs::inside(r,x,y)) {
            let result=if n==0 { self.save() } else { self.draft(true) };
            if let Err(e)=result { self.hint=e.into(); }
            else if n!=0 { return Some(Action::Back) }
        }
        if self.drag.is_some() { unsafe {
            SetCapture(self.hwnd);
            if matches!(self.drag,Some(Drag::Lines)) { SetTimer(Some(self.hwnd),92,45,None); }
        } }
        Some(Action::Paint)
    }

    fn remember(&self) {
        HABIT.set(Habit { drawer:self.preferred,tree:self.file_width,..HABIT.get() });
        restore::changed();
    }

    /// 跳到上一处或下一处改动，到头后从另一头接着来。
    fn step_block(&mut self,back:bool) {
        let heads=self.lines.iter().enumerate().filter(|(_,l)|l.text.starts_with("@@ ")).map(|(i,_)|self.visual(i)).collect::<Vec<_>>();
        // 最后几处可能在最后一屏里，滚不到顶，按能到的位置比较。
        let max=self.max_top();
        let n=if back { heads.iter().rev().find(|&&i|i.min(max)<self.top).or(heads.last()) } else { heads.iter().find(|&&i|i.min(max)>self.top).or(heads.first()) };
        if let Some(&n)=n { self.top=n.min(max); }
        if let Some(i)=n.and_then(|n|heads.iter().position(|h|h==n)) { self.hint=format!("{} {} / {}",crate::language::tr("第几处改动","Change"),i+1,heads.len()); }
    }

    pub(super) fn event(&mut self,msg:u32,wp:WPARAM,lp:LPARAM)->Option<Action> {
        self.relayout();
        let x=lp.0 as i16 as f32/self.scale;
        let y=(lp.0>>16) as i16 as f32/self.scale;
        if let Some(result)=self.popup_event(msg,wp,x,y) { return result }
        match msg {
            WM_SETFOCUS=>{ self.composing=false; }
            0x02a3|WM_SIZE=>{ self.motion.hover(self.hwnd,None); }
            WM_LBUTTONDBLCLK if self.on_grip(x)=>{
                // 双击拖动条恢复自动宽度。
                if self.zen() { HABIT.set(Habit { chat:400.,..HABIT.get() }); } else { self.preferred=0.; self.remember(); }
                return Some(Action::Resize)
            }
            WM_LBUTTONDBLCLK=>return self.event(WM_LBUTTONDOWN,wp,lp),
            WM_MOUSEMOVE if self.drag.is_none() && !self.collapsed=>{
                let (w,h)=self.dimensions();
                let footer=if self.compact_notes() { vec![self.guide()] } else if self.footer()>0. { self.buttons().to_vec() } else { vec![] };
                let keys=self.find_bar().map(|(_,k,_)|k.into_iter().map(|(_,r)|r).collect::<Vec<_>>()).unwrap_or_default();
                let hit=self.on_grip(x).then_some([0.,0.,self.grip(),h]).into_iter().chain(footer).chain(keys).chain(self.source_button()).chain(self.tools().map(|v|v.1)).find(|&r|tabs::inside(r,x,y));
                let hit=hit.or_else(||self.file_hit(x,y).map(|n|self.quick_hit(n,x,y).map_or(
                    [self.grip()+6.,TOP+n as f32*self.item(),if self.wide() { self.code_x() } else { w }-self.grip()-14.,self.item()],|(_,area)|area)));
                if !self.motion.hover(self.hwnd,hit) { return None }
            }
            READY=>{
                self.update();
                if self.confirm_after_read && !self.lines.is_empty() {
                    self.confirm_after_read=false;
                    return Some(Action::Confirm)
                }
            }
            WM_RBUTTONUP if self.drag.is_none() && !self.collapsed && !self.divider(x,y)=>{
                return self.row_file(self.file_hit(x,y)?).map(Action::Context)
            }
            WM_LBUTTONDOWN=>{
                self.motion.push(self.hwnd,self.motion.hovered().filter(|&[l,t,w,h]|(l..l+w).contains(&x) && (t..t+h).contains(&y)));
                return self.click(x,y)
            }
            WM_LBUTTONUP|WM_CAPTURECHANGED=>{
                self.motion.release();
                unsafe { let _=KillTimer(Some(self.hwnd),92); }
                let drag=self.drag.take()?;
                let mut next=Action::Paint;
                if let Drag::Width { start,.. }=drag {
                    self.drag=Some(drag);
                    let pull=if msg==WM_LBUTTONUP { self.pull() } else { None };
                    self.drag=None;
                    if pull.is_some() && !self.zen() { self.preferred=start; }
                    match pull {
                        Some(Pull::Fold)=>{ self.collapsed=true; next=Action::Resize; }
                        Some(Pull::Expand|Pull::Restore)=>next=Action::Toggle,
                        Some(Pull::HideChat)=>next=Action::Chat,
                        None=>{}
                    }
                    self.remember();
                } else if matches!(drag,Drag::Divider(..)) { self.remember(); }
                unsafe {
                    if GetCapture()==self.hwnd { let _=ReleaseCapture(); }
                    if matches!(drag,Drag::Lines) && msg==WM_LBUTTONUP { self.edit.focus(false); }
                }
                return Some(next)
            }
            WM_MOUSEMOVE=>match self.drag.as_ref()? {
                &Drag::Width { at,start,.. }=>{
                    let want=start+(at-self.screen_x(x)?) as f32/self.scale;
                    let total=self.host_width()?;
                    if self.zen() {
                        let room=total-sidebar::RAIL;
                        HABIT.set(Habit { chat:(room-want).clamp(CHAT,(room-ZOOM).max(CHAT)),..HABIT.get() });
                    } else { self.preferred=want.clamp(MIN,(total-keep_width()).max(MIN)); }
                    self.drag=Some(Drag::Width { at,start,want });
                    return Some(Action::Resize)
                }
                Drag::Divider(offset)=>{ self.file_width=(x-offset-self.grip()).clamp(200.,440.); }
                Drag::Lines=>{
                    let start=self.code_y();
                    if y<start { self.top=self.top.saturating_sub(1); }
                    if y>start+self.fonts.metrics.diff_row()*self.page() as f32 { self.top=(self.top+1).min(self.max_top()); }
                    let end=(self.top+((y-start)/self.fonts.metrics.diff_row()) as usize).min(self.total().saturating_sub(1));
                    if let Some(raw)=self.line_at(end,self.lane) { self.selection.as_mut()?.1=raw; }
                }
                Drag::Horizontal(offset)=>{
                    let [_,_,width,_]=self.hbar()?;
                    let span=(self.dimensions().0-self.code_x()-22.-width).max(1.);
                    let ratio=((x-self.code_x()-8.-offset)/span).clamp(0.,1.);
                    self.column=(ratio*self.max_column() as f32).round() as usize;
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
                let files=if self.wide() { pt.x as f32/self.scale<self.code_x() } else { (pt.y as f32/self.scale)<self.code_y()-32. };
                if wp.0 & 4!=0 { self.horizontal(steps); }
                else if files {
                    self.first=self.first.saturating_add_signed(steps*self.count().min(3) as isize).min(self.file_rows().saturating_sub(self.count()));
                } else { self.top=self.top.saturating_add_signed(steps*3).min(self.max_top()); }
            }
            WM_KEYDOWN=>match wp.0 {
                13=>if let Err(e)=self.save() { self.hint=e.into(); }
                0x75|0x76 if !self.files.is_empty()=>{
                    let back=unsafe { GetKeyState(VK_SHIFT.0 as i32)<0 };
                    if wp.0==0x75 {
                        self.step_file(back);
                    } else { self.step_block(back); }
                }
                79 if unsafe { GetKeyState(VK_CONTROL.0 as i32)<0 }=>{
                    self.files.get(self.index)?;
                    let at=self.selected().iter().find_map(|l|l.new.or(l.old)).map(|n|(n,1));
                    self.open_file(self.index,at);
                }
                67 if unsafe { GetKeyState(VK_CONTROL.0 as i32)<0 }=>{
                    let s=if self.selection.is_some() { self.selected().iter().map(|l|l.text.as_str()).collect::<Vec<_>>().join("\r\n") }
                        else { self.root.join(&self.files.get(self.index)?.path).display().to_string() };
                    self.hint=if copy(self.hwnd,&s).is_ok() { crate::language::tr("已复制","Copied") } else { crate::language::tr("复制失败","Copy failed") }.into();
                }
                37|39=>self.horizontal(if wp.0==37 { -1 } else { 1 }),
                33|34|38|40=>{
                    let step=if wp.0<38 { self.page() as isize } else { 1 };
                    self.top=self.top.saturating_add_signed(if wp.0==33 || wp.0==38 { -step } else { step }).min(self.max_top());
                }
                _=>return None,
            }
            WM_COMMAND if wp.0>>16==0x300 && lp.0==self.query.hwnd.0 as isize=>self.find(0),
            WM_COMMAND if wp.0>>16==0x300=>self.hint.clear(),
            _=>{}
        }
        Some(Action::Paint)
    }
}
