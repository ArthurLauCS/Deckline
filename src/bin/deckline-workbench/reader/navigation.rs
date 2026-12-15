//! 提问列表与放大图只接管阅读区，保留底下原对话的滚动位置。
use super::*;
use crate::window::attachments::picture::{self,Preview};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Foundation::HWND;

pub(super) const PREVIEW:f32=166.;
const BAR:f32=44.;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Navigation {
    pub inputs:Option<Box<Reader>>,
    reply:bool,
    pub located:bool,
    pub zoom:Option<Preview>,
    window:usize,
    pub thumbnails:HashMap<usize,(Preview,D2D_RECT_F)>,
    right:f32,
    bottom:f32,
}

impl Navigation {
    pub fn thumbnail(&mut self,p:&Paint,x:f32,y:f32,w:f32,row:usize,url:&Arc<str>,main:bool) {
        let (item,bounds)=self.thumbnails.entry(row).or_insert_with(||(Preview::start(url,self.window,384),D2D_RECT_F::default()));
        item.poll(p.gfx);
        if let Preview::Ready(bitmap)=item {
            *bounds=picture::draw(p,bitmap,x,y,w,PREVIEW-12.,false);
            if main && x+w-bounds.right>=72. {
                p.label(bounds.right+12.,bounds.bottom-20.,60.,"放大",&p.fonts.small,PAL.link);
                bounds.right+=72.;
            }
        } else {
            p.label(x,y+8.,w,item.status(),&p.fonts.small,PAL.muted);
        }
    }

    fn inputs_button(&self,fresh:Option<[f32;4]>)->[f32;4] {
        let right=self.right-54.;
        let left=fresh.map_or(self.right-172.,|r|(r[0]+r[2]+4.).max(self.right-172.));
        [left,self.bottom-BAR+8.,right-left,28.]
    }

    fn controls(&self,p:&Paint,questions:usize,fresh:Option<[f32;4]>) {
        let (x,y)=(self.right,self.bottom-BAR+8.);
        if self.zoom.is_some() {
            p.label(x-158.,y+4.,144.,"返回",&p.fonts.small,PAL.muted);
            return
        }
        if self.inputs.is_some() {
            let label=if self.reply { "协作原文".into() } else { format!("共 {questions} 条输入") };
            p.label(20.,y+4.,x-186.,&label,&p.fonts.small,PAL.muted);
        }
        if let Some([l,t,w,h])=fresh {
            p.round(l,t,w,h,5.,PAL.accent);
            p.paragraph(rect(l,t,w,h),"↓ 有新内容",&p.fonts.action,PAL.panel);
        }
        if questions>0 {
            let [l,t,w,h]=self.inputs_button(fresh);
            let label=if self.inputs.is_some() { "返回对话" } else if w<92. { "输入" } else { "只看我的输入" };
            p.button(l,t,w,h,self.inputs.is_some());
            p.paragraph(rect(l,t,w,h),label,&p.fonts.action,PAL.text);
        }
        p.round(x-48.,y,32.,28.,5.,PAL.surface);
        let at=|dx,dy|windows_numerics::Vector2 { X:x-32.+dx,Y:y+14.+dy };
        unsafe {
            p.gfx.brush.SetColor(&color(PAL.text));
            for a in [at(0.,-7.),at(-6.,0.),at(6.,0.)] { p.gfx.dc.DrawLine(a,at(0.,6.),&p.gfx.brush,1.6,None); }
        }
    }
}

impl Reader {
    pub fn release_images(&mut self) {
        self.navigation.thumbnails.clear();
        self.navigation.zoom=None;
        if let Some(inputs)=&mut self.navigation.inputs { inputs.release_images(); }
    }

    pub fn set_image_window(&mut self,hwnd:HWND) {
        let window=hwnd.0 as usize;
        if window!=self.navigation.window {
            self.release_images();
            self.navigation.window=window;
        }
    }

    pub(super) fn image_row(&self,i:usize)->Option<usize> {
        let (row,inner)=self.order[i];
        (inner==0 && self.history.images.contains_key(&row)).then_some(row)
    }

    pub(super) fn locate(&mut self,index:usize) {
        let Some(&(target,_))=self.history.questions.get(index) else { return };
        self.jump(target);
        self.navigation.located=true;
        self.nav_top=index.saturating_sub(2);
        self.select=None;
    }

    pub fn overlay_open(&self)->bool {
        self.navigation.zoom.is_some() || self.navigation.inputs.is_some()
    }

    pub fn close_overlay(&mut self)->bool {
        self.navigation.reply=false;
        self.navigation.zoom.take().is_some() || self.navigation.inputs.take().is_some()
    }

    pub fn show_reply(&mut self,seat:&str,text:&str) {
        let mut h=History::default();
        h.line(Kind::Heading,seat);
        for line in text.lines() { h.line(Kind::Text,line); }
        self.navigation.zoom=None;
        self.navigation.inputs=Some(Box::new(Self::new(h)));
        self.navigation.reply=true;
    }

    fn new_content(&self)->Option<[f32;4]> {
        let n=&self.navigation;
        if !self.fresh || self.following() || self.overlay_open() || self.select.is_some() || n.bottom-HEADER<BAR+24. { return None }
        Some([(self.nav+n.right-108.)/2.,n.bottom-BAR+8.,108.,28.])
    }

