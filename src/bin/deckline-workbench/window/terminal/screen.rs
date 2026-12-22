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
    /// 按下的鼠标键：None 未按，Some(255) 是在选字，其余是正在上报给程序的键号。
    pressed:Option<u8>,
    clicks:(Option<Instant>,Point,u8),
    pub(super) title:String,
}

/// 界面要做的事：送给程序的字节，或放进剪贴板的文字。
#[derive(Default)]
pub(super) struct Reply { pub(super) bytes:Vec<u8>,pub(super) copy:Option<String> }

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
        Self { term:Term::new(config,&area,Proxy(tx)),parser:Processor::new(),events,face:None,area,high:None,pressed:None,clicks:(None,Point::default(),0),title:String::new() }
    }

    /// 按绘制区域算出行列，变了才返回新的大小。
    pub(super) fn fit(&mut self,fonts:&Rc<Fonts>,w:f32,h:f32)->Result<Option<(u16,u16)>> {
        if self.face.as_ref().is_none_or(|f|f.owner!=Rc::as_ptr(fonts) as usize) { self.face=Some(face(fonts)?); }
        let f=self.face.as_ref().unwrap();
        let next=Area { cols:((w-2.*PAD)/f.cell).clamp(20.,500.) as usize,rows:((h-8.)/f.row).clamp(3.,240.) as usize };
        if next==self.area { return Ok(None) }
        self.area=next;
        self.term.resize(next);
        Ok(Some((next.cols as u16,next.rows as u16)))
    }

    pub(super) fn size(&self)->(u16,u16) { (self.area.cols as u16,self.area.rows as u16) }

    pub(super) fn feed(&mut self,data:&[u8])->Reply {
        self.parser.advance(&mut self.term,data);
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
    /// 最靠下的才是输入框，再往上的是以前发过的；它下面弹出的补全列表（文字后面带说明）跳过。
    pub(super) fn typed_in(&self,text:&str)->bool {
        self.text().lines().rev().filter_map(|l|l.trim_start_matches(['─','│',' ']).strip_prefix(['›','>']).map(str::trim))
            .find(|s|*s==text || !s.starts_with(text)).is_some_and(|s|s==text)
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
    }

    fn latest(&self,w:f32,h:f32)->[f32;4] { [w-108.,h-38.,96.,28.] }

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

    /// 有选中的文字就取走并取消选择。
    pub(super) fn take_selection(&mut self)->Option<String> {
        let text=self.term.selection_to_string().filter(|s|!s.is_empty());
        self.term.selection=None;
        text
    }

    /// 鼠标消息，坐标从终端区域左上角算起。返回要送给程序的字节；按住 Shift 时总是选字。
    pub(super) fn mouse(&mut self,msg:u32,x:f32,y:f32,w:f32,h:f32,delta:i32)->Vec<u8> {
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
                if self.term.grid().display_offset()>0 && (l..l+bw).contains(&x) && (t..t+bh).contains(&y) { self.bottom(); return Vec::new() }
                let key=if msg==WM_LBUTTONDOWN { 0 } else { 1 };
                if reports { self.pressed=Some(key); return report(key,true,self.term.mode()) }
                if key!=0 { return Vec::new() }
                let again=self.clicks.0.is_some_and(|t|t.elapsed().as_millis()<450) && self.clicks.1==point;
                self.clicks=(Some(Instant::now()),point,if again { self.clicks.2%3+1 } else { 1 });
                let kind=[SelectionType::Simple,SelectionType::Semantic,SelectionType::Lines][self.clicks.2 as usize-1];
                if shift && let Some(s)=&mut self.term.selection { s.update(point,side); }
                else { self.term.selection=Some(Selection::new(kind,point,side)); }
                self.pressed=Some(255);
            }
            WM_MOUSEMOVE=>match self.pressed {
                Some(255)=>{
                    if y<0. { self.term.scroll_display(Scroll::Delta(1)); } else if y>h { self.term.scroll_display(Scroll::Delta(-1)); }
                    let (point,side)=self.at(x,y);
                    if let Some(s)=&mut self.term.selection { s.update(point,side); }
                }
                Some(key) if self.term.mode().intersects(TermMode::MOUSE_DRAG|TermMode::MOUSE_MOTION)=>return report(key+32,true,self.term.mode()),
                None if reports && self.mode(TermMode::MOUSE_MOTION)=>return report(35,true,self.term.mode()),
                _=>{}
            },
            WM_LBUTTONUP|WM_MBUTTONUP=>match self.pressed.take() {
                Some(255)=>if self.term.selection.as_ref().is_some_and(Selection::is_empty) { self.term.selection=None; },
                Some(key)=>return report(key,false,self.term.mode()),
                None=>{}
            },
            WM_MOUSEWHEEL=>{
                let lines=(delta*3/120).unsigned_abs().max(1) as usize;
                if reports { return report(if delta>0 { 64 } else { 65 },true,self.term.mode()).repeat(lines.div_ceil(3)) }
                if self.mode(TermMode::ALT_SCREEN) && self.mode(TermMode::ALTERNATE_SCROLL) {
                    let key:&[u8]=match (self.mode(TermMode::APP_CURSOR),delta>0) { (true,true)=>b"\x1bOA",(true,false)=>b"\x1bOB",(_,true)=>b"\x1b[A",_=>b"\x1b[B" };
                    return key.repeat(lines)
                }
                self.term.scroll_display(Scroll::Delta(if delta>0 { lines as i32 } else { -(lines as i32) }));
            }
            _=>{}
        }
        Vec::new()
    }

    pub(super) fn dragging(&self)->bool { self.pressed.is_some() }

    /// 鼠标被别的窗口拿走，这次按下作废。
    pub(super) fn release(&mut self) { self.pressed=None; }

    /// 功能键和带修饰键的组合。普通文字走 `typed`，这里返回 None。
    pub(super) fn key(&self,k:usize,ctrl:bool,shift:bool,alt:bool)->Option<Vec<u8>> {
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
        let key=|s:&Screen,k,c,h,a|String::from_utf8(s.key(k,c,h,a).unwrap()).unwrap();
        assert_eq!(key(&s,38,false,false,false),"\x1b[A");
        assert_eq!(key(&s,38,true,false,false),"\x1b[1;5A");
        assert_eq!((key(&s,13,false,false,false),key(&s,13,false,true,false),key(&s,9,false,true,false)),("\r".into(),"\n".into(),"\x1b[Z".into()));
        assert_eq!(s.key(0x41,false,false,false),None);
        assert_eq!(s.paste("a\r\nb\x1b"),b"a\rb");
        s.feed(b"\x1b[?1h\x1b[?2004h");
        assert_eq!(key(&s,38,false,false,false),"\x1bOA");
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
        s.mouse(WM_LBUTTONDOWN,PAD+0.1,y,700.,300.,0);
        s.mouse(WM_MOUSEMOVE,PAD+cell*9.9,y,700.,300.,0);
        s.mouse(WM_LBUTTONUP,PAD+cell*9.9,y,700.,300.,0);
        assert_eq!(s.take_selection().as_deref(),Some("你好 world"));
        assert_eq!(s.take_selection(),None);
        s.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(s.mouse(WM_LBUTTONDOWN,PAD+cell*2.5,y,700.,300.,0),b"\x1b[<0;3;1M");
        assert_eq!(s.mouse(WM_LBUTTONUP,PAD+cell*2.5,y,700.,300.,0),b"\x1b[<0;3;1m");
        assert_eq!(s.mouse(WM_MOUSEWHEEL,PAD,y,700.,300.,120),b"\x1b[<64;1;1M");
    }
}
