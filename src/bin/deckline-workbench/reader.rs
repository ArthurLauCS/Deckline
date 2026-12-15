//! 视口锚定在首行和行内偏移。只有经过视口的行才调用 DirectWrite，翻页不遍历历史。
use crate::{history::{History, Kind, Row}, style::*};
use crate::history::operation::{Operation,State};
use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::{Direct2D::*, DirectWrite::*};
use windows::core::{BOOL, Result};
use std::sync::Arc;
mod navigation;
mod batches;
use batches::{Batch,BATCH};
pub(crate) mod links;
use navigation::Navigation;

type Position = (usize, u32);

// 只收起与可见文件名重复的本地链接。保留行号，不加载链接，也不改变复制或交接原文。
fn file_reference(text:&mut [u16])->Option<usize> {
    let end=1+text[1..].iter().position(|&c|c==b']' as u16 || c==b'[' as u16)?;
    if end<2 || text[end]!=b']' as u16 { return None }
    let url=text.get(end+2..)?;
    if text[end+1]!=b'(' as u16 || !url.iter().copied().take(8).eq("file:///".encode_utf16()) { return None }
    let close=url.iter().position(|&c|c==b')' as u16)?;
    let dest=String::from_utf16(&url[..close]).ok()?;
    let (path,anchor)=dest.split_at(dest.find('#').unwrap_or(dest.len()));
    if !anchor.is_empty() && !anchor.strip_prefix("#L").is_some_and(|s|!s.is_empty() && s.bytes().all(|c|c.is_ascii_digit())) { return None }
    let label=String::from_utf16(&text[1..end]).ok()?;
    if !path.as_bytes().get(8)?.is_ascii_alphabetic() || path.get(9..11)!=Some(":/") ||
        !path.strip_suffix(&label)?.ends_with('/') || !valid_reference(path) { return None }
    let stop=end+2+close;
    text[0]=0x2060;
    text[end..stop-anchor.len()].fill(0x2060);
    text[stop]=0x2060;
    Some(stop+1)
}

