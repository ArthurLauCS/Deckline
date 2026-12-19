//! 变更栏自己的主题弹层：暂存确认与评论列表。画在面板表面上，打开时由面板独占鼠标和键盘，点外部即关闭。
use super::*;
use crate::language::tr;
use super::view::{Action,TOP};

pub(super) enum Popup {
    Stage { file:File, change:data::Change, dir:PathBuf, serial:u64, hover:Option<usize> },
    /// first 是列表顶端显示的条目，条目多于面板容量时可用滚轮和方向键滚动；hover 指完整列表里的序号。
    Notes { index:usize, note:Option<usize>, at:(f32,f32), hover:Option<usize>, first:usize },
}

/// item 是该行在完整列表里的序号，键盘、悬停与点击都按它映射。
pub(super) struct Row { pub area:[f32;4], pub label:String, pub danger:bool, pub primary:bool, pub item:usize }

const PAD:f32=8.;

impl Panel {
    fn row_height(&self)->f32 { 30.+(self.fonts.metrics.body-METRICS.body)*2. }

    // 暂存确认居中在代码区，评论列表贴着点击位置并收在面板内。
    pub(super) fn popup_layout(&self)->Option<([f32;4],Vec<Row>)> {
        let (w,h)=self.dimensions();
        let row=self.row_height();
        match self.popup.as_ref()? {
            Popup::Stage { .. }=>{
                let width=(w-self.code_x()-24.).clamp(200.,440.).min(w-16.);
                let height=row*3.+PAD*3.+12.;
                let x=(self.code_x()+(w-self.code_x()-width)/2.).max(8.);
                let y=((h-height)/2.).max(TOP+8.);
                let bw=((width-PAD*3.)/2.).min(120.);
                let by=y+height-PAD-row+2.;
                let label=if let Some(Popup::Stage { file,.. })=&self.popup && file.kind=="已暂存" { tr("取消暂存","Unstage") } else { tr("暂存","Stage") };
                Some(([x,y,width,height],vec![
                    Row { area:[x+width-PAD*2.-bw*2.,by,bw,row-4.],label:tr("取消","Cancel").into(),danger:false,primary:false,item:0 },
                    Row { area:[x+width-PAD-bw,by,bw,row-4.],label:label.into(),danger:false,primary:true,item:1 },
                ]))
            }
            Popup::Notes { index,note,at,first,.. }=>{
                let labels=self.note_labels(*index,*note)?;
                if labels.is_empty() { return None }
                let width=(w-16.).min(360.).max(120.);
                let total=labels.len();
                let count=total.min(self.notes_fit());
                let first=(*first).min(total-count);
                let bar=if total>count { 8. } else { 0. };
                let height=count as f32*row+PAD*2.;
                let x=at.0.min(w-width-8.).max(8.);
                let y=if at.1+height<=h-8. { at.1 } else { (at.1.min(h-8.)-height).max(TOP+4.) };
                let rows=labels.into_iter().enumerate().skip(first).take(count).map(|(k,(label,danger))|
                    Row { area:[x+4.,y+PAD+(k-first) as f32*row,width-8.-bar,row],label,danger,primary:false,item:k }).collect();
                Some(([x,y,width,height],rows))
            }
        }
    }

    /// 评论列表一屏放得下的行数，至少一行。
    pub(super) fn notes_fit(&self)->usize {
        let (_,h)=self.dimensions();
        (((h-TOP-16.-PAD*2.)/self.row_height()).floor() as usize).max(1)
    }

    /// 弹层完整列表的条目数（不受一屏容量限制）。
    pub(super) fn popup_len(&self)->usize {
        match &self.popup {
            Some(Popup::Stage { .. })=>2,
            Some(Popup::Notes { index,note,.. })=>self.note_labels(*index,*note).map_or(0,|l|l.len()),
            None=>0,
        }
    }

    fn note_labels(&self,index:usize,note:Option<usize>)->Option<Vec<(String,bool)>> {
        let file=self.files.get(index)?;
        Some(match note {
                    None=>self.notes.iter().filter(|n|n.file==*file).map(|n|{
                        let body=n.body_line().chars().take(40).collect::<String>();
                        (format!("{} · {body}",n.range),false)
                    }).collect(),
                    Some(i)=>{
                        let range=self.notes.get(i).map_or(String::new(),|n|n.range.clone());
                        vec![(format!("‹ {range}"),false),(tr("修改","Edit").into(),false),(tr("加入草稿","Add to draft").into(),false),(tr("删除","Delete").into(),true)]
                    }
        })
    }

