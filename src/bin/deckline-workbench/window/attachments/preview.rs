//! 预览单独持有阅读位置，关闭时不改变对话的选择和滚动。
use super::*;
const BAR:f32=38.;

impl Attachments {
    pub fn panel<'a>(&'a mut self,tasks:&'a mut tasks::Tasks) -> Option<&'a mut Reader> {
        self.reader.as_deref_mut().or_else(||tasks.reader())
    }

    pub fn open(&self) -> bool { self.reader.is_some() || self.bitmap.is_some() }

    pub fn close(&mut self) {
        self.reader=None;
        self.bitmap=None;
        self.thumbnail=None;
    }

    fn preview(&mut self,gfx:&Gfx) -> Result<()> {
        let thumbnail=self.thumbnail.take().filter(|(i,_)|*i==self.current).and_then(|(_,bitmap)|bitmap);
        self.close();
        match &self.items[self.current] {
            Item::Image(_,pic)=>self.bitmap=Some(match thumbnail { Some(bitmap)=>bitmap, None=>pic.bitmap(gfx)? }),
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

    pub fn bar(&mut self,p:&Paint,y:f32,w:f32) {
        let f=&p.fonts;
        let height=self.bar_height();
        p.fill(0.,y,w,height,PAL.panel);
        p.fill(0.,y,w,1.,PAL.line);
        if self.items.is_empty() {
            p.label(20.,y+9.,w-40.,"正在读取附件…",&f.small,PAL.text);
            return
        }
        let title=format!("{}/{}   {}",self.current+1,self.items.len(),self.items[self.current].label());
        p.round(54.,y+5.,w-274.,height-10.,5.,PAL.surface);
        let mut left=64.;
        if let Item::Image(_,pic)=&self.items[self.current] {
            if self.thumbnail.as_ref().is_none_or(|(i,_)|*i!=self.current) {
                self.thumbnail=Some((self.current,self.bitmap.clone().or_else(||pic.bitmap(p.gfx).ok())));
            }
            if let Some((_,Some(bitmap)))=&self.thumbnail {
                let width=(w-296.).clamp(1.,96.);
                picture::draw(p,bitmap,left,y+8.,width,height-16.,true);
                left+=width+10.;
            }
        }
        let y=y+(height-BAR)/2.;
        p.label(left,y+9.,w-228.-left,&title,&f.small,PAL.text);
        for (left,width,label,on) in [
            (16.,32.,"‹",self.items.len()>1),(w-214.,32.,"›",self.items.len()>1),
            (w-176.,78.,if self.open() { "返回对话" } else { "查看原文" },true),(w-92.,76.,"移除",false),
        ] {
            p.round(left,y+5.,width,28.,5.,if on { PAL.hover } else { PAL.surface });
            let caption=if left==w-176. && !self.open() && matches!(self.items[self.current],Item::Image(..)) { "预览图片" } else { label };
            p.paragraph(rect(left,y+5.,width,28.),caption,&f.caption,if on { PAL.text } else { PAL.muted });
        }
    }

    fn bar_height(&self)->f32 {
        if matches!(self.items.get(self.current),Some(Item::Image(..))) { 74. } else { BAR }
    }
}

impl App {
    pub(in crate::window) fn file_bar(&self) -> f32 {
        if self.files.empty() || self.chat.menu || self.chat.tasks.answering() { 0. } else { self.files.bar_height() }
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
        if self.files.preview(&self.gfx).is_err() { self.info="无法预览图片".into(); }
    }
}
