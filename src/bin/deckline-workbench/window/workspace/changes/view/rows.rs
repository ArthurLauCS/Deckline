use super::*;
use crate::language::tr;

#[derive(Clone,Copy,PartialEq,Debug)]
pub(in crate::window::workspace::changes) enum Quick { Open, Index, Copy }

fn icon(path:&str)->&'static str {
    match Path::new(path).extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "json"|"toml"|"yaml"|"yml"|"ini"|"xml"|"cfg"|"jsonc"=>"config",
        "jpg"|"jpeg"|"webp"|"svg"|"bmp"|"gif"|"png"|"ico"|"avif"=>"image",
        "rs"|"ts"|"tsx"|"js"|"jsx"|"lua"|"luau"|"py"|"go"|"cpp"|"c"|"h"|"cs"|"java"|"kt"|"html"|"css"|"ps1"|"sh"|"bat"=>"code",
        _=>"document",
    }
}

impl Quick {
    fn symbol(self,f:&File)->&'static str {
        match self {
            Self::Open=>"open",Self::Index if f.kind=="已暂存"=>"unstage",Self::Index=>"stage",Self::Copy=>"copy",
        }
    }

    pub(super) fn label(self,f:&File)->&'static str {
        match self {
            Self::Open=>tr("打开文件","Open file"),
            Self::Index if f.kind=="已暂存"=>tr("取消暂存","Unstage"),
            Self::Index if !index::eligible(f)=>tr("仅可暂存工作区内无冲突的文件","Only conflict-free workspace files can be staged"),
            Self::Index=>tr("暂存文件","Stage file"),
            Self::Copy=>tr("复制相对路径","Copy relative path"),
        }
    }
}

impl Panel {
    pub(super) fn row_file(&self,slot:usize)->Option<usize> {
        let i=self.first+slot;
        if self.tree_visible() { self.tree.get(i)?.file }
        else if let Some(filtered)=&self.filtered { filtered.get(i).copied() }
        else { (i<self.files.len()).then_some(i) }
    }

    fn shortcuts(&self,slot:usize)->impl Iterator<Item=(Quick,[f32;4])> {
        let y=TOP+(slot as f32+0.5)*self.item()-11.;
        let start=self.code_x()-81.;
        [Quick::Open,Quick::Index,Quick::Copy].into_iter().enumerate().map(move |(i,q)|(q,[start+24.*i as f32,y,22.,22.]))
    }

    pub(super) fn quick_hit(&self,slot:usize,x:f32,y:f32)->Option<(Quick,[f32;4])> {
        if !self.wide() || self.code_x()<180. { return None }
        self.row_file(slot)?;
        self.shortcuts(slot).find(|&(_,area)|tabs::inside(area,x,y))
    }

    fn notes(&self,i:usize)->usize {
        self.notes.iter().filter(|n|n.file==self.files[i]).count()+
            usize::from(i==self.index && self.editing.is_none() && unsafe { GetWindowTextLengthW(self.edit.hwnd) }>0)
    }

    pub(super) fn badge(&self,i:usize,slot:usize)->Option<[f32;4]> {
        let count=self.notes(i);
        if count==0 { return None }
        Some([self.code_x()-106.,TOP+(slot as f32+0.5)*self.item()-9.,22.,18.])
    }

