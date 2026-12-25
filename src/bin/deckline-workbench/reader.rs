//! 视口锚定在首行和行内偏移。只有经过视口的行才调用 DirectWrite，翻页不遍历历史。
use crate::{history::{History, Kind, Row}, style::*};
use crate::history::operation::{Operation,State};
use crate::highlight::{self,Lang,Open,Tone};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::{Direct2D::*, DirectWrite::*};
use windows::core::{BOOL, Result};
use std::sync::Arc;
mod navigation;
mod interaction;
mod lookup;
use std::task::Poll;
pub(crate) use interaction::{occurrences,Matcher};
mod batches;
use batches::{Batch,BATCH};
mod columns;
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
        let size=if code { text[at..].iter().take_while(|&&v|v==96).count() }
            else if text[at..].starts_with(&[42,42]) || text[at..].starts_with(&[126,126]) { 2 }
            else if matches!(text[at],42|95) && text.get(at+1).is_some_and(|&c|c>32)
                && !(text[at]==95 && at>0 && text[at-1]<128 && (text[at-1] as u8).is_ascii_alphanumeric()) { 1 }
            else { at+=1; continue };
        if at>0 && text[at-1]==92 { at+=size; continue }
        let begin=at+size;
        let Some(length)=text[begin..].windows(size).enumerate()
            .find_map(|(n,s)|(s==&text[at..begin] && text[begin+n-1]!=92 && (code || n>0 && text[begin+n-1]>32)).then_some(n)) else { at+=size; continue };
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
    // 只保留到下一次排版。滚轮和滑块已指定新位置，不能再从上一帧推算跟随或文字锚点。
    Scroll,
    Tail,
    Text(Position,f32),
}

#[derive(Default)]
struct Search {
    pending:Option<lookup::Pending>,
    scanned:usize,
    query: String,
    next: usize,
    rows:Vec<(usize,usize)>,
    total:usize,
    current:usize,
    reverse: bool,
}

struct Cell {
    left:f32,
    effects:std::cell::Cell<Option<u32>>,
    source:String,
    links:Vec<links::Link>,
    emphasis:Vec<(DWRITE_TEXT_RANGE,bool)>,
    layout: IDWriteTextLayout,
    start: u32,
    len: u32,
}

