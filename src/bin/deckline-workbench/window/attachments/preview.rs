//! 预览单独持有阅读位置，关闭时不改变对话的选择和滚动。
use super::*;
const BAR:f32=38.;

impl Attachments {
    pub fn panel<'a>(&'a mut self,tasks:&'a mut tasks::Tasks) -> Option<&'a mut Reader> {
        self.reader.as_deref_mut().or_else(||tasks.reader())
    }

    pub fn open(&self) -> bool { self.reader.is_some() || self.image_open }

    pub(in crate::window) fn preview_queue(&mut self,hwnd:HWND,text:&str,files:&Attachments) {
        let mut history=History::default();
        history.line(history::Kind::User,text);
        for item in &files.items {
            let row=history.rows.len();
            history.line(history::Kind::Label,&item.label());
            match item {
                Item::Image(_,pic)=>history.picture(row,pic.url.clone()),
                Item::Paste(_,body)|Item::File(_,body)|Item::Skill(_,body)=>history.line(history::Kind::Output,body),
            }
        }
        let mut reader=Reader::new(history);
        reader.set_image_window(hwnd);
        self.close();
        self.reader=Some(Box::new(reader));
        self.queue_preview=true;
    }

    pub fn close(&mut self) {
        self.queue_preview=false;
        self.reader=None;
        self.bitmap=None;
        self.thumbnail=None;
        self.decoding=None;
        self.image_open=false;
    }

    /// 换了绘图设备，旧位图不能再用。正在看大图时先回到对话。
    pub fn release_images(&mut self) {
        if self.image_open { self.close(); }
        self.thumbnail=None;
        self.decoding=None;
    }

    fn preview(&mut self,gfx:&Gfx) -> Result<()> {
        let thumbnail=self.thumbnail.take().filter(|(i,_)|*i==self.current).and_then(|(_,bitmap)|bitmap);
        self.close();
        match &self.items[self.current] {
            Item::Image(_,pic)=>{
                self.image_open=true;
                self.bitmap=if thumbnail.is_some() || pic.pixels.is_empty() { thumbnail } else { Some(pic.bitmap(gfx)?) };
            }
            Item::Paste(_,body)|Item::File(_,body)|Item::Skill(_,body)=>{
                let mut history=History::default();
                history.line(history::Kind::Output,body);
                self.reader=Some(Box::new(Reader::new(history)));
            }
        }
        Ok(())
    }

    pub fn draw(&mut self,p:&Paint,w:f32,h:f32) -> Result<()> {
        if let Some(reader)=&mut self.reader { return reader.draw_rows(p,w,h) }
        if let Some(bitmap)=&self.bitmap {
            picture::draw(p,bitmap,20.,HEADER+12.,w-40.,h-FOOT-HEADER-24.,true);
        }
        Ok(())
    }

