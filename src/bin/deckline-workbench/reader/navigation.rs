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
    // 底栏按钮文字的实测宽度，按字号和界面语言缓存：展开提问、有新内容、只看我的输入、输入。
    widths:Option<(f32,bool,[f32;4])>,
}

// 底栏三个按钮按实际文字宽度排布，放不下时依次换成短标签，绝不重叠或算出负宽。
#[derive(Clone,Copy,Default,PartialEq,Debug)]
pub(super) struct Bar {
    pub toggle:Option<[f32;4]>,
    pub fresh:Option<[f32;4]>,
    pub inputs:Option<[f32;4]>,
    pub short:[bool;3],
}

const GAP:f32=6.;
const SHORT:f32=36.;

fn toggle_label(open:bool,short:bool)->&'static str {
    match (open,short) {
        (true,false)=>crate::language::tr("‹ 收起提问","‹ Hide prompts"),
        (false,false)=>crate::language::tr("展开提问 ›","Prompts ›"),
        (true,true)=>"‹",
        (false,true)=>"›",
    }
}

fn inputs_label(open:bool,short:bool)->&'static str {
    match (open,short) {
        (true,false)=>crate::language::tr("返回对话","Back"),
        (false,false)=>crate::language::tr("只看我的输入","My prompts"),
        (true,true)=>crate::language::tr("返回","Back"),
        (false,true)=>crate::language::tr("输入","Inputs"),
    }
}

fn fresh_label(short:bool)->&'static str {
    if short { "↓" } else { crate::language::tr("↓ 有新内容","↓ New messages") }
}

fn measure(p:&Paint,text:&str,fmt:&IDWriteTextFormat)->f32 {
    let wide=text.encode_utf16().collect::<Vec<_>>();
    let mut m=DWRITE_TEXT_METRICS::default();
    unsafe { p.fonts.dw.CreateTextLayout(&wide,fmt,4096.,64.).and_then(|l|l.GetMetrics(&mut m)) }.map_or(text.chars().count() as f32*9.,|_|m.width.ceil())
}

impl Navigation {
    pub fn thumbnail(&mut self,p:&Paint,x:f32,y:f32,w:f32,row:usize,url:&Arc<str>,main:bool) {
        let (item,bounds)=self.thumbnails.entry(row).or_insert_with(||(Preview::start(url,self.window,384),D2D_RECT_F::default()));
        item.poll(p.gfx);
        if let Preview::Ready(bitmap)=item {
            *bounds=picture::draw(p,bitmap,x,y,w,PREVIEW-12.,false);
            if main && x+w-bounds.right>=72. {
                p.label(bounds.right+12.,bounds.bottom-20.,60.,crate::language::tr("放大","Zoom"),&p.fonts.small,PAL.link);
                bounds.right+=72.;
            }
        } else {
            p.label(x,y+8.,w,item.status(),&p.fonts.small,PAL.muted);
        }
    }

    fn measure(&mut self,p:&Paint) {
        let key=(p.fonts.metrics.body,crate::language::is_en());
        if self.widths.is_some_and(|w|(w.0,w.1)==key) { return }
        let pair=|a:&str,b:&str,fmt:&IDWriteTextFormat|measure(p,a,fmt).max(measure(p,b,fmt));
        self.widths=Some((key.0,key.1,[
            pair(toggle_label(true,false),toggle_label(false,false),&p.fonts.caption)+28.,
            measure(p,fresh_label(false),&p.fonts.action)+28.,
            pair(inputs_label(true,false),inputs_label(false,false),&p.fonts.action)+28.,
            pair(inputs_label(true,true),inputs_label(false,true),&p.fonts.action)+24.,
        ]));
    }

