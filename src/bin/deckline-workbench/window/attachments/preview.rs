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
    }

    fn preview(&mut self,gfx:&Gfx) -> Result<()> {
        self.close();
        match &self.items[self.current] {
            Item::Image(_,pic)=>self.bitmap=Some(pic.bitmap(gfx)?),
            Item::Paste(_,body)|Item::File(_,body)=>{
                let mut history=History::default();
                history.line(history::Kind::Output,body);
                self.reader=Some(Box::new(Reader::new(history)));
            }
        }
        Ok(())
    }

    pub fn draw(&mut self,p:&Paint,w:f32,h:f32) -> Result<()> {
        if let Some(reader)=&mut self.reader { return reader.draw_rows(p,w,h) }
        if let Some(bitmap)=&self.bitmap && let Item::Image(_,pic)=&self.items[self.current] {
            let available=(h-FOOT-HEADER-24.).max(1.);
            let scale=((w-40.)/pic.width as f32).min(available/pic.height as f32).min(1.);
            let (bw,bh)=(pic.width as f32*scale,pic.height as f32*scale);
            let bounds=rect((w-bw)/2.,HEADER+12.+(available-bh)/2.,bw,bh);
            unsafe { p.gfx.dc.DrawBitmap(bitmap,Some(&bounds),1.,D2D1_INTERPOLATION_MODE_LINEAR,None,None); }
        }
        Ok(())
    }

    pub fn bar(&self,p:&Paint,y:f32,w:f32) {
        let f=&p.fonts;
        p.fill(0.,y,w,BAR,PANEL);
        p.fill(0.,y,w,1.,LINE);
        if self.items.is_empty() {
            p.label(20.,y+9.,w-40.,"正在读取附件…",&f.small,ACCENT);
            return
        }
        let title=format!("{}/{}   {}",self.current+1,self.items.len(),self.items[self.current].label());
        p.fill(54.,y+5.,w-274.,28.,SURFACE);
        p.label(64.,y+9.,w-292.,&title,&f.small,TEXT);
        for (left,width,label,on) in [
            (16.,32.,"‹",self.items.len()>1),(w-214.,32.,"›",self.items.len()>1),
            (w-176.,78.,if self.open() { "返回对话" } else { "查看原文" },true),(w-92.,76.,"移除",false),
        ] {
            p.fill(left,y+5.,width,28.,if on { QUESTION } else { SURFACE });
            let caption=if left==w-176. && !self.open() && matches!(self.items[self.current],Item::Image(..)) { "预览图片" } else { label };
            p.label(left+11.,y+9.,width-11.,caption,&f.small,if on { ACCENT } else { MUTED });
        }
    }
}

impl App {
    pub(in crate::window) fn file_bar(&self) -> f32 {
        if self.files.empty() || self.chat.menu || self.chat.tasks.answering() { 0. } else { BAR }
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