    pub fn bar(&mut self,p:&Paint,y:f32,w:f32,hwnd:HWND) {
        let f=&p.fonts;
        let height=self.bar_height();
        p.fill(0.,y,w,height,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        if self.queue_preview {
            p.label(16.,y+8.,w-140.,crate::language::tr("排队消息 · 只读","Queued message · Read only"),&f.small,PAL.text);
            p.paragraph(rect(w-120.,y+4.,105.,28.),crate::language::tr("返回对话","Back"),&f.caption,PAL.link);
            return
        }
        if self.items.is_empty() {
            p.label(20.,y+9.,w-40.,crate::language::tr("正在读取附件…","Reading files…"),&f.small,PAL.text);
            return
        }
        use crate::language::tr;
        let count=self.items.len();
        let (name,kind)=self.items[self.current].parts();
        let detail=format!("{kind} · {} KiB · {} {:.1} MiB",self.items[self.current].bytes().div_ceil(1024),tr("剩余","Free"),self.budget() as f32/1048576.);
        p.round(54.,y+5.,(w-274.).max(0.),height-10.,5.,PAL.surface);
        let mut status=None;
        if let Item::Image(_,pic)=&self.items[self.current] {
            if self.thumbnail.as_ref().is_none_or(|(i,_)|*i!=self.current) {
                if !pic.pixels.is_empty() || self.bitmap.is_some() {
                    self.thumbnail=Some((self.current,self.bitmap.clone().or_else(||pic.bitmap(p.gfx).ok())));
                } else {
                    if self.decoding.as_ref().is_none_or(|(i,_)|*i!=self.current) {
                        self.decoding=Some((self.current,picture::Preview::start(&pic.url,hwnd.0 as usize,1280)));
                    }
                    if let Some((_,preview))=&mut self.decoding {
                        preview.poll(p.gfx);
                        if let picture::Preview::Ready(bitmap)=preview {
                            self.thumbnail=Some((self.current,Some(bitmap.clone())));
                            if self.image_open { self.bitmap=Some(bitmap.clone()); }
                            self.decoding=None;
                            unsafe { let _=InvalidateRect(Some(hwnd),None,false); }
                        } else { status=Some(preview.status().to_string()); }
                    }
                }
            }
            if let Some((_,Some(bitmap)))=&self.thumbnail && self.thumb_width(w)>0. {
                picture::draw(p,bitmap,62.,y+8.,self.thumb_width(w),height-16.,true);
            }
        }
        // 加载提示并入说明行，不另占位置，避免和文件名叠字。
        let detail=match status { Some(s)=>format!("{s} · {detail}"),None=>detail };
        let (top,second)=self.rows();
        let left=self.content_left(w);
        let slots=self.slots(w);
        for (slot,x,span) in &slots {
            let i=(self.current+slot)%count;
            p.round(*x,y+top,span-4.,28.,5.,if *slot==0 { PAL.hover } else { PAL.panel });
            p.paragraph(rect(x+6.,y+top,span-16.,28.),&format!("{} {}",i+1,self.items[i].parts().0),&f.single,if *slot==0 { PAL.link } else { PAL.text });
        }
        match second {
            // 多附件：第一行是编号与文件名（宽窗为胶囊），第二行是类型、大小与剩余容量。
            Some(second)=>{
                if slots.is_empty() {
                    p.paragraph(rect(left,y+top,(w-222.-left).max(0.),28.),&format!("{}/{} · {name}",self.current+1,count),&f.single,PAL.text);
                }
                let detail=if slots.is_empty() { detail } else { format!("{}/{} · {detail}",self.current+1,count) };
                p.paragraph(rect(left,y+second,(w-100.-left).max(0.),28.),&detail,&f.single,PAL.muted);
            }
            None=>p.paragraph(rect(left,y+top,(w-222.-left).max(0.),28.),&format!("{name} · {detail}"),&f.single,PAL.text),
        }
        for (hit,[l,t,bw,bh]) in self.buttons(w) {
            let (label,on)=match hit {
                Hit::Prev=>("‹",true),Hit::Next=>("›",true),
                Hit::View=>(if self.open() { tr("返回对话","Back") } else if matches!(self.items[self.current],Item::Image(..)) { tr("预览图片","Preview") } else { tr("查看原文","View") },true),
                Hit::Remove=>(tr("移除","Remove"),false),
                Hit::Clear=>(tr("清空全部","Clear all"),false),
                Hit::Slot(_)|Hit::Body=>continue,
            };
            p.round(l,y+t,bw,bh,5.,if on { PAL.hover } else { PAL.surface });
            p.paragraph(rect(l,y+t,bw,bh),label,&f.caption,if hit==Hit::Clear { PAL.neg } else if on { PAL.text } else { PAL.muted });
        }
    }

    /// 按钮行与第二行（多附件时）相对附件条顶部的位置。
    pub(super) fn rows(&self)->(f32,Option<f32>) {
        if self.items.len()>1 { (8.,Some(46.)) } else { ((self.bar_height()-28.)/2.,None) }
    }

    /// 缩略图只在说明仍留得下约 120 DIP 时出现，窄栏先保文件名。
    fn thumb_width(&self,w:f32)->f32 {
        let shown=matches!(&self.thumbnail,Some((i,Some(_))) if *i==self.current) && matches!(self.items.get(self.current),Some(Item::Image(..)));
        if shown { thumb_room(w) } else { 0. }
    }

    pub(super) fn content_left(&self,w:f32)->f32 {
        let thumb=self.thumb_width(w);
        if thumb>0. { 62.+thumb+10. } else { 62. }
    }

    /// 编号胶囊只在宽窗、缩略图右侧仍有余量时出现。
    pub(super) fn slots(&self,w:f32)->Vec<(usize,f32,f32)> {
        let count=self.items.len();
        if count<2 || w<680. { return Vec::new() }
        let (left,right)=(self.content_left(w),w-226.);
        let n=count.min(3);
        let span=(right-left)/n as f32;
        if span<72. { return Vec::new() }
        (0..n).map(|slot|(slot,left+slot as f32*span,span)).collect()
    }

    /// 附件条上的全部按钮，相对附件条顶部。绘制、悬停和点击共用这一份矩形。
    pub(super) fn buttons(&self,w:f32)->Vec<(Hit,[f32;4])> {
        if self.items.is_empty() { return Vec::new() }
        let (top,second)=self.rows();
        let mut list=Vec::new();
        if self.items.len()>1 { list.extend([(Hit::Prev,[16.,top,32.,28.]),(Hit::Next,[w-214.,top,32.,28.])]); }
        list.extend([(Hit::View,[w-176.,top,78.,28.]),(Hit::Remove,[w-92.,top,76.,28.])]);
        if let Some(second)=second { list.push((Hit::Clear,[w-92.,second,76.,28.])); }
        list.extend(self.slots(w).into_iter().filter(|s|s.0>0).map(|(slot,x,span)|(Hit::Slot(slot),[x,top,span-4.,28.])));
        list
    }

    /// 点中的区域：按钮按绘制矩形判定，说明卡片本身切换预览，其余空白不响应。
    pub(super) fn hit(&self,w:f32,x:f32,y:f32)->Option<Hit> {
        let inside=|[l,t,bw,bh]:[f32;4]|x>=l && x<l+bw && y>=t && y<t+bh;
        if let Some((hit,_))=self.buttons(w).into_iter().find(|(_,r)|inside(*r)) { return Some(hit) }
        inside([54.,5.,(w-274.).max(0.),self.bar_height()-10.]).then_some(Hit::Body)
    }

    /// 附件条上可点的按钮，相对附件条顶部，用于悬停反馈。
    pub(in crate::window) fn controls(&self,w:f32)->Vec<[f32;4]> {
        if self.queue_preview { return vec![[w-120.,4.,105.,28.]] }
        self.buttons(w).into_iter().map(|(_,r)|r).collect()
    }

    fn bar_height(&self)->f32 {
        if self.queue_preview { BAR } else if self.items.len()>1 { 84. } else if matches!(self.items.get(self.current),Some(Item::Image(..))) { 74. } else { BAR }
    }
}

pub(super) fn thumb_room(w:f32)->f32 {
    let room=w-222.-72.-120.;
    if room>=40. { room.min(96.) } else { 0. }
}

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Hit { Prev,Next,View,Remove,Clear,Slot(usize),Body }

impl App {
    pub(in crate::window) fn file_bar(&self) -> f32 {
        if self.files.empty() && !self.files.queue_preview || self.chat.menu || self.chat.tasks.answering() { 0. } else { self.files.bar_height() }
    }