    fn controls(&self,p:&Paint,questions:usize,bar:&Bar) {
        let (x,y)=(self.right,self.bottom-BAR+8.);
        if self.zoom.is_some() {
            p.line(x-158.,y+2.,144.,crate::language::tr("返回","Back"),&p.fonts.single,PAL.muted);
            return
        }
        if self.inputs.is_some() {
            let label=if self.reply { crate::language::tr("协作原文","Original").into() } else { format!("{questions} {}",crate::language::tr("条输入","prompts")) };
            let end=bar.inputs.map_or(x-60.,|r|r[0]-GAP);
            p.line(20.,y+2.,end-20.,&label,&p.fonts.single,PAL.muted);
        }
        if let Some([l,t,w,h])=bar.fresh {
            p.round(l,t,w,h,5.,PAL.accent);
            p.paragraph(rect(l,t,w,h),fresh_label(bar.short[1]),&p.fonts.action,PAL.panel);
        }
        if questions>0 && let Some([l,t,w,h])=bar.inputs {
            p.button(l,t,w,h,self.inputs.is_some());
            p.paragraph(rect(l,t,w,h),inputs_label(self.inputs.is_some(),bar.short[2]),&p.fonts.action,PAL.text);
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

    pub fn input_list(&mut self)->Option<&mut Reader> { self.navigation.inputs.as_deref_mut() }

    pub fn overlay_open(&self)->bool {
        self.navigation.zoom.is_some() || self.navigation.inputs.is_some()
    }

    pub fn close_overlay(&mut self)->bool {
        self.navigation.reply=false;
        self.navigation.zoom.take().is_some() || self.navigation.inputs.take().is_some()
    }

    pub fn show_reply_match(&mut self,seat:&str,text:&str,query:String) {
        self.show_reply(seat,text);
        if let Some(reply)=&mut self.navigation.inputs {
            reply.start_search(query);
            while reply.searching() { reply.search_slice(); }
        }
    }

    pub fn show_reply(&mut self,seat:&str,text:&str) {
        let mut h=History::default();
        h.line(Kind::Heading,seat);
        for line in text.lines() { h.line(Kind::Text,line); }
        self.navigation.zoom=None;
        self.navigation.inputs=Some(Box::new(Self::new(h)));
        self.navigation.reply=true;
    }

    pub(super) fn bar_layout(&self)->Bar {
        let n=&self.navigation;
        let mut bar=Bar::default();
        if n.bottom-self.header<BAR+24. || n.zoom.is_some() { return bar }
        let [toggle,fresh,inputs,inputs_short]=n.widths.map_or([112.,108.,118.,60.],|w|w.2);
        let questions=!self.history.questions.is_empty();
        let show_fresh=self.fresh && !self.following() && !self.overlay_open() && self.select.is_none();
        let show_toggle=n.right>=404. && questions && !self.overlay_open();
        let mut widths=[show_toggle.then_some(toggle),show_fresh.then_some(fresh),questions.then_some(inputs.max(118.))];
        let (start,end)=(12.,n.right-54.);
        let need=|w:&[Option<f32>;3]|w.iter().flatten().map(|v|v+GAP).sum::<f32>();
        // 依次换短标签：先「输入」，再收提问按钮，最后才缩「有新内容」。
        for (slot,short) in [(2,inputs_short),(0,SHORT),(1,SHORT)] {
            if need(&widths)<=end-start { break }
            if let Some(w)=&mut widths[slot] { *w=short.min(*w); bar.short[slot]=true; }
        }
        let t=n.bottom-BAR+8.;
        let mut left=start;
        if let Some(w)=widths[0] { bar.toggle=Some([start,t,w,28.]); left=start+w+GAP; }
        let mut right=end;
        if let Some(w)=widths[2] {
            let w=w.min((end-left).max(0.));
            bar.inputs=Some([end-w,t,w,28.]);
            right=end-w-GAP;
        }
        if let Some(w)=widths[1] {
            let w=w.min((right-left).max(0.));
            let x=((self.nav+n.right-w)/2.).min(right-w).max(left);
            bar.fresh=Some([x,t,w,28.]);
        }
        bar
    }

    fn new_content(&self)->Option<[f32;4]> { self.bar_layout().fresh }

    pub fn control_at(&self,x:f32,y:f32)->Option<[f32;4]> {
        let contains=|&[l,t,w,h]:&[f32;4]|(l..l+w).contains(&x) && (t..t+h).contains(&y);
        if let Some(r)=self.new_content().filter(contains) { return Some(r) }
        if let Some(r)=self.nav_toggle().filter(contains) { return Some(r) }
        let n=&self.navigation;
        if n.bottom-self.header>=BAR+24. && n.zoom.is_none() {
            let t=n.bottom-BAR+8.;
            let tail=[n.right-48.,t,32.,28.];
            if contains(&tail) { return Some(tail) }
            if let Some(inputs)=self.bar_layout().inputs.filter(contains) { return Some(inputs) }
        }
        if self.overlay_open() || !(self.header..self.header+self.height).contains(&y) { return None }
        if self.nav>0. && x<self.nav {
            return [self.nav-72.,self.nav-39.].map(|l|[l,self.header+8.,29.,27.]).into_iter().find(contains)
        }
        let (i,dy)=self.index_at(y)?;
        let top=y-dy;
        let right=self.left+self.width;
        if dy>=self.cache.get(&i)?.height { return None }
        if self.patch_at(x,y).is_some() { return Some([right-86.,top+2.,83.,24.]) }
        if self.block_at(i) || self.order[i].1==0 && self.row(i).kind==Kind::Answer { let (sx,sw)=self.span(i); let right=sx+sw; return Some([right-74.,top+3.,68.,23.]).filter(contains) }
        if let (row,BATCH)=self.order[i] && self.batches.contains_key(&row) { return Some([right-TOOL_INSET-51.,top+3.,47.,30.]).filter(contains) }
        if self.order[i].1==0 && self.history.agent_rows.contains_key(&self.order[i].0) {
            return Some([right-TOOL_INSET-49.,top+TOOL_GAP,45.,self.cache[&i].height-2.*TOOL_GAP]).filter(contains)
        }
        if self.row(i).kind==Kind::Tool {
            return tool_slots(self.tool_width).map(|(dx,bw)|[right-TOOL_INSET-dx,top+TOOL_BUTTON_Y,bw,24.]).into_iter().find(contains)
        }
        None
    }

    pub fn nav_toggle(&self)->Option<[f32;4]> { self.bar_layout().toggle }

    pub(super) fn draw_conversation(&mut self,p:&Paint,w:f32,h:f32)->Result<()> {
        self.navigation.right=w;
        self.navigation.bottom=h-FOOT;
        let bar=if h-self.header-FOOT>=BAR+24. { BAR } else { 0. };
        if let Some(zoom)=&mut self.navigation.zoom {
            zoom.poll(p.gfx);
            if let Preview::Ready(bitmap)=zoom {
                picture::draw(p,bitmap,12.,self.header+8.,w-24.,h-FOOT-self.header-bar-16.,true);
            } else { p.label(20.,self.header+12.,w-40.,zoom.status(),&p.fonts.small,PAL.muted); }
        } else if let Some(inputs)=&mut self.navigation.inputs {
            inputs.header=self.header;
            inputs.navigation.window=self.navigation.window;
            inputs.draw_rows(p,w,h-bar)?;
        } else {
            self.draw_contents(p,w,h-bar,true)?;
        }
        self.navigation.measure(p);
        let layout=self.bar_layout();
        if bar>0. { self.navigation.controls(p,self.history.questions.len(),&layout); }
        if let Some([x,y,width,height])=layout.toggle {
            p.button(x,y,width,height,false);
            p.paragraph(rect(x,y,width,height),toggle_label(self.nav>0.,layout.short[0]),&p.fonts.caption,PAL.text);
        }
        Ok(())
    }

    pub fn click_overlay(&mut self,x:f32,y:f32)->bool {
        let (w,bottom)=(self.navigation.right,self.navigation.bottom);
        if self.navigation.zoom.take().is_some() { return true }
        if bottom-self.header>=BAR+24. && y>=bottom-BAR {
            if (bottom-BAR+8. ..bottom-8.).contains(&y) {
                let layout=self.bar_layout();
                if (w-48. ..w-16.).contains(&x) || layout.fresh.is_some_and(|r|(r[0]..r[0]+r[2]).contains(&x)) { self.manual_tail(); }
                else if layout.inputs.is_some_and(|r|(r[0]..r[0]+r[2]).contains(&x)) && !self.history.questions.is_empty() && !self.close_overlay() {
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
            if (20. ..w-28.).contains(&x) && let Some((i,dy))=inputs.index_at(y)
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