fn valid_reference(path:&str)->bool {
    !path.chars().any(|c|c.is_control() || matches!(c,'"'|'('| '<'|'>'|'?'|'\\'|'`'|'|'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

// 只排版已经配对的行内标记。保留相同的 UTF-16 长度，搜到的原文、选区和复制仍使用源位置。
#[test]
fn bold_with_inline_code_preserves_source_offsets() {
    let src="**加粗 `code` 结尾**";
    let mut wide=src.encode_utf16().collect::<Vec<_>>();
    let spans=inline(&mut wide);
    assert_eq!(excerpt(src),"加粗 code 结尾");
    assert_eq!(wide.len(),src.encode_utf16().count());
    assert!(spans.iter().any(|(r,code)|*code && r.length==4));
}

fn inline(text:&mut [u16]) -> Vec<(DWRITE_TEXT_RANGE,bool)> {
    let mut ranges=Vec::new();
    let mut at=0;
    while at<text.len() {
        if text[at]==91 && (at==0 || !matches!(text[at-1],33|92)) && let Some(len)=file_reference(&mut text[at..]) {
            ranges.push((DWRITE_TEXT_RANGE { startPosition:at as u32,length:len as u32 },false));
            at+=len;
            continue
        }
        let code=text[at]==96;
        let size=if code { 1 } else if text[at..].starts_with(&[42,42]) { 2 } else { at+=1; continue };
        if at>0 && text[at-1]==92 { at+=size; continue }
        let begin=at+size;
        let Some(length)=text[begin..].windows(size).enumerate()
            .find_map(|(n,s)|(s==&text[at..begin] && text[begin+n-1]!=92).then_some(n)) else { at+=size; continue };
        let end=begin+length;
        if length>0 && text[end-1]!=92 {
            text[at..begin].fill(0x2060);
            text[end..end+size].fill(0x2060);
            ranges.push((DWRITE_TEXT_RANGE { startPosition:begin as u32,length:length as u32 },code));
            if !code {
                for (mut range,mono) in inline(&mut text[begin..end]) {
                    range.startPosition+=begin as u32;
                    ranges.push((range,mono));
                }
            }
        }
        at=end+size;
    }
    ranges
}

// 交接卡片沿用正文的行内标记规则。只处理短摘录，输入框保留未经排版的原文。
pub(crate) fn excerpt(text:&str)->String {
    let prefix=text.trim().chars().take(320).collect::<String>();
    let mut result=String::new();
    for line in prefix.lines().map(str::trim).filter(|s|!s.is_empty()).take(4) {
        let mut wide=line.encode_utf16().collect::<Vec<_>>();
        inline(&mut wide);
        if !result.is_empty() { result.push('\n'); }
        result.push_str(&String::from_utf16_lossy(&wide).replace('\u{2060}',""));
    }
    result
}

#[derive(Clone,Copy)]
enum Anchor {
    Tail,
    Text(Position,f32),
}

#[derive(Default)]
struct Search {
    scanned:usize,
    query: String,
    next: usize,
    rows:Vec<(usize,usize)>,
    total:usize,
    current:usize,
    reverse: bool,
}

struct Cell {
    links:Vec<links::Link>,
    emphasis:Vec<(DWRITE_TEXT_RANGE,bool)>,
    layout: IDWriteTextLayout,
    start: u32,
    len: u32,
}

struct Line {
    quote:bool,
    number: Option<IDWriteTextLayout>,
    gutter: f32,
    cells: Vec<Cell>,
    height: f32,
    pad: f32,
}

// 绘制、换行与鼠标命中共用同一组边距。
const TOOL_INSET:f32=12.;
const TOOL_GAP:f32=5.;
const TOOL_BUTTON_Y:f32=9.;

impl Line {
    // 取实际换行后的字形纵坐标，表格各列的行高可能不同。
    fn glyph_center(&self, pos: u32) -> f32 {
        let cell = self.cells.iter().rev().find(|c| pos >= c.start).unwrap_or(&self.cells[0]);
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        let (mut x,mut y) = (0.,0.);
        let col = (pos-cell.start).min(cell.len.saturating_sub(1));
        if unsafe { cell.layout.HitTestTextPosition(col,false,&mut x,&mut y,&mut hit) }.is_err() { return self.height/2. }
        self.pad + hit.top + hit.height/2.
    }

    fn new(kind: Kind, text: &str, fonts: &Fonts, width: f32, number: Option<u32>) -> Result<Self> {
        use Kind::*;
        let (format, pad) = match kind {
            Code | Add | Remove | Output => (&fonts.mono, 2.),
            Label => (&fonts.small, 4.),
            Heading => (&fonts.bold, 7.),
            Markdown(1) => (&fonts.title, 10.),
            Markdown(2) => (&fonts.subtitle, 8.),
            Markdown(_) => (&fonts.bold, 6.),
            Progress | Answer => (&fonts.bold, 7.),
            Tool => (&fonts.bold, 10.),
            User | Choice(..) => (&fonts.body, 6.),
            Table => (&fonts.body, 5.),
            Text => (&fonts.body, 3.),
        };
        let quote=kind==Text && text.trim_start().starts_with("> ");
        let gutter = if number.is_some() { 46. } else { 0. };
        let number = number.map(|n| unsafe {
            let text=n.to_string().encode_utf16().collect::<Vec<_>>();
            let layout=fonts.dw.CreateTextLayout(&text,&fonts.small,gutter-7.,23.)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok::<_,windows::core::Error>(layout)
        }).transpose()?;
        let mut cells = Vec::new();
        let columns = if kind == Table { text.matches('|').count() + 1 } else { 1 };
        let mut height = 21_f32;
        let mut start = 0;
        for part in text.splitn(columns, '|') {
            let mut wide: Vec<_> = part.encode_utf16().collect();
            if quote { wide[text[..text.find('>').unwrap()].encode_utf16().count()]=0x2060; }
            let spans=if matches!(kind,Text|Table|Markdown(_)) && (part.contains("**") || part.contains('`') || part.contains("](file:///")) { inline(&mut wide) } else { Vec::new() };
            let links=if matches!(kind,Text|Table|Markdown(_)|Code|Output|Add|Remove|Answer|User) {
                links::parse(part,&mut wide,matches!(kind,Text|Table|Markdown(_)))
            } else { Vec::new() };
            let len = wide.len() as u32;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe {
                let layout = fonts.dw.CreateTextLayout(&wide, format, (width / columns as f32 - 24.-gutter).max(1.), 1_000_000.)?;
                if kind==Tool {
                    // 只压缩工具摘要，命令原文、审批和展开后的输出始终保留。
                    layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    let trim=DWRITE_TRIMMING { granularity:DWRITE_TRIMMING_GRANULARITY_CHARACTER,..Default::default() };
                    layout.SetTrimming(&trim,&fonts.dw.CreateEllipsisTrimmingSign(format)?)?;
                } else { layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?; }
                for &(range,code) in &spans {
                    if code {
                        layout.SetFontFamilyName(fonts.mono_face,range)?;
                        if let Ok(collection)=fonts.mono.GetFontCollection() { layout.SetFontCollection(&collection,range)?; }
                        layout.SetFontSize(fonts.mono.GetFontSize(),range)?;
                    }
                    else { layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD,range)?; }
                }
                for link in &links { layout.SetUnderline(true,link.range())?; }
                layout.GetMetrics(&mut metrics)?;
                height = height.max(metrics.height);
                cells.push(Cell { layout, start, len,emphasis:spans,links });
            }
            start += len + 1;
        }
        Ok(Self { cells, height: height.ceil() + pad * 2., pad,gutter,number,quote })
    }

    fn hit(&self, width: f32, x: f32, y: f32) -> u32 {
        let w = width / self.cells.len() as f32;
        let n = ((x / w) as usize).min(self.cells.len() - 1);
        let cell = &self.cells[n];
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        let (mut tail, mut inside) = (BOOL::default(), BOOL::default());
        unsafe { let _ = cell.layout.HitTestPoint(x - w * n as f32 - 12.-self.gutter, y - self.pad, &mut tail, &mut inside, &mut hit); }
        cell.start + (hit.textPosition + if tail.as_bool() { hit.length } else { 0 }).min(cell.len)
    }

    fn draw(&self, p: &Paint, x: f32, y: f32, width: f32, row: &Row, selected: (u32, u32), expanded: bool,table_head:bool) {
        use Kind::*;
        let (fg, bg) = match row.kind {
            User => (PAL.text, PAL.surface),
            Choice(_,true) => (PAL.link,PAL.surface),
            Choice(_,false) => (PAL.text,PAL.surface),
            Heading | Markdown(_) | Answer => (PAL.text, PAL.bg),
            Progress => (PAL.muted, PAL.bg),
            Tool => match row.state {
                State::Failed => (PAL.neg,PAL.minus),
                State::Declined | State::Stopped => (PAL.neg,PAL.surface),
                State::Running => (PAL.link,PAL.surface),
                State::Passed => (PAL.pos,PAL.surface),
                State::Unknown => (PAL.muted,PAL.surface),
            },
            Label => (PAL.muted, PAL.surface),
            Table if table_head => (PAL.link, PAL.surface),
            Table => (PAL.text, PAL.bg),
            Code => (PAL.text, PAL.code),
            Output => (PAL.muted, PAL.output),
            Add => (PAL.pos, PAL.plus),
            Remove => (PAL.neg, PAL.minus),
            Text if self.quote => (PAL.muted,PAL.panel),
            Text => (PAL.text, PAL.bg),
        };
        let h = self.height;
        let w = width / self.cells.len() as f32;
        if row.kind==Tool {
            p.round(x,y+TOOL_GAP,width,h-2.*TOOL_GAP,6.,bg);
        } else if matches!(row.kind,Label|Choice(..)) {
            p.round(x,y+1.,width,h-2.,6.,bg);
        } else if bg != PAL.bg && !matches!(row.kind,User|Code) { p.fill(x,y,width,h,bg); }
        match row.kind {
            Markdown(1|2)=>p.fill(x+12.,y+h-3.,width-24.,1.,PAL.line),
            Text if self.quote=>p.fill(x,y,3.,h,PAL.link),
            Choice(_,selected) => {
                if selected { p.round(x,y+6.,3.,h-12.,1.5,PAL.link); }
            }
            Tool => {
                p.round(x,y+TOOL_GAP+4.,3.,h-2.*TOOL_GAP-8.,1.5,fg);
                for (dx,label) in [(100.,0),(52.,if expanded { 2 } else { 1 })] {
                    p.round(x+width-dx,y+TOOL_BUTTON_Y,43.,24.,5.,PAL.panel);
                    p.layout(x+width-dx,y+TOOL_BUTTON_Y,&p.fonts.tools[label],PAL.text);
                }
            }
            Code | Add | Remove => {
                if matches!(row.kind,Add|Remove) { p.fill(x,y,3.,h,fg); }
                if let Some(layout) = &self.number {
                    p.fill(x+self.gutter,y,1.,h,PAL.line);
                    p.layout(x+6.,y+self.pad,layout,PAL.muted);
                }
            }
            Table => {
                p.fill(x,y,width,1.,PAL.line);
                p.fill(x,y+h-1.,width,1.,PAL.line);
                p.fill(x+width-1.,y,1.,h,PAL.line);
            }
            Answer | Progress => p.fill(x,y,width,1.,PAL.line),
            _ => {}
        }
        for (n, cell) in self.cells.iter().enumerate() {
            let left = x + w * n as f32;
            if row.kind == Table { p.fill(left, y, 1., h, PAL.line); }
            let (tx, ty) = (left + 12.+self.gutter, y + self.pad);
            let backdrop=|range:DWRITE_TEXT_RANGE,[tone,edge,ink]:[u32;3]| {
                let mut hits=[DWRITE_HIT_TEST_METRICS::default();16];
                let mut count=0;
                let mut draw=|hits:&mut [DWRITE_HIT_TEST_METRICS]|unsafe {
                    cell.layout.HitTestTextRange(range.startPosition,range.length,tx,ty,Some(hits),&mut count)
                };
                let mut extra;
                let boxes=if draw(&mut hits).is_ok() { &hits[..count as usize] } else if count>0 {
                    extra=vec![DWRITE_HIT_TEST_METRICS::default();count as usize];
                    if unsafe { cell.layout.HitTestTextRange(range.startPosition,range.length,tx,ty,Some(&mut extra),&mut count) }.is_err() { return }
                    &extra[..]
                } else { return };
                for b in boxes {
                    if b.width<=0. { continue }
                    p.round(b.left-2.,b.top,b.width+4.,b.height,4.,edge);
                    p.round(b.left-1.,b.top+1.,b.width+2.,b.height-2.,3.,tone);
                }
                unsafe {
                    if let Ok(brush)=p.gfx.dc.CreateSolidColorBrush(&color(ink),None) {
                        let _=cell.layout.SetDrawingEffect(&brush,range);
                    }
                }
            };
            for &(range,code) in &cell.emphasis {
                if code { backdrop(range,PAL.inline); }
            }
            for link in &cell.links {
                if matches!(link.target,links::Target::File {..}) { backdrop(link.range(),PAL.path); }
            }
            let from = selected.0.saturating_sub(cell.start);
            let end = selected.1.saturating_sub(cell.start).min(cell.len);
            if end > from {
                let mut count = 0;
                unsafe {
                    let _ = cell.layout.HitTestTextRange(from, end-from, tx, ty, None, &mut count);
                    let mut hits = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
                    if cell.layout.HitTestTextRange(from, end-from, tx, ty, Some(&mut hits), &mut count).is_ok() {
                        for b in hits { p.fill(b.left, b.top, b.width, b.height, PAL.select); }
                    }
                }
            }
            if !cell.links.is_empty() && let Ok(brush)=unsafe { p.gfx.dc.CreateSolidColorBrush(&color(PAL.link),None) } {
                for link in &cell.links { if matches!(link.target,links::Target::File {..}) { continue } unsafe { let _=cell.layout.SetDrawingEffect(&brush,link.range()); } }
            }
            p.layout(tx, ty, &cell.layout, fg);
        }
    }
}

pub struct Reader {
    pub history: History,
    pub scroll_hot:bool,
    pub(super) patches:std::collections::BTreeMap<usize,String>,
    pub(super) receipts:std::collections::BTreeMap<usize,(usize,usize)>,
    // (消息行号, 0 表示本行，正数表示展开的详情行号 + 1)
    order: Vec<(usize, usize)>,
    batches:std::collections::BTreeMap<usize,Batch>,
    expanded: HashSet<usize>,
    cache: HashMap<usize, Line>,
    nav_labels: HashMap<usize,(IDWriteTextLayout,IDWriteTextLayout)>,
    first: usize,
    offset: f32,
    pub nav_top: usize,
    nav_active:Option<usize>,
    pub nav: f32,
    pub nav_preference:Option<i32>,
    pub fresh:bool,
    width: f32,
    font_size:f32,
    height: f32,
    end: bool,
    visible: Vec<(usize, f32)>,
    select: Option<(Position, Position)>,
    pub requested: Option<usize>,
    pub copying: bool,
    pub refresh: HashSet<usize>,
    search: Option<Search>,
    results:Option<Search>,
    centered: bool,
    // 连续拖动窗口时始终用同一个字定位，避免每次换行都往前挪一截。
    anchor:Option<Anchor>,
    navigation:Navigation,
}

impl Reader {
    pub fn reading_question(&self) -> Option<usize> {
        if self.following() { return None }
        let row = self.order.get(self.first)?.0;
        self.history.questions.partition_point(|(index,_)| *index<=row).checked_sub(1)
    }

    #[cfg(test)]
    pub fn trial(&mut self, prompt: &str) {
        self.begin(prompt,"本地回放    /    示例回复");
    }

    #[cfg(test)]
    pub fn begin(&mut self, prompt: &str, label: &str) {
        self.begin_with_images(prompt,label,Vec::new());
    }

    pub fn begin_with_images(&mut self,prompt:&str,label:&str,images:Vec<Arc<str>>) {
        let start = self.history.rows.len();
        self.invalidate_tail();
        self.history.begin_with_images(prompt,label,images);
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        self.select = None;
        self.tail();
        self.nav_top = self.history.questions.len().saturating_sub(self.nav_count());
    }

    pub fn received(&mut self,task:Option<&str>,agent:&str,answers:&[(String,String)],follow:bool) {
        let start=self.history.rows.len();
        self.invalidate_tail();
        self.history.received(task,agent,answers);
        self.include_rows(start,follow);
    }

    pub fn turn_info(&mut self,text:&str,follow:bool) {
        let start=self.history.rows.len();
        self.history.line(Kind::Label,text);
        self.include_rows(start,follow);
    }

    // 只保留当前打开的阅读器内最近 12 MiB 的逐轮差异，不从工作区推测谁改了哪些行。
    pub fn keep_patch(&mut self,diff:&str) {
        if diff.is_empty() || self.history.rows.is_empty() { return }
        let mut size=self.patches.values().map(String::len).sum::<usize>()+diff.len();
        while size>12*1024*1024 {
            let Some((_,old))=self.patches.pop_first() else { return };
            size-=old.len();
        }
        self.patches.insert(self.history.rows.len()-1,diff.into());
    }

    pub fn receipt_at(&self,x:f32,y:f32)->Option<(usize,usize)> {
        if x<self.nav || x>=self.nav+self.width { return None }
        let (i,dy)=self.index_at(y)?;
        let (row,detail)=self.order[i];
        if detail!=0 || dy>=self.cache.get(&i)?.height { return None }
        self.receipts.get(&row).copied()
    }

    pub fn patch_at(&self,x:f32,y:f32)->Option<usize> {
        if !(self.nav+self.width-66. ..self.nav+self.width+20.).contains(&x) { return None }
        let (i,dy)=self.index_at(y)?;
        let (row,detail)=self.order[i];
        (detail==0 && dy<self.cache.get(&i)?.height && self.patches.contains_key(&row)).then_some(row)
    }

    pub fn generated_image(&mut self,data:&str,follow:bool) {
        let start=self.history.rows.len();
        self.invalidate_tail();
        self.history.generated_image(data);
        self.include_rows(start,follow);
    }

    fn include_rows(&mut self,start:usize,follow:bool) {
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        if follow && !self.searching() && self.select.is_none() { self.end=true; }
        if !follow { self.fresh=true; }
    }

    pub fn following(&self) -> bool {
        if self.navigation.located || self.navigation.inputs.is_some() || self.navigation.zoom.is_some() || self.centered || self.select.is_some() || self.searching() { return false }
        if self.end { return true }
        if matches!(self.anchor,Some(Anchor::Text(..))) { return false }
        let Some(&(i,y)) = self.visible.last() else { return false };
        i+1 == self.order.len() && self.cache.get(&i).is_some_and(|line| y+line.height <= self.height+0.5)
    }

    pub fn append(&mut self, chunk: &str, follow: bool) -> bool {
        let start = self.history.rows.len();
        let visible = self.visible.last().is_some_and(|(i,_)| *i+1==self.order.len());
        self.invalidate_tail();
        self.history.append(chunk);
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        if follow && !self.searching() { self.end = true; }
        let first_unseen=!follow && !self.fresh;
        if !follow { self.fresh=true; }
        visible || follow || first_unseen
    }

    fn invalidate_tail(&mut self) {
        let tail = self.order.partition_point(|&(n,_)|n+1<self.history.rows.len());
        self.invalidate(tail);
    }

    fn invalidate(&mut self, i: usize) {
        self.cache.remove(&i);
        self.results=None;
        if let Some(s)=&mut self.search && s.next>i {
            s.rows.truncate(s.rows.partition_point(|&(row,_)|row<i));
            s.total=s.rows.last().map_or(0,|v|v.1);
            s.next=i;
            s.scanned=0;
        }
    }

    pub fn operation(&mut self, op: Operation, follow: bool) {
        if !follow { self.fresh=true; }
        self.invalidate_tail();
        let start = self.history.rows.len();
        if op.agent.is_some() {
            for &(r,..) in self.history.agents.values() {
                if self.expanded.contains(&r) { self.refresh.insert(r); }
            }
        }
        let row = self.history.operation(op);
        if self.expanded.contains(&row) { self.refresh.insert(row); }
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        self.invalidate(self.order.partition_point(|&(n,_)|n<row));
        self.group_tools(row);
        if follow && !self.searching() && self.select.is_none() { self.end=true; }
    }

    pub fn finish(&mut self, stopped: bool) {
        self.invalidate_tail();
        for row in self.history.finish(stopped) {
            self.group_tools(row);
        }
    }

    pub fn new(history: History) -> Self {
        let order = (0..history.rows.len()).map(|i| (i,0)).collect();
        let mut reader=Self { history, scroll_hot:false, order, batches:Default::default(), expanded: HashSet::new(), cache: HashMap::new(), nav_labels: HashMap::new(), first: 0, offset: 0., nav_top: 0, nav: 0.,nav_preference:None,fresh:false,
            width: 0., font_size:0., height: 0., end: false, visible: Vec::new(), select: None, requested: None, copying:false, refresh:HashSet::new(), search: None, results:None, centered: false, anchor:None,nav_active:None,navigation:Navigation::default(),patches:Default::default(),receipts:Default::default() };
        if !reader.history.tools.is_empty() { reader.rebuild_tools(0,reader.history.rows.len(),false); }
        reader
    }

    pub fn jump(&mut self, n: usize) {
        self.jump_visible(self.order.partition_point(|&(row,_)|row<n));
    }

    fn jump_visible(&mut self,n:usize) {
        self.close_overlay();
        self.clear_search();
        self.first = n.min(self.order.len()-1);
        self.offset = 0.;
        self.end = false;
    }

    pub fn step_question(&mut self,next:bool) {
        let count=self.history.questions.len();
        if count==0 { return }
        let at=self.order.get(self.first).map_or(0,|p|p.0);
        let index=if next {
            let i=self.history.questions.partition_point(|(r,_)|*r<=at);
            if i==count { self.tail(); self.nav_top=count.saturating_sub(self.nav_count()); return }
            i
        } else {
            self.history.questions.partition_point(|(r,_)|*r<at).saturating_sub(1)
        };
        self.locate(index);
    }

    fn block_at(&self,i:usize)->bool {
        self.order.get(i).is_some_and(|&(_,inner)|inner==0) && self.row(i).kind==Kind::Label &&
            i+1<self.order.len() && self.row(i+1).number==Some(1) && matches!(self.row(i+1).kind,Kind::Code|Kind::Add|Kind::Remove)
    }

    fn block_text(&mut self,header:usize)->Option<String> {
        if !self.block_at(header) { return None }
        let mut data=String::new();
        for i in header+1..self.order.len() {
            let row=self.row(i);
            if !matches!(row.kind,Kind::Code|Kind::Add|Kind::Remove) { break }
            if i!=header+1 && !row.continued { data.push_str("\r\n"); }
            data.push_str(self.text(i).trim_end_matches('\r'));
        }
        Some(data)
    }

    pub fn code_at(&mut self,x:f32,y:f32)->Option<String> {
        let (i,dy)=self.index_at(y)?;
        if !(self.width-74. ..self.width-6.).contains(&(x-self.nav-20.)) || !(3. ..27.).contains(&dy)
            || dy>=self.cache.get(&i)?.height { return None }
        self.block_text(i)
    }

    fn clear_search(&mut self) {
        self.navigation.located=false;
        self.anchor=None;
        self.search = None;
        self.results=None;
        self.centered = false;
    }

    pub fn tail(&mut self) { self.close_overlay(); self.clear_search(); self.select = None; self.end = true; self.fresh=false; self.nav_active=None; }

    pub fn scroll(&mut self, dy: f32) {
        if let Some(inputs)=&mut self.navigation.inputs { inputs.scroll(dy); return }
        if self.navigation.zoom.is_some() { return }
        self.anchor=None;
        self.navigation.located=false;
        self.centered=false;
        self.search=None;
        self.offset += dy;
        self.end = false;
    }

    pub fn seek(&mut self, y: f32) {
        let f = ((y-HEADER-12.) / (self.height - 24.).max(1.)).clamp(0.,1.);
        if f == 1. { self.tail() } else { self.jump_visible((f * self.order.len() as f32) as usize); }
    }

    fn row(&self, i: usize) -> &Row {
        let (index, inner) = self.order[i];
        if inner==BATCH { return &self.batches[&index].label }
        let r = &self.history.rows[index];
        if inner == 0 { r } else { &r.details.as_ref().unwrap()[inner-1] }
    }

    fn text(&mut self, i: usize) -> &str {
        let (n, inner) = self.order[i];
        if inner == 0 { self.history.text(n) } else { &self.row(i).text }
    }

    fn measure(&mut self, i: usize, fonts: &Fonts) -> Result<f32> {
        if let Some(line) = self.cache.get(&i) { return Ok(line.height) }
        let row = self.row(i);
        let w = if self.order[i].1==BATCH { self.width-72.-2.*TOOL_INSET } else if row.kind == Kind::Tool { self.width-104.-2.*TOOL_INSET } else if self.block_at(i) { self.width-78. } else { self.width };
        let (kind,number)=(row.kind,row.number);
        let mut line = Line::new(kind,self.text(i),fonts,w,number)?;
        if self.order[i].1==BATCH { line.height=36.; }
        if kind==Kind::Code && number==Some(1) { line.pad+=6.; line.height+=6.; }
        if kind==Kind::Code && (i+1==self.order.len() || self.row(i+1).kind!=Kind::Code) { line.height+=6.; }
        if self.image_row(i).is_some() { line.height+=navigation::PREVIEW; }
        let height = line.height;
        self.cache.insert(i, line);
        Ok(height)
    }

    fn layout(&mut self, fonts: &Fonts) -> Result<()> {
        let last = self.order.len()-1;
        if self.centered && let Some(((a,start),(b,end))) = self.select {
            self.measure(a,fonts)?;
            let top = self.cache[&a].glyph_center(start);
            let mut bottom = 0.;
            for i in a..b {
                bottom += self.measure(i,fonts)?;
                if bottom > top+self.height { break }
            }
            self.measure(b,fonts)?;
            bottom += self.cache[&b].glyph_center(end.saturating_sub(1));
            self.first = a;
            self.offset = (if bottom-top > self.height { top } else { (top+bottom)/2. }) - self.height/2.;
        }
        if self.end {
            self.first = last;
            self.offset = self.measure(last, fonts)? - self.height;
            self.end = false;
        }
        while self.offset < 0. && self.first > 0 {
            self.first -= 1;
            self.offset += self.measure(self.first, fonts)?;
        }
        if !self.centered { self.offset = self.offset.max(0.); }
        while self.first < last {
            let h = self.measure(self.first, fonts)?;
            if self.offset < h { break }
            self.offset -= h;
            self.first += 1;
        }
        self.visible.clear();
        let mut y = -self.offset;
        for i in self.first..=last {
            self.visible.push((i, y));
            y += self.measure(i, fonts)?;
            if y >= self.height { break }
        }
        // 到底后从最后一行向上补满，不给末尾留一页空白。
        if !self.centered && !self.navigation.located && y < self.height && (self.first > 0 || self.offset > 0.) {
            let missing = self.height-y;
            self.offset -= missing;
            let mut shift = missing;
            let mut extra = Vec::new();
            while self.offset < 0. && self.first > 0 {
                self.first -= 1;
                self.offset += self.measure(self.first, fonts)?;
                extra.push((self.first, -self.offset));
            }
            shift += self.offset.min(0.);
            for (_,y) in &mut self.visible { *y += shift; }
            for (_,y) in &mut extra { *y += self.offset.min(0.); }
            self.offset = self.offset.max(0.);
            extra.reverse();
            extra.append(&mut self.visible);
            self.visible = extra;
        }
        if self.cache.len() > self.visible.len()+64 {
            let lo = self.first.saturating_sub(16);
            let hi = self.first+self.visible.len()+16;
            self.cache.retain(|i,_| (lo..hi).contains(i));
        }
        Ok(())
    }

    fn nav_count(&self) -> usize { ((self.height-44.)/36.) as usize }

    pub fn nav_scroll(&mut self, delta: isize) {
        if let Some(inputs)=&mut self.navigation.inputs { inputs.scroll(delta as f32*26.); return }
        if self.navigation.zoom.is_some() { return }
        let max = self.history.questions.len().saturating_sub(self.nav_count());
        self.nav_top = self.nav_top.saturating_add_signed(delta).min(max);
    }

    pub fn nav_width(&self,w:f32) -> f32 {
        if self.history.questions.is_empty() || w<404. { return 0. }
        let preferred=self.nav_preference.map_or(if w>=850. { NAV } else { 0. },|n|n as f32);
        if preferred<=0. { 0. } else { preferred.min(Self::max_nav(w)) }
    }

    pub fn max_nav(w:f32)->f32 { (w-292.).clamp(160.,640.) }

    pub fn divider(&self,x:f32,y:f32)->bool {
        self.nav>0. && !self.overlay_open() && (x-self.nav).abs()<=5. && (HEADER..HEADER+self.height).contains(&y)
    }

    pub fn draw(&mut self, p: &Paint, w: f32, h: f32) -> Result<()> {
        let nav=self.nav_width(w);
        if self.nav!=nav { self.nav_labels.clear(); }
        self.nav=nav;
        self.draw_conversation(p,w,h)
    }

    // 待办和计划单独显示，沿用正文的可视区排版，不画提问索引。
    pub fn draw_rows(&mut self, p: &Paint, w: f32, h: f32) -> Result<()> {
        self.draw_contents(p,w,h,false)
    }

    // 直接画在回复预留的空行，不把等待提示写进对话、复制内容或搜索索引。
    pub fn waiting(&self,p:&Paint,seconds:f32,animated:bool) {
        if self.navigation.inputs.is_some() || self.navigation.zoom.is_some() { return }
        let Some(&(i,y))=self.visible.last() else { return };
        if i==0 || i+1!=self.order.len() || self.row(i-1).kind!=Kind::Answer || self.row(i).kind!=Kind::Text || !self.row(i).text.is_empty() { return }
        if y<0. || y+26.>self.height { return }
        let left=self.nav+32.;
        for n in 0..3 {
            let phase=if animated { 0.5+0.5*(seconds*5.-n as f32*1.2).cos() } else { 0.65 };
            p.round(left+10.*n as f32,HEADER+y+11.,5.,5.,2.5,blend(PAL.track,PAL.link,phase));
        }
        p.paragraph(rect(left+34.,HEADER+y,self.width-62.,26.),"等待回复",&p.fonts.single,PAL.muted);
    }

    fn draw_contents(&mut self,p:&Paint,w:f32,h:f32,main:bool)->Result<()> {
        let width = (w-self.nav-48.).max(96.);
        let height=(h-FOOT-HEADER).max(1.);
        if self.centered { self.anchor=None; }
        else if self.end { self.anchor=Some(Anchor::Tail); }
        let reflow=width!=self.width || self.font_size!=p.fonts.metrics.body;
        if reflow || height!=self.height {
            if self.anchor.is_none() && !self.centered && (self.first>0 || self.offset>0.) && self.following() {
                self.anchor=Some(Anchor::Tail);
            }
            if !self.centered && self.anchor.is_none() && let Some(line)=self.cache.get(&self.first) {
                // 表格某一列可能已经结束，取最接近视口上沿的字。
                let pos=(0..line.cells.len()).map(|i|line.hit(self.width,(i as f32+0.01)*self.width/line.cells.len() as f32,self.offset+1.))
                    .min_by_key(|&pos|(line.glyph_center(pos)-self.offset).abs() as u32).unwrap_or(0);
                self.anchor=Some(Anchor::Text((self.first,pos),line.glyph_center(pos)-self.offset));
            }
            if reflow {
                self.cache.clear();
                self.nav_labels.clear();
                self.font_size=p.fonts.metrics.body;
            }
            self.width = width;
            if let Some(Anchor::Text((row,pos),y))=self.anchor {
                self.first=row;
                self.measure(row,p.fonts)?;
                self.offset=(self.cache[&row].glyph_center(pos)-y).max(0.);
            } else if matches!(self.anchor,Some(Anchor::Tail)) { self.end=true; }
        }
        self.height=height;
        self.layout(p.fonts)?;
        if self.following() { self.fresh=false; }
        if self.nav > 0. {
            let nav=self.nav;
            p.fill(0.,HEADER,nav,self.height,PAL.panel);
            p.fill(nav-1.,HEADER,1.,self.height,PAL.line);
            p.round(nav-2.,HEADER+self.height*0.5-18.,3.,36.,1.5,PAL.track);
            p.label(12.,HEADER+12.,nav-88.,&format!("我的提问   {}",self.history.questions.len()),&p.fonts.bold,PAL.muted);
            for (x,name) in [(nav-72.,"↑"),(nav-39.,"↓")] {
                p.button(x,HEADER+8.,29.,27.,false);
                p.paragraph(rect(x,HEADER+8.,29.,27.),name,&p.fonts.action,PAL.text);
            }
            let active=if self.results.is_some() && let Some((from,_))=self.select { from.0 }
                else if self.following() { self.order.len()-1 } else { self.first };
            let current = self.history.questions.partition_point(|(n,_)| *n <= self.order[active].0);
            if self.nav_active!=Some(current) {
                self.nav_active=Some(current);
                let i=current.saturating_sub(1);
                if i<self.nav_top || i>=self.nav_top+self.nav_count() { self.nav_top=i.saturating_sub(2); }
            }
            self.nav_scroll(0);
            let visible = self.nav_top..self.nav_top+self.nav_count();
            self.nav_labels.retain(|i,_| visible.contains(i));
            for (i,(_,q)) in self.history.questions.iter().enumerate().skip(self.nav_top).take(self.nav_count()) {
                let y = HEADER + 44. + (i-self.nav_top) as f32 * 36.;
                let active = current == i+1;
                if active {
                    p.round(8.,y,nav-16.,34.,5.,PAL.surface);
                    p.round(8.,y+6.,3.,22.,1.5,PAL.link);
                }
                if let std::collections::hash_map::Entry::Vacant(slot) = self.nav_labels.entry(i) {
                    let label = |s: &str, fmt: &IDWriteTextFormat, w| unsafe {
                        let text = p.fonts.dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(),fmt,w,23.)?;
                        text.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                        Ok::<_,windows::core::Error>(text)
                    };
                    slot.insert((label(&format!("{:02}",i+1),&p.fonts.small,36.)?,label(q,&p.fonts.bold,nav-68.)?));
                }
                let (number,title) = &self.nav_labels[&i];
                unsafe {
                    p.gfx.brush.SetColor(&color(if active { PAL.link } else { PAL.muted }));
                    p.gfx.dc.DrawTextLayout(windows_numerics::Vector2 { X:17., Y:y+7. },number,&p.gfx.brush,D2D1_DRAW_TEXT_OPTIONS_CLIP);
                    p.gfx.brush.SetColor(&color(if active { PAL.link } else { PAL.text }));
                    p.gfx.dc.DrawTextLayout(windows_numerics::Vector2 { X:52., Y:y+7. },title,&p.gfx.brush,D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }
            }
        }
        let span = self.select.map(|(a,b)| (a.min(b), a.max(b)));
        unsafe { p.gfx.dc.PushAxisAlignedClip(&rect(self.nav, HEADER, w-self.nav, self.height), D2D1_ANTIALIAS_MODE_ALIASED); }
        // 同一次提问的多行共用底色和标记，避免视觉上被拆成几条消息。
        let mut group=None;
        for &(i,y) in &self.visible {
            if self.row(i).kind!=Kind::User { continue }
            let top=*group.get_or_insert(HEADER+y);
            if i+1<self.order.len() && self.row(i+1).kind==Kind::User && self.visible.last().is_some_and(|&(j,_)|i<j)
                && self.history.questions.binary_search_by_key(&self.order[i+1].0,|q|q.0).is_err() { continue }
            let h=HEADER+y+self.cache[&i].height-top;
            p.round(self.nav+20.,top+2.,width,h-4.,7.,PAL.bubble[1]);
            p.round(self.nav+21.,top+3.,width-2.,h-6.,6.,PAL.bubble[0]);
            p.round(self.nav+20.,top+8.,3.,h-16.,1.5,PAL.accent);
            group=None;
        }
        // 连续代码行共用一块底板，滚动到中间时由阅读区裁剪两端。
        let mut block=None;
        for &(i,y) in &self.visible {
            if self.row(i).kind!=Kind::Code { continue }
            let top=*block.get_or_insert(HEADER+y);
            if i+1<self.order.len() && self.row(i+1).kind==Kind::Code && self.visible.last().is_some_and(|&(j,_)|i<j) { continue }
            let h=HEADER+y+self.cache[&i].height-top;
            p.round(self.nav+20.,top,width,h,6.,PAL.line);
            p.round(self.nav+21.,top+1.,width-2.,h-2.,5.,PAL.code);
            block=None;
        }
        // 贴着视口各多留两行缩略图，鼠标滚轮在边界往返时直接复用。
        if let (Some(&(first,_)),Some(&(last,_)))=(self.visible.first(),self.visible.last()) {
            let rows=self.order[first].0.saturating_sub(2)..=self.order[last].0+2;
            self.navigation.thumbnails.retain(|row,_|rows.contains(row));
        }
        for &(i, y) in &self.visible {
            if let (row,BATCH)=self.order[i] {
                let batch=&self.batches[&row];
                let x=self.nav+20.+TOOL_INSET;
                let w=width-2.*TOOL_INSET;
                p.round(x,HEADER+y+3.,w,30.,5.,PAL.surface);
                let color=if batch.warning { PAL.neg } else if batch.label.state==State::Running { PAL.link } else { PAL.muted };
                p.chevron(x+15.,HEADER+y+18.,if batch.open { 1. } else { 0. },color);
                p.paragraph(rect(x+31.,HEADER+y+3.,w-83.,30.),&batch.label.text,&p.fonts.single,
                    if batch.warning { PAL.neg } else { PAL.text });
                p.paragraph(rect(x+w-51.,HEADER+y+3.,47.,30.),if batch.open { "收起" } else { "展开" },&p.fonts.caption,PAL.link);
                continue
            }
            let (row,detail)=self.order[i];
            if detail==0 && let Some((role,duration))=self.history.agent_rows.get(&row) {
                let (x,y,w)=(self.nav+20.+TOOL_INSET,HEADER+y+TOOL_GAP,width-2.*TOOL_INSET);
                let h=self.cache[&i].height-2.*TOOL_GAP;
                let (status,tone)=match self.history.rows[row].state {
                    State::Running=>("运行中",PAL.link),State::Passed=>("✓ 已完成",PAL.pos),
                    State::Stopped=>("已停止",PAL.muted),State::Unknown=>("结果未知",PAL.muted),
                    _=>("✗ 失败",PAL.neg),
                };
                let elapsed=self.history.agents.values().find(|(r,..)|*r==row).map(|v|v.2.elapsed());
                let seconds=duration.or_else(||elapsed.map(|d|d.as_secs())).unwrap_or(0);
                let pulse=elapsed.map_or(1.,|t|0.7+0.3*(t.as_secs_f32()*5.).cos());
                p.round(x,y,w,h,6.,PAL.line);
                p.round(x+1.,y+1.,w-2.,h-2.,5.,PAL.surface);
                p.round(x+10.,y+h/2.-3.,6.,6.,3.,blend(PAL.surface,tone,pulse));
                p.label(x+22.,y+h/2.-10.,(w-185.).max(1.),&format!("子代理 · {role}"),&p.fonts.single,PAL.text);
                p.label(x+w-154.,y+h/2.-10.,106.,&format!("{status} {seconds}s"),&p.fonts.small,tone);
                p.paragraph(rect(x+w-49.,y,45.,h),if self.expanded.contains(&row) { "收起" } else { "展开" },&p.fonts.caption,PAL.link);
                continue
            }
            let range = match span {
                Some(((a,l),(b,r))) if a <= i && i <= b => (if i==a {l} else {0}, if i==b {r} else {u32::MAX}),
                _ => (0,0),
            };
            let inset=if self.row(i).kind==Kind::Tool { TOOL_INSET } else { 0. };
            let table_head=self.row(i).kind==Kind::Table && (i==0 || self.row(i-1).kind!=Kind::Table);
            self.cache[&i].draw(p,self.nav+20.+inset,HEADER+y,width-2.*inset,self.row(i),range,self.expanded.contains(&self.order[i].0),table_head);
            if main && self.order[i].1==0 && self.patches.contains_key(&self.order[i].0) {
                let x=self.nav+width-66.;
                p.button(x,HEADER+y+2.,83.,24.,true);
                p.paragraph(rect(x,HEADER+y+2.,83.,24.),"查看改动 ›",&p.fonts.caption,PAL.link);
            }
            if let Some(row)=self.image_row(i) {
                let top=HEADER+y+self.cache[&i].height-navigation::PREVIEW;
                self.navigation.thumbnail(p,self.nav+32.,top,width-24.,row,&self.history.images[&row],main);
            }
            if main && self.block_at(i) {
                let x=self.nav+20.+width-74.;
                p.round(x,HEADER+y+3.,68.,23.,5.,PAL.panel);
                p.paragraph(rect(x,HEADER+y+3.,68.,23.),"复制整段",&p.fonts.caption,PAL.link);
            }
        }
        unsafe { p.gfx.dc.PopAxisAlignedClip(); }
        if self.visible.len()==self.order.len() && self.visible.last().is_none_or(|&(i,y)|y+self.cache[&i].height<=self.height+0.5) && self.offset<=0. { return Ok(()) }
        let n = self.order.len() as f32;
        let thumb = (self.height*self.visible.len() as f32/n).max(24.).min(self.height);
        let den = (self.order.len()-self.visible.len()).max(1);
        let thickness=if self.scroll_hot { 4. } else { 2. };
        p.round(w-4.-thickness,HEADER+(self.height-thumb)*self.first as f32/den as f32,thickness,thumb,thickness/2.,if self.scroll_hot { PAL.muted } else { PAL.edge });
        Ok(())
    }

    fn index_at(&self, y: f32) -> Option<(usize, f32)> {
        let y = y - HEADER;
        let &(i, top) = self.visible.iter().rev().find(|(_, at)| *at <= y)?;
        Some((i,y-top))
    }

    fn hit(&self, x: f32, y: f32) -> Option<Position> {
        let (i, dy) = self.index_at(y)?;
        let inset=if self.row(i).kind==Kind::Tool { TOOL_INSET } else { 0. };
        Some((i,self.cache.get(&i)?.hit(self.width-2.*inset, x-self.nav-20.-inset, dy)))
    }

    pub fn choose(&mut self,x:f32,y:f32) -> Option<usize> {
        let (i,dy)=self.index_at(y)?;
        if !(20. ..self.width+20.).contains(&x) || dy>=self.cache.get(&i)?.height { return None }
        let Kind::Choice(n,_)=self.row(i).kind else { return None };
        self.mark_choice(Some(n));
        Some(n)
    }

    pub fn mark_choice(&mut self, choice: Option<usize>) {
        for (i,row) in self.history.rows.iter_mut().enumerate().rev() {
            if let Kind::Choice(n,selected)=&mut row.kind {
                let on=Some(*n)==choice;
                if *selected==on { continue }
                *selected=on;
                if !row.continued && row.text.starts_with(['○','●']) {
                    row.text.replace_range(..'○'.len_utf8(),if on { "●" } else { "○" });
                    self.cache.remove(&i);
                }
            } else if row.kind!=Kind::Label { break }
        }
    }

    pub fn down(&mut self, x: f32, y: f32) -> bool {
        self.clear_search();
        self.select = None;
        if x < self.nav {
            if (HEADER+8. ..HEADER+35.).contains(&y) {
                if (self.nav-72. ..self.nav-43.).contains(&x) { self.step_question(false); }
                if (self.nav-39. ..self.nav-10.).contains(&x) { self.step_question(true); }
                return false
            }
            if (HEADER+44. ..HEADER+44.+36.*self.nav_count() as f32).contains(&y) {
                self.locate(self.nav_top+((y-HEADER-44.)/36.) as usize);
            }
            return false
        }
        let Some((i,dy)) = self.index_at(y) else { return false };
        if !self.cache.get(&i).is_some_and(|l| dy < l.height) { return false }
        let (r, detail) = self.order[i];
        if detail==BATCH {
            if (self.nav+20.+TOOL_INSET..self.nav+20.+self.width-TOOL_INSET).contains(&x) && (3. ..33.).contains(&dy) {
                let b=self.batches.get_mut(&r).unwrap();
                b.open=!b.open;
                let end=b.end;
                self.rebuild_tools(r,end,false);
                self.end=false;
            }
            return false
        }
        if detail == 0 && let Some(rows) = &mut self.history.rows[r].details {
            let right=self.nav+20.+self.width-TOOL_INSET;
            if !(self.nav+20.+TOOL_INSET..right).contains(&x) || !(TOOL_GAP..self.cache[&i].height-TOOL_GAP).contains(&dy) { return false }
            self.copying=!self.history.agent_rows.contains_key(&r) && (right-100. ..right-57.).contains(&x) && (TOOL_BUTTON_Y..TOOL_BUTTON_Y+24.).contains(&dy);
            if self.copying { self.requested=Some(r); return false }
            if self.expanded.remove(&r) {
                self.refresh.remove(&r);
                self.order.drain(i+1..i+1+rows.len());
                if self.history.outputs.contains_key(&r) { *rows = Vec::new(); }
                self.cache.retain(|&idx,_| idx <= i);
                self.visible.clear();
            } else if self.history.outputs.contains_key(&r) {
                self.requested = Some(r);
            } else {
                self.expand(r, Vec::new());
            }
            return false
        }
        if let Some(pos) = self.hit(x,y) { self.select = Some((pos,pos)); }
        self.select.is_some()
    }

    pub fn expand(&mut self, r: usize, extra: Vec<Row>) {
        if self.batches.range(..=r).next_back().is_some_and(|(_,b)|r<b.end && !b.open) { return }
        let fresh = self.expanded.insert(r);
        let i = self.order.partition_point(|&(n,d)| n<r || n==r && d==BATCH);
        let rows = self.history.rows[r].details.get_or_insert_with(Vec::new);
        let old = if fresh { 0 } else { rows.len() };
        if self.history.outputs.contains_key(&r) { *rows=extra; }
        else { rows.extend(extra); }
        let new = rows.len();
        self.order.splice(i+1..i+1+old, (1..=new).map(|n| (r,n)));
        // 异步返回期间用户可能已滚动、查找或选中文字。只移动这段之后的索引。
        let shift = |n: usize| if n<=i { n } else if n>i+old { n-old+new } else { n.min(i+new) };
        self.first=shift(self.first);
        if let Some(Anchor::Text((row,_),_))=&mut self.anchor { *row=shift(*row); }
        if let Some((a,b))=&mut self.select { a.0=shift(a.0); b.0=shift(b.0); }
        self.invalidate(i);
        self.cache.retain(|&idx,_| idx <= i);
        self.visible.clear();
    }

    pub fn is_expanded(&self, index: usize) -> bool { self.expanded.contains(&index) }

    pub fn drag(&mut self, x: f32, y: f32) {
        if let Some(pos) = self.hit(x,y.max(HEADER)) && let Some(pair) = self.select.as_mut() { pair.1 = pos; }
    }

    pub fn selected(&mut self) -> String {
        self.selected_up_to(usize::MAX).unwrap_or_default()
    }

    pub fn selected_up_to(&mut self,limit:usize)->Option<String> {
        let Some((start,end)) = self.select else { return Some(String::new()) };
        if start == end { return Some(String::new()) }
        let ((a,l),(b,r)) = (start.min(end), start.max(end));
        let mut result = String::new();
        for i in a..=b {
            if i>a && !self.row(i).continued { result.push_str("\r\n"); }
            let text = self.text(i);
            let from = if i == a { l as usize } else { 0 };
            let to = if i == b { r as usize } else { usize::MAX };
            let part: Vec<_> = text.encode_utf16().take(to).skip(from).collect();
            result.push_str(&String::from_utf16_lossy(&part));
            if result.len()>limit { return None }
        }
        Some(if self.history.cache_error { String::new() } else { result })
    }

    pub fn start_search(&mut self, query: String) {
        self.find(query,false);
    }

    pub fn find(&mut self,query:String,reverse:bool) {
        if query.is_empty() {
            if self.results.is_some() { self.select=None; }
            self.clear_search();
            return
        }
        self.close_overlay();
        self.navigation.located=false;
        if let Some(mut s)=self.results.take().filter(|s|s.query==query && s.total>0) {
            s.current=if reverse { (s.current+s.total-1)%s.total } else { (s.current+1)%s.total };
            self.highlight(s);
            return
        }
        self.select=None;
        self.search=Some(Search { query,reverse,..Default::default() });
    }

    // 每个命中行只存一个累计数。长行被切成多段时，在起点所在段统计跨界匹配。
    fn matches_in(&mut self,i:usize,query:&str,ordinal:Option<usize>)->(usize,Option<usize>) {
        let mut extra=String::new();
        let mut j=i+1;
        while j<self.order.len() && self.row(j).continued && extra.len()<query.len() {
            let part=self.text(j);
            extra.push_str(&part[..part.ceil_char_boundary((query.len()-extra.len()).min(part.len()))]);
            j+=1;
        }
        let base=self.text(i);
        let len=base.len();
        let joined;
        let line=if extra.is_empty() { base } else { joined=[base,&extra].concat(); &joined };
        let mut matches=line.match_indices(query).take_while(|(at,_)|*at<len);
        if let Some(n)=ordinal { (0,matches.nth(n).map(|v|v.0)) } else { (matches.count(),None) }
    }

    fn highlight(&mut self,s:Search) {
        let n=s.rows.partition_point(|&(_,count)|count<=s.current);
        let i=s.rows[n].0;
        let within=s.current-if n==0 { 0 } else { s.rows[n-1].1 };
        let Some(at)=self.matches_in(i,&s.query,Some(within)).1 else { return };
        let start=self.text(i)[..at].encode_utf16().count() as u32;
        let mut end=at+s.query.len();
        let mut k=i;
        while end>self.text(k).len() { end-=self.text(k).len(); k+=1; }
        let stop=self.text(k)[..end].encode_utf16().count() as u32;
        self.jump_visible(i);
        self.select=Some(((i,start),(k,stop)));
        self.results=Some(s);
        self.centered=true;
        let current=self.history.questions.partition_point(|(n,_)|*n<=self.order[i].0);
        self.nav_top=current.saturating_sub(1+self.nav_count()/2);
    }

    pub fn search_count(&self)->Option<(usize,usize)> {
        let s=self.results.as_ref()?;
        Some(((s.current+1).min(s.total),s.total))
    }

    pub fn searching(&self) -> bool { self.search.is_some() }
    pub fn release_selection(&mut self) {
        if !self.has_selection() { self.select=None; }
    }
    pub fn has_selection(&self)->bool { self.select.is_some_and(|(a,b)|a!=b) }

    fn matching_detail(&self,n:usize,query:&str)->Option<Vec<Row>> {
        let loaded=self.history.outputs.get(&n).map(|out|out.load()).transpose().ok()?;
        let rows=loaded.as_ref().or(self.history.rows[n].details.as_ref())?;
        let mut line=String::new();
        for r in rows {
            if !r.continued { line.clear(); }
            line+=&r.text;
            if line.contains(query) { return Some(loaded.unwrap_or_default()) }
            if line.len()>query.len() { line.drain(..line.floor_char_boundary(line.len()-query.len())); }
        }
        None
    }

    pub fn search_slice(&mut self)->Option<bool> {
        let mut s=self.search.take()?;
        let start=std::time::Instant::now();
        while s.next<self.order.len() {
            let (row,inner)=self.order[s.next];
            if inner==BATCH {
                let b=&self.batches[&row];
                let end=b.end;
                if !b.open {
                    for n in row.max(s.scanned)..end {
                        if self.history.rows[n].text.contains(&s.query) || self.matching_detail(n,&s.query).is_some() {
                            self.rebuild_tools(row,end,true);
                            break
                        }
                        s.scanned=n+1;
                        if start.elapsed().as_millis()>=3 { self.search=Some(s); return None }
                    }
                }
                s.next+=1;
                continue
            }
            if inner==0 && row>=s.scanned && self.history.tools.contains_key(&row) && !self.expanded.contains(&row)
                && let Some(rows)=self.matching_detail(row,&s.query) {
                self.expand(row,rows);
            }
            let count=self.matches_in(s.next,&s.query,None).0;
            if self.history.cache_error { return Some(false) }
            if count>0 {
                s.total+=count;
                s.rows.push((s.next,s.total));
            }
            s.next+=1;
            if (inner==0 || s.next%128==0) && start.elapsed().as_millis()>=3 {
                self.search=Some(s);
                return None
            }
        }
        if s.total==0 { self.results=Some(s); return Some(false) }
        let n=s.rows.partition_point(|&(i,_)|i<self.first || s.reverse && i==self.first);
        let before=if n==0 { 0 } else { s.rows[n-1].1 };
        s.current=if s.reverse { (before+s.total-1)%s.total } else { before%s.total };
        self.highlight(s);
        Some(true)
    }

    #[cfg(test)]
    pub fn cached(&self) -> usize { self.cache.len() }


    #[cfg(test)]
    pub fn top_glyph(&self) -> (usize,u32) {
        (self.first,self.cache[&self.first].hit(self.width,0.,self.offset+1.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_block_preserves_diff_markers_empty_lines_and_split_unicode() {
        let long="十🙂".repeat(2000);
        let mut h=History::default();
        h.begin("核对","Codex");
        h.append(&format!("~~~diff\n- 删除\n+ 新增\n\n{long}\n~~~\n正文"));
        h.finish(false);
        let mut r=Reader::new(h);
        let i=(0..r.order.len()).find(|&i|r.block_at(i)).unwrap();
        assert_eq!(r.block_text(i).unwrap(),format!("- 删除\r\n+ 新增\r\n\r\n{long}"));
        assert!(r.block_text(i+1).is_none());
    }

    #[test]
    fn previous_next_use_real_questions_even_with_expanded_tools() {
        let mut r=Reader::new(History::demo(4));
        let tool=(0..r.order.len()).find(|&i|r.row(i).kind==Kind::Tool).unwrap();
        r.expand(tool,Vec::new());
        r.jump(0);
        r.step_question(true);
        assert_eq!(r.order[r.first].0,r.history.questions[1].0);
        r.step_question(false);
        assert_eq!(r.first,0);
    }

    #[test]
    fn local_references_keep_line_numbers_and_original_text() {
        let source="检查 [示例.rs](file:///C:/workspace/src/示例.rs#L21) 和 [a.rs](file:///D:/folder/a.rs)";
        assert_eq!(excerpt(source),"检查 示例.rs#L21 和 a.rs");
        for literal in ["[a.rs](file:///C:/x/b.rs)","[a.rs](https://example.invalid/a.rs)","[a.rs](file:///C:/a.rs#L12",r"\[a.rs](file:///C:/a.rs)"] {
            assert_eq!(excerpt(literal),literal);
        }
        let mut h=History::default();
        h.line(Kind::Text,source);
        let mut r=Reader::new(h);
        r.find("file:///C:/workspace/src/示例.rs".into(),false);
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"file:///C:/workspace/src/示例.rs");
    }

    #[test]
    fn inline_formatting_preserves_utf16_search_and_raw_code() {
        let text="😀 **任务进度** 与 `cargo test`，未闭合 **内容";
        let mut wide=text.encode_utf16().collect::<Vec<_>>();
        let ranges=inline(&mut wide);
        assert_eq!(wide.len(),text.encode_utf16().count());
        assert_eq!(ranges.len(),2);
        assert_eq!(ranges[0].0.startPosition,5);
        assert_eq!(ranges[0].0.length,4);
        assert!(ranges[1].1 && ranges[1].0.length==10);
        assert!(String::from_utf16(&wide).unwrap().ends_with("**内容"));
        let mut escaped=r"`a\`b` 和 `c`".encode_utf16().collect::<Vec<_>>();
        let segments=inline(&mut escaped);
        assert_eq!(segments.len(),2);
        assert_eq!(segments[0].0.length,4);
        assert_eq!(segments[1].0.length,1);
        let fonts=Fonts::new().unwrap();
        Line::new(Kind::Text,text,&fonts,330.,None).unwrap();
        let mut h=History::default();
        h.line(Kind::Text,text);
        let mut r=Reader::new(h);
        r.find("任务进度".into(),false);
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"任务进度");
    }

    #[test]
    fn search_continues_inside_the_same_line_and_across_wrapped_parts() {
        let line = format!("匹配匹配{}BC","a".repeat(4083));
        let json = format!(r#"{{"role":"assistant","content":"{line}"}}"#);
        let mut r = Reader::new(crate::history::parse(json.as_bytes(),None).unwrap());
        for col in [0,2,0] {
            r.start_search("匹配".into());
            while r.searching() { r.search_slice(); }
            assert_eq!(r.select.unwrap().0,(1,col));
            assert_eq!(r.search_count(),Some((1+col as usize/2,2)));
        }
        r.find("匹配".into(),true);
        assert_eq!(r.search_count(),Some((2,2)));
        r.scroll(20.);
        assert_eq!(r.search_count(),Some((2,2)));
        r.start_search("BC".into());
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"BC");
        r.select = Some(((1,0),(2,1)));
        assert_eq!(r.selected(),line);
    }

    #[test]
    fn center_uses_wrapped_glyph_after_resize_and_stops_when_user_scrolls() {
        let fonts = Fonts::new().unwrap();
        let data = format!(r#"{{"role":"assistant","content":"{}目标{}"}}"#, "前文".repeat(150), "后文".repeat(170));
        let mut r = Reader::new(crate::history::parse(data.as_bytes(),None).unwrap());
        r.start_search("目标".into());
        while r.searching() { r.search_slice(); }
        for (w,h) in [(720.,420.),(330.,540.),(960.,300.)] {
            r.width = w;
            r.height = h;
            r.cache.clear();
            r.layout(&fonts).unwrap();
            let y = r.visible.iter().find(|(i,_)| *i==1).unwrap().1;
            assert!((y+r.cache[&1].glyph_center(300)-h/2.).abs()<1.);
        }
        r.scroll(30.);
        r.layout(&fonts).unwrap();
        assert!(!r.centered);
    }

    #[test]
    fn live_chunks_do_not_move_history_or_change_selected_text() {
        let fonts = Fonts::new().unwrap();
        let mut r = Reader::new(History::demo(12));
        r.width = 510.;
        r.height = 360.;
        r.trial("中文输入\nsecond line");
        r.layout(&fonts).unwrap();
        assert!(r.following());
        r.append(&"中😀文\n".repeat(1024),true);
        r.layout(&fonts).unwrap();
        assert!(r.following());
        r.scroll(-215.);
        r.layout(&fonts).unwrap();
        let anchor = (r.first,r.offset);
        assert!(!r.following());
        r.append("new text",false);
        r.layout(&fonts).unwrap();
        assert_eq!(anchor,(r.first,r.offset));
        r.start_search("中文输入".into());
        while r.searching() { r.search_slice(); }
        r.append("。",false);
        assert_eq!(r.selected(),"中文输入");
    }

    #[test]
    fn late_completion_refreshes_open_output_without_moving_selection() {
        let fonts=Fonts::new().unwrap();
        let mut r=Reader::new(History::welcome(true));
        r.width=640.;
        r.height=580.;
        r.begin("查看日志","Codex");
        let item=|done| {
            let raw=if done { r#"{"type":"commandExecution","id":"a","command":"cargo test","status":"completed","exitCode":0,"aggregatedOutput":"first\nsecond"}"# }
                else { r#"{"type":"commandExecution","id":"a","command":"cargo test","status":"inProgress"}"# };
            Operation::new(crate::json::Json::parse(raw).unwrap().into(),Default::default(),done).unwrap()
        };
        r.operation(item(false),true);
        let at=r.history.rows.len()-1;
        let source=r.history.outputs[&at].clone();
        r.rebuild_tools(at,at+1,true);
        r.expand(at,source.load().unwrap());
        r.append("继续读这里",false);
        r.start_search("继续读这里".into());
        while r.searching() { r.search_slice(); }
        r.operation(item(true),false);
        assert!(r.refresh.contains(&at));
        assert!(!source.same_version(&r.history.outputs[&at]));
        r.expand(at,r.history.outputs[&at].load().unwrap());
        r.layout(&fonts).unwrap();
        assert_eq!(r.selected(),"继续读这里");
        assert!(r.history.rows[at].text.contains("测试通过"));
        assert_eq!(r.history.rows[at].details.as_ref().unwrap().last().unwrap().text,"second");
    }

    #[test]
    fn blank_space_below_questions_is_not_a_hidden_target() {
        let mut r = Reader::new(History::demo(5));
        r.height = 126.;
        r.nav = NAV;
        r.down(32.,HEADER+122.);
        assert_eq!(r.first,0);
    }

    #[test]
    fn viewport_selection_and_expansion() {
        let fonts = Fonts::new().unwrap();
        let mut r = Reader::new(History::demo(120));
        r.width = 500.;
        r.height = 540.;
        r.layout(&fonts).unwrap();
        let y = HEADER + r.visible[1].1 + 10.;
        assert!(r.down(32., y));
        assert!(!r.has_selection());
        r.drag(130., y);
        assert!(r.selected_up_to(3).is_none());
        assert!(r.selected().starts_with("第 1 轮"));
        let tool = HEADER + r.visible[4].1 + 10.;
        let len = r.order.len();
        r.down(22.,tool);
        r.down(65.,tool-8.);
        assert_eq!(r.order.len(),len);
        r.down(20.+r.width-TOOL_INSET-96.,tool+10.);
        assert!(r.copying && r.requested.take().is_some());
        assert_eq!(r.order.len(),len);
        r.down(65., tool);
        assert!(r.order.len() > len);
        r.layout(&fonts).unwrap();
        r.down(65., tool);
        assert_eq!(r.order.len(), len);
        r.start_search("第 120 轮".into());
        while r.searching() { r.search_slice(); }
        assert_eq!(r.selected(),"第 120 轮");
        r.layout(&fonts).unwrap();
        assert!(r.first > len - 50);
        r.tail();
        r.layout(&fonts).unwrap();
        let (last, y) = *r.visible.last().unwrap();
        assert_eq!(last,len-1);
        assert_eq!(y+r.cache[&last].height,r.height);
        r.scroll(10000.);
        r.layout(&fonts).unwrap();
        assert_eq!(r.visible.last().unwrap().0,len-1);
        for _ in 0..500 {
            r.scroll(-360.);
            r.layout(&fonts).unwrap();
            assert!(r.cache.len() <= r.visible.len()+64);
        }
        assert_eq!(r.first,0);
    }
}