    /// 让键盘选中的条目留在可见范围内。
    fn reveal_popup(&mut self) {
        let fit=self.notes_fit();
        let total=self.popup_len();
        if let Some(Popup::Notes { hover,first,.. })=&mut self.popup {
            if let Some(k)=*hover {
                if k<*first { *first=k; } else if k>=*first+fit { *first=k+1-fit; }
            }
            *first=(*first).min(total.saturating_sub(fit));
        }
    }

    fn scroll_popup(&mut self,lines:isize) {
        let max=self.popup_len().saturating_sub(self.notes_fit());
        if let Some(Popup::Notes { first,.. })=&mut self.popup { *first=(*first as isize+lines).clamp(0,max as isize) as usize; }
    }

    pub(super) fn draw_popup(&self,p:&Paint) {
        let Some(([x,y,w,h],rows))=self.popup_layout() else { return };
        let f=&self.fonts;
        let shade=if PAL.light { blend(PAL.panel,PAL.track,0.35) } else { blend(PAL.bg,0,0.6) };
        p.veil(x+1.,y+3.,w,h,8.,shade,0.45);
        p.round(x,y,w,h,8.,PAL.edge);
        p.round(x+1.,y+1.,w-2.,h-2.,7.,PAL.popup);
        let hover=match self.popup { Some(Popup::Stage { hover,.. }|Popup::Notes { hover,.. })=>hover,None=>None };
        if let Some(Popup::Stage { file,change,dir,.. })=&self.popup {
            let name=change.from.as_ref().map_or_else(||file.path.clone(),|old|format!("{old} → {}",file.path));
            let verb=if file.kind=="已暂存" { tr("取消暂存","Unstage") } else { tr("暂存","Stage") };
            p.line(x+14.,y+10.,w-28.,&format!("{verb} {name}?"),&f.single_bold,PAL.text);
            p.line(x+14.,y+10.+self.row_height()*0.8,w-28.,&dir.display().to_string(),&f.single,PAL.muted);
            p.line(x+14.,y+10.+self.row_height()*1.5,w-28.,tr("只操作这个文件的全部改动，保留工作区内容。","Whole file only. Working tree is kept."),&f.single,PAL.muted);
        }
        if let Some(Popup::Notes { first,.. })=self.popup && let Some(r)=rows.first() {
            let total=self.popup_len();
            if total>rows.len() {
                // 条目超过一屏时在右侧画滚动位置。
                let track=rows.len() as f32*self.row_height();
                let thumb=(track*rows.len() as f32/total as f32).max(16.);
                let at=(track-thumb)*first.min(total-rows.len()) as f32/(total-rows.len()) as f32;
                p.round(x+w-9.,r.area[1]+at,4.,thumb,2.,PAL.track);
            }
        }
        for r in &rows {
            let [rx,ry,rw,rh]=r.area;
            let k=r.item;
            let lit=hover==Some(k);
            if r.primary {
                p.round(rx,ry,rw,rh,5.,if lit { blend(PAL.accent,PAL.text,0.12) } else { PAL.accent });
                p.paragraph(rect(rx,ry,rw,rh),&r.label,&f.caption,PAL.panel);
                continue
            }
            if matches!(self.popup,Some(Popup::Stage { .. })) {
                p.round(rx,ry,rw,rh,5.,if lit { PAL.text } else { PAL.edge });
                p.round(rx+1.,ry+1.,rw-2.,rh-2.,4.,if lit { PAL.menu_hover } else { PAL.surface });
                p.paragraph(rect(rx,ry,rw,rh),&r.label,&f.caption,PAL.text);
                continue
            }
            if lit { p.round(rx,ry+1.,rw,rh-2.,5.,PAL.menu_hover); }
            if k==0 && matches!(self.popup,Some(Popup::Notes { note:Some(_),.. })) {
                p.fill(rx+8.,ry+rh,rw-16.,1.,PAL.line);
            }
            p.paragraph(rect(rx+10.,ry,rw-20.,rh),&r.label,&f.single_body,if r.danger { PAL.neg } else { PAL.text });
        }
    }

    pub(super) fn open_stage(&mut self) {
        let Some(f)=self.files.get(self.index) else { return };
        if self.source.is_some() || !index::eligible(f) || self.refreshing || self.lines.is_empty() || !self.status.is_empty() { return }
        self.popup=Some(Popup::Stage { file:f.clone(),change:self.states[self.index].clone(),dir:self.root.clone(),serial:self.serial,hover:Some(0) });
        unsafe { let _=SetFocus(Some(self.hwnd)); }
    }

