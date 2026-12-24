use super::*;

// 同一关键词扫描大量历史行时，提前完成大小写转换。命中位置始终保留原文的 UTF-8 边界。
pub(crate) struct Matcher { needle:String,literal:bool }

impl Matcher {
    pub(crate) fn new(query:&str)->Self {
        let needle=query.to_lowercase();
        let literal=needle.chars().all(|c|matches!(c,'\u{4e00}'..='\u{9fff}') || c.is_ascii() && !c.is_ascii_alphabetic());
        Self { needle,literal }
    }

    pub(crate) fn first(&self,text:&str)->Option<(usize,usize)> {
        let needle=self.needle.as_str();
        let first=*needle.as_bytes().first()?;
        if self.literal {
            let start=text.find(needle)?;
            return Some((start,start+needle.len()))
        }
        let mut cursor=0;
        'candidate: while cursor<text.len() {
            // 先跳过不可能命中的 ASCII 前缀。非 ASCII 的大小写映射仍按原字符逐个核对。
            if text.as_bytes()[cursor].is_ascii() {
                cursor+=text.as_bytes()[cursor..].iter().position(|b|!b.is_ascii() || b.eq_ignore_ascii_case(&first))?;
            }
            let start=cursor;
            let head=text[start..].chars().next()?;
            cursor+=head.len_utf8();
            if first.is_ascii() && matches!(head,'\u{4e00}'..='\u{9fff}') { continue }
            let mut rest=needle;
            for (i,ch) in text[start..].char_indices() {
                let mut buf=[0;4];
                for c in ch.to_lowercase() {
                    let Some(next)=rest.strip_prefix(&*c.encode_utf8(&mut buf)) else { continue 'candidate };
                    rest=next;
                }
                if rest.is_empty() { return Some((start,start+i+ch.len_utf8())) }
            }
        }
        None
    }
}

pub(crate) fn occurrences<'a>(text:&'a str,query:&str)->impl Iterator<Item=(usize,usize)>+'a {
    let matcher=Matcher::new(query);
    let mut offset=0;
    std::iter::from_fn(move ||{
        let (start,end)=matcher.first(&text[offset..])?;
        let hit=(offset+start,offset+end);
        offset+=end;
        Some(hit)
    })
}

impl Reader {
    pub fn select_all(&mut self) {
        self.clear_search();
        if let Some(last)=self.order.len().checked_sub(1) {
            self.select=Some(((0,0),(last,self.text(last).encode_utf16().count() as u32)));
        }
    }

    pub(super) fn whole_line(&mut self,i:usize) {
        let (mut a,mut b)=(i,i);
        while a>0 && self.row(a).continued { a-=1; }
        while b+1<self.order.len() && self.row(b+1).continued { b+=1; }
        self.select=Some(((a,0),(b,self.text(b).encode_utf16().count() as u32)));
    }

    pub fn multi_click(&mut self,x:f32,y:f32) {
        if x<self.nav || !(self.header..self.header+self.height).contains(&y) { return }
        let Some((i,col))=self.hit(x,y) else { return };
        self.clear_search();
        self.double=Some((std::time::Instant::now(),x,y));
        let mut pos=0;
        let mut group=None;
        let mut start=0;
        for c in self.text(i).chars() {
            let class=if c.is_alphanumeric() || c=='_' { 1 } else if c.is_whitespace() { 2 } else { 3 };
            if group!=Some(class) || class==3 {
                if pos>col { break }
                start=pos;
                group=Some(class);
            }
            pos+=c.len_utf16() as u32;
        }
        self.select=Some(((i,start),(i,pos)));
    }

    pub fn auto_drag(&mut self,x:f32,y:f32)->bool {
        let edge=y.clamp(self.header,self.header+self.height-1.);
        if edge==y || self.select.is_none() { return false }
        self.scroll((y-edge).clamp(-56.,56.));
        self.drag(x,edge);
        true
    }

