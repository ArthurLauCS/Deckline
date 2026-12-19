//! 只识别文本。绘制和悬停不访问磁盘或网络，所有坐标仍指向原始 UTF-16 文本。
use super::*;

#[derive(Clone,Debug,PartialEq)]
pub(crate) enum Target {
    Web(String),
    File { path:String, at:Option<(u32,u32)> },
}

#[derive(Clone,Debug,PartialEq)]
pub(crate) struct Link {
    pub label:String,
    pub target:Target,
    start:u32,
    end:u32,
}

impl Link {
    pub(crate) fn local(path:String)->Self {
        Self { label:path.clone(),target:Target::File { path,at:None },start:0,end:0 }
    }

    pub fn address(&self)->String {
        match &self.target {
            Target::Web(url)=>url.clone(),
            Target::File { path,at:None }=>path.clone(),
            Target::File { path,at:Some((line,col)) }=>format!("{path}:{line}:{col}"),
        }
    }
}

fn decode(s:&str)->Option<String> {
    let mut bytes=s.bytes();
    let mut out=Vec::new();
    while let Some(b)=bytes.next() {
        out.push(if b==b'%' {
            let a=(bytes.next()? as char).to_digit(16)?;
            (16*a+(bytes.next()? as char).to_digit(16)?) as u8
        } else { b });
    }
    String::from_utf8(out).ok()
}

fn location(s:&str)->(&str,Option<(u32,u32)>) {
    let number=|n:&str|n.parse::<u32>().ok().filter(|&v|v>0);
    if let Some((path,anchor))=s.rsplit_once("#L") {
        let anchor=anchor.split('-').next().unwrap();
        let (line,column)=anchor.split_once('C').unwrap_or((anchor,"1"));
        if let (Some(l),Some(c))=(number(line),number(column)) { return (path,Some((l,c))) }
    }
    if let Some((prefix,n))=s.rsplit_once(':') && let Some(n)=number(n) {
        if let Some((path,l))=prefix.rsplit_once(':') && let Some(l)=number(l) { return (path,Some((l,n))) }
        return (prefix,Some((n,1)))
    }
    (s,None)
}

// 裸文件名识别和点击分流使用同一份表。未知扩展名只允许编辑或定位。
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Format { Html, Media, Document, Text, Source, Restricted, Unknown }

impl Format {
    pub fn of(path:&std::path::Path)->Self {
        match path.extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "html"|"htm"=>Self::Html,
            "png"|"jpg"|"jpeg"|"webp"|"gif"|"bmp"|"tif"|"tiff"|"ico"|"avif"|"heic"|"svg"|
            "mp4"|"webm"|"mov"|"mkv"|"avi"|"m4v"|"wmv"|"mp3"|"wav"|"flac"|"aac"|"ogg"|"m4a"|"wma"=>Self::Media,
            "pdf"|"doc"|"docx"|"xls"|"xlsx"|"ppt"|"pptx"|"odt"|"ods"|"odp"|"rtf"|"csv"|"tsv"|"epub"=>Self::Document,
            "md"|"markdown"|"txt"|"log"=>Self::Text,
            "toml"|"json"|"yml"|"yaml"|"ini"|"xml"|"css"|
            "rs"|"ts"|"tsx"|"jsx"|"lua"|"luau"|"cpp"|"c"|"h"|"cs"|"go"|"lock"|"java"|"swift"|"kt"=>Self::Source,
            "exe"|"lnk"|"bat"|"ps1"|"cmd"|"reg"|"url"|"js"|"py"|"sh"|"com"|"msi"|"vbs"|"hta"|"scr"|"cpl"|"msc"|"pif"|"wsf"|"wsh"|"jse"|"vbe"|"msp"|"msix"|"appref-ms"|"sct"|"psm1"|"psd1"=>Self::Restricted,
            _=>Self::Unknown,
        }
    }
}

