//! 终端画面：解析程序输出、按格子绘制、选字复制，以及把键盘和鼠标换成终端序列。
use super::*;
use alacritty_terminal::{event::{Event,EventListener,WindowSize},grid::{Dimensions,Scroll},index::{Column,Line,Point,Side},selection::{Selection,SelectionType},
    term::{Config,Term,TermMode,cell::Flags,viewport_to_point},vte::ansi::{Color,CursorShape,NamedColor,Processor,Rgb}};
use windows::Win32::Graphics::DirectWrite::*;

/// 终端固定用深色底：两家 CLI 的默认配色都按深色设计，浅色主题下照样看得清。比聊天的底色更深，一眼分得开。
pub(super) const BACK:u32=0x0e0d0c;
const INK:u32=0xe6e1d8;
const SELECT:u32=0x3d4a5c;
const TONES:[u32;16]=[0x2a2825,0xe06c6c,0x8fbf7f,0xd9b36c,0x7aa7e0,0xc08fd8,0x6cc0c0,0xcfc9bd,0x8a857b,0xf08a8a,0xa9d49a,0xecc988,0x9bc0f0,0xd5aae8,0x8cd6d6,0xf5f1e8];
pub(super) const PAD:f32=10.;
/// 右边滚动条占的宽度，也是能按住拖的范围。
pub(super) const BAR:f32=14.;
/// 查找到的文字垫的底色：其他处和当前这一处。
const FOUND:[u32;2]=[0x5a4a1e,0xd9b36c];

struct Proxy(mpsc::Sender<Event>);
impl EventListener for Proxy { fn send_event(&self,e:Event) { let _=self.0.send(e); } }

#[derive(Clone,Copy,PartialEq)]
struct Area { cols:usize,rows:usize }
impl Dimensions for Area {
    fn total_lines(&self)->usize { self.rows }
    fn screen_lines(&self)->usize { self.rows }
    fn columns(&self)->usize { self.cols }
}

struct Face { owner:usize,regular:IDWriteTextFormat,bold:IDWriteTextFormat,cell:f32,row:f32 }

pub(super) struct Screen {
    term:Term<Proxy>,
    parser:Processor,
    events:Receiver<Event>,
    face:Option<Face>,
    area:Area,
    high:Option<u16>,
    /// 按下的鼠标键：None 未按，255 是在选字，254 是在拖滚动条，其余是正在上报给程序的键号。
    pressed:Option<u8>,
    clicks:(Option<Instant>,Point,u8),
    pub(super) title:String,
    /// 正在拖滚动条：按下处离滑块顶端多远。
    grab:f32,
    roll:Roll,
    /// 鼠标停在滚动条上，画宽一点。
    pub(super) hot:bool,
    /// 历史里每次提问在第几行，从最早的一行数起，画在滚动条旁边。
    asked:Vec<usize>,
    find:Option<Find>,
}

/// 滚一下以后，过这么久画面还没变，才算没滚动。
const SETTLE:std::time::Duration=std::time::Duration::from_millis(150);

/// 全屏程序滚到了哪里。程序自己不说，只能按滚过的格数推算；再滚画面也不动，就是到头了。
#[derive(Default)]
struct Roll {
    /// 比最新内容高多少格。
    above:i32,
    /// 到过的最高处。`top` 说明那里就是开头。
    deep:i32,
    top:bool,
    /// 这一次核对从什么时候、往上还是往下、第几格、什么画面开始。
    from:Option<(Instant,bool,i32,u64)>,
}

impl Roll {
    /// 一共能滚多少格。没到过开头时先往大里估，滑块不会提前顶到头。
    fn range(&self)->i32 { if self.top { self.deep } else { self.deep.max(self.above+10).max(40) } }

    /// 往上（正数）或往下滚几格。`view` 是滚之前的画面。
    fn step(&mut self,steps:i32,view:u64,now:Instant) {
        let up=steps>0;
        match self.from {
            Some((at,way,..)) if way==up && now.saturating_duration_since(at)<SETTLE=>{}
            Some((_,way,was,seen)) if way==up && seen==view=>{
                self.above=if up { was } else { 0 };
                if up { (self.deep,self.top)=(was,true); }
                self.from=Some((now,up,self.above,view));
                return
            }
            _=>{
                // 以为到头了却还能往上，说明后来又多了内容。
                if up && self.above>=self.deep { self.top=false; }
                self.from=Some((now,up,self.above,view));
            }
        }
        self.above=(self.above+steps).max(0);
        if self.top { self.above=self.above.min(self.deep); }
        self.deep=self.deep.max(self.above);
    }

    /// 发了消息，程序会回到最新内容。
    fn latest(&mut self) { (self.above,self.top,self.from)=(0,false,None); }
}

/// CLI 里的查找。`at` 是当前这一处的行和起止格，行从最早的一行数起。
struct Find { query:Vec<char>,at:Option<(usize,usize,usize)>,index:usize,total:usize }

/// 输入框里还没发的内容。`part` 是框里装不下、只看得到后半截，`image` 是带着图片，文字存不下它。
#[derive(Clone,Debug,Default,PartialEq)]
pub(super) struct Composed { pub(super) text:String,pub(super) part:bool,pub(super) image:bool }

/// 界面要做的事：送给程序的字节，或放进剪贴板的文字。
#[derive(Default)]
pub(super) struct Reply { pub(super) bytes:Vec<u8>,pub(super) copy:Option<String> }
impl From<Vec<u8>> for Reply { fn from(bytes:Vec<u8>)->Self { Self { bytes,copy:None } } }

fn face(fonts:&Rc<Fonts>)->Result<Face> {
    let size=fonts.metrics.project;
    let custom=crate::fonts::collection(&fonts.dw);
    let collection=if fonts.mono_face==crate::fonts::FAMILY { custom.as_ref() } else { None };
    let row=(size*1.36).round();
    unsafe {
        let make=|weight|->Result<_> {
            let f=fonts.dw.CreateTextFormat(fonts.mono_face,collection,weight,DWRITE_FONT_STYLE_NORMAL,DWRITE_FONT_STRETCH_NORMAL,size,w!("zh-CN"))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM,row,(row*0.77).round())?;
            Ok(f)
        };
        let (regular,bold)=(make(DWRITE_FONT_WEIGHT_NORMAL)?,make(DWRITE_FONT_WEIGHT_BOLD)?);
        let mut m=DWRITE_TEXT_METRICS::default();
        fonts.dw.CreateTextLayout(&[b'M' as u16;64],&regular,4096.,row)?.GetMetrics(&mut m)?;
        Ok(Face { owner:Rc::as_ptr(fonts) as usize,regular,bold,cell:m.width/64.,row })
    }
}