    // 未测量的行用正文行高估算，已排版的行按实际像素累计。
    pub(super) fn bar(&self)->(f32,f32,f32) {
        let estimate=(self.font_size+12.).max(24.);
        let mut total=self.order.len() as f32*estimate;
        if let Some(i)=self.order.len().checked_sub(1) {
            total+=self.work_tail(i,self.cache.get(&i).map_or(estimate,|line|line.height));
        }
        let mut before=self.first as f32*estimate+self.offset;
        for (&i,line) in &self.cache {
            total+=line.height-estimate;
            if i<self.first { before+=line.height-estimate; }
        }
        let span=(total-self.height).max(1.);
        let size=(self.height*self.height/total.max(1.)).max(24.).min(self.height);
        (self.header+(self.height-size)*(before/span).clamp(0.,1.),size,span)
    }

    pub fn in_view(&self,y:f32)->bool { (self.header..self.header+self.height).contains(&y) }

    pub fn begin_seek(&mut self,y:f32) {
        if self.order.is_empty() { return }
        let (top,h,_)=self.bar();
        self.grab=if (top..top+h).contains(&y) { y-top } else { h/2. };
        self.seek(y);
    }

    pub fn seek(&mut self,y:f32) {
        if self.order.is_empty() { return }
        let (_,h,span)=self.bar();
        let f=((y-self.header-self.grab)/(self.height-h).max(1.)).clamp(0.,1.);
        if f>=1. { self.manual_tail(); return }
        let mut left=f*span;
        let estimate=(self.font_size+12.).max(24.);
        let mut row=(left/estimate) as usize;
        let mut measured=self.cache.iter().map(|(&i,l)|(i,l.height)).collect::<Vec<_>>();
        measured.sort_unstable_by_key(|v|v.0);
        for (i,height) in measured {
            if row<i { break }
            if left<i as f32*estimate+height { row=i; break }
            left-=height-estimate;
            row=(left/estimate) as usize;
        }
        self.jump_visible(row.min(self.order.len().saturating_sub(1)));
        self.anchor=Some(Anchor::Scroll);
        self.offset=(left-row as f32*estimate).max(0.);
    }

    pub(super) fn code_start(&self,mut i:usize)->usize {
        while i>0 && self.row(i).number!=Some(1) && matches!(self.row(i-1).kind,Kind::Code|Kind::Add|Kind::Remove) { i-=1; }
        i
    }

    pub fn pan_code(&mut self,y:f32,delta:f32)->bool {
        let Some((row,_))=self.index_at(y) else { return false };
        if !matches!(self.row(row).kind,Kind::Code|Kind::Add|Kind::Remove) { return false }
        let block=self.code_start(row);
        let mut end=row+1;
        while end<self.order.len() && self.row(end).number!=Some(1) && matches!(self.row(end).kind,Kind::Code|Kind::Add|Kind::Remove) { end+=1; }
        let cells=self.cache.iter().filter(|(i,_)|(block..end).contains(*i)).map(|(_,line)|line);
        let max=cells.clone().map(|l|l.overflow).fold(0.,f32::max);
        let pan=self.code_pan.entry(block).or_default();
        *pan=(*pan+delta).clamp(0.,max);
        for line in cells { line.pan.set(*pan); }
        true
    }

    pub(super) fn sticky(&self)->Option<usize> {
        let &(mut i,top)=self.visible.first()?;
        if self.block_at(i) && top<0. { return Some(i) }
        if !matches!(self.row(i).kind,Kind::Code|Kind::Add|Kind::Remove) { return None }
        while i>0 && matches!(self.row(i).kind,Kind::Code|Kind::Add|Kind::Remove) { i-=1; }
        self.block_at(i).then_some(i)
    }
}

#[test]
fn matching_preserves_unicode_offsets() {
    assert_eq!(occurrences("中ÉaéA","éA").collect::<Vec<_>>(),[(3,6),(6,9)]);
    assert_eq!(occurrences("ab x ab ","AB ").count(),2);
    assert_eq!(occurrences("Key KEY","key").collect::<Vec<_>>(),[(0,5),(6,9)]);
    assert_eq!(occurrences("甲123乙123","123").collect::<Vec<_>>(),[(3,6),(9,12)]);
    assert_eq!(occurrences("a中中b中中","中中").collect::<Vec<_>>(),[(1,7),(8,14)]);
}