struct Line {
    overflow:f32,
    pan:std::cell::Cell<f32>,
    quote:bool,
    number: Option<IDWriteTextLayout>,
    gutter: f32,
    cells: Vec<Cell>,
    height: f32,
    pad: f32,
    // 代码块首尾行的内边距和块下方留白，差异行底色只铺在文字带内。
    band:(f32,f32),
    outer:f32,
    tokens:Vec<(u32,u32,Tone)>,
    /// 正文协作操作行的四个按钮，相对本行左上角；按当前语言与字体整体测量换行，绘制与点击共用。
    actions:Vec<[f32;4]>,
    /// 结论 / 错误与阻塞 / 待确认决策的提示标签，绘制时加左侧细条并给标签上色。
    mark:Option<(Mark,u32)>,
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Mark { Conclusion, Problem, Decision }

impl Mark {
    fn tone(self)->u32 { match self { Self::Conclusion=>PAL.link,Self::Problem=>PAL.neg,Self::Decision=>PAL.gold } }
}

/// 以「结论：」「错误：」「待确认：」等标签开头的正文行，返回类别与标签含冒号的 UTF-16 长度。
/// 只认行首标签加冒号，正文中间出现的词不算，避免把普通叙述染色。
pub(crate) fn mark(text:&str)->Option<(Mark,u32)> {
    let body=text.trim_start();
    let body=body.strip_prefix("- ").or_else(||body.strip_prefix("* ")).unwrap_or(body);
    let lead=text.len()-body.len();
    let bare=body.strip_prefix("**").unwrap_or(body);
    let (word,rest)=bare.split_at(bare.find(['：',':','*']).filter(|&n|n>0 && n<=40)?);
    let rest=rest.strip_prefix("**").unwrap_or(rest);
    let colon=if rest.starts_with('：') { '：' } else if rest.starts_with(':') { ':' } else { return None };
    let word=word.trim().to_lowercase();
    let kind=match word.as_str() {
        "结论"|"总结"|"最终结论"|"一句话结论"|"conclusion"|"summary"|"tl;dr"|"bottom line"=>Mark::Conclusion,
        "错误"|"报错"|"失败"|"阻塞"|"卡点"|"风险"|"警告"|"注意"|"error"|"failed"|"failure"|"blocked"|"blocker"|"warning"|"risk"=>Mark::Problem,
        "待确认"|"待拍板"|"待决策"|"需要你决定"|"需要你确认"|"需要确认"|"请确认"|"决策"|"decision"|"needs decision"|"decision needed"|"action required"|"needs your input"=>Mark::Decision,
        _=>return None,
    };
    let end=lead+(body.len()-rest.len())+colon.len_utf8();
    Some((kind,text[..end].encode_utf16().count() as u32))
}

// 只保留最近一个围栏的行尾注释状态，跳到块中间或反向滚动时无需反复扫描块首。
#[derive(Default)]
struct Fence {
    first:usize,
    lang:Lang,
    after:Vec<Open>,
}

// 展开的子代理详情右移，左侧留出引导线。
const AGENT_INDENT:f32=14.;
// 回复抬头左侧的品牌色标点。
const ANSWER_DOT:f32=14.;
// 代码块内上下边距与块下方留白。
const BLOCK_PAD:f32=6.;
const BLOCK_GAP:f32=8.;
// 单栏正文居中，给表格和代码保留更宽的阅读区。
pub(crate) const READ_MAX:f32=664.;
pub(crate) const WIDE_MAX:f32=960.;
// 段落之间的空行只保留一小段间距；阅读双字体下加大段距。
const PARAGRAPH:f32=10.;
fn paragraph(fonts:&Fonts)->f32 { if fonts.prose_on { 16. } else { PARAGRAPH } }

fn code_like(kind:Kind)->bool { matches!(kind,Kind::Code|Kind::Add|Kind::Remove) }

// 回复抬头写着哪家就用哪家的品牌色，本地回放等其他抬头用弱色。
fn answer_tone(label:&str)->u32 {
    Agent::ALL.into_iter().find(|a|label.contains(a.name())).map_or(PAL.muted,Agent::tone)
}

fn duration(seconds:f32)->String {
    if seconds<60. { format!("{seconds:.1}s") } else { format!("{}m {:02}s",(seconds/60.) as u32,seconds as u32%60) }
}
const TOOL_GAP:f32=5.;
const TOOL_BUTTON_Y:f32=9.;
/// 工具行两个按钮距右缘的距离和宽度：标准宽 43 时是 (100,43)、(52,43)。
fn tool_slots(width:f32)->[(f32,f32);2] { [(2.*width+14.,width),(width+9.,width)] }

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
            Markdown(1) => (&fonts.h1, 10.),
            Markdown(2) => (&fonts.h2, 8.),
            Markdown(_) => (&fonts.h3, 6.),
            Progress | Answer => (&fonts.bold, 7.),
            Tool => (&fonts.bold, 10.),
            User | Choice(..) => (&fonts.prose, 6.),
            Table => (&fonts.prose, 5.),
            Text => (&fonts.prose, 3.),
        };
        // 阅读双字体下标题上方多留白，与上一段拉开；下边距不变。
        let lead=if fonts.prose_on { match kind { Markdown(1)=>12.,Markdown(2)=>10.,Markdown(_)=>6.,_=>0. } } else { 0. };
        let quote=kind==Text && (text.trim_start().starts_with("> ") || text.trim()==">");
        let marked=if matches!(kind,Text|Markdown(_)) && !quote { mark(text) } else { None };
        let gutter = if number.is_some() { 46.+(fonts.metrics.body-15.).max(0.)*3. } else if kind==Answer { ANSWER_DOT } else { 0. };
        let number = number.map(|n| unsafe {
            let text=n.to_string().encode_utf16().collect::<Vec<_>>();
            let layout=fonts.dw.CreateTextLayout(&text,&fonts.small,gutter-7.,23.)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok::<_,windows::core::Error>(layout)
        }).transpose()?;
        let mut cells = Vec::new();
        let parts=if kind==Table { crate::history::columns(text) } else { vec![text] };
        let columns=parts.len();
        let mut overflow=0.;
        let mut height = 21_f32;
        let mut start = 0;
        for part in parts {
            let mut wide: Vec<_> = part.encode_utf16().collect();
            if quote { wide[text[..text.find('>').unwrap()].encode_utf16().count()]=0x2060; }
            let spans=if matches!(kind,Text|Table|Markdown(_)) { inline(&mut wide) } else { Vec::new() };
            let links=if matches!(kind,Text|Table|Markdown(_)|Code|Output|Add|Remove|Answer|User) {
                links::parse(part,&mut wide,matches!(kind,Text|Table|Markdown(_)))
            } else { Vec::new() };
            let len = wide.len() as u32;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe {
                let layout = fonts.dw.CreateTextLayout(&wide, format, (width / columns as f32 - 24.-gutter).max(1.), 1_000_000.)?;
                if matches!(kind,Code|Add|Remove) {
                    layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    layout.SetMaxWidth(1000000.)?;
                } else if kind==Tool {
                    // 只压缩工具摘要，命令原文、审批和展开后的输出始终保留。
                    layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    let trim=DWRITE_TRIMMING { granularity:DWRITE_TRIMMING_GRANULARITY_CHARACTER,..Default::default() };
                    layout.SetTrimming(&trim,&fonts.dw.CreateEllipsisTrimmingSign(format)?)?;
                } else { layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?; }
                // 三级及以下标题与正文同字号加粗，和一、二级标题逐级递增。
                if matches!(kind,Markdown(3..)) && !fonts.prose_on { layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD,DWRITE_TEXT_RANGE { startPosition:0,length:len })?; }
                let mono=|range:DWRITE_TEXT_RANGE|->windows::core::Result<()>{
                    layout.SetFontFamilyName(fonts.mono_face,range)?;
                    if let Ok(collection)=fonts.mono.GetFontCollection() { layout.SetFontCollection(&collection,range)?; }
                    layout.SetFontSize(fonts.mono.GetFontSize(),range)
                };
                for &(range,code) in &spans {
                    if code { mono(range)?; }
                    else {
                        let n=range.startPosition as usize;
                        let mut before=part.encode_utf16().take(n).collect::<Vec<_>>().into_iter().rev();
                        let marker=before.next();
                        if marker==Some(126) { layout.SetStrikethrough(true,range)?; }
                        else if marker==Some(95) || marker==Some(42) && before.next()!=Some(42) { layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC,range)?; }
                        else { layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD,range)?; }
                    }
                }
                for link in &links {
                    layout.SetUnderline(true,link.range())?;
                    // 裸路径和文件链接与行内代码、反引号路径一样用等宽字体；网页链接跟随正文。
                    if matches!(link.target,links::Target::File {..}) { mono(link.range())?; }
                }
                // 提示标签加粗，排版前设置，测得的高度与绘制一致。
                if let Some((_,n))=marked && start==0 { layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD,DWRITE_TEXT_RANGE { startPosition:0,length:n.min(len) })?; }
                layout.GetMetrics(&mut metrics)?;
                height = height.max(metrics.height);
                if matches!(kind,Code|Add|Remove) { overflow=(metrics.widthIncludingTrailingWhitespace+gutter+24.-width).max(0.); }
                cells.push(Cell { layout, start, len,emphasis:spans,links,source:part.into(),left:width*cells.len() as f32/columns as f32,effects:Default::default() });
            }
            start += len + 1;
        }
        Ok(Self { cells,overflow,pan:Default::default(), height: height.ceil() + pad * 2. + lead, pad:pad+lead,gutter,number,quote,band:(0.,0.),outer:0.,tokens:Vec::new(),actions:Vec::new(),mark:marked })
    }

    fn hit(&self, width: f32, x: f32, y: f32) -> u32 {
        let n=self.cells.partition_point(|c|c.left<=x.min(width)).saturating_sub(1);
        let cell = &self.cells[n];
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        let (mut tail, mut inside) = (BOOL::default(), BOOL::default());
        unsafe { let _ = cell.layout.HitTestPoint(x+self.pan.get()-cell.left-12.-self.gutter, y - self.pad, &mut tail, &mut inside, &mut hit); }
        cell.start + (hit.textPosition + if tail.as_bool() { hit.length } else { 0 }).min(cell.len)
    }

    fn draw(&self, p: &Paint, x: f32, y: f32, width: f32, row: &Row, selected: (u32, u32), expanded: bool,table_head:bool,query:Option<&str>) {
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
        if row.kind==Tool {
            p.round(x,y+TOOL_GAP,width,h-2.*TOOL_GAP,6.,bg);
        } else if matches!(row.kind,Label|Choice(..)) {
            p.round(x,y+1.,width,h-2.,6.,bg);
        } else if matches!(row.kind,Add|Remove) {
            p.fill(x+1.,y+self.band.0,width-2.,h-self.band.0-self.band.1-self.outer,bg);
        } else if bg != PAL.bg && !matches!(row.kind,User|Code) { p.fill(x,y,width,h,bg); }
        match row.kind {
            Markdown(1|2)=>p.fill(x+12.,y+h-3.,width-24.,1.,PAL.line),
            Text if self.quote=>p.fill(x,y,3.,h,PAL.link),
            Text | Markdown(_) if let Some((mark,_))=self.mark => p.round(x+2.,y+self.pad.min(8.),3.,(h-2.*self.pad.min(8.)).max(6.),1.5,mark.tone()),
            Choice(_,selected) => {
                if selected { p.round(x,y+6.,3.,h-12.,1.5,PAL.link); }
            }
            Tool => {
                p.round(x,y+TOOL_GAP+4.,3.,h-2.*TOOL_GAP-8.,1.5,fg);
                let [(copy,bw),(fold,_)]=tool_slots(p.fonts.tool_width);
                for (dx,label) in [(copy,0),(fold,if expanded { 2 } else { 1 })] {
                    p.round(x+width-dx,y+TOOL_BUTTON_Y,bw,24.,5.,PAL.panel);
                    p.layout(x+width-dx,y+TOOL_BUTTON_Y,&p.fonts.tools[label],PAL.text);
                }
            }
            Code | Add | Remove => {
                if matches!(row.kind,Add|Remove) { p.fill(x+1.,y+self.band.0,3.,h-self.band.0-self.band.1-self.outer,fg); }
                if let Some(layout) = &self.number {
                    p.fill(x+self.gutter,y,1.,h-self.outer,PAL.line);
                    p.layout(x+6.,y+self.pad,layout,PAL.muted);
                }
            }
            Table => {
                p.fill(x,y,width,1.,PAL.line);
                p.fill(x,y+h-1.,width,1.,PAL.line);
                p.fill(x+width-1.,y,1.,h,PAL.line);
            }
            Answer => {
                p.fill(x,y,width,1.,PAL.line);
                p.round(x+12.,y+h/2.-4.,8.,8.,4.,answer_tone(&row.text));
            }
            Progress => p.fill(x,y,width,1.,PAL.line),
            _ => {}
        }
        let code=matches!(row.kind,Code|Add|Remove);
        if code { unsafe { p.gfx.dc.PushAxisAlignedClip(&rect(x+self.gutter,y,width-self.gutter,h-self.outer),D2D1_ANTIALIAS_MODE_ALIASED); } }
        for cell in &self.cells {
            let left=x+cell.left-self.pan.get();
            if row.kind == Table { p.fill(left, y, 1., h, PAL.line); }
            let (tx, ty) = (left + 12.+self.gutter, y + self.pad);
            if row.kind==Kind::Text && cell.source.trim()=="---" { p.fill(x+12.,y+h/2.,width-24.,1.,PAL.edge); continue }
            let style=cell.effects.replace(Some(PAL.link))!=Some(PAL.link);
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
                    if style && let Ok(brush)=p.gfx.dc.CreateSolidColorBrush(&color(ink),None) {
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
            if let Some(q)=query {
                let mut base=0;
                let mut offset=0;
                for (a,b) in occurrences(&cell.source,q) {
                    offset+=cell.source[base..a].encode_utf16().count() as u32;
                    let len=cell.source[a..b].encode_utf16().count() as u32;
                    let mut hits=[DWRITE_HIT_TEST_METRICS::default();32];
                    let mut count=0;
                    if unsafe { cell.layout.HitTestTextRange(offset,len,tx,ty,Some(&mut hits),&mut count) }.is_ok() {
                        for hit in &hits[..count as usize] { p.fill(hit.left,hit.top,hit.width,hit.height,blend(PAL.bg,PAL.link,0.23)); }
                    }
                    offset+=len;
                    base=b;
                }
            }
            if style && let Some((mark,len))=self.mark && cell.start==0 && let Ok(brush)=unsafe { p.gfx.dc.CreateSolidColorBrush(&color(mark.tone()),None) } {
                unsafe { let _=cell.layout.SetDrawingEffect(&brush,DWRITE_TEXT_RANGE { startPosition:0,length:len.min(cell.len) }); }
            }
            if style && !self.tokens.is_empty() {
                // 只在首次绘制或换主题时着色，结果留在缓存的行布局里。
                let brushes=PAL.syntax.map(|tone|unsafe { p.gfx.dc.CreateSolidColorBrush(&color(tone),None) }.ok());
                for &(start,length,token) in &self.tokens {
                    if let Some(brush)=&brushes[token as usize] {
                        unsafe { let _=cell.layout.SetDrawingEffect(brush,DWRITE_TEXT_RANGE { startPosition:start,length }); }
                    }
                }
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
            if style && !cell.links.is_empty() && let Ok(brush)=unsafe { p.gfx.dc.CreateSolidColorBrush(&color(PAL.link),None) } {
                for link in &cell.links {
                    if matches!(link.target,links::Target::File {..}) { continue }
                    unsafe { let _=cell.layout.SetDrawingEffect(&brush,link.range()); }
                }
            }
            p.layout(tx, ty, &cell.layout, fg);
        }
        if code {
            unsafe { p.gfx.dc.PopAxisAlignedClip(); }
            if self.overflow>0. {
                let track=(width-self.gutter-20.).max(1.);
                let size=track*track/(track+self.overflow);
                p.fill(x+self.gutter+10.+(track-size)*(self.pan.get()/self.overflow).min(1.),y+h-self.outer-2.,size,2.,PAL.edge);
            }
        }
    }
}

pub struct Reader {
    pub header:f32,
    pub history: History,
    double:Option<(std::time::Instant,f32,f32)>,
    grab:f32,
    code_pan:HashMap<usize,f32>,
    /// 工具行按钮宽度，随字体在测量时更新，绘制与点击共用。
    tool_width:f32,
    pub scroll_hot:bool,
    pub(super) patches:std::collections::BTreeMap<usize,Arc<str>>,
    pub(super) receipts:std::collections::BTreeMap<usize,(usize,usize)>,
    // (消息行号, 0 表示本行，正数表示展开的详情行号 + 1)
    order: Vec<(usize, usize)>,
    batches:std::collections::BTreeMap<usize,Batch>,
    expanded: HashSet<usize>,
    cache: HashMap<usize, Line>,
    /// 测试用：因前段续行被清空而丢掉排版的行。
    #[cfg(test)]
    pub(crate) dropped: Vec<usize>,
    fence:Fence,
    nav_labels: HashMap<usize,(IDWriteTextLayout,IDWriteTextLayout)>,
    first: usize,
    offset: f32,
    pub nav_top: usize,
    nav_active:Option<usize>,
    pub nav: f32,
    pub nav_preference:Option<i32>,
    pub fresh:bool,
    width: f32,
    fonts:u32,
    font_size:f32,
    /// 运行中末尾工作提示占用的高度，空闲时为 0。
    work:f32,
    /// 窗口在绘制前告知本栏是否单栏，只有单栏限制正文宽度。
    pub single:bool,
    /// 正文内容左缘，绘制与命中共用。
    left:f32,
    /// 代码块、差异与表格行比正文多出的宽度，限宽时最多放到 960。
    spread:f32,
    /// 排版时的阅读字体，切换后重新测量。
    /// 排版时的界面语言：切换语言后按新文字重新测量协作操作等按钮。
    english:bool,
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
    // 只记本窗口实时跑完的轮次。恢复的历史没有耗时，不显示。
    clock:Option<(usize,std::time::Instant)>,
    durations:HashMap<usize,f32>,
    /// 协作回执行当前的成员状态，由窗口在绘制前按协作记录填入，不写进正文、复制或搜索。
    pub receipt_states:HashMap<usize,(&'static str,u32)>,
    /// 正文内联协作块的操作行：行号与协作记录序号。四个操作「查看任务原文 / 查看进度 / 暂停 / 取消后续」。
    pub(super) relay_actions:std::collections::BTreeMap<usize,usize>,
    /// 操作行当前可用状态：(协作仍在进行, 后续已暂停)。由窗口在绘制前按协作记录填入。
    pub action_states:HashMap<usize,(bool,bool)>,
    /// 上面两份映射对应的协作显示版本与回执、操作行数，未变时绘制不重算。
    pub view_key:Option<(u64,usize,usize)>,
    /// 本帧画出的、随时间脉动的子代理胶囊（DIP）。窗口的 100 毫秒脉冲只重画这些位置。
    pub live:Vec<[f32;4]>,
    /// 未读分割线画在这一行之上。由窗口在绘制前按会话的未读起点填入，不写进正文、复制或搜索。
    pub unread_row:Option<usize>,
    /// 用户停在第一条未读之上时，顶部画一枚「回到未读」。由窗口在绘制前填入。
    pub unread_hint:bool,
    /// 本帧「回到未读」实际画出的位置（DIP），点击按它判断。
    hint_area:Option<[f32;4]>,
}

/// 未读分割线小字的顶边。分割线贴着或略高出正文顶边时，
/// 标签改画在线下并收进正文顶边以内；靠近正文底边时向上收，整枚标签始终完整落在可见区内。
pub(crate) fn divider_label_top(line:f32,header:f32,bottom:f32)->f32 {
    let top=if line-9.<header { line+1. } else { line-9. };
    top.max(header).min((bottom-18.).max(header))
}

fn caption_width(fonts:&Fonts,text:&str)->f32 {
    let mut m=DWRITE_TEXT_METRICS::default();
    unsafe { fonts.dw.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(),&fonts.caption,100000.,100.).and_then(|l|l.GetMetrics(&mut m)).map_or(160.,|_|m.width.ceil()) }
}

/// 内联协作操作的排布：每个操作按当前语言与字体实测整体宽度，
/// 放不下时整个按钮换到下一行，不会把一个操作拆成两段或裁掉字。返回各按钮矩形与整行高度。
fn action_layout(fonts:&Fonts,width:f32)->Result<(Vec<[f32;4]>,f32)> {
    use crate::language::tr;
    let mut m=DWRITE_TEXT_METRICS::default();
    unsafe { fonts.dw.CreateTextLayout(&"暂停 Pause".encode_utf16().collect::<Vec<_>>(),&fonts.caption,100000.,100.)?.GetMetrics(&mut m)?; }
    let h=(m.height.ceil()+8.).max(24.);
    let labels=[vec![tr("查看任务原文","View task")],vec![tr("查看进度","Progress")],vec![tr("暂停","Pause"),tr("继续","Resume")],vec![tr("取消后续","Cancel next")]];
    let (pad,gap,room)=(4.,8.,width.max(1.));
    let (mut x,mut y)=(0.,pad);
    let mut areas=Vec::new();
    for group in labels {
        let w=group.iter().map(|s|caption_width(fonts,s)).fold(0.,f32::max)+18.;
        if x>0. && x+w>room { x=0.; y+=h+6.; }
        areas.push([x,y,w,h]);
        x+=w+gap;
    }
    Ok((areas,y+h+pad))
}

/// 内联协作块的四个操作。按语言与是否暂停给出文字，绘制和点击共用同一份。
pub(crate) fn relay_action_labels(paused:bool)->[&'static str;4] {
    use crate::language::tr;
    [tr("查看任务原文","View task"),tr("查看进度","Progress"),if paused { tr("继续","Resume") } else { tr("暂停","Pause") },tr("取消后续","Cancel next")]
}

impl Reader {
    pub fn reading_question(&self) -> Option<usize> {
        if self.following() { return None }
        let row = self.order.get(self.first)?.0;
        self.history.questions.partition_point(|(index,_)| *index<=row).checked_sub(1)
    }

    #[cfg(test)]
    pub fn trial(&mut self, prompt: &str) {
        self.begin(prompt,"本地回放 / 示例回复");
    }

    #[cfg(test)]
    pub fn begin(&mut self, prompt: &str, label: &str) {
        self.begin_with_images(prompt,label,Vec::new());
    }

    pub fn begin_with_images(&mut self,prompt:&str,label:&str,images:Vec<Arc<str>>) {
        self.open_with(|h|h.begin_with_images(prompt,label,images));
    }

    /// 运行中追加的回显，不清空原任务轮的待标记序号。
    pub fn steered_with_images(&mut self,prompt:&str,label:&str,images:Vec<Arc<str>>) {
        self.open_with(|h|h.steered_with_images(prompt,label,images));
    }

    fn open_with(&mut self,open:impl FnOnce(&mut History)) {
        let start = self.history.rows.len();
        self.invalidate_tail();
        open(&mut self.history);
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        self.start_clock();
        self.select = None;
        self.tail();
        self.nav_top = self.history.questions.len().saturating_sub(self.nav_count());
    }

    pub fn received(&mut self,task:Option<&str>,agent:&str,answers:&[(String,String)],follow:bool) {
        let start=self.history.rows.len();
        self.invalidate_tail();
        self.history.received(task,agent,answers);
        self.include_rows(start,follow);
        self.start_clock();
    }

    fn start_clock(&mut self) {
        let answer=self.history.rows.len().checked_sub(2).filter(|&i|self.history.rows[i].kind==Kind::Answer);
        self.clock=answer.map(|i|(i,std::time::Instant::now()));
    }

    /// 在正文内联协作块末尾加一行操作。文字只作排版占位，绘制时按当前状态画成可点的链接。
    pub fn relay_action_row(&mut self,entry:usize,follow:bool) {
        // 占位文字取较宽的一组，暂停与继续切换时不越出可点区域。
        self.turn_info(&relay_action_labels(crate::language::is_en()).join("   "),follow);
        self.relay_actions.insert(self.history.rows.len()-1,entry);
    }

    /// 内联操作行上点中的操作：(协作记录序号, 操作 0–3)。
    pub fn relay_action_at(&self,x:f32,y:f32)->Option<(usize,usize)> {
        if self.overlay_open() || !(self.header..self.header+self.height).contains(&y) { return None }
        let (i,dy)=self.index_at(y)?;
        let (row,detail)=self.order[i];
        let entry=*self.relay_actions.get(&row)?;
        if detail!=0 || dy>=self.cache.get(&i)?.height { return None }
        let x=x-self.left;
        let live=self.action_states.get(&row).is_some_and(|v|v.0);
        self.action_areas(i).into_iter().take(if live { 4 } else { 2 }).position(|r|(r[0]..r[0]+r[2]).contains(&x) && (r[1]..r[1]+r[3]).contains(&dy)).map(|n|(entry,n))
    }

    /// 测试用：可见内联操作的中心点 (协作记录序号, 操作, x, y)。
    #[cfg(test)]
    pub fn relay_action_points(&self)->Vec<(usize,usize,f32,f32)> {
        self.visible.iter().filter(|&&(i,_)|self.order[i].1==0).filter_map(|&(i,y)|{
            let entry=*self.relay_actions.get(&self.order[i].0)?;
            Some(self.action_areas(i).into_iter().enumerate().map(move|(n,r)|(entry,n,self.left+r[0]+r[2]/2.,self.header+y+r[1]+r[3]/2.)).collect::<Vec<_>>())
        }).flatten().collect()
    }

    /// 各操作相对本行左上角的完整矩形。由 measure 按当前语言与字体整体排布，绘制与点击共用。
    fn action_areas(&self,i:usize)->Vec<[f32;4]> {
        self.cache.get(&i).map_or(Vec::new(),|line|line.actions.clone())
    }

    /// 测试用：可见内联操作的完整矩形、实际要画的文字与按当前字体量出的文字宽度。
    #[cfg(test)]
    pub fn relay_action_boxes(&self,fonts:&Fonts)->(f32,Vec<([f32;4],&'static str,f32)>) {
        (self.width,self.visible.iter().filter(|&&(i,_)|self.order[i].1==0 && self.relay_actions.contains_key(&self.order[i].0)).flat_map(|&(i,_)|{
            let paused=self.action_states.get(&self.order[i].0).is_some_and(|v|v.1);
            self.action_areas(i).into_iter().zip(relay_action_labels(paused)).map(|(r,label)|(r,label,caption_width(fonts,label))).collect::<Vec<_>>()
        }).collect())
    }

    pub fn turn_info(&mut self,text:&str,follow:bool) {
        let start=self.history.rows.len();
        self.history.line(Kind::Label,text);
        self.include_rows(start,follow);
    }


    /// 旧现场没有轮次定位时的退路：只有恰好一条标记能被改写时才改；多条候选时无法确定对应哪一轮，不改。
    pub fn retag_unique(&mut self,change:impl Fn(&str)->Option<String>)->Option<(String,String)> {
        let labels=(0..self.history.rows.len()).filter(|&i|self.history.rows[i].kind==Kind::Label).collect::<Vec<_>>();
        let mut found=None;
        for i in labels {
            let Some(text)=change(self.history.text(i)) else { continue };
            if found.is_some() { return None }
            found=Some((i,text));
        }
        let (row,text)=found?;
        Some(self.rewrite_label(row,text))
    }

    /// 按收到任务轮的序号改写该轮的结束标记，不会误改同步号的其他轮次。
    pub fn retag_note(&mut self,ordinal:usize,change:impl Fn(&str)->Option<String>)->Option<(String,String)> {
        let row=*self.history.note_rows.get(&ordinal)?;
        if self.history.rows.get(row)?.kind!=Kind::Label { return None }
        let text=change(self.history.text(row))?;
        Some(self.rewrite_label(row,text))
    }

    /// 收到任务轮的结束标记当前的文字。
    pub fn note_text(&mut self,ordinal:usize)->Option<String> {
        let row=*self.history.note_rows.get(&ordinal)?;
        if self.history.rows.get(row)?.kind!=Kind::Label { return None }
        Some(self.history.text(row).to_owned())
    }

    pub(crate) fn rewrite_label(&mut self,row:usize,text:String)->(String,String) {
        let old=self.history.text(row).to_owned();
        self.history.rewrite(row,text.clone());
        let i=self.order.partition_point(|&(n,_)|n<row);
        if self.order.get(i).is_some_and(|&(n,d)|n==row && d==0) { self.invalidate(i); }
        (old,text)
    }

    /// 写下本轮结束标记。本轮是收到任务轮时返回它的序号，供保存与之后按轮次改写。
    pub fn turn_note(&mut self,text:&str,follow:bool)->Option<usize> {
        let n=self.history.note_turn();
        self.turn_info(text,follow);
        n
    }

    // 只保留当前打开的阅读器内最近 12 MiB 的逐轮差异，不从工作区推测谁改了哪些行。
    pub fn keep_patch(&mut self,diff:&Arc<str>) {
        if diff.is_empty() || self.history.rows.is_empty() { return }
        let mut size=self.patches.values().map(|p|p.len()).sum::<usize>()+diff.len();
        while size>12*1024*1024 {
            let Some((_,old))=self.patches.pop_first() else { return };
            size-=old.len();
        }
        self.patches.insert(self.history.rows.len()-1,diff.clone());
    }

    /// 回执行按绘制时的正文列命中，与画出的文字和右侧状态同一边界。
    pub fn receipt_at(&self,x:f32,y:f32)->Option<(usize,usize)> {
        if x<self.left || x>=self.left+self.width { return None }
        let (i,dy)=self.index_at(y)?;
        let (row,detail)=self.order[i];
        if detail!=0 || dy>=self.cache.get(&i)?.height { return None }
        self.receipts.get(&row).copied()
    }

    pub fn patch_at(&self,x:f32,y:f32)->Option<usize> {
        if !(self.left+self.width-86. ..self.left+self.width).contains(&x) { return None }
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
        let follow=follow && !self.scrolling();
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        if follow && !self.searching() && self.select.is_none() { self.end=true; }
        if !follow { self.fresh=true; }
    }

    pub fn scrolling(&self)->bool { matches!(self.anchor,Some(Anchor::Scroll)) }

    pub fn following(&self) -> bool {
        if self.navigation.located || self.navigation.inputs.is_some() || self.navigation.zoom.is_some() || self.centered || self.select.is_some() || self.searching() { return false }
        if self.end { return true }
        if matches!(self.anchor,Some(Anchor::Scroll|Anchor::Text(..))) { return false }
        let Some(&(i,y)) = self.visible.last() else { return false };
        i+1 == self.order.len() && self.cache.get(&i).is_some_and(|line| y+line.height+self.work_tail(i,line.height) <= self.height+0.5)
    }

    pub fn append(&mut self, chunk: &str, follow: bool) -> bool {
        let follow=follow && !self.scrolling();
        let start = self.history.rows.len();
        let visible = self.visible.last().is_some_and(|(i,_)| *i+1==self.order.len());
        self.invalidate_tail();
        self.history.append(chunk);
        let reflow=self.sync_shrunk(start);
        self.order.extend((start..self.history.rows.len()).map(|i|(i,0)));
        if follow && !self.searching() { self.end = true; }
        let first_unseen=!follow && !self.fresh;
        if !follow { self.fresh=true; }
        visible || follow || first_unseen || reflow
    }

    /// 派单指令头跨在超长空白拆出的续行上时，历史会收掉这些续行。去掉指向已删行的位置，
    /// 并让主题收齐或结束定稿后已展开的派单明细重新读取。
    fn sync_shrunk(&mut self,before:usize)->bool {
        let len=self.history.rows.len();
        let mut redraw=len<before;
        if len<before {
            let cut=self.order.partition_point(|&(n,_)|n+1<len);
            self.order.truncate(cut);
            self.order.extend((len.saturating_sub(1)..len).map(|i|(i,0)));
            self.invalidate(cut);
            self.cache.retain(|&i,_|i<cut);
            if matches!(self.anchor,Some(Anchor::Text((row,_),_)) if row>=cut) { self.anchor=None; }
            self.visible.clear();
            self.first=self.first.min(self.order.len().saturating_sub(1));
            if self.select.is_some_and(|(a,b)|a.0>=self.order.len() || b.0>=self.order.len()) { self.select=None; }
        }
        for row in std::mem::take(&mut self.history.stale) {
            if self.expanded.contains(&row) { self.refresh.insert(row); }
        }
        // 包括分隔线到达后才确定的表头。只丢弃修改过的行，保留其余布局。
        let reflow=std::mem::take(&mut self.history.reflow);
        for row in reflow {
            let i=self.order.partition_point(|&(n,_)|n<row);
            if self.order.get(i).is_some_and(|&(n,_)|n==row) {
                // 屏幕外新增的单元格也可能撑宽眼前这张表；只重排受影响的表格。
                let after=if let Some((_,end))=self.history.table(row) {
                    let after=self.order.partition_point(|&(n,_)|n<end);
                    self.cache.retain(|&j,_|j<i || j>=after);
                    after
                } else { i+1 };
                redraw|=self.visible.iter().any(|&(j,_)|(i..after).contains(&j));
                self.invalidate(i);
                #[cfg(test)]
                self.dropped.push(row);
            }
        }
        if redraw { self.visible.clear(); }
        redraw
    }

    fn invalidate_tail(&mut self) {
        let tail = self.order.partition_point(|&(n,_)|n+1<self.history.rows.len());
        self.invalidate(tail);
    }

    fn invalidate(&mut self, i: usize) {
        if i<=self.fence.first { self.fence=Fence::default(); }
        else { self.fence.after.truncate(i-self.fence.first); }
        self.cache.remove(&i);
        self.results=None;
        if let Some(s)=&mut self.search && s.next>i {
            s.rows.truncate(s.rows.partition_point(|&(row,_)|row<i));
            s.total=s.rows.last().map_or(0,|v|v.1);
            s.next=i;
            s.scanned=0;
        }
    }

    pub fn tool_output(&mut self,item:&str,delta:&str) {
        if let Some(row)=self.history.tool_output(item,delta) && self.expanded.contains(&row) {
            self.refresh.insert(row);
        }
    }

    pub fn operation(&mut self, op: Operation, follow: bool) -> &str {
        let follow=follow && !self.scrolling();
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
        &self.history.rows[row].text
    }

    pub fn finish(&mut self, stopped: bool) {
        if let Some((row,started))=self.clock.take() && !stopped { self.durations.insert(row,started.elapsed().as_secs_f32()); }
        self.invalidate_tail();
        let before=self.history.rows.len();
        let finished=self.history.finish(stopped);
        self.sync_shrunk(before);
        for row in finished {
            self.group_tools(row);
        }
    }

    pub fn new(history: History) -> Self {
        let order = (0..history.rows.len()).map(|i| (i,0)).collect();
        let mut reader=Self { header:HEADER,history,double:None,grab:0.,code_pan:Default::default(),tool_width:43.,scroll_hot:false, order, batches:Default::default(), expanded: HashSet::new(), cache: HashMap::new(), fence:Default::default(), nav_labels: HashMap::new(), first: 0, offset: 0., nav_top: 0, nav: 0.,nav_preference:None,fresh:false,
            width: 0., fonts:0, font_size:0., work:0., single:false, left:16., spread:0., english:false, height: 0., end: false, visible: Vec::new(), select: None, requested: None, copying:false, refresh:HashSet::new(), search: None, results:None, centered: false, anchor:None,nav_active:None,navigation:Navigation::default(),patches:Default::default(),receipts:Default::default(),clock:None,durations:HashMap::new(),receipt_states:HashMap::new(),relay_actions:Default::default(),action_states:HashMap::new(),view_key:None,live:Vec::new(),unread_row:None,unread_hint:false,hint_area:None,
            #[cfg(test)]
            dropped:Vec::new() };
        if !reader.history.tools.is_empty() { reader.rebuild_tools(0,reader.history.rows.len(),false); }
        reader
    }

    pub fn jump(&mut self, n: usize) {
        self.jump_visible(self.order.partition_point(|&(row,_)|row<n));
    }

    fn jump_visible(&mut self,n:usize) {
        self.close_overlay();
        self.clear_search();
        self.first = n.min(self.order.len().saturating_sub(1));
        self.offset = 0.;
        self.end = false;
        // 上一帧的可见行已不在视口：重新排版前不再按它判断看到了哪里。
        self.visible.clear();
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

    fn block_first(&self,i:usize)->bool {
        i==0 || self.row(i).number==Some(1) || !code_like(self.row(i-1).kind)
    }

    fn block_last(&self,i:usize)->bool {
        i+1>=self.order.len() || self.row(i+1).number==Some(1) || !code_like(self.row(i+1).kind)
    }

    // 子代理展开的详情整体右移，与上方的子代理卡片形成从属关系。
    fn indent(&self,i:usize)->f32 {
        let (row,inner)=self.order[i];
        if inner!=0 && inner!=BATCH && self.history.agent_rows.contains_key(&row) { AGENT_INDENT } else { 0. }
    }

    // 长提问折叠成的原文卡片属于提问本身，画在用户气泡里。
    fn in_bubble(&self,i:usize)->bool {
        let row=self.row(i);
        row.kind==Kind::User || self.order[i].1==0 && row.kind==Kind::Tool && i>0 && self.row(i-1).kind==Kind::User
            && ["原文 · ","Full text · "].iter().any(|p|row.text.starts_with(p))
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
        let sticky=(3. ..27.).contains(&(y-self.header)) && self.sticky().is_some();
        let right=if sticky { self.wide_right() } else { let (sx,sw)=self.span(i); sx+sw };
        if !(right-74. ..right-6.).contains(&x) { return None }
        if sticky && let Some(head)=self.sticky() { return self.block_text(head) }
        if !(3. ..27.).contains(&dy) || dy>=self.cache.get(&i)?.height { return None }
        if self.row(i).kind==Kind::Answer {
            let mut answer=String::new();
            for n in i+1..self.order.len() {
                if matches!(self.row(n).kind,Kind::Answer|Kind::User|Kind::Heading) { break }
                if self.order[n].1!=0 || !matches!(self.row(n).kind,Kind::Text|Kind::Code|Kind::Add|Kind::Remove|Kind::Table|Kind::Markdown(_)) { continue }
                if !answer.is_empty() && !self.row(n).continued { answer.push_str("\r\n"); }
                answer+=&self.text(n);
            }
            return Some(answer)
        }
        self.block_text(i)
    }

    fn clear_search(&mut self) {
        self.navigation.located=false;
        self.anchor=None;
        self.search = None;
        self.results=None;
        self.centered = false;
    }

    /// 当前视口最上方的记录行，重建同一份内容时用来恢复阅读位置。
    pub fn top_row(&self)->Option<usize> { self.order.get(self.first).map(|&(row,_)|row).filter(|&row|row>0) }

    /// 顶行在视口里的行内偏移（像素）。与 top_row 一起保存，重建后用 place 原样恢复，不跳到行首。
    pub fn top_offset(&self)->f32 { self.offset }

    /// 视口里最靠后的记录行。跟随到底时为末行；刚跳转、尚未重新排版时至少按顶行算。
    pub fn last_seen_row(&self)->Option<usize> {
        let rows=self.history.rows.len();
        if rows==0 { return None }
        if self.end { return Some(rows-1) }
        let top=self.order.get(self.first).map(|r|r.0);
        let bottom=self.visible.last().and_then(|&(i,_)|self.order.get(i)).map(|r|r.0);
        top.into_iter().chain(bottom).max().map(|r|r.min(rows-1))
    }

    /// 这一记录行是否在上一帧画出的视口里。刚跳转、尚未重新排版时为否。
    pub fn shows_row(&self,row:usize)->bool {
        let mut rows=self.visible.iter().filter_map(|&(i,_)|self.order.get(i).map(|r|r.0));
        // 刚跳转、尚未重新排版：跳到的那一行就是视口顶行。
        let Some(first)=rows.next() else { return !self.end && self.order.get(self.first).is_some_and(|r|r.0==row) };
        let last=rows.next_back().unwrap_or(first);
        (first.min(last)..=first.max(last)).contains(&row)
    }

    /// 视口已越过这一记录行。跟随到底而尚未排版过时按越过算。
    pub fn passed(&self,row:usize)->bool {
        let rows=self.visible.iter().filter_map(|&(i,_)|self.order.get(i).map(|r|r.0));
        match rows.fold(None,|acc:Option<(usize,usize)>,r|Some(acc.map_or((r,r),|(lo,hi)|(lo.min(r),hi.max(r))))) {
            // 跟随到底时上一帧之后又追加了内容：这一行还没排版，下一帧画的是末屏，同样按越过算。
            Some((top,bottom))=>top>row || self.end && bottom<row,
            None if self.end=>true,
            None=>self.order.get(self.first).is_some_and(|r|r.0>row),
        }
    }

    /// 视口真的到了正文末尾。刚跳转、尚未重新排版时为否。
    pub fn sees_end(&self)->bool {
        if self.history.rows.is_empty() || self.end { return true }
        let Some(&(i,y))=self.visible.last() else { return false };
        i+1==self.order.len() && self.cache.get(&i).is_some_and(|line|y+line.height<=self.height+0.5)
    }

    /// 视口最后一行是否整行可见。长段落只露出开头时为否，这一行后面的内容不算看过。
    pub fn last_row_whole(&self)->bool {
        if self.end { return true }
        let Some(&(i,y))=self.visible.last() else { return true };
        self.cache.get(&i).is_some_and(|line|y+line.height<=self.height+0.5)
    }

    /// 点中顶部的「回到未读」。
    pub fn hint_at(&self,x:f32,y:f32)->bool {
        self.unread_hint && self.hint_area.is_some_and(|[l,t,w,h]|(l..l+w).contains(&x) && (t..t+h).contains(&y))
    }

    /// 跳到第 n 行并保留行内偏移。
    pub fn place(&mut self,n:usize,offset:f32) {
        self.jump(n);
        self.offset=offset;
    }

    pub fn tail(&mut self) { self.close_overlay(); self.clear_search(); self.select = None; self.end = true; self.fresh=false; self.nav_active=None; }

    pub fn manual_tail(&mut self) {
        self.tail();
        self.anchor=Some(Anchor::Scroll);
    }

    pub fn scroll(&mut self, dy: f32) {
        if let Some(inputs)=&mut self.navigation.inputs { inputs.scroll(dy); return }
        if self.navigation.zoom.is_some() { return }
        self.anchor=Some(Anchor::Scroll);
        self.navigation.located=false;
        self.centered=false;
        self.search=None;
        self.offset += dy;
        self.end = false;
    }


    fn code_tokens(&mut self,i:usize,source:&str)->Vec<(u32,u32,Tone)> {
        if self.fence.after.is_empty() || i<self.fence.first || i>self.fence.first+self.fence.after.len() || self.block_first(i) {
            let mut first=i;
            while !self.block_first(first) { first-=1; }
            let lang=if first>0 && self.row(first-1).kind==Kind::Label { Lang::of_label(&self.text(first-1)) } else { Lang::Plain };
            self.fence=Fence { first,lang,after:Vec::new() };
        }
        let lang=self.fence.lang;
        let index=i-self.fence.first;
        while self.fence.after.len()<index {
            let n=self.fence.first+self.fence.after.len();
            let mut open=self.fence.after.last().copied().unwrap_or_default();
            let s=self.text(n);
            if open!=Open::None || lang.opens(&s) { highlight::scan(&s,lang,&mut open); }
            self.fence.after.push(open);
        }
        let mut open=if index==0 { Open::None } else { self.fence.after[index-1] };
        let tokens=highlight::utf16(source,highlight::scan(source,lang,&mut open));
        if index==self.fence.after.len() { self.fence.after.push(open); }
        tokens
    }

    fn row(&self, i: usize) -> &Row {
        let (index, inner) = self.order[i];
        if inner==BATCH { return &self.batches[&index].label }
        let r = &self.history.rows[index];
        if inner == 0 { r } else { &r.details.as_ref().unwrap()[inner-1] }
    }

    /// 第 i 行的左缘与宽度：限宽时代码块、差异、表格向两侧各放宽一半，最多到 960；其余行与正文同宽。
    pub(super) fn span(&self,i:usize)->(f32,f32) {
        if self.spread>0. && self.order[i].1!=BATCH && (code_like(self.row(i).kind) || self.row(i).kind==Kind::Table || self.block_at(i)) {
            (self.left-(self.spread/2.).floor(),self.width+self.spread)
        } else { (self.left,self.width) }
    }

    /// 放宽行的右缘，吸顶「复制代码」按钮用。
    fn wide_right(&self)->f32 { self.left-(self.spread/2.).floor()+self.width+self.spread }

    /// 测试用：正文左缘与宽度。
    #[cfg(test)]
    pub fn column(&self)->(f32,f32) { (self.left,self.width) }

    fn text(&mut self, i: usize) -> Cow<'_,str> {
        let (n, inner) = self.order[i];
        if inner!=0 { return self.row(i).text.as_str().into() }
        let kind=self.history.rows[n].kind;
        let text=self.history.text(n);
        match kind {
            Kind::Tool=>crate::history::operation::shown(text),
            // 讨论里最后那行表态是写给工作台认的，界面上换成一句话。
            Kind::Text if crate::relay_text::stance_line(text)=>crate::relay_text::stance_text(text).map_or(text.into(),Cow::from),
            _=>text.into(),
        }
    }

    fn measure(&mut self, i: usize, fonts: &Fonts) -> Result<f32> {
        if let Some(line) = self.cache.get(&i) { return Ok(line.height+self.work_tail(i,line.height)) }
        self.tool_width=fonts.tool_width;
        let row = self.row(i);
        let full=self.span(i).1;
        let w = if self.order[i].1==BATCH { full-72. } else if row.kind == Kind::Tool { full-tool_slots(fonts.tool_width)[0].0-4. } else if self.block_at(i) { full-78. } else { full };
        let w = w-self.indent(i);
        let (kind,number)=(row.kind,row.number);
        let mut line = Line::new(kind,&self.text(i),fonts,w,number)?;
        if kind==Kind::Code { line.tokens=self.code_tokens(i,&line.cells[0].source); }
        if kind==Kind::Table && self.order[i].1==0 && let Some((weights,_))=self.history.table(self.order[i].0) && line.cells.len()<=weights.len() {
            let mut x=0.;
            line.height=21.+line.pad*2.;
            for (cell,span) in line.cells.iter_mut().zip(columns::spans(w,weights)) {
                cell.left=x;
                let mut m=DWRITE_TEXT_METRICS::default();
                unsafe { cell.layout.SetMaxWidth((span-24.).max(1.))?; cell.layout.GetMetrics(&mut m)?; }
                line.height=line.height.max(m.height.ceil()+line.pad*2.);
                x+=span;
            }
        }
        if self.order[i].1==BATCH { line.height=36.; }
        if self.order[i].1==0 && self.relay_actions.contains_key(&self.order[i].0) {
            (line.actions,line.height)=action_layout(fonts,w)?;
        }
        // 代码块和差异块共用底板：首行上边距，末行下边距和块外留白。
        if code_like(kind) && self.block_first(i) { line.pad+=BLOCK_PAD; line.height+=BLOCK_PAD; line.band.0=BLOCK_PAD; }
        if code_like(kind) && self.block_last(i) { line.height+=BLOCK_PAD+BLOCK_GAP; line.band.1=BLOCK_PAD; line.outer=BLOCK_GAP; }
        if kind==Kind::Text && self.order[i].1==0 && i+1<self.order.len() && line.cells.iter().all(|c|c.len==0) {
            let twice=i>0 && self.order[i-1].1==0 && self.row(i-1).kind==Kind::Text && self.text(i-1).is_empty();
            line.height=if twice { 0. } else { paragraph(fonts) };
        }
        if self.image_row(i).is_some() { line.height+=navigation::PREVIEW; }
        let height = line.height;
        if matches!(kind,Kind::Code|Kind::Add|Kind::Remove) {
            let block=self.code_start(i);
            line.pan.set(self.code_pan.get(&block).copied().unwrap_or_default());
        }
        self.cache.insert(i, line);
        Ok(height+self.work_tail(i,height))
    }

    fn layout(&mut self, fonts: &Fonts) -> Result<()> {
        if self.order.is_empty() { self.visible.clear(); return Ok(()) }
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
        self.nav>0. && !self.overlay_open() && (x-self.nav).abs()<=5. && (self.header..self.header+self.height).contains(&y)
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
    /// 运行中在对话末尾留出一行工作提示的高度。只加在最后一行的排版高度上，不写进正文、复制或搜索。
    pub fn set_work(&mut self,height:f32) { self.work=height; }

    // 回复抬头下预留的空行：工作提示直接画在这一行，不再另占一行。
    fn reserved(&self,i:usize)->bool {
        i>0 && i+1==self.order.len() && self.row(i-1).kind==Kind::Answer && self.row(i).kind==Kind::Text && self.row(i).text.is_empty()
    }

    fn work_tail(&self,i:usize,height:f32)->f32 {
        if self.work<=0. || i+1!=self.order.len() { return 0. }
        if self.reserved(i) { (self.work-height).max(0.) } else { self.work }
    }

    /// 工作提示行完整在视口内时返回它的 (左缘, 顶边, 宽度)，否则为 None。窗口据此决定底部状态条是否接管。
    pub fn work_line(&self)->Option<(f32,f32,f32)> {
        if self.work<=0. || self.navigation.inputs.is_some() || self.navigation.zoom.is_some() { return None }
        let &(i,y)=self.visible.last()?;
        if i+1!=self.order.len() { return None }
        let line=self.cache.get(&i)?;
        let top=if self.reserved(i) { y } else { y+line.height };
        (top>=-0.5 && top+self.work<=self.height+0.5).then_some((self.left,self.header+top,self.width))
    }

    // 提问面板只量到高度上限，复用随后绘制用的行缓存。避免长问题每帧从头排到末尾。
    pub fn fit_rows(&mut self,fonts:&Fonts,w:f32,limit:f32)->Result<f32> {
        self.prepare_contents(fonts,w,self.height)?;
        let mut height=8.;
        for i in 0..self.order.len() {
            height+=self.measure(i,fonts)?;
            if height>=limit { return Ok(limit) }
        }
        Ok(height.min(limit))
    }

    pub fn viewport_height(&self)->f32 { self.height }

    fn prepare_contents(&mut self,fonts:&Fonts,w:f32,height:f32)->Result<()> {
        let avail=(w-self.nav-44.).max(96.);
        let width=if self.single { avail.min(READ_MAX) } else { avail };
        let spread=(avail.min(WIDE_MAX)-width).max(0.);
        self.left=self.nav+16.+((avail-width)/2.).floor();
        if self.centered { self.anchor=None; }
        else if self.end { self.anchor=Some(Anchor::Tail); }
        let reflow=width!=self.width || spread!=self.spread || self.fonts!=fonts.id || self.english!=crate::language::is_en();
        if reflow || height!=self.height {
            if self.anchor.is_none() && !self.centered && (self.first>0 || self.offset>0.) && self.following() {
                self.anchor=Some(Anchor::Tail);
            }
            if !self.centered && self.anchor.is_none() && !self.visible.is_empty() && let Some(line)=self.cache.get(&self.first) {
                // 表格某一列可能已经结束，取最接近视口上沿的字。
                let pos=(0..line.cells.len()).map(|i|line.hit(self.width,(i as f32+0.01)*self.width/line.cells.len() as f32,self.offset+1.))
                    .min_by_key(|&pos|(line.glyph_center(pos)-self.offset).abs() as u32).unwrap_or(0);
                self.anchor=Some(Anchor::Text((self.first,pos),line.glyph_center(pos)-self.offset));
            }
            if reflow {
                self.cache.clear();
                self.nav_labels.clear();
                (self.fonts,self.font_size)=(fonts.id,fonts.metrics.body);
                self.english=crate::language::is_en();
            }
            self.width = width;
            self.spread = spread;
            if let Some(Anchor::Text((row,pos),y))=self.anchor {
                self.first=row;
                self.measure(row,fonts)?;
                self.offset=(self.cache[&row].glyph_center(pos)-y).max(0.);
            } else if matches!(self.anchor,Some(Anchor::Tail)) { self.end=true; }
        }
        self.height=height;
        Ok(())
    }

    fn draw_contents(&mut self,p:&Paint,w:f32,h:f32,main:bool)->Result<()> {
        self.live.clear();
        self.prepare_contents(p.fonts,w,(h-FOOT-self.header).max(1.))?;
        let width=self.width;
        self.layout(p.fonts)?;
        if self.scrolling() { self.anchor=None; }
        if self.following() { self.fresh=false; }
        if self.nav > 0. {
            let nav=self.nav;
            p.fill(0.,self.header,nav,self.height,PAL.panel);
            p.fill(nav-1.,self.header,1.,self.height,PAL.line);
            p.round(nav-2.,self.header+self.height*0.5-18.,3.,36.,1.5,PAL.track);
            p.line(12.,self.header+10.,nav-88.,&format!("{} · {}",crate::language::tr("我的提问","My prompts"),self.history.questions.len()),&p.fonts.single_bold,PAL.muted);
            for (x,name) in [(nav-72.,"↑"),(nav-39.,"↓")] {
                p.button(x,self.header+8.,29.,27.,false);
                p.paragraph(rect(x,self.header+8.,29.,27.),name,&p.fonts.action,PAL.text);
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
                let y = self.header + 44. + (i-self.nav_top) as f32 * 36.;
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
        unsafe { p.gfx.dc.PushAxisAlignedClip(&rect(self.nav, self.header, w-self.nav, self.height), D2D1_ANTIALIAS_MODE_ALIASED); }
        // 同一次提问的多行共用底色和标记，避免视觉上被拆成几条消息。
        let mut group=None;
        for &(i,y) in &self.visible {
            if !self.in_bubble(i) { continue }
            let top=*group.get_or_insert(self.header+y);
            if i+1<self.order.len() && self.in_bubble(i+1) && self.visible.last().is_some_and(|&(j,_)|i<j)
                && self.history.questions.binary_search_by_key(&self.order[i+1].0,|q|q.0).is_err() { continue }
            let h=self.header+y+self.cache[&i].height-top;
            p.round(self.left,top+2.,width,h-4.,7.,PAL.bubble[1]);
            p.round(self.left+1.,top+3.,width-2.,h-6.,6.,PAL.bubble[0]);
            p.round(self.left,top+8.,3.,h-16.,1.5,PAL.accent);
            group=None;
        }
        // 连续代码行共用一块底板，滚动到中间时由阅读区裁剪两端。
        let mut block=None;
        for &(i,y) in &self.visible {
            if !code_like(self.row(i).kind) { continue }
            let top=*block.get_or_insert(self.header+y);
            if !self.block_last(i) && self.visible.last().is_some_and(|&(j,_)|i<j) { continue }
            let (x,width)={ let (x,w)=self.span(i); (x+self.indent(i),w-self.indent(i)) };
            let line=&self.cache[&i];
            let h=self.header+y+line.height-line.outer-top;
            block=None;
            if h<=0. { continue }
            p.round(x,top,width,h,6.,PAL.line);
            p.round(x+1.,top+1.,width-2.,h-2.,5.,PAL.code);
        }
        // 子代理详情左侧的引导线，标出从属范围。
        for &(i,y) in &self.visible {
            if self.indent(i)>0. { p.fill(self.left+AGENT_INDENT*0.5-1.,self.header+y,2.,self.cache[&i].height,PAL.edge); }
        }
        // 贴着视口各多留两行缩略图，鼠标滚轮在边界往返时直接复用。
        if let (Some(&(first,_)),Some(&(last,_)))=(self.visible.first(),self.visible.last()) {
            let rows=self.order[first].0.saturating_sub(2)..=self.order[last].0+2;
            self.navigation.thumbnails.retain(|row,_|rows.contains(row));
        }
        for &(i, y) in &self.visible {
            if let (row,BATCH)=self.order[i] {
                let batch=&self.batches[&row];
                let (x,w)=(self.left,width);
                p.round(x,self.header+y+3.,w,30.,5.,PAL.surface);
                let color=if batch.warning { PAL.neg } else if batch.label.state==State::Running { PAL.link } else { PAL.muted };
                p.chevron(x+15.,self.header+y+18.,if batch.open { 1. } else { 0. },color);
                p.paragraph(rect(x+31.,self.header+y+3.,w-83.,30.),&batch.label.text,&p.fonts.single,
                    if batch.warning { PAL.neg } else { PAL.text });
                p.paragraph(rect(x+w-51.,self.header+y+3.,47.,30.),if batch.open { crate::language::tr("收起","Hide") } else { crate::language::tr("展开","Show") },&p.fonts.caption,PAL.link);
                continue
            }
            let (row,detail)=self.order[i];
            if detail==0 && let Some((role,duration))=self.history.agent_rows.get(&row) {
                let (x,y,w)=(self.left,self.header+y+TOOL_GAP,width);
                let h=self.cache[&i].height-2.*TOOL_GAP;
                if self.history.rows[row].state==State::Running { self.live.push([x,y.max(self.header),w,(y+h).min(self.header+self.height)-y.max(self.header)]); }
                let (status,tone)=match self.history.rows[row].state {
                    State::Running=>(crate::language::tr("运行中","Running"),PAL.link),State::Passed=>(crate::language::tr("✓ 已完成","✓ Done"),PAL.pos),
                    State::Stopped=>(crate::language::tr("已停止","Stopped"),PAL.muted),State::Unknown=>(crate::language::tr("结果未知","Unknown"),PAL.muted),
                    _=>(crate::language::tr("✗ 失败","✗ Failed"),PAL.neg),
                };
                let elapsed=self.history.agents.values().find(|(r,..)|*r==row).map(|v|v.2.elapsed());
                let seconds=duration.or_else(||elapsed.map(|d|d.as_secs())).unwrap_or(0);
                let pulse=elapsed.map_or(1.,|t|0.7+0.3*(t.as_secs_f32()*5.).cos());
                p.round(x,y,w,h,6.,PAL.line);
                p.round(x+1.,y+1.,w-2.,h-2.,5.,PAL.surface);
                p.round(x+10.,y+h/2.-3.,6.,6.,3.,blend(PAL.surface,tone,pulse));
                p.label(x+22.,y+h/2.-10.,(w-185.).max(1.),&format!("{} · {role}",crate::language::tr("子代理","Subagent")),&p.fonts.single,PAL.text);
                p.line(x+w-154.,y+h/2.-10.,106.,&format!("{status} {seconds}s"),&p.fonts.single,tone);
                p.paragraph(rect(x+w-49.,y,45.,h),if self.expanded.contains(&row) { crate::language::tr("收起","Hide") } else { crate::language::tr("展开","Show") },&p.fonts.caption,PAL.link);
                continue
            }
            let range = match span {
                Some(((a,l),(b,r))) if a <= i && i <= b => (if i==a {l} else {0}, if i==b {r} else {u32::MAX}),
                _ => (0,0),
            };
            if detail==0 && self.relay_actions.contains_key(&row) {
                let (live,paused)=self.action_states.get(&row).copied().unwrap_or((false,false));
                let labels=relay_action_labels(paused);
                let x=self.left;
                // 协作结束后暂停和取消都没用了，只留原文和进度。
                for (n,r) in self.action_areas(i).into_iter().enumerate().take(if live { 4 } else { 2 }) {
                    p.round(x+r[0],self.header+y+r[1],r[2],r[3],4.,PAL.surface);
                    p.paragraph(rect(x+r[0],self.header+y+r[1],r[2],r[3]),labels[n],&p.fonts.caption,PAL.link);
                }
                continue
            }
            let indent=self.indent(i);
            let table_head=self.row(i).kind==Kind::Table && (i==0 || self.row(i-1).kind!=Kind::Table);
            let (sx,sw)=self.span(i);
            self.cache[&i].draw(p,sx+indent,self.header+y,sw-indent,self.row(i),range,self.expanded.contains(&self.order[i].0),table_head,self.results.as_ref().or(self.search.as_ref()).map(|s|s.query.as_str()));
            if main && self.order[i].1==0 && self.patches.contains_key(&self.order[i].0) {
                let x=self.left+width-86.;
                p.button(x,self.header+y+2.,83.,24.,true);
                p.paragraph(rect(x,self.header+y+2.,83.,24.),crate::language::tr("查看改动 ›","Changes ›"),&p.fonts.caption,PAL.link);
            }
            if let Some(row)=self.image_row(i) {
                let top=self.header+y+self.cache[&i].height-navigation::PREVIEW;
                self.navigation.thumbnail(p,self.left+12.,top,width-24.,row,&self.history.images[&row],main);
            }
            if main && (self.block_at(i) || self.row(i).kind==Kind::Answer) {
                let x=sx+sw-74.;
                p.round(x,self.header+y+3.,68.,23.,5.,PAL.panel);
                p.paragraph(rect(x,self.header+y+3.,68.,23.),crate::language::tr("复制整段","Copy"),&p.fonts.caption,PAL.link);
            }
            if main && self.order[i].1==0 && width>=380. && let Some(&(label,tone))=self.receipt_states.get(&self.order[i].0) {
                // 最长的是「已选择 · 待交到发起会话」和「Received · not handed off」。
                p.line_end(self.left+width-12.,self.header+y+1.5,150.,label,&p.fonts.single,tone);
            }
            // 窄栏里抬头可能很长，用时让给它。
            if self.order[i].1==0 && width>=340. && self.row(i).kind==Kind::Answer && let Some(&seconds)=self.durations.get(&self.order[i].0) {
                p.line_end(self.left+width-if main { 86. } else { 12. },self.header+y+3.,120.,&format!("{} {}",crate::language::tr("用时","Took"),duration(seconds)),&p.fonts.single,PAL.muted);
            }
        }
        // 离开期间新增内容的起点。1px 细线加一行小字，区分已读与新内容，不占正文行高。
        if main && let Some(unread)=self.unread_row && unread>0 && unread<self.history.rows.len()
            && let Some(&(_,y))=self.visible.iter().find(|&&(i,_)|self.order[i]==(unread,0)) {
            let top=self.header+y;
            let label=crate::language::tr("以下为新内容","New since you left");
            let room=caption_width(p.fonts,label)+16.;
            let label_top=divider_label_top(top,self.header,self.header+self.height);
            p.fill(self.left,top,width,1.,PAL.pos);
            p.fill(self.left+width-room-8.,label_top,room,18.,PAL.bg);
            p.paragraph(rect(self.left+width-room-8.,label_top,room,18.),label,&p.fonts.caption,PAL.pos);
        }
        // 用户在第一条未读之上翻看时，顶部给一枚轻量的「回到未读」，点一下回到分割线。
        self.hint_area=None;
        if main && self.unread_hint {
            let label=crate::language::tr("↓ 回到未读","↓ Back to unread");
            let room=caption_width(p.fonts,label)+20.;
            let area=[self.left+((width-room)/2.).max(0.).floor(),self.header+6.,room,24.];
            p.round(area[0],area[1],area[2],area[3],12.,PAL.panel);
            p.paragraph(rect(area[0],area[1],area[2],area[3]),label,&p.fonts.caption,PAL.pos);
            self.hint_area=Some(area);
        }
        if main && self.sticky().is_some() {
            let x=self.wide_right()-74.;
            p.round(x,self.header+3.,68.,23.,5.,PAL.panel);
            p.paragraph(rect(x,self.header+3.,68.,23.),crate::language::tr("复制代码","Copy"),&p.fonts.caption,PAL.link);
        }
        unsafe { p.gfx.dc.PopAxisAlignedClip(); }
        if self.visible.len()==self.order.len() && self.visible.last().is_none_or(|&(i,y)|y+self.cache[&i].height+self.work_tail(i,self.cache[&i].height)<=self.height+0.5) && self.offset<=0. { return Ok(()) }
        let (bar,thumb,_)=self.bar();
        let thickness=if self.scroll_hot { 4. } else { 2. };
        p.round(w-4.-thickness,bar,thickness,thumb,thickness/2.,if self.scroll_hot { PAL.muted } else { PAL.edge });
        Ok(())
    }

    fn index_at(&self, y: f32) -> Option<(usize, f32)> {
        let y = y - self.header;
        let &(i, top) = self.visible.iter().rev().find(|(_, at)| *at <= y)?;
        Some((i,y-top))
    }

    fn hit(&self, x: f32, y: f32) -> Option<Position> {
        let (i, dy) = self.index_at(y)?;
        let indent=self.indent(i);
        let (sx,sw)=self.span(i);
        Some((i,self.cache.get(&i)?.hit(sw-indent, x-sx-indent, dy)))
    }

    pub fn choose(&mut self,x:f32,y:f32) -> Option<usize> {
        let (i,dy)=self.index_at(y)?;
        if !(self.left..self.left+self.width).contains(&x) || dy>=self.cache.get(&i)?.height { return None }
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
        if let Some((at,px,py))=self.double.take()
            && at.elapsed().as_millis()<=unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u128
            && (x-px).abs()<5. && (y-py).abs()<5. && let Some((i,_))=self.hit(x,y) {
            self.whole_line(i);
            return false
        }
        if x < self.nav {
            if (self.header+8. ..self.header+35.).contains(&y) {
                if (self.nav-72. ..self.nav-43.).contains(&x) { self.step_question(false); }
                if (self.nav-39. ..self.nav-10.).contains(&x) { self.step_question(true); }
                return false
            }
            if (self.header+44. ..self.header+44.+36.*self.nav_count() as f32).contains(&y) {
                self.locate(self.nav_top+((y-self.header-44.)/36.) as usize);
            }
            return false
        }
        let Some((i,dy)) = self.index_at(y) else { return false };
        if !self.cache.get(&i).is_some_and(|l| dy < l.height) { return false }
        let (r, detail) = self.order[i];
        if detail==BATCH {
            if (self.left..self.left+self.width).contains(&x) && (3. ..33.).contains(&dy) {
                let b=self.batches.get_mut(&r).unwrap();
                b.open = !b.open;
                let end=b.end;
                self.rebuild_tools(r,end,false);
                self.end=false;
            }
            return false
        }
        if detail == 0 && let Some(rows) = &mut self.history.rows[r].details {
            let right=self.left+self.width;
            if !(self.left..right).contains(&x) || !(TOOL_GAP..self.cache[&i].height-TOOL_GAP).contains(&dy) { return false }
            self.copying=!self.history.agent_rows.contains_key(&r) && { let (dx,bw)=tool_slots(self.tool_width)[0]; (right-dx..right-dx+bw).contains(&x) } && (TOOL_BUTTON_Y..TOOL_BUTTON_Y+24.).contains(&dy);
            if self.copying { self.requested=Some(r); return false }
            if self.expanded.remove(&r) {
                self.refresh.remove(&r);
                self.order.drain(i+1..i+1+rows.len());
                self.fence=Fence::default();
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
        if let Some(pos) = self.hit(x,y.max(self.header)) && let Some(pair) = self.select.as_mut() { pair.1 = pos; }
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
    fn matches_in(&mut self,i:usize,query:&str,ordinal:Option<usize>)->(usize,Option<(usize,usize)>) {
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
        let line=if extra.is_empty() { &*base } else { joined=[&*base,&extra].concat(); &joined };
        let mut matches=occurrences(line,query).take_while(|(at,_)|*at<len);
        if let Some(n)=ordinal { (0,matches.nth(n)) } else { (matches.count(),None) }
    }

    fn highlight(&mut self,s:Search) {
        let n=s.rows.partition_point(|&(_,count)|count<=s.current);
        let i=s.rows[n].0;
        let within=s.current-if n==0 { 0 } else { s.rows[n-1].1 };
        let Some((at,mut end))=self.matches_in(i,&s.query,Some(within)).1 else { return };
        let start=self.text(i)[..at].encode_utf16().count() as u32;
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

    pub fn waiting_for_output(&self)->bool { self.search.as_ref().is_some_and(|s|s.pending.is_some()) }

    fn matching_detail(&self,n:usize,s:&mut Search)->Poll<Option<Vec<Row>>> {
        let source=self.history.outputs.get(&n);
        if let Some(output)=source.filter(|o|o.large()) {
            if !s.pending.as_ref().is_some_and(|p|p.current(output)) { s.pending=lookup::Pending::start(output,&s.query); }
            if let Some(p)=&s.pending {
                let result=match p.reply.try_recv() {
                    Ok(value)=>value,
                    Err(std::sync::mpsc::TryRecvError::Empty)=>return Poll::Pending,
                    Err(_)=>None,
                };
                s.pending=None;
                return Poll::Ready(result)
            }
        }
        s.pending=None;
        let loaded=source.and_then(|out|out.load().ok());
        let hit=loaded.as_ref().or(self.history.rows[n].details.as_ref()).is_some_and(|rows|lookup::matches(rows,&s.query));
        Poll::Ready(hit.then(||loaded.unwrap_or_default()))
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
                        let title=occurrences(&self.history.rows[n].text,&s.query).next().is_some();
                        let details=if title { None } else {
                            let Poll::Ready(hit)=self.matching_detail(n,&mut s) else { self.search=Some(s); return None };
                            hit
                        };
                        if title || details.is_some() {
                            self.rebuild_tools(row,end,true);
                            if let Some(rows)=details { self.expand(n,rows); }
                            break
                        }
                        s.scanned=n+1;
                        if start.elapsed().as_millis()>=3 { self.search=Some(s); return None }
                    }
                }
                s.next+=1;
                continue
            }
            if inner==0 && row>=s.scanned && self.history.tools.contains_key(&row) && !self.expanded.contains(&row) {
                let Poll::Ready(hit)=self.matching_detail(row,&mut s) else { self.search=Some(s); return None };
                if let Some(rows)=hit { self.expand(row,rows); }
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
impl Reader {
    /// 阅读顺序里的每个位置都指向现存的正文行。
    pub fn order_valid(&self)->bool { self.order.iter().all(|&(n,_)|n<self.history.rows.len()) && self.order.last().is_none_or(|&(n,_)|n+1==self.history.rows.len()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 讨论里那行表态是写给工作台认的，正文里换成一句话；用户自己写的、代码里的和认不准的照原样。
    #[test]
    fn the_stance_line_reads_as_a_sentence_in_the_members_own_chat() {
        let shown=|text:&str|{
            let mut r=Reader::new(History::default());
            r.begin("〔讨论〕坚持，有新证据","Codex");
            r.append(text,true);
            r.finish(false);
            (0..r.order.len()).map(|i|r.text(i).into_owned()).collect::<Vec<_>>()
        };
        let rows=shown("我还是这个看法。\n\n〔讨论〕坚持，有新证据");
        assert!(rows.iter().any(|s|s=="坚持原来的主张 · 拿出了新证据") && rows.iter().filter(|s|s.contains("〔讨论〕")).count()==1,"{rows:?}");
        assert!(shown("```text\n〔讨论〕坚持，有新证据\n```").iter().filter(|s|s.contains("〔讨论〕坚持")).count()==2);
        assert!(shown("〔讨论〕坚持 或 改主意，有新证据").iter().any(|s|s=="〔讨论〕坚持 或 改主意，有新证据"));
        crate::language::set(true);
        let english=shown("Same view.\n\n〔Debate〕changed my mind, no new evidence");
        crate::language::set(false);
        assert!(english.iter().any(|s|s=="Changed its mind · no new evidence"),"{english:?}");
    }

    // 只认行首标签加冒号，三类锚点分别用青、红、橙，普通叙述不染色。
    #[test]
    fn conclusion_problem_and_decision_labels_get_a_quiet_anchor() {
        for (text,expect) in [("结论：可以进入阶段 3",Some((Mark::Conclusion,3))),("**结论**：通过",Some((Mark::Conclusion,7))),("- 阻塞：缺少权限",Some((Mark::Problem,5))),
            ("错误: 编译失败",Some((Mark::Problem,3))),("待确认：是否保留旧格式",Some((Mark::Decision,4))),("Decision needed: keep it?",Some((Mark::Decision,16))),
            ("Summary: done",Some((Mark::Conclusion,8))),("这个结论：不是标签",None),("结论是可以",None),("> 结论：引用里不标",None),("普通一行",None)] {
            let got=mark(text);
            if text.starts_with('>') { assert!(Line::new(Kind::Text,text,&Fonts::new().unwrap(),400.,None).unwrap().mark.is_none()); continue }
            assert_eq!(got,expect,"{text}");
        }
        for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
            PAL.set(theme);
            for m in [Mark::Conclusion,Mark::Problem,Mark::Decision] { assert!(contrast(m.tone(),PAL.bg)>=4.5,"{theme:?} {m:?}"); }
        }
        PAL.set(Theme::Warm);
    }

    // 阅读双字体下，裸路径与文件链接和反引号路径一样用等宽字体，网页链接与普通正文跟随比例字体。
    #[test]
    fn bare_paths_and_file_links_use_the_mono_face_like_inline_code() {
        let prose=crate::style::PROSE.get();
        crate::style::PROSE.set(true);
        let fonts=Fonts::new().unwrap();
        assert!(fonts.prose_on);
        let family=|layout:&IDWriteTextLayout,at:u32|unsafe {
            let mut name=[0u16;64];
            layout.GetFontFamilyName(at,&mut name,None).unwrap();
            String::from_utf16_lossy(&name[..name.iter().position(|&c|c==0).unwrap_or(64)])
        };
        let mono=unsafe { fonts.mono_face.to_string().unwrap() };
        let text="改了 src/bin/deckline-workbench/window/tabs.rs:128 和 [tabs.rs](file:///C:/a/b/tabs.rs) 见 https://example.com/a 及 `src/a/b/c/d.rs`";
        let line=Line::new(Kind::Text,text,&fonts,900.,None).unwrap();
        let cell=&line.cells[0];
        let files=cell.links.iter().filter(|l|matches!(l.target,links::Target::File{..})).collect::<Vec<_>>();
        assert_eq!(files.len(),3,"裸路径、文件链接和反引号路径");
        for link in files {
            let r=link.range();
            assert_eq!(family(&cell.layout,r.startPosition+r.length-1),mono,"{}",link.label);
        }
        let web=cell.links.iter().find(|l|matches!(l.target,links::Target::Web(_))).unwrap();
        assert_ne!(family(&cell.layout,web.range().startPosition+1),mono,"网页链接跟随正文");
        assert_ne!(family(&cell.layout,0),mono,"正文仍是比例字体");
        let code=cell.emphasis.iter().find(|(_,code)|*code).unwrap().0;
        assert_eq!(family(&cell.layout,code.startPosition+1),mono,"反引号路径");
        crate::style::PROSE.set(prose);
    }

    #[test]
    fn jumping_into_comments_and_repainting_never_crosses_a_fence() {
        let mut h=History::default();
        h.begin("检查","Codex");
        h.append("~~~rust\n/*\nif in for\n*/ let x\n/*\n~~~\n~~~rust\nreturn\n~~~\n");
        h.finish(false);
        let mut r=Reader::new(h);
        let f=Fonts::from_metrics(METRICS).unwrap();
        let code=(0..r.order.len()).filter(|&i|r.row(i).kind==Kind::Code).collect::<Vec<_>>();
        for index in [1,2,3,4,1,0,1] {
            let i=code[index];
            r.cache.clear();
            r.measure(i,&f).unwrap();
            let tokens=&r.cache[&i].tokens;
            match index {
                1=>assert_eq!(tokens,&[(0,9,Tone::Comment)]),
                2=>assert_eq!(tokens,&[(0,2,Tone::Comment),(3,3,Tone::Keyword)]),
                4=>assert_eq!(tokens,&[(0,6,Tone::Keyword)]),
                _=>assert_eq!(tokens,&[(0,2,Tone::Comment)]),
            }
        }
    }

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
    fn deep_replacing_a_search_or_updating_a_stream_discards_old_results() {
        let mut r=Reader::new(History::default());
        r.begin("测试大输出","Codex");
        let item=|state|Operation::local("one","Bash","工具".into(),state,"demo","");
        r.operation(item(State::Running),true);
        r.tool_output("one",&format!("{}旧关键词\n", "abcdef0123456789\n".repeat(10000)));
        let waiting=|r:&mut Reader|{
            let start=std::time::Instant::now();
            while !r.waiting_for_output() {
                assert!(r.searching() && start.elapsed().as_secs()<5);
                r.search_slice();
            }
        };
        r.start_search("旧关键词".into());
        waiting(&mut r);
        r.start_search("最后的新关键词".into());
        waiting(&mut r);
        r.tool_output("one","最后的新关键词\n");
        r.operation(item(State::Passed),true);
        let start=std::time::Instant::now();
        while r.searching() {
            r.search_slice();
            if r.waiting_for_output() { std::thread::sleep(std::time::Duration::from_millis(1)); }
            assert!(start.elapsed().as_secs()<5);
        }
        assert_eq!(r.selected(),"最后的新关键词");
        assert!(r.order_valid());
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
            Operation::new(crate::json::Json::parse(raw).unwrap(),done).unwrap()
        };
        r.operation(item(false),true);
        let at=r.history.rows.len()-1;
        let source=r.history.outputs[&at].clone();
        r.rebuild_tools(at,at+1,true);
        r.expand(at,source.load().unwrap());
        for delta in ["first","\nsecond"] { r.tool_output("a",delta); }
        assert!(r.refresh.remove(&at));
        assert!(!source.same_version(&r.history.outputs[&at]));
        let source=r.history.outputs[&at].clone();
        assert_eq!(source.load().unwrap().last().unwrap().text,"second");
        r.append("继续读这里",false);
        r.start_search("继续读这里".into());
        while r.searching() { r.search_slice(); }
        r.operation(item(true),false);
        assert_eq!(r.history.outputs[&at].load().unwrap().iter().filter(|r|r.text=="first").count(),1);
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
        r.down(10.,tool);
        r.down(65.,tool-8.);
        assert_eq!(r.order.len(),len);
        r.down(16.+r.width-96.,tool+10.);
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