fn hex(c:Rgb)->u32 { u32::from(c.r)<<16 | u32::from(c.g)<<8 | u32::from(c.b) }
fn rgb(v:u32)->Rgb { Rgb { r:(v>>16) as u8,g:(v>>8) as u8,b:v as u8 } }

/// 256 色表：前 16 个用自己的配色，中间是 6×6×6 色块，最后 24 个是灰阶。
fn indexed(i:usize)->u32 {
    match i {
        0..16=>TONES[i],
        16..232=>{ let i=i-16; [i/36,i/6%6,i%6].iter().fold(0,|v,&n|v<<8 | if n==0 { 0 } else { n as u32*40+55 }) }
        232..256=>(i as u32-232)*10*0x010101+0x080808,
        _=>match i { 257=>BACK,_=>INK }
    }
}

/// 等宽字体里宽度可靠的字符才能连成一段画，其余按格子逐个放，避免替补字体把后面的字推歪。
fn steady(c:char)->bool { (c as u32)<0x250 || (0x2500..0x25a0).contains(&(c as u32)) }

impl Screen {
    pub(super) fn new()->Self {
        let (tx,events)=mpsc::channel();
        let area=Area { cols:80,rows:24 };
        let config=Config { scrolling_history:5000,..Default::default() };
        Self { term:Term::new(config,&area,Proxy(tx)),parser:Processor::new(),events,face:None,area,high:None,pressed:None,clicks:(None,Point::default(),0),title:String::new(),grab:0.,roll:Default::default(),hot:false,asked:Vec::new(),find:None }
    }

    /// 按绘制区域算出行列，变了才返回新的大小。
    pub(super) fn fit(&mut self,fonts:&Rc<Fonts>,w:f32,h:f32)->Result<Option<(u16,u16)>> {
        if self.face.as_ref().is_none_or(|f|f.owner!=Rc::as_ptr(fonts) as usize) { self.face=Some(face(fonts)?); }
        let f=self.face.as_ref().unwrap();
        let next=Area { cols:((w-2.*PAD)/f.cell).clamp(20.,500.) as usize,rows:((h-8.)/f.row).clamp(3.,240.) as usize };
        if next==self.area { return Ok(None) }
        self.area=next;
        self.term.resize(next);
        // 行数变了，到头的位置也变了，重新试。
        (self.roll.top,self.roll.from)=(false,None);
        Ok(Some((next.cols as u16,next.rows as u16)))
    }

    pub(super) fn size(&self)->(u16,u16) { (self.area.cols as u16,self.area.rows as u16) }

    pub(super) fn feed(&mut self,data:&[u8])->Reply {
        self.parser.advance(&mut self.term,data);
        // 一屏就放得下的不画滑块。画面变了说明内容可能多了，重新估。
        let short=self.roll.top && self.roll.deep==0;
        if !self.own_scroll() || short && { let view=self.view(); self.roll.from.is_none_or(|f|f.3!=view) } { self.new_session(); }
        self.drain()
    }

    /// 程序声明“这一帧还没画完”后迟迟不结束时，到时间直接显示已有内容。
    pub(super) fn waiting_frame(&self)->bool { self.parser.sync_bytes_count()>0 }
    pub(super) fn end_frame(&mut self)->Reply {
        self.parser.stop_sync(&mut self.term);
        self.drain()
    }

    fn drain(&mut self)->Reply {
        let mut reply=Reply::default();
        while let Ok(e)=self.events.try_recv() {
            match e {
                Event::PtyWrite(s)=>reply.bytes.extend(s.bytes()),
                Event::ColorRequest(i,answer)=>{
                    let value=self.term.colors()[i].map_or_else(||indexed(i),hex);
                    reply.bytes.extend(answer(rgb(value)).bytes());
                }
                Event::TextAreaSizeRequest(answer)=>{
                    let (cell,row)=self.face.as_ref().map_or((8,19),|f|(f.cell as u16,f.row as u16));
                    reply.bytes.extend(answer(WindowSize { num_lines:self.area.rows as u16,num_cols:self.area.cols as u16,cell_width:cell,cell_height:row }).bytes());
                }
                Event::ClipboardStore(_,text)=>reply.copy=Some(text),
                Event::Title(t)=>self.title=t,
                Event::ResetTitle=>self.title.clear(),
                _=>{}
            }
        }
        reply
    }

    fn mode(&self,flag:TermMode)->bool { self.term.mode().contains(flag) }

    /// 当前画面上的文字，逐行。用来核对界面状态，不进日志。
    pub(super) fn text(&self)->String {
        let end=Point::new(Line(self.area.rows as i32-1),Column(self.area.cols-1));
        self.term.bounds_to_string(Point::new(Line(0),Column(0)),end)
    }

    /// 画面底部正停在一道选择题上，等用户回车或取消。打 / 时弹出的补全列表、直接打字就能略过的推广不算。
    pub(super) fn asks(&self)->bool {
        let text=self.text().to_lowercase();
        text.lines().rev().filter(|l|!l.trim().is_empty()).take(8).any(|l|!l.contains("tab complete") && !l.contains("type to continue") && ["enter to confirm","enter confirm","press enter","enter to select","enter select","esc to cancel","esc back"].iter().any(|s|l.contains(s)))
    }

    /// 输入框里正好是这段文字。Codex 和 AGY 的输入框以 › 或 > 开头，上面那条横线有时和它连成一行。
    /// 最靠下的才是输入框，再往上的是以前发过的；它下面弹出的补全列表跳过。
    pub(super) fn typed_in(&self,text:&str)->bool {
        // Codex 会在命令后面同一行跟一句灰色说明，按输入框里的实字认。
        self.composed().is_some_and(|c|c.text==text) || self.text().lines().rev().filter_map(|l|l.trim_start_matches(['─','│',' ']).strip_prefix(['›','>']).map(str::trim))
            .find(|s|*s==text || !s.starts_with(text)).is_some_and(|s|s==text)
    }