    pub(in crate::window) fn file_action(&mut self,x:f32,y:f32,w:f32) {
        if self.files.queue_preview { self.files.close(); return }
        let count=self.files.items.len();
        match self.files.hit(w,x,y) {
            Some(Hit::Clear)=>{
                for i in (0..count).rev() { self.remove_file(i); }
                self.draft.focus(false);
            }
            Some(Hit::Slot(slot))=>{
                self.files.close();
                self.files.current=(self.files.current+slot)%count;
            }
            // 按钮只认绘制出来的矩形，上下左右的空白都不会误删。
            Some(Hit::Remove)=>self.click_file(w-54.,w),
            Some(Hit::Prev)=>self.click_file(32.,w),
            Some(Hit::Next)=>self.click_file(w-198.,w),
            Some(Hit::View)=>self.click_file(w-137.,w),
            Some(Hit::Body)=>self.click_file(60.,w),
            None=>{}
        }
    }

    pub(in crate::window) fn click_file(&mut self,x:f32,w:f32) {
        let count=self.files.items.len();
        if count==0 { return }
        let i=self.files.current;
        if (w-92. ..w-16.).contains(&x) {
            self.remove_file(i);
            self.draft.focus(false);
            return
        }
        if (16. ..48.).contains(&x) || (w-214. ..w-182.).contains(&x) {
            self.files.current=if x<48. { (i+count-1)%count } else { (i+1)%count };
            if !self.files.open() { return }
        } else if (54. ..w-220.).contains(&x) || (w-176. ..w-98.).contains(&x) {
            if self.files.open() { self.files.close(); return }
        } else { return }
        self.chat.meter.close();
        self.chat.tasks.close();
        if self.files.preview(&self.gfx).is_err() { self.info=crate::language::tr("无法预览图片","Cannot preview image").into(); }
    }
}