    pub(super) fn draw_row(&self,p:&Paint,slot:usize) {
        let f=&self.fonts;
        let h=self.item();
        let y=TOP+slot as f32*h;
        let center=y+h/2.;
        let end=self.code_x();
        if end<180. { return }
        let left=self.grip();
        let row=self.tree_visible().then(||&self.tree[self.first+slot]);
        let file=self.row_file(slot);
        let active=file==Some(self.index);
        let hover=self.motion.hovered().filter(|&[x,y,_,_]|self.file_hit(x,y)==Some(slot));
        if active || hover.is_some() {
            p.round(left+6.,y+1.,end-left-14.,h-2.,5.,if hover.is_some() { PAL.hover } else { PAL.surface });
            if active { p.round(left+6.,y+5.,2.,h-10.,1.,PAL.link); }
        }
        let mut x=left+12.;
        let folder=file.is_none();
        if let Some(r)=row {
            let max=((end-left-if folder { 116. } else { 190. }).max(0.)/16.) as usize;
            for level in 0..r.depth.min(max) {
                if r.guides & (1<<level)!=0 {
                    p.fill(((x+7.)*self.scale).round()/self.scale,y,1./self.scale,h,PAL.line);
                }
                x+=16.;
            }
            if folder {
                p.chevron(x+7.,center,if self.closed.contains(&r.folder) { 0. } else { 1. },PAL.muted);
                sidebar::file_icon(p,"folder",PAL.muted,x+19.,center,self.scale);
                let count=r.count.to_string();
                let room=end-x-52.-count.len() as f32*8.;
                let width=self.text_width(&r.name,&f.single);
                let width=if width.is_finite() { width.ceil().min(room) } else { room };
                p.paragraph(rect(x+39.,y,room,h),&r.name,&f.single,PAL.text);
                p.paragraph(rect(x+45.+width,y,end-x-width-50.,h),&count,&f.single,PAL.muted);
                return
            }
        }
        let Some(i)=file else { return };
        let file=&self.files[i];
        let code=self.states.get(i).map_or('·',|s|s.code);
        let tone=match code { 'M'=>PAL.gold,'A'=>PAL.pos,'D'|'U'=>PAL.neg,'R'=>PAL.link,_=>PAL.muted };
        // 已暂存的状态字母放进绿色底块，同一文件的未暂存那行保持素色。
        if file.kind=="已暂存" { p.round(x-2.,center-9.,19.,18.,4.,blend(PAL.panel,PAL.pos,0.22)); }
        p.paragraph(rect(x,y,15.,h),&code.to_string(),&f.action,if file.kind=="已暂存" { PAL.pos } else { tone });
        sidebar::file_icon(p,icon(&file.path),PAL.muted,x+19.,center,self.scale);
        let badge=self.badge(i,slot);
        let mut right=end-10.;
        if let Some(area)=hover {
            for (q,[l,t,w,h]) in self.shortcuts(slot) {
                if l==area[0] { p.round(l,t,w,h,4.,PAL.menu_hover); }
                let color=if q==Quick::Index && !index::eligible(file) { PAL.muted } else { PAL.text };
                sidebar::file_icon(p,q.symbol(file),color,l+4.,center,self.scale);
            }
            right=end-84.;
        } else if let Some((plus,minus))=self.counts[i] {
            for (text,tone) in [(format!("-{minus}"),PAL.neg),(format!("+{plus}"),PAL.pos)] {
                let w=(text.len() as f32*(f.metrics.small*0.66)+4.).min(if badge.is_some() { 36. } else { 54. });
                right-=w;
                p.paragraph(rect(right,y,w,h),&text,&f.caption,tone);
            }
        }
        if let Some([l,t,w,h])=badge {
            right=right.min(l-3.);
            p.round(l,t,w,h,5.,PAL.select);
            p.paragraph(rect(l,t,w,h),&self.notes(i).to_string(),&f.caption,PAL.text);
        }
        if let Some(tag)=self.stage_tag(i) {
            let width=if crate::language::is_en() { 64. } else { 48. };
            if right-x-40.>width+60. {
                right-=width+4.;
                p.paragraph(rect(right,y,width,h),tag,&f.caption,if file.kind=="已暂存" { PAL.pos } else { PAL.muted });
            }
        }
        match row {
            Some(r)=>p.paragraph(rect(x+39.,y,right-x-40.,h),&r.name,&f.single,PAL.text),
            None=>self.name_and_dir(p,x+39.,y,right-x-40.,h,&file.path,&f.single),
        }
    }

    /// 同一路径同时有暂存和未暂存两行时，给每行补上各自的状态字样。
    pub(in crate::window::workspace::changes) fn stage_tag(&self,i:usize)->Option<&'static str> {
        let file=self.files.get(i)?;
        if !matches!(file.kind,"已暂存"|"未暂存") || !self.duplicated(i) { return None }
        Some(if file.kind=="已暂存" { tr("已暂存","Staged") } else { tr("未暂存","Unstaged") })
    }

    // 返回 true 时由窗口在解除借用后显示暂存确认。
    pub(in crate::window::workspace::changes) fn shortcut(&mut self,q:Quick,i:usize)->bool {
        match q {
            Quick::Open=>self.open_file(i,None),
            Quick::Copy=>{
                self.hint=if copy(self.hwnd,&self.files[i].path).is_ok() { tr("已复制相对路径","Relative path copied") } else { tr("复制失败","Copy failed") }.into();
            }
            Quick::Index=>{
                if self.source.is_some() || !index::eligible(&self.files[i]) {
                    self.hint=q.label(&self.files[i]).into();
                } else if self.refreshing {
                    self.hint=tr("正在刷新，请稍后再试","Refreshing. Try again shortly.").into();
                } else if self.index!=i || self.lines.is_empty() {
                    self.choose(i);
                    self.confirm_after_read=true;
                } else { return true }
            }
        }
        false
    }

    // 已删除的文件仍可复制路径。真正打开时会再次检查文件和项目范围。
    pub(in crate::window::workspace::changes) fn menu_file(&self,path:&Path)->bool {
        if !path.starts_with(&self.root) || path.components().any(|p|p==std::path::Component::ParentDir) { return false }
        self.in_project(path) || path.starts_with(&self.dir) && matches!(path.try_exists(),Ok(false))
    }

    fn in_project(&self,path:&Path)->bool {
        path.is_file() && path.canonicalize().ok().zip(self.dir.canonicalize().ok()).is_some_and(|(p,d)|p.starts_with(d))
    }

    pub(super) fn open_file(&mut self,i:usize,at:Option<(u32,u32)>) {
        let path=self.root.join(&self.files[i].path);
        self.hint=if self.in_project(&path) {
            links::open_file(&path,at)
        } else { tr("文件不在当前项目中","File unavailable in this project") }.into();
    }
}