fn target(s:&str,explicit:bool)->Option<Target> {
    let starts=|prefix:&str|s.get(..prefix.len()).is_some_and(|v|v.eq_ignore_ascii_case(prefix));
    let unsafe_char=|c:char|c.is_control() || matches!(c,'"'|'<'|'>'|'|'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}');
    if s.is_empty() || s.contains(unsafe_char) { return None }
    if starts("https://") || starts("http://") {
        let host=s.split_once("://")?.1.split(['/','?','#']).next()?;
        if host.is_empty() || s.contains(char::is_whitespace) || s.contains('\\') { return None }
        return Some(Target::Web(s.into()))
    }
    let uri=starts("file:///");
    let raw=if uri { &s[8..] } else if s.starts_with('/') && s.as_bytes().get(2)==Some(&b':') { &s[1..] } else { s };
    let (path,at)=location(raw);
    let path=if uri || explicit && path.contains('%') { decode(path)? } else { path.into() };
    let path=path.replace('/',"\\");
    let absolute=path.as_bytes().first()?.is_ascii_alphabetic() && path.get(1..3)==Some(":\\");
    let rest=if absolute { &path[3..] } else { &path };
    if uri && !absolute || path.starts_with('\\') || rest.contains([':', '?','*']) || path.contains(unsafe_char)
        || rest.split('\\').any(|v|v.ends_with(' ') || v.ends_with('.') && !matches!(v,"."|"..")) { return None }
    if !absolute && !explicit && !path.starts_with(".\\") && !path.starts_with("..\\") && Format::of(std::path::Path::new(&path))==Format::Unknown { return None }
    if !absolute && !explicit && path.contains(' ') && path.split('\\').next()?.contains(' ') { return None }
    Some(Target::File { path,at })
}

fn markdown(s:&str)->Option<(&str,&str,usize)> {
    let end=s.find("](")?;
    let label=&s[1..end];
    if label.is_empty() || label.contains(['[',']']) { return None }
    let mut depth=1;
    for (i,c) in s.char_indices().skip_while(|(i,_)|*i<end+2) {
        match c { '('=>depth+=1,')'=>depth-=1,_=>{} }
        if depth==0 {
            let url=s[end+2..i].trim();
            let url=url.strip_prefix('<').and_then(|v|v.strip_suffix('>')).unwrap_or(url);
            return Some((label,url,i+1))
        }
    }
    None
}

/// 至少四级的路径要隐藏的前缀长度（UTF-16）：保留末两级与行号，如 `window/tabs.rs:128`。只差一个盘符或一级目录的不改写。
pub(super) fn short_prefix(label:&str)->Option<usize> {
    let cut=label.trim_end_matches(|c:char|c.is_ascii_digit() || c==':').rfind(['/','\\'])?;
    let cut=label[..cut].rfind(['/','\\'])?;
    label[..cut].rfind(['/','\\']).filter(|&n|n>0)?;
    Some(label[..=cut].encode_utf16().count())
}

