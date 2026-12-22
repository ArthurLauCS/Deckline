use super::*;
use std::collections::HashMap;
mod rows;
pub(super) use rows::Quick;

pub(super) const TOP:f32=42.;
const ITEM:f32=26.;
const FOOTER:f32=140.;
const COMPACT:f32=68.;

pub(super) enum Action { Source, Close, Toggle, Back, Resize, Paint, Confirm, Context(usize), Shortcut(Quick,usize), Find(bool) }

#[derive(Clone,Copy,PartialEq,Debug)]
pub(super) enum Tool { Tree, Unified, Split, Zen, Refresh, Close, Fold, Find, Files }

/// 可见代码行的排版缓存。只在内容、横向位置、选中状态或主题变化时重排，离开视口即释放。
#[derive(Default)]
pub(in crate::window::workspace::changes) struct Cells { owner:(usize,usize,u8), frame:u64, map:std::collections::HashMap<(usize,usize,usize,bool),Cell> }
struct Cell { layout:windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, marks:Vec<(f32,f32)>, frame:u64 }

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

    fn gutter(&self)->f32 { 50.+(self.fonts.metrics.body-15.).max(0.)*3. }

    /// 与正文裁剪框共用行号和右侧留白，用当前字体实测半角列宽。
    pub(super) fn visible_columns(&self)->usize {
        let (w,_)=self.dimensions();
        let left=self.code_x();
        let measured=self.text_width("0000000000",&self.fonts.diff)/10.;
        let char_width=if measured>0. { measured } else { self.fonts.metrics.project*0.6 };
        let lane=if self.is_split() { (w-7.-left)/2.-self.gutter() } else { w-7.-left-2.*self.gutter() };
        ((lane-10.-3.)/char_width).floor().max(1.) as usize
    }

    pub(super) fn max_column(&self)->usize { self.longest.saturating_sub(self.visible_columns()) }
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
    pub(super) fn tools(&self)->impl Iterator<Item=(Tool,[f32;4])> {
        use Tool::*;
        let w=self.dimensions().0;
        let zen=self.zen();
        let extra=if zen { 18. } else { 0. };
        let icons=if zen { w>=640. } else { w>=440. };
        let (find,files)=if zen { (w-500.,w-464.) } else { (w-250.,w-214.) };
        [(Find,find,32.,icons),(Files,files,32.,icons),(Tree,w-424.,62.,zen),(Unified,w-346.,74.,zen),(Split,w-270.,74.,zen),
         (Zen,w-176.-extra,76.+extra,true),(Refresh,w-98.,44.,self.source.is_none()),(Close,w-52.,46.,true),(Fold,8.,24.,!zen)]
            .into_iter().filter(|v|v.3 && v.1>=8.).map(|(tool,x,width,_)|(tool,[x,5.,width,31.]))
    }

    fn tool_tip(tool:Tool)->&'static str {
        use crate::language::tr;
        match tool {
            Tool::Find=>tr("查找改动内容 · Ctrl+F","Find in diff · Ctrl+F"),
            Tool::Files=>tr("筛选文件 · Ctrl+P","Filter files · Ctrl+P"),
            Tool::Tree=>tr("切换树形 / 平铺文件列表","Toggle tree / flat file list"),
            Tool::Unified|Tool::Split=>tr("统一 / 并排显示改动","Unified / side-by-side diff"),
            _=>"",
        }
    }

    // 左端：查找框或来源按钮；右端让给第一组工具按钮。
    fn bar_end(&self)->f32 {
        let w=self.dimensions().0;
        self.tools().filter(|(t,_)|*t!=Tool::Fold).map(|(_,r)|r[0]).fold(w,f32::min)-8.
    }

    pub(super) fn dimensions(&self)->(f32,f32) { (self.size.0 as f32/self.scale,self.size.1 as f32/self.scale) }
    fn zen(&self)->bool { self.mode==Display::Zen }
    pub(super) fn is_split(&self)->bool { self.zen() && self.split }
    // 禅模式窄到放不下文件列时直接收起左栏，不留空壳；Ctrl+P 和 F6 仍可切换文件。
    pub(super) fn code_x(&self)->f32 {
        if !self.zen() { return 7. }
        let w=self.dimensions().0;
        let x=self.file_width.min((w-330.).max(0.));
        if x<180. { 0. } else { x }
    }
    pub(super) fn divider(&self,x:f32,y:f32)->bool {
        if self.zen() { y>=TOP && (x-self.code_x()).abs()<=4. } else { x<=7. && !self.collapsed }
    }
    pub(super) fn item(&self)->f32 { if self.zen() { 28.+self.fonts.metrics.project-METRICS.project } else { ITEM+self.fonts.metrics.diff_row()-24. } }
    pub(super) fn tree_visible(&self)->bool { self.filtered.is_none() && self.zen() && !self.flat }
    fn source_button(&self)->Option<[f32;4]> {
        let x=if self.zen() { 14. } else { 36. };
        let end=self.bar_end();
        (!self.find_open && end>x+65.).then_some([x,5.,end-x,31.])
    }

    /// 查找条：外框、命中数和 ↑ ↓ × 按钮。窄时依次省掉命中数和上下按钮，只留关闭。
    pub(super) fn find_bar(&self)->Option<([f32;4],Vec<(usize,[f32;4])>,Option<[f32;4]>)> {
        if !self.find_open || self.collapsed { return None }
        let x=if self.zen() { 14. } else { 36. };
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
        if self.zen() { (((h-TOP)/self.item()) as usize).max(1).min(self.file_rows()) }
        else { ((h/136.) as usize).clamp(2,6).min(self.file_rows()) }
    }
    pub(super) fn code_y(&self)->f32 { TOP+if self.zen() { 0. } else { self.item()*self.count() as f32 }+if self.files.is_empty() { 0. } else { 32. } }
    pub(super) fn page(&self)->usize { (((self.dimensions().1-self.footer()-self.code_y())/self.fonts.metrics.diff_row()) as usize).max(1) }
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
    pub(super) fn file_hit(&self,x:f32,y:f32)->Option<usize> {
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
        p.fill(0.,0.,2.,h,if matches!(self.drag,Some(Drag::Width(..))) { PAL.muted } else { PAL.edge });
        if self.collapsed {
            p.chevron(18.,20.,2.,PAL.muted);
            for (i,label) in [crate::language::tr("改","±"),crate::language::tr("动","")].iter().enumerate() { p.paragraph(rect(0.,36.+20.*i as f32,RAIL,20.),label,&f.action,PAL.text); }
            if !self.notes.is_empty() { p.paragraph(rect(0.,80.,RAIL,20.),&self.notes.len().to_string(),&f.caption,PAL.muted); }
            unsafe { dc.EndDraw(None,None)?; }
            return self.gfx.present(&self.surface.swap)
        }
        self.column=self.column.min(self.max_column());
        let source=if self.source.is_some() { crate::language::tr("任务改动","Task diff") } else { crate::language::tr("工作区改动","Workspace") };
        let zen=self.zen();
        let split=self.is_split();
        let left=self.code_x();
        let fw=if zen { left } else { w };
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
            let selected=tool==Unified && !split || tool==Split && split || matches!(tool,Find|Files) && self.find_open && self.find_files==(tool==Files);
            if selected { p.round(x,y,width,height,5.,PAL.hover); }
            if matches!(tool,Find|Files) {
                p.paragraph(rect(x,y,width,height),if tool==Find { "\u{e721}" } else { "\u{e71c}" },&f.icons,if selected { PAL.text } else { PAL.muted });
                continue
            }
            let label=match tool {
                Tree=>if self.flat { tr("树形","Tree") } else { tr("平铺","Flat") },
                Unified=>tr("统一","Unified"),Split=>tr("并排","Split"),
                Zen=>if zen { tr("退出全屏","Exit full") } else { tr("全屏看","Full view") },
                Refresh=>tr("刷新","Sync"),Close=>tr("关闭","Close"),_=>"›",
            };
            p.paragraph(rect(x,y,width,height),label,&f.caption,if selected { PAL.text } else { PAL.muted });
        }
        let kind_width=self.kind_width();
        for slot in 0..self.count() {
            if zen { self.draw_row(&p,slot); continue }
            let y=TOP+slot as f32*item;
            let Some(i)=self.row_file(slot) else { continue };
            let file=&self.files[i];
            let active=self.index==i;
            if active {
                p.fill(7.,y,fw-12.,item,PAL.surface);
                p.fill(7.,y+4.,3.,item-8.,PAL.muted);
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
            p.paragraph(rect(16.,y,kind_width,item),kind,&f.single,tone);
            self.name_and_dir(&p,16.+kind_width+2.,y,fw-kind_width-30.-reserve,item,&file.path,&f.single_bold);
        }
        if self.file_rows()>self.count() {
            let k=item*self.count() as f32/self.file_rows() as f32;
            p.fill(fw-6.,TOP+k*self.first as f32,3.,(k*self.count() as f32).max(4.),PAL.track);
        }
        if zen && left>0. { p.fill(left-1.,TOP,1.,h-TOP,if matches!(self.drag,Some(Drag::Divider(_))) { PAL.muted } else { PAL.edge }); }
        let start=self.code_y();
        let mid=left+(w-left-7.)/2.;
        let row=self.fonts.metrics.diff_row();
        if !self.files.is_empty() {
            p.fill(left,start-31.,w-left,30.,PAL.surface);
            p.line(left+8.,start-26.,46.,crate::language::tr("旧行","Old"),&f.single,PAL.muted);
            p.line(if split {mid+8.} else {left+56.},start-26.,46.,crate::language::tr("新行","New"),&f.single,PAL.muted);
            let hint=if split { left+58. } else { left+108. };
            let end=if split { mid-6. } else { w-68. };
            let name=self.files.get(self.index).map_or("",|v|v.path.as_str());
            let filtered;
            let name=if let Some(files)=&self.filtered {
                let position=files.iter().position(|&i|i==self.index).map_or(0,|i|i+1);
                filtered=format!("{position}/{} · {name}",files.len());
                &filtered
            } else { name };
            p.paragraph(rect(hint,start-31.,(end-hint).max(1.),30.),name,&f.single,PAL.text);
            p.label(w-60.,start-26.,22.,"←",&f.bold,PAL.link);
            p.label(w-30.,start-26.,22.,"→",&f.bold,PAL.link);
            if split { p.fill(mid,start-31.,1.,30.,PAL.line); }
        }
        p.fill(left,start,w-left,(bottom-start).max(0.),PAL.code);
        if !self.status.is_empty() { p.line(left+12.,start+12.,w-left-24.,&self.status,&f.single_bold,PAL.muted); }
        let mut cells=std::mem::take(&mut self.cells);
        let owner=(Rc::as_ptr(&self.gfx) as usize,Rc::as_ptr(&self.fonts) as usize,PAL.theme() as u8);
        if cells.owner!=owner { cells.map.clear(); cells.owner=owner; }
        cells.frame=cells.frame.wrapping_add(1);
        let lang=syntax::Lang::of(self.files.get(self.index).map_or("",|f|f.path.as_str()));
        let band=blend(PAL.code,PAL.link,if PAL.light { 0.07 } else { 0.1 });
        let empty=blend(PAL.code,PAL.line,if PAL.light { 0.45 } else { 0.5 });
        for visual in self.top..(self.top+self.page()).min(self.total()) {
            let y=start+(visual-self.top) as f32*row;
            let mut cell=|i:usize,x:f32,right:f32,lane:Lane| {
                let line=&self.lines[i];
                let selected=self.match_row==Some(i) || self.selection.is_some_and(|(a,b)|(a.min(b)..=a.max(b)).contains(&i)) && self.lane.accepts(line)
                    && (lane==Lane::Both || self.lane==Lane::Both || self.lane==lane);
                let (bg,tone)=match (line.old,line.new) {
                    (Some(_),None)=>(PAL.minus,PAL.neg),(None,Some(_))=>(PAL.plus,PAL.pos),(None,None)=>(band,PAL.link),_=>(PAL.code,PAL.text),
                };
                if selected || bg!=PAL.code { p.fill(x,y,right-x,row,if selected { PAL.select } else { bg }); }
                if self.markers.iter().any(|&(first,side)|first==i && (lane==Lane::Both || side==Lane::Both || lane==side)) {
                    p.round(x+1.,y+8.,6.,6.,3.,PAL.link);
                }
                let mut col=x+10.;
                let gutter=self.gutter();
                for (side,n) in [(Lane::Old,line.old),(Lane::New,line.new)] {
                    if lane!=Lane::Both && lane!=side { continue }
                    if let Some(n)=n { p.line(col,y+2.,gutter-2.,&n.to_string(),&f.single,if selected { PAL.text } else { PAL.muted }); }
                    col+=gutter;
                }
                let limit=((right-col)/6.) as usize+2;
                let key=(i,self.column,limit,selected);
                if !cells.map.contains_key(&key) && let Some(made)=self.build_cell(i,limit,selected,lang,tone) {
                    cells.map.insert(key,made);
                }
                let Some(c)=cells.map.get_mut(&key) else { return };
                c.frame=cells.frame;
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
                let [a,b]=self.pairs[visual];
                // 改动块标题只画一次，横跨两栏。
                if a.is_some() && a==b && a.is_some_and(|i|self.lines[i].old.is_none() && self.lines[i].new.is_none()) {
                    cell(a.unwrap_or_default(),left,w-7.,Lane::Both);
                    continue
                }
                match a { Some(i)=>cell(i,left,mid,Lane::Old),None=>p.fill(left,y,mid-left,row,empty) }
                match b { Some(i)=>cell(i,mid,w-7.,Lane::New),None=>p.fill(mid,y,w-7.-mid,row,empty) }
                p.fill(mid,y,1.,row,PAL.line);
            } else { cell(visual,left,w-7.,Lane::Both); }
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

    // 代码行排版：语法着色写进排版，词级差异按排版实测的横坐标存下，横向滚动只换缓存键。
    fn build_cell(&self,i:usize,limit:usize,selected:bool,lang:syntax::Lang,tone:u32)->Option<Cell> {
        use windows::Win32::Graphics::DirectWrite::*;
        let f=&self.fonts;
        let line=self.lines.get(i)?;
        let (first,pad)=line.start(self.column);
        let mut text=line.slice(first,limit);
        if pad>0 { text.insert_str(0,&" ".repeat(pad)); }
        let wide:Vec<u16>=text.encode_utf16().collect();
        let layout=unsafe { f.dw.CreateTextLayout(&wide,&f.diff,8192.,f.metrics.diff_row()-2.).ok()? };
        let code=line.old.is_some() || line.new.is_some();
        let mut stops=syntax::stops(line.chars_from(first),limit);
        if pad>0 { for stop in &mut stops { *stop+=pad as u32; } }
        if !selected && code {
            let mut ranges:Vec<(std::ops::Range<usize>,u32)>=syntax::highlight(line.text.get(1..).unwrap_or(""),lang).into_iter().map(|(r,t)|(r.start+1..r.end+1,match t {
                syntax::Tone::Comment=>PAL.muted,syntax::Tone::Text=>PAL.gold,syntax::Tone::Number=>PAL.link,syntax::Tone::Keyword=>PAL.accent,
            })).collect();
            if line.old.is_some()!=line.new.is_some() { ranges.push((0..1,tone)); }
            // 字符位置表每格只建一次；同色片段共用一个画刷。
            let mut brushes:Vec<(u32,windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush)>=Vec::new();
            for (r,ink) in ranges {
                for span in syntax::spans(&stops,std::slice::from_ref(&r),first) {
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
            let changed=syntax::word_changes(&line.text,&other.text);
            for span in syntax::spans(&stops,&changed,first) {
                let at=|pos:u32|{
                    let (mut x,mut y,mut m)=(0.,0.,DWRITE_HIT_TEST_METRICS::default());
                    unsafe { layout.HitTestTextPosition(pos,false,&mut x,&mut y,&mut m).ok().map(|_|x) }
                };
                if let (Some(a),Some(b))=(at(span.start),at(span.end)) && b>a { marks.push((a,b)); }
            }
        }
        Some(Cell { layout,marks,frame:0 })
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
        if self.zen() && self.divider(x,y) {
            self.drag=Some(Drag::Divider(x-self.code_x()));
        } else if !self.zen() && x<=7. {
            let mut pt=POINT::default();
            unsafe { GetCursorPos(&mut pt).ok()?; }
            self.drag=Some(Drag::Width(pt.x,w));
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
                Fold=>{ self.collapsed=true; return Some(Action::Resize) }
                Unified|Split=>{ let old=self.split; self.split=tool==Split; self.remap_top(old); }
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
            let notes=if self.zen() { self.badge(i,slot).is_some_and(|r|tabs::inside(r,x,y)) }
                else { x>=w-80. && (self.notes.iter().any(|n|n.file==self.files[i]) || i==self.index && !self.edit.text().trim().is_empty()) };
            if notes { self.open_notes(i,(x,y+6.)); return Some(Action::Paint) }
            else if i!=self.index { self.choose(i); }
        } else if x<self.code_x() { return None }
        else if y<start {
            if x>w-68. { self.horizontal(if x<w-36. { -1 } else { 1 }); }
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

    pub(super) fn event(&mut self,msg:u32,wp:WPARAM,lp:LPARAM)->Option<Action> {
        let x=lp.0 as i16 as f32/self.scale;
        let y=(lp.0>>16) as i16 as f32/self.scale;
        if let Some(result)=self.popup_event(msg,wp,x,y) { return result }
        match msg {
            WM_SETFOCUS=>{ self.composing=false; }
            0x02a3|WM_SIZE=>{ self.motion.hover(self.hwnd,None); }
            WM_MOUSEMOVE if self.drag.is_none() && !self.collapsed=>{
                let w=self.dimensions().0;
                let footer=if self.compact_notes() { vec![self.guide()] } else if self.footer()>0. { self.buttons().to_vec() } else { vec![] };
                let keys=self.find_bar().map(|(_,k,_)|k.into_iter().map(|(_,r)|r).collect::<Vec<_>>()).unwrap_or_default();
                let hit=footer.into_iter().chain(keys).chain(self.source_button()).chain(self.tools().map(|v|v.1)).find(|&r|tabs::inside(r,x,y));
                let hit=hit.or_else(||self.file_hit(x,y).map(|n|self.quick_hit(n,x,y).map_or(
                    [7.,TOP+n as f32*self.item(),if self.zen(){self.code_x()-12.}else{w-12.},self.item()],|(_,area)|area)));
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
                if matches!(drag,Drag::Width(..)|Drag::Divider(..)) {
                    WIDTHS.set((self.preferred,self.file_width));
                    restore::changed();
                }
                unsafe {
                    if GetCapture()==self.hwnd { let _=ReleaseCapture(); }
                    if matches!(drag,Drag::Lines) && msg==WM_LBUTTONUP { self.edit.focus(false); }
                }
            }
            WM_MOUSEMOVE=>match self.drag.as_ref()? {
                Drag::Width(at,start)=>{
                    let mut pt=POINT::default();
                    unsafe { GetCursorPos(&mut pt).ok()?; }
                    let mut area=RECT::default();
                    unsafe { GetClientRect(screens::host(self.side),&mut area).ok()?; }
                    self.preferred=(start+(*at-pt.x) as f32/self.scale).clamp(MIN,(area.right as f32/self.scale-keep_width()).max(MIN));
                    self.drag=Some(Drag::Width(pt.x,self.preferred));
                    return Some(Action::Resize)
                }
                Drag::Divider(offset)=>{ self.file_width=(x-offset).clamp(240.,440.); }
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
                let files=if self.zen() { pt.x as f32/self.scale<self.code_x() } else { (pt.y as f32/self.scale)<self.code_y()-32. };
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
                    } else {
                        let heads=self.lines.iter().enumerate().filter(|(_,l)|l.text.starts_with("@@ ")).map(|(i,_)|self.visual(i)).collect::<Vec<_>>();
                        let n=if back { heads.iter().rev().find(|&&i|i<self.top).or(heads.last()) } else { heads.iter().find(|&&i|i>self.top).or(heads.first()) };
                        if let Some(n)=n { self.top=(*n).min(self.max_top()); }
                    }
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