    pub(super) fn open_notes(&mut self,index:usize,at:(f32,f32)) {
        self.park_edit();
        self.refresh_markers();
        self.popup=Some(Popup::Notes { index,note:None,at,hover:None,first:0 });
        if self.popup_layout().is_none() { self.popup=None; self.resume_file(); return }
        unsafe { let _=SetFocus(Some(self.hwnd)); }
    }

    fn close_popup(&mut self) {
        if matches!(self.popup.take(),Some(Popup::Notes { .. })) { self.resume_file(); }
    }

    fn activate(&mut self,k:usize)->Option<Action> {
        match self.popup.take()? {
            Popup::Stage { file,change,dir,serial,.. }=>{
                if k==1 { self.stage(file,change,dir,serial); }
            }
            Popup::Notes { index,note:None,at,.. }=>{
                let file=self.files.get(index)?.clone();
                let i=self.notes.iter().enumerate().filter(|(_,n)|n.file==file).nth(k)?.0;
                self.popup=Some(Popup::Notes { index,note:Some(i),at,hover:Some(1),first:0 });
            }
            Popup::Notes { index,note:Some(i),at,.. }=>{
                if k==0 {
                    // 返回列表时回到刚才那一条。
                    let file=self.files.get(index)?.clone();
                    let back=self.notes.iter().enumerate().filter(|(_,n)|n.file==file).position(|(j,_)|j==i);
                    self.popup=Some(Popup::Notes { index,note:None,at,hover:back,first:0 });
                    self.reveal_popup();
                    return Some(Action::Paint)
                }
                if self.comment_action(index,i,k-1) { return Some(Action::Back) }
            }
        }
        Some(Action::Paint)
    }

    fn stage(&mut self,file:File,change:data::Change,dir:PathBuf,serial:u64) {
        if self.serial!=serial || self.files.get(self.index)!=Some(&file) || self.root!=dir || self.states.get(self.index)!=Some(&change) { return }
        if self.files.iter().filter(|f|f.path==file.path).count()>1 {
            self.hint=tr("文件同时有暂存和未暂存改动，请分开处理","File has both staged and unstaged changes. Handle separately.").into();
            return
        }
        self.serial=self.serial.wrapping_add(1);
        self.status=tr("正在核对改动…","Checking changes…").into();
        self.refreshing=self.requests.send((self.serial,Request::Index(file,change,self.lines.iter().map(|l|l.text.clone()).collect()))).is_ok();
    }

    /// 弹层打开时所有鼠标和按键都先到这里。返回 None 表示不是弹层的消息。
    pub(super) fn popup_event(&mut self,msg:u32,wp:WPARAM,x:f32,y:f32)->Option<Option<Action>> {
        self.popup.as_ref()?;
        let (frame,rows)=self.popup_layout().unwrap_or(([0.;4],vec![]));
        let hit=rows.iter().find(|r|tabs::inside(r.area,x,y)).map(|r|r.item);
        let set=|m:&mut Self,v:Option<usize>|if let Some(Popup::Stage { hover,.. }|Popup::Notes { hover,.. })=&mut m.popup { *hover=v; };
        let current=match self.popup { Some(Popup::Stage { hover,.. }|Popup::Notes { hover,.. })=>hover,None=>None };
        Some(match msg {
            WM_MOUSEMOVE=>{
                if hit==current { return Some(None) }
                set(self,hit);
                Some(Action::Paint)
            }
            WM_LBUTTONDOWN|WM_RBUTTONUP=>{
                if let Some(k)=hit.filter(|_|msg==WM_LBUTTONDOWN) { return Some(self.activate(k)) }
                if !tabs::inside(frame,x,y) { self.close_popup(); }
                Some(Action::Paint)
            }
            WM_MOUSEWHEEL=>{
                let delta=(wp.0>>16) as u16 as i16 as isize;
                self.scroll_popup(if delta>0 { -3 } else { 3 });
                Some(Action::Paint)
            }
            WM_KEYDOWN=>{
                let n=self.popup_len().max(1);
                match wp.0 {
                    27=>self.close_popup(),
                    13|32=>if let Some(k)=current { return Some(self.activate(k)) },
                    37|38=>set(self,Some(current.map_or(n-1,|k|(k+n-1)%n))),
                    9|39|40=>set(self,Some(current.map_or(0,|k|(k+1)%n))),
                    33|34=>{
                        let page=self.notes_fit().max(1);
                        let k=current.unwrap_or(0);
                        set(self,Some(if wp.0==33 { k.saturating_sub(page) } else { (k+page).min(n-1) }));
                    }
                    36=>set(self,Some(0)),
                    35=>set(self,Some(n-1)),
                    _=>{}
                }
                self.reveal_popup();
                Some(Action::Paint)
            }
            _=>None,
        })
    }
}