    /// 一格一格读这一行：第几格、什么字、是不是灰色的提示字。
    fn cells(&self,line:i32)->impl Iterator<Item=(usize,char,bool)>+'_ {
        let row=&self.term.grid()[Line(line)];
        (0..self.area.cols).filter_map(move |i|{
            let c=&row[Column(i)];
            if c.flags.intersects(Flags::WIDE_CHAR_SPACER|Flags::LEADING_WIDE_CHAR_SPACER) { return None }
            let faint=c.flags.contains(Flags::DIM) || matches!(c.fg,Color::Named(n) if n==NamedColor::BrightBlack || (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&(n as usize)));
            Some((i,if c.c=='\0' { ' ' } else { c.c },faint))
        })
    }

    /// 输入框里还没发的字。三家的输入框都夹在两条横线之间，第一行以 ❯ › > 开头，光标停在里面；灰色的提示字不算。
    /// 找不到输入框时返回空，和「框里没有字」分得开。
    pub(super) fn composed(&self)->Option<Composed> {
        let rows=self.area.rows as i32;
        let rule=|l:i32|self.cells(l).take(3).all(|(_,c,_)|c=='─');
        let caret=self.term.grid().cursor.point.line.0;
        let top=(0..caret).rev().find(|&l|rule(l))?;
        let end=(caret+1..rows).find(|&l|rule(l)).unwrap_or(rows);
        let mark=self.cells(top+1).next()?.1;
        if !matches!(mark,'❯'|'›'|'>'|'!') { return None }
        let mut out=Composed::default();
        let wide=|c:char|(c as u32)>=0x2e80;
        // 每行有字的部分，连同画到第几格。
        let mut lines=Vec::new();
        for l in top+1..end {
            let mut text=String::new();
            let mut right=2;
            for (i,c,faint) in self.cells(l).filter(|v|v.0>=2) {
                if faint { out.part|=l==top+1 && c=='↑' && i+4>self.area.cols; text.push(' '); continue }
                text.push(c);
                if c!=' ' { right=i+1+wide(c) as usize; }
            }
            lines.push((text.trim_end().to_owned(),right));
        }
        while lines.last().is_some_and(|l|l.0.is_empty()) { lines.pop(); }
        for (i,(text,_)) in lines.iter().enumerate() {
            if i>0 {
                let (before,right)=&lines[i-1];
                // 下一行的第一个词接在上一行末尾也放不下，说明是太长自动折的行，不是用户打的换行。
                let (last,first)=(before.chars().last(),text.chars().next());
                let word=match first { Some(c) if wide(c)=>2,_=>text.chars().take_while(|&c|c!=' ' && !wide(c)).count() };
                let gap=!(last.is_none_or(wide) || first.is_none_or(wide));
                if last.is_none() || first.is_none() || right+gap as usize+word+4<=self.area.cols { out.text.push('\n'); }
                else if gap && (before.contains(' ') || right+4<self.area.cols) { out.text.push(' '); }
            }
            out.text.push_str(text);
        }
        if mark=='!' && !out.text.is_empty() { out.text.insert(0,'!'); }
        while let Some(at)=out.text.find("[Image #") {
            out.image=true;
            let end=out.text[at..].find(']').map_or(out.text.len(),|n|at+n+1);
            out.text.replace_range(at..end,"");
        }
        out.text.truncate(out.text.trim_end().len());
        Some(out)
    }

    /// 历史加上当前画面一共多少行，和最早一行在网格里的编号。
    fn span(&self)->(usize,i32) { let n=self.term.grid().history_size(); (n+self.area.rows,-(n as i32)) }

    /// 重新数一遍每次提问在哪一行。最下面的输入框不算。
    pub(super) fn note_questions(&mut self) {
        let (total,first)=self.span();
        let floor=self.composed().map_or(total,|_|total-self.area.rows+self.term.grid().cursor.point.line.0.max(1) as usize-1);
        let found=(0..floor).filter(|&n|{
            let mut row=self.cells(first+n as i32);
            row.next().is_some_and(|c|matches!(c.1,'❯'|'›'|'>')) && row.next().is_some_and(|c|matches!(c.1,' '|'\u{a0}')) && row.next().is_some_and(|c|c.1!=' ' && !c.2)
        }).collect();
        self.asked=found;
    }

    /// 查找。`step` 为 0 是换了要找的字，从最新的往上找；正数往下，负数往上。
    pub(super) fn find(&mut self,query:&str,step:i32) {
        let query=query.trim().to_lowercase().chars().collect::<Vec<_>>();
        if query.is_empty() { self.find=None; return }
        let (total,first)=self.span();
        let all=(0..total).flat_map(|n|self.matches(first+n as i32,&query).into_iter().map(move |(a,b)|(n,a,b))).collect::<Vec<_>>();
        let before=self.find.take().filter(|f|f.query==query).and_then(|f|f.at);
        let index=match before {
            Some(at) if step>0=>all.iter().position(|v|*v>at).unwrap_or(0),
            Some(at) if step<0=>all.iter().rposition(|v|*v<at).unwrap_or(all.len().saturating_sub(1)),
            Some(at)=>all.iter().position(|v|*v>=at).unwrap_or(0),
            None=>all.len().saturating_sub(1),
        };
        let at=all.get(index).copied();
        if let Some((n,..))=at {
            let want=(self.area.rows as i32/2-(first+n as i32)).clamp(0,-first);
            self.term.scroll_display(Scroll::Delta(want-self.term.grid().display_offset() as i32));
        }
        self.find=Some(Find { query,at,index,total:all.len() });
    }

    /// 第几处、共几处。没在查找时为空。
    pub(super) fn found(&self)->Option<(usize,usize)> { self.find.as_ref().map(|f|(if f.total==0 { 0 } else { f.index+1 },f.total)) }

    /// 这一行里要找的字占哪几格。
    fn matches(&self,line:i32,query:&[char])->Vec<(usize,usize)> {
        let row=self.cells(line).flat_map(|(i,c,_)|c.to_lowercase().map(move |c|(i,c,c as u32>=0x2e80))).collect::<Vec<_>>();
        let mut out=Vec::new();
        let mut i=0;
        while i+query.len()<=row.len() {
            if row[i..i+query.len()].iter().zip(query).all(|(a,b)|a.1==*b) {
                let last=row[i+query.len()-1];
                out.push((row[i].0,last.0+1+last.2 as usize));
                i+=query.len();
            } else { i+=1; }
        }
        out
    }

    /// 程序自己管滚动，滚动条的位置由 `Roll` 推算。
    fn own_scroll(&self)->bool { self.mode(TermMode::ALT_SCREEN) && (self.term.mode().intersects(TermMode::MOUSE_MODE) || self.mode(TermMode::ALTERNATE_SCROLL)) }

    /// 换了会话，从最新内容重新算。
    pub(super) fn new_session(&mut self) { self.roll=Default::default(); }

    /// 滚一格大约几行：收鼠标滚轮的程序三行，收方向键的一行。
    fn stride(&self)->i32 { if self.term.mode().intersects(TermMode::MOUSE_MODE) { 3 } else { 1 } }

    /// 滑块的上边和长度，从终端区域顶端算起。没有可翻的内容时不画。
    fn thumb(&self,h:f32)->Option<(f32,f32)> {
        let track=(h-8.).max(1.);
        if self.own_scroll() {
            let (range,rows)=(self.roll.range() as f32,self.area.rows as f32);
            if range<1. { return None }
            let len=(track*rows/(rows+range*self.stride() as f32)).clamp(36f32.min(track),track);
            return Some((4.+(track-len)*(1.-self.roll.above as f32/range),len))
        }
        let history=self.term.grid().history_size();
        if history<3 { return None }
        let len=(track*self.area.rows as f32/(history+self.area.rows) as f32).clamp(36f32.min(track),track);
        Some((4.+(track-len)*(1.-self.term.grid().display_offset() as f32/history as f32),len))
    }

    /// 鼠标在不在滚动条上。
    pub(super) fn on_bar(&self,x:f32,y:f32,w:f32,h:f32)->bool { (w-BAR..w).contains(&x) && (0. ..h).contains(&y) && self.thumb(h).is_some() }

    /// 画面上半截的样子，用来看滚没滚动。下半截有输入框和进度，不滚也会变。
    fn view(&self)->u64 {
        use std::hash::{Hash,Hasher};
        let mut hash=std::hash::DefaultHasher::new();
        for line in 0..(self.area.rows/2).max(1) as i32 { for (col,c,_) in self.cells(line) { (line,col,c).hash(&mut hash); } }
        hash.finish()
    }

    /// 全屏程序往上（正数）或往下滚几格，记下滚到了哪里。
    fn roll_by(&mut self,steps:i32,now:Instant) { if self.own_scroll() && steps!=0 { let view=self.view(); self.roll.step(steps,view,now); } }

    /// 把滑块拖到这个高度。程序自己管滚动时换成一格格的滚轮。
    fn drag_bar(&mut self,y:f32,h:f32)->Reply {
        let Some((_,len))=self.thumb(h) else { return Reply::default() };
        let room=(h-8.-len).max(1.);
        let place=1.-((y-self.grab-4.)/room).clamp(0.,1.);
        if self.own_scroll() {
            let steps=(self.roll.range() as f32*place).round() as i32-self.roll.above;
            if steps==0 { return Reply::default() }
            self.roll_by(steps,Instant::now());
            let up=steps>0;
            let data=if self.term.mode().intersects(TermMode::MOUSE_MODE) {
                if self.mode(TermMode::SGR_MOUSE) { format!("\x1b[<{};2;2M",if up { 64 } else { 65 }).into_bytes() } else { vec![0x1b,b'[',b'M',32+if up { 64 } else { 65 },34,34] }
            } else { match (self.mode(TermMode::APP_CURSOR),up) { (true,true)=>b"\x1bOA".to_vec(),(true,false)=>b"\x1bOB".to_vec(),(_,true)=>b"\x1b[A".to_vec(),_=>b"\x1b[B".to_vec() } };
            return data.repeat(steps.unsigned_abs() as usize).into()
        }
        let want=(self.term.grid().history_size() as f32*place).round() as i32;
        self.term.scroll_display(Scroll::Delta(want-self.term.grid().display_offset() as i32));
        Reply::default()
    }

    /// 滚动条：滑块、每次提问的刻度、查找到的位置。
    fn draw_bar(&self,p:&Paint,[left,top,w,h]:[f32;4]) {
        let Some((y,len))=self.thumb(h) else { return };
        let on=self.hot || self.pressed==Some(254);
        let width=if on { 8. } else { 5. };
        let x=left+w-width-3.;
        if on { p.round(x-1.,top+4.,width+2.,h-8.,5.,0x1d1b19); }
        p.round(x,top+y,width,len,width*0.5,if self.pressed==Some(254) { 0xa39c8f } else if on { 0x837c70 } else { 0x4d4841 });
        if self.own_scroll() { return }
        let (total,_)=self.span();
        let place=|n:usize|top+4.+(h-8.)*n as f32/total.max(1) as f32;
        for &n in &self.asked { p.fill(x-5.,place(n),4.,2.,0x7a8fae); }
        if let Some((n,..))=self.find.as_ref().and_then(|f|f.at) { p.fill(x-5.,place(n)-1.,4.+width,3.,FOUND[1]); }
    }

    /// 还一个字都没画出来。
    pub(super) fn blank(&self)->bool { self.text().trim().is_empty() }

    pub(super) fn draw(&self,p:&Paint,[left,top,w,h]:[f32;4],focused:bool) {
        let Some(f)=&self.face else { return };
        let content=self.term.renderable_content();
        let offset=content.display_offset as i32;
        let origin=top+4.;
        let tone=|c:Color|match c {
            Color::Spec(v)=>hex(v),
            Color::Indexed(i)=>content.colors[i as usize].map_or_else(||indexed(i as usize),hex),
            Color::Named(n)=>content.colors[n].map_or_else(||match n {
                NamedColor::Background=>BACK,
                n if (n as usize)<16=>TONES[n as usize],
                n if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&(n as usize))=>blend(BACK,TONES[n as usize-NamedColor::DimBlack as usize],0.66),
                _=>INK,
            },hex),
        };
        let first=self.span().1;
        let marks=self.find.as_ref().map(|f|(0..self.area.rows as i32).flat_map(|r|{
            let n=(r-offset-first) as usize;
            self.matches(r-offset,&f.query).into_iter().map(move |(a,b)|(r,a,b,f.at==Some((n,a,b))))
        }).collect::<Vec<_>>()).unwrap_or_default();
        let selection=content.selection;
        let cursor=content.cursor;
        struct Run { row:i32,col:usize,end:usize,ink:u32,back:u32,flags:Flags,text:Vec<u16> }
        let paint=|r:&Run| {
            let (x,y)=(left+PAD+r.col as f32*f.cell,origin+r.row as f32*f.row);
            let width=(r.end-r.col) as f32*f.cell;
            if r.back!=BACK { p.fill(x,y,width,f.row,r.back); }
            if r.flags.intersects(Flags::ALL_UNDERLINES) { p.fill(x,y+f.row-2.,width,1.,r.ink); }
            if r.flags.contains(Flags::STRIKEOUT) { p.fill(x,y+f.row*0.5,width,1.,r.ink); }
            if r.flags.contains(Flags::HIDDEN) || r.text.iter().all(|&c|c==32) { return }
            unsafe {
                p.gfx.brush.SetColor(&color(r.ink));
                p.gfx.dc.DrawText(&r.text,if r.flags.contains(Flags::BOLD) { &f.bold } else { &f.regular },&rect(x,y,width+f.cell*2.,f.row),&p.gfx.brush,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,DWRITE_MEASURING_MODE_NATURAL);
            }
        };
        let mut run:Option<Run>=None;
        for item in content.display_iter {
            let c=item.cell;
            if c.flags.intersects(Flags::WIDE_CHAR_SPACER|Flags::LEADING_WIDE_CHAR_SPACER) { continue }
            let (row,col)=(item.point.line.0+offset,item.point.column.0);
            let wide=c.flags.contains(Flags::WIDE_CHAR);
            let (mut ink,mut back)=(tone(c.fg),tone(c.bg));
            if c.flags.contains(Flags::BOLD) && let Color::Named(n)=c.fg && (n as usize)<8 { ink=TONES[n as usize+8]; }
            if c.flags.contains(Flags::DIM) { ink=blend(back,ink,0.62); }
            if c.flags.contains(Flags::INVERSE) { std::mem::swap(&mut ink,&mut back); }
            if selection.is_some_and(|s|s.contains_cell(&item,cursor.point,cursor.shape)) { back=SELECT; }
            else if let Some(&(.., now))=marks.iter().find(|m|m.0==row && (m.1..m.2).contains(&col)) { back=FOUND[now as usize]; if now { ink=BACK; } }
            let end=col+1+wide as usize;
            let look=c.flags&(Flags::BOLD|Flags::ALL_UNDERLINES|Flags::STRIKEOUT|Flags::HIDDEN);
            let alone=wide || !steady(c.c) || c.zerowidth().is_some();
            let joins=!alone && run.as_ref().is_some_and(|r|r.row==row && r.end==col && r.ink==ink && r.back==back && r.flags==look);
            if !joins && let Some(r)=run.take() { paint(&r); }
            let r=run.get_or_insert_with(||Run { row,col,end,ink,back,flags:look,text:Vec::new() });
            r.end=end;
            for ch in std::iter::once(if c.c=='\t' { ' ' } else { c.c }).chain(c.zerowidth().unwrap_or(&[]).iter().copied()) {
                let mut two=[0;2];
                r.text.extend_from_slice(ch.encode_utf16(&mut two));
            }
            if alone && let Some(r)=run.take() { paint(&r); }
        }
        if let Some(r)=run { paint(&r); }
        if cursor.shape!=CursorShape::Hidden && offset==0 {
            let (x,y)=(left+PAD+cursor.point.column.0 as f32*f.cell,origin+cursor.point.line.0 as f32*f.row);
            match cursor.shape {
                CursorShape::Underline=>p.fill(x,y+f.row-2.,f.cell,2.,INK),
                CursorShape::Beam=>p.fill(x,y,2.,f.row,INK),
                _ if focused=>p.veil(x,y,f.cell,f.row,1.,INK,0.55),
                _=>for [l,t,w,h] in [[x,y,f.cell,1.],[x,y+f.row-1.,f.cell,1.],[x,y,1.,f.row],[x+f.cell-1.,y,1.,f.row]] { p.fill(l,t,w,h,INK); }
            }
        }
        if offset>0 {
            let [x,y,bw,bh]=self.latest(w,h);
            let at=[left+x,top+y,bw,bh];
            p.bubble(at[0],at[1],at[2],at[3],6.);
            p.paragraph(rect(at[0],at[1],at[2],at[3]),tr("回到最新 ↓","Latest ↓"),&p.fonts.caption,PAL.link);
        }
        self.draw_bar(p,[left,top,w,h]);
    }

    fn latest(&self,w:f32,h:f32)->[f32;4] { [w-124.,h-38.,96.,28.] }

    /// 光标在窗口里的位置，输入法候选框跟着它走。
    pub(super) fn caret(&self,[left,top,..]:[f32;4])->(f32,f32) {
        let at=self.term.grid().cursor.point;
        self.face.as_ref().map_or((left+PAD,top),|f|(left+PAD+at.column.0 as f32*f.cell,top+4.+at.line.0 as f32*f.row))
    }

    pub(super) fn bottom(&mut self) { self.term.scroll_display(Scroll::Bottom); }

    fn at(&self,x:f32,y:f32)->(Point,Side) {
        let Some(f)=&self.face else { return (Point::default(),Side::Left) };
        let col=((x-PAD)/f.cell).max(0.);
        let row=((y-4.)/f.row).clamp(0.,self.area.rows as f32-1.) as usize;
        let side=if col.fract()<0.5 { Side::Left } else { Side::Right };
        (viewport_to_point(self.term.grid().display_offset(),Point::new(row,Column((col as usize).min(self.area.cols-1)))),side)
    }

    fn selected(&self)->Option<String> { self.term.selection_to_string().filter(|s|!s.is_empty()) }

    /// 有选中的文字就取走并取消选择。
    pub(super) fn take_selection(&mut self)->Option<String> {
        let text=self.selected();
        self.term.selection=None;
        text
    }

    /// 鼠标消息，坐标从终端区域左上角算起。程序要管鼠标的交给它，其余在这里选字，松开就复制。按住 Shift 时总是选字。
    pub(super) fn mouse(&mut self,msg:u32,x:f32,y:f32,w:f32,h:f32,delta:i32)->Reply {
        let held=|k:VIRTUAL_KEY|unsafe { GetKeyState(k.0 as i32)<0 };
        let shift=held(VK_SHIFT);
        let reports=!shift && self.term.mode().intersects(TermMode::MOUSE_MODE);
        let (point,side)=self.at(x,y);
        let report=|button:u8,down:bool,mode:&TermMode|->Vec<u8> {
            let button=button+if held(VK_MENU) { 8 } else { 0 }+if held(VK_CONTROL) { 16 } else { 0 };
            let (col,row)=(point.column.0+1,point.line.0.max(0)+1);
            if mode.contains(TermMode::SGR_MOUSE) { format!("\x1b[<{button};{col};{row}{}",if down { 'M' } else { 'm' }).into_bytes() }
            else { vec![0x1b,b'[',b'M',32+if down { button } else { 3 },(32+col).min(255) as u8,(32+row).min(255) as u8] }
        };
        match msg {
            WM_LBUTTONDOWN|WM_MBUTTONDOWN=>{
                let [l,t,bw,bh]=self.latest(w,h);
                if self.term.grid().display_offset()>0 && (l..l+bw).contains(&x) && (t..t+bh).contains(&y) { self.bottom(); return Reply::default() }
                if msg==WM_LBUTTONDOWN && self.on_bar(x,y,w,h) {
                    let (t,len)=self.thumb(h).unwrap_or((0.,0.));
                    self.pressed=Some(254);
                    // 点空白处直接到那里，按住滑块接着拖。
                    self.grab=if (t..t+len).contains(&y) { y-t } else { len*0.5 };
                    return self.drag_bar(y,h)
                }
                let key=if msg==WM_LBUTTONDOWN { 0 } else { 1 };
                if reports { self.pressed=Some(key); return report(key,true,self.term.mode()).into() }
                if key!=0 { return Reply::default() }
                let again=self.clicks.0.is_some_and(|t|t.elapsed().as_millis()<450) && self.clicks.1==point;
                self.clicks=(Some(Instant::now()),point,if again { self.clicks.2%3+1 } else { 1 });
                let kind=[SelectionType::Simple,SelectionType::Semantic,SelectionType::Lines][self.clicks.2 as usize-1];
                if shift && let Some(s)=&mut self.term.selection { s.update(point,side); }
                else { self.term.selection=Some(Selection::new(kind,point,side)); }
                self.pressed=Some(255);
            }
            WM_MOUSEMOVE=>match self.pressed {
                Some(254)=>return self.drag_bar(y,h),
                Some(255)=>{
                    if y<0. { self.term.scroll_display(Scroll::Delta(1)); } else if y>h { self.term.scroll_display(Scroll::Delta(-1)); }
                    let (point,side)=self.at(x,y);
                    if let Some(s)=&mut self.term.selection { s.update(point,side); }
                }
                Some(key) if self.term.mode().intersects(TermMode::MOUSE_DRAG|TermMode::MOUSE_MOTION)=>return report(key+32,true,self.term.mode()).into(),
                None if reports && self.mode(TermMode::MOUSE_MOTION)=>return report(35,true,self.term.mode()).into(),
                _=>{}
            },
            WM_LBUTTONUP|WM_MBUTTONUP=>match self.pressed.take() {
                Some(254)=>{}
                Some(255)=>{
                    if self.term.selection.as_ref().is_some_and(Selection::is_empty) { self.term.selection=None; }
                    return Reply { copy:self.selected(),..Default::default() }
                }
                Some(key)=>return report(key,false,self.term.mode()).into(),
                None=>{}
            },
            WM_MOUSEWHEEL=>{
                let lines=(delta*3/120).unsigned_abs().max(1) as usize;
                let turn=|steps:usize|if delta>0 { steps as i32 } else { -(steps as i32) };
                if reports {
                    let steps=lines.div_ceil(3);
                    self.roll_by(turn(steps),Instant::now());
                    return report(if delta>0 { 64 } else { 65 },true,self.term.mode()).repeat(steps).into()
                }
                if self.mode(TermMode::ALT_SCREEN) && self.mode(TermMode::ALTERNATE_SCROLL) {
                    self.roll_by(turn(lines),Instant::now());
                    let key:&[u8]=match (self.mode(TermMode::APP_CURSOR),delta>0) { (true,true)=>b"\x1bOA",(true,false)=>b"\x1bOB",(_,true)=>b"\x1b[A",_=>b"\x1b[B" };
                    return key.repeat(lines).into()
                }
                self.term.scroll_display(Scroll::Delta(turn(lines)));
            }
            _=>{}
        }
        Reply::default()
    }

    pub(super) fn dragging(&self)->bool { self.pressed.is_some() }

    /// 鼠标被别的窗口拿走，这次按下作废。
    pub(super) fn release(&mut self) { self.pressed=None; }

    /// 功能键和带修饰键的组合。普通文字走 `typed`，这里返回 None。
    pub(super) fn key(&mut self,k:usize,ctrl:bool,shift:bool,alt:bool)->Option<Vec<u8>> {
        // 翻页键在全屏程序里翻半屏。
        let half=(self.area.rows as i32/2/self.stride()).max(1);
        match k { 13 if !shift && !ctrl && !alt && self.composed().is_none_or(|c|c.image || !c.text.is_empty())=>self.roll.latest(),33=>self.roll_by(half,Instant::now()),34=>self.roll_by(-half,Instant::now()),_=>{} }
        let m=1+shift as u8+2*alt as u8+4*ctrl as u8;
        let letter=|c:char|if m>1 { format!("\x1b[1;{m}{c}") } else if self.mode(TermMode::APP_CURSOR) { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
        let number=|n:u8|if m>1 { format!("\x1b[{n};{m}~") } else { format!("\x1b[{n}~") };
        Some(match k {
            // 换行而不提交：三家 CLI 都认 Ctrl+J。
            13 if shift || ctrl || alt=>"\n".into(),
            13=>"\r".into(),
            9=>if shift { "\x1b[Z".into() } else { "\t".into() },
            27=>"\x1b".into(),
            8=>if ctrl { "\x17".into() } else if alt { "\x1b\x7f".into() } else { "\x7f".into() },
            37=>letter('D'),38=>letter('A'),39=>letter('C'),40=>letter('B'),36=>letter('H'),35=>letter('F'),
            33=>number(5),34=>number(6),45=>number(2),46=>number(3),
            112..=115=>if m>1 { format!("\x1b[1;{m}{}",(b'P'+(k-112) as u8) as char) } else { format!("\x1bO{}",(b'P'+(k-112) as u8) as char) },
            116..=123=>number([15,17,18,19,20,21,23,24][k-116]),
            0xbf if ctrl=>"\x1f".into(),
            32 if ctrl=>"\0".into(),
            _=>return None
        }.into_bytes())
    }

    /// 输入的文字。超出基本平面的字符分两次送来，凑齐再发。
    pub(super) fn typed(&mut self,c:u16,alt:bool)->Vec<u8> {
        if (0xd800..=0xdbff).contains(&c) { self.high=Some(c); return Vec::new() }
        let text=match self.high.take() { Some(hi)=>String::from_utf16_lossy(&[hi,c]),None=>String::from_utf16_lossy(&[c]) };
        if alt { format!("\x1b{text}").into_bytes() } else { text.into_bytes() }
    }

    /// 程序认得整段粘贴，多行文字不会被一行行提交。
    pub(super) fn takes_paste(&self)->bool { self.mode(TermMode::BRACKETED_PASTE) }

    /// 粘贴。程序支持整段粘贴时包起来送，换行不会被当成提交。
    pub(super) fn paste(&self,text:&str)->Vec<u8> {
        let text=text.replace("\r\n","\n").chars().filter(|c|!c.is_control() || matches!(c,'\n'|'\t')).collect::<String>();
        if self.takes_paste() { format!("\x1b[200~{text}\x1b[201~").into_bytes() } else { text.replace('\n',"\r").into_bytes() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_covered_chinese_survives_every_resize_and_erase() {
        // 这里曾让整个窗口崩溃：宽字符被缩窄切成一半后，程序再清行。
        let mut s=Screen::new();
        for cols in [80,41,40,39,21,20,33,79] {
            s.area=Area { cols,rows:6 };
            s.term.resize(s.area);
            s.feed("\x1b[H中文宽字符测试中文宽字符测试中文宽字符测试\r\n\x1b[1;2H\x1b[K\x1b[2;40H\x1b[1K字\x1b[3;1H\x1b[P\x1b[@中\x1b[J".as_bytes());
        }
        assert_eq!(s.size(),(79,6));
    }

    #[test]
    fn only_a_choice_at_the_bottom_counts_as_a_question() {
        let asks=|text:&str|{ let mut s=Screen::new(); s.feed(text.replace('\n',"\r\n").as_bytes()); s.asks() };
        assert!(asks("Do you trust the contents of this project?\n> Yes, I trust this folder\n  No, exit\n  ↑/↓ Navigate · enter Confirm\n状态 │ 分支"));
        assert!(asks(" Do you want to proceed?\n ❯ 1. Yes\n   2. No\n Esc to cancel · Tab to amend"));
        assert!(asks("Where should it run?\n› 1. Use current directory\n  2. Create new Git worktree\n  enter select · esc back"));
        assert!(!asks("• Working (5s • esc to interrupt)\n› 说点什么\n  ? for shortcuts"));
        assert!(!asks("› 说点什么\n  ? for shortcuts"));
        assert!(!asks("> /help\n────\n> /help  Show available commands\n  ↑/↓ Navigate · enter Select · tab Complete"));
        assert!(!asks("Your Codex Recap\n› Watch now\n  ↑↓ choose · enter select · esc dismiss · type to continue\n› 说点什么"));
        assert!(!asks(&format!("Press enter to continue\n{}","正文\n".repeat(9))));
    }

    fn shown(cols:usize,rows:usize,text:&str)->Screen {
        let mut s=Screen::new();
        s.area=Area { cols,rows };
        s.term.resize(s.area);
        s.feed(text.replace('\n',"\r\n").as_bytes());
        s
    }

    #[test]
    fn unsent_text_is_read_back_from_all_three_input_boxes() {
        let line="─".repeat(40);
        // 光标停在输入框里，画完下面的状态行再回去，和真的一样。
        let read=|mark:&str,body:&str,up:usize|{
            let s=shown(40,16,&format!("以前的回答\n{line}\n{mark} {body}\n{line}\n  状态行\n  提示\x1b[{up}A\r"));
            s.composed()
        };
        let text=|v:Option<Composed>|v.unwrap().text;
        assert_eq!(text(read("❯","修一下登录","3".parse().unwrap())),"修一下登录");
        // 灰色的提示字不算：Claude、Codex 用暗色，AGY 用亮黑。
        assert_eq!(text(read("❯","\x1b[2mTry \"refactor\"\x1b[0m",3)),"");
        assert_eq!(text(read(">","\x1b[90mAccept-edits mode\x1b[0m",3)),"");
        // 自己打的换行留着，空行也在；太长折成两行的接回一行。
        assert_eq!(text(read("›","第一行\n  第二行\n\n  第四行",3)),"第一行\n第二行\n\n第四行");
        assert_eq!(text(read("›","aaaa bbbb cccc dddd eeee ffff gggg hhh\n  iiii jjjj",3)),"aaaa bbbb cccc dddd eeee ffff gggg hhh iiii jjjj");
        assert_eq!(text(read("›",&format!("{}\n  很长",'很'.to_string().repeat(18)),3)),format!("{}很长","很".repeat(18)));
        // 图片存不进文字，要说明带着图片。
        let v=read("❯","看这张 [Image #1] 图",3).unwrap();
        assert!(v.image && v.text=="看这张  图");
        // 框里装不下时上面有个 ↑，只看得到后半截。
        assert!(read("›",&format!("line 20{}\x1b[2m↑\x1b[0m\n  line 21"," ".repeat(30)),3).unwrap().part);
        // 菜单盖住了输入框，和「没有字」不是一回事。
        assert_eq!(shown(40,8,"Select model\n❯ 1. Opus\n  2. Sonnet").composed(),None);
    }

    #[test]
    fn the_scroll_bar_drags_through_the_history() {
        let mut s=shown(40,10,&(0..100).map(|i|format!("line {i}")).collect::<Vec<_>>().join("\n"));
        let (w,h)=(400.,208.);
        let (y,len)=s.thumb(h).unwrap();
        assert!((y+len-204.).abs()<1. && len>=36.);
        assert!(s.on_bar(w-4.,100.,w,h) && !s.on_bar(w-40.,100.,w,h));
        // 按住滑块拖到顶，看到最早一行；松开后再动不会跟着走。
        s.mouse(WM_LBUTTONDOWN,w-4.,y+5.,w,h,0);
        s.mouse(WM_MOUSEMOVE,w-4.,-50.,w,h,0);
        assert_eq!(s.term.grid().display_offset(),90);
        s.mouse(WM_LBUTTONUP,w-4.,-50.,w,h,0);
        s.mouse(WM_MOUSEMOVE,w-4.,200.,w,h,0);
        assert_eq!(s.term.grid().display_offset(),90);
        // 点空白处直接到那里。
        s.mouse(WM_LBUTTONDOWN,w-4.,h-2.,w,h,0);
        assert_eq!(s.term.grid().display_offset(),0);
        s.mouse(WM_LBUTTONUP,w-4.,h-2.,w,h,0);
        // 内容不多的画面不出现滚动条。
        assert!(shown(40,10,"一行").thumb(h).is_none());
    }

    #[test]
    fn the_bar_comes_back_when_a_short_screen_grows_and_starts_over_in_a_new_chat() {
        let full="\x1b[?1049h\x1b[?1000h\x1b[?1006h";
        let t=Instant::now();
        let mut s=shown(40,10,full);
        s.feed("\x1b[H一屏放得下".as_bytes());
        for i in 0..2 { s.roll_by(1,t+SETTLE*2*i); }
        assert!(s.thumb(208.).is_none());
        s.feed("\x1b[H后来又多了".as_bytes());
        assert!(s.thumb(208.).is_some());
        s.roll_by(6,t+SETTLE*6);
        s.new_session();
        assert_eq!((s.roll.above,s.roll.deep),(0,0));
        // 输入框空着按回车什么也没发，还停在原来的地方；写了字再按才回到最新。
        let mut s=shown(40,10,&format!("{full}\x1b[5;1H────────\r\n❯ \r\n────────\x1b[6;3H"));
        s.roll_by(4,t);
        s.key(13,false,false,false);
        assert_eq!(s.roll.above,4);
        s.feed("你好".as_bytes());
        s.key(13,false,false,false);
        assert_eq!(s.roll.above,0);
        // 只收方向键的程序一格就是一行，翻半屏的格数跟着变。
        let mut s=shown(40,12,"\x1b[?1049h\x1b[?1007h");
        s.key(33,false,false,false);
        assert_eq!(s.roll.above,6);
    }

    #[test]
    fn the_bar_follows_a_full_screen_program_that_scrolls_itself() {
        let (w,h)=(400.,208.);
        let mut s=shown(40,10,"\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        let gap=|s:&Screen|{ let (y,len)=s.thumb(h).unwrap(); (y-4.,h-4.-y-len) };
        let show=|s:&mut Screen,text:&str|{ s.feed(format!("\x1b[H{text}\x1b[K").as_bytes()); };
        let t=Instant::now();
        show(&mut s,"最新");
        assert!(gap(&s).1<1.,"没往上滚就停在最下面");
        s.roll_by(4,t);
        show(&mut s,"开头");
        let after=gap(&s);
        assert!(after.0>1. && after.1>1.,"滚上去一点，两头都还有：{after:?}");
        // 连着滚得太快，画面还没来得及变，不算到头。
        s.roll_by(4,t+SETTLE*2);
        s.roll_by(1,t+SETTLE*2+SETTLE/2);
        assert!(!s.roll.top);
        // 再滚画面也不动，就是开头，滑块顶到最上面。
        s.roll_by(4,t+SETTLE*4);
        assert_eq!((s.roll.above,s.roll.top),(4,true));
        assert!(gap(&s).0<1.);
        // 后来多了内容，还能接着往上。
        show(&mut s,"更早");
        s.roll_by(4,t+SETTLE*6);
        assert!(!s.roll.top && s.roll.above==8);
        show(&mut s,"最新");
        s.roll_by(-20,t+SETTLE*8);
        assert!(gap(&s).1<1.);
        // 按住滑块往上拖，换成往上的滚轮，滑块跟着走。
        let (y,_)=s.thumb(h).unwrap();
        s.mouse(WM_LBUTTONDOWN,w-4.,y+5.,w,h,0);
        let sent=s.mouse(WM_MOUSEMOVE,w-4.,y-35.,w,h,0).bytes;
        assert!(!sent.is_empty() && sent.chunks(10).all(|c|c==b"\x1b[<64;2;2M"));
        assert!(gap(&s).1>1.);
        s.mouse(WM_LBUTTONUP,w-4.,y-35.,w,h,0);
        // 发了消息就回到最新。
        s.key(13,false,false,false);
        assert!(gap(&s).1<1.);
        // 退出全屏后从头算。
        s.roll_by(4,t+SETTLE*10);
        s.feed(b"\x1b[?1049l");
        assert_eq!(s.roll.above,0);
    }

    #[test]
    fn finding_text_starts_at_the_newest_and_scrolls_to_it() {
        let mut s=shown(40,10,&(0..100).map(|i|if i%30==0 { format!("报错 Error {i}") } else { format!("line {i}") }).collect::<Vec<_>>().join("\n"));
        s.find("error",0);
        assert_eq!((s.found(),s.term.grid().display_offset()),(Some((4,4)),5));
        s.find("error",-1);
        assert_eq!(s.found(),Some((3,4)));
        assert!(s.term.grid().display_offset()>20);
        for _ in 0..3 { s.find("error",-1); }
        assert_eq!(s.found(),Some((4,4)));
        assert_eq!(s.matches(-90,&['报','错']),[(0,4)]);
        s.find("没有",0);
        assert_eq!(s.found(),Some((0,0)));
        s.find("",0);
        assert_eq!(s.found(),None);
    }

    #[test]
    fn colours_cover_the_whole_palette() {
        assert_eq!((indexed(16),indexed(231),indexed(196),indexed(232),indexed(255)),(0,0xffffff,0xff0000,0x080808,0xeeeeee));
        assert_eq!(hex(rgb(0x12_34_56)),0x12_34_56);
    }

    #[test]
    fn the_input_line_is_told_from_history_and_completions() {
        let there=|text:&str|{ let mut s=Screen::new(); s.feed(text.replace('\n',"\r\n").as_bytes()); s.typed_in("/help") };
        assert!(there("────› /help\n────\n  ? for shortcuts"));
        assert!(there("────\n> /help\n────\n> /help  Show available commands\n  tab Complete"));
        assert!(there("› /help      show help\n  /helper    other\n────› /help"));
        assert!(!there("> /help\n  结果\n────\n> \n────"));
        assert!(!there("› Ask Codex to do anything"));
    }

    #[test]
    fn keys_paste_and_queries_follow_the_programs_mode() {
        let mut s=Screen::new();
        let key=|s:&mut Screen,k,c,h,a|String::from_utf8(s.key(k,c,h,a).unwrap()).unwrap();
        assert_eq!(key(&mut s,38,false,false,false),"\x1b[A");
        assert_eq!(key(&mut s,38,true,false,false),"\x1b[1;5A");
        assert_eq!((key(&mut s,13,false,false,false),key(&mut s,13,false,true,false),key(&mut s,9,false,true,false)),("\r".into(),"\n".into(),"\x1b[Z".into()));
        assert_eq!(s.key(0x41,false,false,false),None);
        assert_eq!(s.paste("a\r\nb\x1b"),b"a\rb");
        s.feed(b"\x1b[?1h\x1b[?2004h");
        assert_eq!(key(&mut s,38,false,false,false),"\x1bOA");
        assert_eq!(s.paste("a\nb"),b"\x1b[200~a\nb\x1b[201~");
        assert_eq!((s.typed(0xd83d,false),s.typed(0xde00,false)),(Vec::new(),"😀".as_bytes().to_vec()));
        assert!(s.feed(b"\x1b[c").bytes.starts_with(b"\x1b[?"));
        // 询问底色时如实回答深色，程序据此选配色。
        assert_eq!(s.feed(b"\x1b]11;?\x07").bytes,b"\x1b]11;rgb:0e0e/0d0d/0c0c\x07");
        s.feed(b"\x1b]0;hello\x07");
        assert_eq!(s.title,"hello");
    }

    #[test]
    fn dragging_selects_text_and_mouse_programs_get_reports() {
        let fonts=Rc::new(Fonts::new().unwrap());
        let mut s=Screen::new();
        s.fit(&fonts,700.,300.).unwrap();
        s.feed("你好 world".as_bytes());
        let (cell,row)=s.face.as_ref().map(|f|(f.cell,f.row)).unwrap();
        let y=4.+row*0.5;
        // 松开就复制，选中的样子留着，右键和 Ctrl+C 还能再用。
        let text=[(WM_LBUTTONDOWN,0.1),(WM_MOUSEMOVE,9.9),(WM_LBUTTONUP,9.9)].map(|(msg,at)|s.mouse(msg,PAD+cell*at,y,700.,300.,0).copy);
        assert_eq!(text,[None,None,Some("你好 world".into())]);
        assert_eq!(s.take_selection().as_deref(),Some("你好 world"));
        assert_eq!(s.take_selection(),None);
        // 只点一下没选字，不动剪贴板；双击选一个词也复制。
        let mut click=||{ s.mouse(WM_LBUTTONDOWN,PAD+cell*6.2,y,700.,300.,0); s.mouse(WM_LBUTTONUP,PAD+cell*6.2,y,700.,300.,0).copy };
        assert_eq!([click(),click()],[None,Some("world".into())]);
        // 程序管鼠标时由它自己复制，之前留下的选区不重复放。
        s.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(s.mouse(WM_LBUTTONDOWN,PAD+cell*2.5,y,700.,300.,0).bytes,b"\x1b[<0;3;1M");
        let up=s.mouse(WM_LBUTTONUP,PAD+cell*2.5,y,700.,300.,0);
        assert_eq!((up.bytes.as_slice(),up.copy),(b"\x1b[<0;3;1m".as_slice(),None));
        assert_eq!(s.mouse(WM_MOUSEWHEEL,PAD,y,700.,300.,120).bytes,b"\x1b[<64;1;1M");
    }
}