    pub fn control_at(&self,x:f32,y:f32)->Option<[f32;4]> {
        let contains=|&[l,t,w,h]:&[f32;4]|(l..l+w).contains(&x) && (t..t+h).contains(&y);
        if let Some(r)=self.new_content().filter(contains) { return Some(r) }
        if let Some(r)=self.nav_toggle().filter(contains) { return Some(r) }
        let n=&self.navigation;
        if n.bottom-HEADER>=BAR+24. && n.zoom.is_none() {
            let t=n.bottom-BAR+8.;
            let tail=[n.right-48.,t,32.,28.];
            if contains(&tail) { return Some(tail) }
            let inputs=n.inputs_button(self.new_content());
            if !self.history.questions.is_empty() && contains(&inputs) { return Some(inputs) }
        }
        if self.overlay_open() || !(HEADER..HEADER+self.height).contains(&y) { return None }
        if self.nav>0. && x<self.nav {
            return [self.nav-72.,self.nav-39.].map(|l|[l,HEADER+8.,29.,27.]).into_iter().find(contains)
        }
        let (i,dy)=self.index_at(y)?;
        let top=y-dy;
        let right=self.nav+20.+self.width;
        if dy>=self.cache.get(&i)?.height { return None }
        if self.patch_at(x,y).is_some() { return Some([right-86.,top+2.,83.,24.]) }
        if self.block_at(i) { return Some([right-74.,top+3.,68.,23.]).filter(contains) }
        if self.row(i).kind==Kind::Tool {
            return [100.,52.].map(|dx|[right-TOOL_INSET-dx,top+TOOL_BUTTON_Y,43.,24.]).into_iter().find(contains)
        }
        None
    }

    pub fn nav_toggle(&self)->Option<[f32;4]> {
        let n=&self.navigation;
        (n.right>=404. && n.bottom-HEADER>=BAR+24. && !self.history.questions.is_empty() && !self.overlay_open())
            .then_some([12.,n.bottom-BAR+8.,112.,28.])
    }

    pub(super) fn draw_conversation(&mut self,p:&Paint,w:f32,h:f32)->Result<()> {
        self.navigation.right=w;
        self.navigation.bottom=h-FOOT;
        let bar=if h-HEADER-FOOT>=BAR+24. { BAR } else { 0. };
        if let Some(zoom)=&mut self.navigation.zoom {
            zoom.poll(p.gfx);
            if let Preview::Ready(bitmap)=zoom {
                picture::draw(p,bitmap,12.,HEADER+8.,w-24.,h-FOOT-HEADER-bar-16.,true);
            } else { p.label(20.,HEADER+12.,w-40.,zoom.status(),&p.fonts.small,PAL.muted); }
        } else if let Some(inputs)=&mut self.navigation.inputs {
            inputs.navigation.window=self.navigation.window;
            inputs.draw_rows(p,w,h-bar)?;
        } else {
            self.draw_contents(p,w,h-bar,true)?;
        }
        if bar>0. { self.navigation.controls(p,self.history.questions.len(),self.new_content()); }
        if let Some([x,y,width,height])=self.nav_toggle() {
            p.button(x,y,width,height,false);
            p.paragraph(rect(x,y,width,height),if self.nav>0. { "‹  收起提问" } else { "展开提问  ›" },&p.fonts.caption,PAL.text);
        }
        Ok(())
    }

    pub fn click_overlay(&mut self,x:f32,y:f32)->bool {
        let (w,bottom)=(self.navigation.right,self.navigation.bottom);
        if self.navigation.zoom.take().is_some() { return true }
        if bottom-HEADER>=BAR+24. && y>=bottom-BAR {
            if (bottom-BAR+8. ..bottom-8.).contains(&y) {
                if (w-48. ..w-16.).contains(&x) || self.new_content().is_some_and(|r|(r[0]..r[0]+r[2]).contains(&x)) { self.tail(); }
                else if (self.navigation.inputs_button(self.new_content())[0]..w-54.).contains(&x) && !self.history.questions.is_empty() && !self.close_overlay() {
                    let current=self.reading_question();
                    let mut inputs=Self::new(self.history.inputs());
                    if let Some(n)=current { inputs.jump(inputs.history.questions[n].0); }
                    else { inputs.tail(); }
                    self.navigation.inputs=Some(Box::new(inputs));
                }
            }
            return true
        }
        if let Some(inputs)=&mut self.navigation.inputs {
            if x>=w-14. { inputs.seek(y); }
            else if (20. ..w-28.).contains(&x) && let Some((i,dy))=inputs.index_at(y)
                && inputs.cache.get(&i).is_some_and(|line|dy<line.height) {
                let n=inputs.history.questions.partition_point(|&(row,_)|row<=i);
                if n>0 { self.locate(n-1); }
            }
            return true
        }
        if let Some((i,_))=self.index_at(y) && let Some(row)=self.image_row(i)
            && let Some((Preview::Ready(_),bounds))=self.navigation.thumbnails.get(&row)
            && (bounds.left..bounds.right).contains(&x) && (bounds.top..bounds.bottom).contains(&y) {
            self.navigation.zoom=Some(Preview::start(&self.history.images[&row],self.navigation.window,1280));
            return true
        }
        false
    }
}