pub(super) fn parse(text:&str,wide:&mut [u16],format:bool)->Vec<Link> {
    let mut links=Vec::new();
    if !text.contains(['.','\\','/']) { return links }
    let separator=|c:char|c.is_whitespace() || "，。！？、；：”“‘’《》【】（）「」\u{60}\"'<>|*".contains(c);
    let mut s=text;
    let mut pos=0;
    while !s.is_empty() {
        let first=s.chars().next().unwrap();
        let mut take=first.len_utf8();
        let mut found=None;
        if first=='[' && let Some((label,url,n))=markdown(s) {
            take=n;
            let prev=text[..text.len()-s.len()].chars().next_back();
            if !matches!(prev,Some('!'|'\\')) && let Some(dest)=target(url,true) {
                if format {
                    let finish=pos+s[..n].encode_utf16().count();
                    let end=pos+1+label.encode_utf16().count();
                    wide[pos]=0x2060;
                    // 旧格式已保留可见的 #L 行号。
                    if wide[end]!=0x2060 { wide[end..finish].fill(0x2060); }
                    found=Some((label,1,dest,finish-pos-1));
                } else { found=Some((&s[..n],0,dest,s[..n].encode_utf16().count())); }
            }
        } else if matches!(first,'\u{60}'|'"'|'\'') && let Some(n)=s[1..].find(first)
            && let Some(dest)=target(&s[1..1+n],false) {
            take=n+2;
            found=Some((&s[1..1+n],1,dest,1+s[1..1+n].encode_utf16().count()));
        } else if !separator(first) && !"([{},;=".contains(first) {
            let word=&s[..s.find(separator).unwrap_or(s.len())];
            let mut token=word.trim_end_matches(['.',',',';',':','!','?',']','}']);
            if first.is_ascii_alphabetic() && matches!(s.get(1..3),Some(":\\"|":/")) && word.len()<s.len()
                && !word.rsplit(['\\','/']).next().unwrap_or("").contains('.') {
                // 没有引号的 Windows 路径可能含空格，仅延伸到第一个带扩展名的文件。
                let span=&s[..s.find(|c|separator(c) && c!=' ').unwrap_or(s.len())];
                for (n,_) in span.match_indices(' ').chain(std::iter::once((span.len(),""))) {
                    let part=span[..n].trim_end_matches(['.',',',';',')']);
                    if part.contains("  ") || part[word.len().min(part.len())..].contains(':') && location(part).1.is_none() { break }
                    if part.rsplit(['\\','/']).next().is_some_and(|f|f.contains('.')) {
                        token=part;
                        break
                    }
                }
            }
            let extra=token.matches(')').count().saturating_sub(token.matches('(').count());
            let trim=extra.min(token.bytes().rev().take_while(|&b|b==b')').count());
            token=&token[..token.len()-trim];
            take=word.len().max(token.len());
            if let Some(dest)=target(token,false) {
                found=Some((token,0,dest,token.encode_utf16().count()));
            } else if let Some(i)=word.find(['(','[','=',',']) { take=i+1; }
        }
        if let Some((label,offset,target,end))=found {
            if format && offset<=1 && matches!(target,Target::File {..}) && let Some(hide)=short_prefix(label) {
                // 规则 4：正文里的裸路径与反引号路径只显示末两级加行号，前缀换成零宽字符，UTF-16 长度与源偏移不变；
                // 复制、搜索、悬停与打开仍用完整原文。
                let from=pos+offset;
                wide[from..from+hide].fill(0x2060);
            }
            links.push(Link { label:label.into(),target,start:(pos+offset) as u32,end:(pos+end) as u32 });
        }
        pos+=s[..take].encode_utf16().count();
        s=&s[take..];
    }
    links
}

impl Reader {
    pub fn link_at(&self,x:f32,y:f32)->Option<&Link> {
        if self.overlay_open() || !(self.header..self.header+self.height).contains(&y) { return None }
        let (i,dy)=self.index_at(y)?;
        let line=self.cache.get(&i)?;
        let (sx,sw)=self.span(i);
        let x=x-sx-self.indent(i);
        if !(0. ..sw).contains(&x) || dy>=line.height { return None }
        let n=line.cells.partition_point(|cell|cell.left<=x).saturating_sub(1);
        let cell=line.cells.get(n)?;
        if cell.links.is_empty() { return None }
        let mut hit=DWRITE_HIT_TEST_METRICS::default();
        let (mut tail,mut inside)=(BOOL::default(),BOOL::default());
        unsafe { cell.layout.HitTestPoint(x+line.pan.get()-cell.left-12.-line.gutter,dy-line.pad,&mut tail,&mut inside,&mut hit).ok()?; }
        cell.links.iter().find(|link|inside.as_bool() && hit.width>0. && (link.start..link.end).contains(&hit.textPosition))
    }
}

impl Link {
    pub(super) fn range(&self)->DWRITE_TEXT_RANGE {
        DWRITE_TEXT_RANGE { startPosition:self.start,length:self.end-self.start }
    }
}

#[test]
fn long_paths_show_the_last_two_levels_but_keep_the_source() {
    assert_eq!(short_prefix("src/bin/window/tabs.rs:128"),Some("src/bin/".len()));
    assert_eq!(short_prefix("C:\\Work\\Deckline\\window\\tabs.rs"),Some("C:\\Work\\Deckline\\".len()));
    assert_eq!(short_prefix("window/tabs.rs:128"),None);
    assert_eq!(short_prefix("C:\\中文 路径\\文件.md"),None);
    assert_eq!(short_prefix("bin/window/tabs.rs"),None);
    assert_eq!(short_prefix("tabs.rs"),None);
    for (text,shown) in [("见 src/bin/deckline-workbench/window/tabs.rs:128 处","见 window/tabs.rs:128 处"),
        ("见 `C:/Work/很长的目录/window/tabs.rs` 处","见 `window/tabs.rs` 处"),
        ("见 window/tabs.rs:12 处","见 window/tabs.rs:12 处")] {
        let mut wide=text.encode_utf16().collect::<Vec<_>>();
        let links=parse(text,&mut wide,true);
        assert_eq!(wide.len(),text.encode_utf16().count());
        assert_eq!(String::from_utf16(&wide).unwrap().replace('\u{2060}',""),shown);
        // 点击与悬停打开完整路径，显示文字（复制用）仍是原文。
        let Target::File { path,.. }=&links[0].target else { panic!() };
        assert!(path.ends_with("window\\tabs.rs") && text.contains(&links[0].label));
        // 代码块等非正文不改写。
        let mut raw=text.encode_utf16().collect::<Vec<_>>();
        parse(text,&mut raw,false);
        assert_eq!(String::from_utf16(&raw).unwrap(),text);
    }
}

#[test]
fn slash_phrases_are_plain_text_but_file_locations_still_link() {
    let s=r"仅改分支不丢滚动/草稿，新增/删除，读\写，and/or，foo/bar.xyz，chrome.rs:107，chrome/time.rs:43:9，./目录，../资料，[说明](资料/指南)";
    let links=parse(s,&mut s.encode_utf16().collect::<Vec<_>>(),true);
    assert_eq!(links.iter().map(Link::address).collect::<Vec<_>>(),
        [r"chrome.rs:107:1",r"chrome\time.rs:43:9",r".\目录",r"..\资料",r"资料\指南"]);
}

#[test]
fn web_and_local_links_keep_correct_utf16_ranges_and_reject_commands() {
    let text=r#"😀 [文档](https://example.org/a(b)?x=1&y=2)，[源文件](file:///C:/目录/one%20two.rs#L42C8) 见 src/main.rs:24:2，`C:\中文 路径\文件.md`。https://example.org/help!"#;
    let mut wide=text.encode_utf16().collect::<Vec<_>>();
    inline(&mut wide);
    let links=parse(text,&mut wide,true);
    assert_eq!(links.iter().map(Link::address).collect::<Vec<_>>(),[
        "https://example.org/a(b)?x=1&y=2",r"C:\目录\one two.rs:42:8",r"src\main.rs:24:2",r"C:\中文 路径\文件.md","https://example.org/help"]);
    assert_eq!(links[0].start,4);
    for s in ["demo.htm","demo.HTML#L32","设计.svg","指南.docx","演示.webm","音乐.flac","source.md"] {
        assert!(matches!(target(s,false),Some(Target::File { .. })),"{s}");
    }
    assert_eq!(target("demo.htm#L32",false),Some(Target::File {path:"demo.htm".into(),at:Some((32,1))}));
    let bare=r"文件 C:\Work Files\代码\main.rs:16 和其他说明。";
    assert_eq!(parse(bare,&mut bare.encode_utf16().collect::<Vec<_>>(),true)[0].address(),r"C:\Work Files\代码\main.rs:16:1");
    assert_eq!(String::from_utf16(&wide).unwrap().replace('\u{2060}',""),r"😀 文档，源文件 见 src/main.rs:24:2，C:\中文 路径\文件.md。https://example.org/help!");
    for s in ["[不要](javascript:alert(1))","file://host/share/a.rs",r"\\server\share\r.rs",r"\\?\C:\a.rs",
        "file:///C:/a%00.rs","file:///C:/a%3Aevil.rs","[x](command:open)","https://","[网络](file://///host/share)"] {
        assert!(parse(s,&mut s.encode_utf16().collect::<Vec<_>>(),true).is_empty(),"{s}");
    }
}
