//! 代码着色，聊天里的代码块和改动栏共用。先认注释和字符串，里面的词不再当成关键字或数字。
//! 只看这一行和上一行留下的状态，不建语法树，滚动时画到哪行算到哪行。
use crate::style::PAL;
use std::ops::Range;

/// 顺序与 `Palette::syntax` 一致。
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub enum Tone { Comment, Text, Number, Keyword, Type, Call, Field, Constant }
impl Tone { pub fn ink(self)->u32 { PAL.syntax[self as usize] } }

/// `Loose` 是认不出语言的代码：注释记号前后有空白才算，免得误伤。
#[derive(Clone,Copy,PartialEq,Eq,Debug,Default)]
pub enum Lang { #[default] Plain, Loose, Rust, Script, C, Go, Python, Shell, Lua, Sql, Css, Markup, Json, Config, Markdown }

/// 到行尾还没结束、要带到下一行的注释或字符串。
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Open { #[default] None, Block(usize), Lua(usize,bool), Until(&'static str,Tone) }
impl Open {
    fn tone(self)->Tone { match self { Self::Lua(_,false)=>Tone::Text,Self::Until(_,tone)=>tone,_=>Tone::Comment } }
}

const LOOSE:&[&str]=&["if","else","elif","elseif","fn","func","function","def","let","mut","pub","struct","enum","trait","impl","class","async","await","local","const","static",
    "var","return","for","in","while","loop","break","continue","import","from","use","mod","end","match","type","where","new","try","catch","finally","throw","yield",
    "lambda","then","do","switch","case","default","interface","package","go","defer","and","or","not","repeat","until"];
const RUST:&[&str]=&["as","async","await","break","const","continue","crate","dyn","else","enum","extern","fn","for","if","impl","in","let","loop","match","mod","move","mut",
    "pub","ref","return","static","struct","super","trait","type","union","unsafe","use","where","while"];
const SCRIPT:&[&str]=&["abstract","as","async","await","break","case","catch","class","const","continue","declare","default","delete","do","else","enum","export","extends","finally",
    "for","from","function","get","if","implements","import","in","instanceof","interface","let","namespace","new","of","private","protected","public","readonly","return","set",
    "static","switch","throw","try","type","typeof","var","void","while","yield"];
const C:&[&str]=&["abstract","as","auto","base","break","case","catch","class","const","constexpr","continue","default","define","delete","do","else","endif","enum","explicit","extends",
    "extern","final","finally","for","foreach","friend","fun","goto","if","ifdef","ifndef","implements","import","in","include","inline","interface","internal","is","let","namespace",
    "new","noexcept","operator","out","override","package","params","pragma","private","protected","public","readonly","record","ref","return","sealed","sizeof","static","struct",
    "super","switch","template","throw","throws","try","typedef","typename","union","using","val","var","virtual","void","volatile","when","where","while","yield"];
const GO:&[&str]=&["break","case","chan","const","continue","default","defer","else","fallthrough","for","func","go","goto","if","import","interface","map","package","range","return",
    "select","struct","switch","type","var"];
const PYTHON:&[&str]=&["and","as","assert","async","await","break","case","class","continue","def","del","elif","else","except","finally","for","from","global","if","import","in","is",
    "lambda","match","nonlocal","not","or","pass","raise","return","try","while","with","yield"];
const SHELL:&[&str]=&["begin","break","case","catch","class","continue","def","do","done","elif","else","elseif","elsif","end","esac","exit","export","fi","finally","for","foreach",
    "function","if","in","local","module","param","process","require","return","select","set","shift","source","switch","then","throw","trap","try","unless","unset","until","while",
    "FROM","RUN","COPY","ADD","ENV","ARG","WORKDIR","CMD","ENTRYPOINT","EXPOSE","USER","VOLUME"];
const LUA:&[&str]=&["and","break","continue","do","else","elseif","end","export","for","function","goto","if","in","local","not","or","repeat","return","then","type","typeof","until","while"];
const SQL:&[&str]=&["add","all","alter","and","as","asc","begin","between","by","case","check","column","commit","constraint","create","cross","default","delete","desc","distinct","drop",
    "else","end","exists","foreign","from","full","group","having","if","in","index","inner","insert","into","is","join","key","left","like","limit","not","offset","on","or","order",
    "outer","primary","references","replace","returning","right","rollback","select","set","table","then","trigger","union","unique","update","using","values","view","when","where","with"];
const CONSTANTS:&[&str]=&["true","false","True","False","None","nil","null","undefined","NULL","nullptr","NaN","iota","self","Self","this","cls","super"];
const PRIMITIVES:&[&str]=&["bool","boolean","char","str","string","number","any","unknown","never","object","byte","short","int","long","float","double","decimal","unsigned","signed",
    "u8","u16","u32","u64","u128","usize","i8","i16","i32","i64","i128","isize","f32","f64","int8","int16","int32","int64","uint","uint8","uint16","uint32","uint64","rune","error",
    "size_t","buffer","thread","vector","list","dict","tuple","bytes"];

impl Lang {
    /// 按文件名认语言。
    pub fn of_path(path:&str)->Self {
        let name=path.rsplit(['/','\\']).next().unwrap_or(path).to_ascii_lowercase();
        if matches!(name.as_str(),"dockerfile"|"makefile"|".gitignore"|".gitattributes") { return Self::Shell }
        match Self::named(name.rsplit_once('.').map_or("",|(_,e)|e)) { Some(Self::Loose)|None=>Self::Plain,Some(lang)=>lang }
    }

    /// 按代码块开头写的语言名认，例如 ```rust 里的 rust。没写语言时标签是本地化的「代码 / Code」。
    pub fn of_label(label:&str)->Self {
        let label=label.trim().to_ascii_lowercase();
        let name=label.split(|c:char|c.is_whitespace() || c==',' || c=='{').next().unwrap_or_default().trim_start_matches('.');
        match name {
            ""|"代码"|"code"|"text"|"txt"|"plain"|"plaintext"|"md"|"markdown"|"mdx"|"log"|"logs"|"output"|"out"|"csv"|"tsv"|"diff"|"patch"|"prompt"|"quote"=>Self::Plain,
            _=>Self::named(name).unwrap_or(Self::Loose),
        }
    }

    fn named(name:&str)->Option<Self> {
        Some(match name {
            "rust"|"rs"=>Self::Rust,
            "js"|"javascript"|"mjs"|"cjs"|"ts"|"typescript"|"mts"|"cts"|"jsx"|"tsx"=>Self::Script,
            "c"|"h"|"cpp"|"c++"|"cc"|"cxx"|"hpp"|"hh"|"cs"|"csharp"|"c#"|"java"|"kotlin"|"kt"|"kts"|"swift"|"dart"|"scala"|"zig"|"groovy"|"gradle"|"objc"|"m"|"mm"|"proto"|"glsl"|"hlsl"|"wgsl"|"shader"|"v"|"d"=>Self::C,
            "go"|"golang"=>Self::Go,
            "py"|"python"|"python3"|"pyi"|"pyw"=>Self::Python,
            "sh"|"bash"|"zsh"|"shell"|"fish"|"ps1"|"psm1"|"psd1"|"powershell"|"pwsh"|"rb"|"ruby"|"pl"|"perl"|"r"|"dockerfile"|"makefile"|"make"|"mk"|"cmake"|"nim"|"elixir"|"ex"|"exs"|"nix"|"gitignore"=>Self::Shell,
            "lua"|"luau"=>Self::Lua,
            "sql"|"plsql"|"psql"|"mysql"|"haskell"|"hs"|"elm"|"ada"=>Self::Sql,
            "css"|"scss"|"less"=>Self::Css,
            "html"|"htm"|"xml"|"svg"|"vue"|"svelte"|"xaml"|"csproj"|"plist"|"rbxlx"|"rbxmx"=>Self::Markup,
            "json"|"jsonc"|"json5"=>Self::Json,
            "toml"|"yaml"|"yml"|"ini"|"cfg"|"conf"|"env"|"properties"|"editorconfig"=>Self::Config,
            "md"|"markdown"|"mdx"=>Self::Markdown,
            "php"=>Self::Loose,
            _=>return None,
        })
    }

    fn slash(self)->bool { matches!(self,Self::Rust|Self::Script|Self::C|Self::Go|Self::Json|Self::Loose) }
    fn block(self)->bool { self.slash() || matches!(self,Self::Css|Self::Sql) }

    fn keywords(self)->&'static [&'static str] {
        match self {
            Self::Loose=>LOOSE,Self::Rust=>RUST,Self::Script=>SCRIPT,Self::C=>C,Self::Go=>GO,Self::Python=>PYTHON,Self::Shell=>SHELL,Self::Lua=>LUA,Self::Sql=>SQL,_=>&[],
        }
    }

    /// 这一行会不会留下没结束的注释或字符串。不会的行不用为后面的行先算一遍。
    pub fn opens(self,line:&str)->bool {
        self.block() && line.contains("/*") || match self {
            Self::Lua=>line.contains("[[") || line.contains("[="),
            Self::Python=>line.contains("\"\"\"") || line.contains("'''"),
            Self::Script|Self::Go=>line.contains('`'),
            Self::Rust=>line.contains("r#\""),
            Self::Markup=>line.contains("<!--"),
            Self::Markdown=>line.contains("```") || line.contains("<!--"),
            _=>false,
        }
    }

    /// 改动只露出一段代码，开头可能正在注释中间：先遇到注释结尾就是。
    pub fn starts_inside<'a>(self,lines:impl Iterator<Item=&'a str>)->Open {
        if !self.block() { return Open::None }
        for line in lines {
            match (line.find("/*"),line.find("*/")) {
                (a,Some(b)) if a.is_none_or(|a|b<a)=>return Open::Block(1),
                (Some(_),_)=>break,
                _=>{}
            }
        }
        Open::None
    }
}

fn ident(c:char)->bool { c.is_alphanumeric() || c=='_' }
fn starts(rest:&[char],s:&str)->bool { s.chars().enumerate().all(|(k,c)|rest.get(k)==Some(&c)) }

/// 从这里开始的跨行注释或字符串，以及开头记号有几个字符。
fn begin(rest:&[char],lang:Lang)->Option<(Open,usize)> {
    match lang {
        Lang::Lua=>{
            let comment=starts(rest,"--");
            let at=if comment { 2 } else { 0 };
            if rest.get(at)!=Some(&'[') { return None }
            let eq=rest[at+1..].iter().take_while(|&&c|c=='=').count();
            (rest.get(at+1+eq)==Some(&'[')).then_some((Open::Lua(eq,comment),at+2+eq))
        }
        Lang::Python if starts(rest,"\"\"\"")=>Some((Open::Until("\"\"\"",Tone::Text),3)),
        Lang::Python if starts(rest,"'''")=>Some((Open::Until("'''",Tone::Text),3)),
        Lang::Script|Lang::Go if rest[0]=='`'=>Some((Open::Until("`",Tone::Text),1)),
        Lang::Rust if starts(rest,"r#\"")=>Some((Open::Until("\"#",Tone::Text),3)),
        Lang::Markup|Lang::Markdown if starts(rest,"<!--")=>Some((Open::Until("-->",Tone::Comment),4)),
        Lang::Markdown if starts(rest,"```")=>Some((Open::Until("```",Tone::Text),3)),
        _ if lang.block() && starts(rest,"/*")=>Some((Open::Block(1),2)),
        _=>None,
    }
}

/// 走到跨行内容的结尾，没有结尾就到行尾并把状态留给下一行。
fn finish(chars:&[char],mut i:usize,lang:Lang,open:&mut Open)->usize {
    while i<chars.len() {
        let rest=&chars[i..];
        match *open {
            Open::Block(depth) if starts(rest,"*/")=>{
                i+=2;
                if depth==1 { *open=Open::None; return i }
                *open=Open::Block(depth-1);
            }
            Open::Block(depth) if lang==Lang::Rust && starts(rest,"/*")=>{ *open=Open::Block(depth+1); i+=2; }
            Open::Lua(eq,_) if rest[0]==']' && rest.get(1+eq)==Some(&']') && rest[1..1+eq].iter().all(|&c|c=='=')=>{ *open=Open::None; return i+eq+2 }
            Open::Until(_,_) if rest[0]=='\\'=>i+=2,
            Open::Until(end,_) if starts(rest,end)=>{ *open=Open::None; return i+end.len() }
            Open::None=>return i,
            _=>i+=1,
        }
    }
    chars.len()
}

/// 一个词该染什么颜色，普通变量不染。
fn word(chars:&[char],at:Range<usize>,lang:Lang)->Option<Tone> {
    let text:String=chars[at.clone()].iter().collect();
    let before=at.start.checked_sub(1).map(|i|chars[i]);
    let rest=chars[at.end..].iter().position(|c|!c.is_whitespace()).map_or(&[][..],|k|&chars[at.end+k..]);
    let next=rest.first().copied();
    let touching=chars.get(at.end).copied();
    match lang {
        Lang::Json=>return matches!(text.as_str(),"true"|"false"|"null").then_some(Tone::Constant),
        Lang::Config=>{
            let key=matches!(next,Some('='|':')) && chars[..at.start].iter().all(|&c|c.is_whitespace() || ident(c) || matches!(c,'-'|'.'|'"'));
            return if key { Some(Tone::Field) } else if chars.iter().find(|c|!c.is_whitespace())==Some(&'[') && !chars.contains(&'=') { Some(Tone::Type) }
                else { matches!(text.as_str(),"true"|"false"|"yes"|"no"|"on"|"off"|"null").then_some(Tone::Constant) }
        }
        Lang::Css=>return match before {
            Some('.'|'#')=>Some(Tone::Type),
            Some('@')=>Some(Tone::Keyword),
            Some('$')=>Some(Tone::Field),
            _ if next==Some(':') && rest.get(1)!=Some(&':') && !chars.contains(&'{')=>Some(Tone::Field),
            _ if touching==Some('(')=>Some(Tone::Call),
            _=>None,
        },
        Lang::Markup=>{
            let tag=before==Some('<') || before==Some('/') && at.start>1 && chars[at.start-2]=='<';
            return if tag { Some(Tone::Keyword) } else { (next==Some('=')).then_some(Tone::Field) }
        }
        _=>{}
    }
    let dotted=before==Some('.') && (at.start<2 || chars[at.start-2]!='.') || lang==Lang::Lua && before==Some(':') && touching==Some('(');
    if !dotted {
        let known=if lang==Lang::Sql { lang.keywords().contains(&text.to_ascii_lowercase().as_str()) } else { lang.keywords().contains(&text.as_str()) };
        if known { return Some(Tone::Keyword) }
        if CONSTANTS.contains(&text.as_str()) { return Some(Tone::Constant) }
        if before==Some('$') && lang==Lang::Shell { return Some(Tone::Field) }
        if before==Some('@') && matches!(lang,Lang::Python|Lang::Script|Lang::C) { return Some(Tone::Call) }
    }
    if touching==Some('(') || lang==Lang::Rust && touching==Some('!') && matches!(chars.get(at.end+1),Some('('|'['|'{')) { return Some(Tone::Call) }
    if dotted { return Some(Tone::Field) }
    if lang==Lang::Shell { return None }
    let upper=text.chars().next().is_some_and(char::is_uppercase);
    if upper && text.chars().count()>1 && !text.chars().any(char::is_lowercase) { return Some(Tone::Constant) }
    (upper || PRIMITIVES.contains(&text.as_str())).then_some(Tone::Type)
}

/// Markdown 只标结构：标题、引用、列表记号、行内代码、加粗和链接地址。
fn markdown(chars:&[char],out:&mut Vec<(Range<usize>,Tone)>) {
    let n=chars.len();
    let lead=chars.iter().position(|c|!c.is_whitespace()).unwrap_or(n);
    let rest=&chars[lead..];
    let hashes=rest.iter().take_while(|&&c|c=='#').count();
    if (1..=6).contains(&hashes) && rest.get(hashes).is_none_or(|&c|c==' ') { out.push((lead..n,Tone::Keyword)); return }
    if rest.first()==Some(&'>') { out.push((lead..n,Tone::Comment)); return }
    let digits=rest.iter().take_while(|c|c.is_ascii_digit()).count();
    let mark=if matches!(rest.first(),Some('-'|'*'|'+')) && rest.get(1)==Some(&' ') { 1 } else if digits>0 && starts(&rest[digits..],". ") { digits+1 } else { 0 };
    if mark>0 { out.push((lead..lead+mark,Tone::Constant)); }
    let mut i=lead+mark;
    while i<n {
        let close=|from:usize,s:&str|(from..n).find(|&k|starts(&chars[k..],s));
        if chars[i]=='`' && let Some(end)=close(i+1,"`") { out.push((i..end+1,Tone::Text)); i=end+1; }
        else if starts(&chars[i..],"**") && let Some(end)=close(i+2,"**") { out.push((i..end+2,Tone::Type)); i=end+2; }
        else if starts(&chars[i..],"](") && let Some(end)=close(i+2,")") { out.push((i+2..end,Tone::Field)); i=end+1; }
        else { i+=1; }
    }
}

/// 按字符下标返回要染色的区间。`open` 进来时是上一行留下的状态，出去时给下一行。
pub fn scan(line:&str,lang:Lang,open:&mut Open)->Vec<(Range<usize>,Tone)> {
    if lang==Lang::Plain { return Vec::new() }
    // 压成一行的超长文件只染前面这一段。
    let chars:Vec<char>=line.chars().take(4096).collect();
    let n=chars.len();
    let mut out=Vec::new();
    if lang==Lang::Markdown && *open==Open::None && !line.trim_start().starts_with("```") && !line.contains("<!--") { markdown(&chars,&mut out); return out }
    let closing=|from:usize,quote:char|->Option<usize> {
        let mut j=from;
        while j<n {
            if chars[j]=='\\' { j+=2; continue }
            if chars[j]==quote { return Some(j) }
            j+=1;
        }
        None
    };
    let kebab=matches!(lang,Lang::Css|Lang::Markup|Lang::Config);
    let mut i=0;
    while i<n {
        let from=i;
        if *open==Open::None && let Some((next,skip))=begin(&chars[i..],lang) { *open=next; i+=skip; }
        if *open!=Open::None {
            let tone=open.tone();
            i=finish(&chars,i,lang,open);
            out.push((from..i,tone));
            continue
        }
        let c=chars[i];
        let next=chars.get(i+1).copied();
        let prev=i.checked_sub(1).map(|p|chars[p]);
        let spaced=prev.is_none_or(char::is_whitespace);
        let comment=match (c,next) {
            ('/',Some('/'))=>lang.slash(),
            ('#',_)=>match lang { Lang::Python|Lang::Shell=>spaced || prev!=Some('$') && prev!=Some('{'),Lang::Config=>spaced,Lang::Loose=>spaced && next.is_none_or(|q|q==' '),_=>false },
            ('-',Some('-'))=>match lang { Lang::Lua|Lang::Sql=>true,Lang::Loose=>spaced && chars.get(i+2).is_none_or(|q|*q==' '),_=>false },
            (';',_)=>lang==Lang::Config && spaced,
            _=>false,
        };
        if comment { out.push((i..n,Tone::Comment)); break }
        if lang==Lang::Markup && matches!(c,'"'|'\'') && prev!=Some('=') { i+=1; continue }
        if c=='"' || c=='`' && lang!=Lang::Markdown {
            let end=closing(i+1,c).map_or(n,|j|j+1);
            let key=matches!(lang,Lang::Json|Lang::Config) && chars[end..].iter().find(|c|!c.is_whitespace()).is_some_and(|c|*c==':' || *c=='=' && lang==Lang::Config);
            out.push((i..end,if key { Tone::Field } else { Tone::Text }));
            i=end;
            continue
        }
        if c=='\'' {
            // 字符字面量或带闭合的单引号串算字符串；Rust 生命周期另染，英文撇号不染。
            let run=(i+1..n).find(|&j|!ident(chars[j])).unwrap_or(n);
            let literal=if next==Some('\\') { closing(i+1,'\'') }
                else if run>i+1 && run<n && chars[run]=='\'' { Some(run) }
                else if prev.is_some_and(|p|ident(p) || p=='&' || p=='<') || lang==Lang::Rust { None }
                else { closing(i+1,'\'') };
            if let Some(end)=literal { out.push((i..end+1,Tone::Text)); i=end+1; }
            else if lang==Lang::Rust && run>i+1 && next.is_some_and(|c|!c.is_ascii_digit()) { out.push((i..run,Tone::Constant)); i=run; }
            else { i+=1; }
            continue
        }
        if lang==Lang::Css && c=='#' && chars[..i].contains(&':') {
            let end=(i+1..n).find(|&j|!chars[j].is_ascii_hexdigit()).unwrap_or(n);
            if (4..=9).contains(&(end-i)) { out.push((i..end,Tone::Number)); i=end; continue }
        }
        if c.is_ascii_digit() && !prev.is_some_and(ident) && lang!=Lang::Markup {
            let mut end=i+1;
            while end<n && (ident(chars[end]) || chars[end]=='.' && chars.get(end+1).is_some_and(char::is_ascii_digit)) { end+=1; }
            out.push((i..end,Tone::Number));
            i=end;
            continue
        }
        if ident(c) {
            let end=(i..n).find(|&j|!ident(chars[j]) && !(kebab && chars[j]=='-')).unwrap_or(n);
            if let Some(tone)=word(&chars,i..end,lang) { out.push((i..end,tone)); }
            i=end;
            continue
        }
        i+=1;
    }
    out
}

/// 把字符区间换成 (UTF-16 起点, 长度)，给排版用。
pub fn utf16(line:&str,ranges:Vec<(Range<usize>,Tone)>)->Vec<(u32,u32,Tone)> {
    if ranges.is_empty() { return Vec::new() }
    let mut at=vec![0u32];
    for c in line.chars() { at.push(at[at.len()-1]+c.len_utf16() as u32); }
    ranges.into_iter().map(|(r,tone)|(at[r.start],at[r.end]-at[r.start],tone)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Tone::*;

    fn words(line:&str,lang:Lang)->Vec<(String,Tone)> {
        scan(line,lang,&mut Open::None).into_iter().map(|(r,t)|(line.chars().skip(r.start).take(r.len()).collect(),t)).collect()
    }
    fn has(line:&str,lang:Lang,want:&[(&str,Tone)]) {
        let got=words(line,lang);
        for (text,tone) in want { assert!(got.iter().any(|(s,t)|s==text && t==tone),"{line:?} 缺 {text:?} {tone:?}: {got:?}"); }
    }

    #[test]
    fn block_comments_resume_only_after_the_matching_close() {
        for (lang,open,inner,close) in [(Lang::Rust,"/*","/* if */ return","*/"),(Lang::C,"/*","if for in","*/"),(Lang::Lua,"--[=[","if ]] for","]=]")] {
            let mut state=Open::None;
            scan(&format!("\"{open}\""),lang,&mut state);
            assert_eq!(state,Open::None,"字符串里的注释记号不算");
            scan(open,lang,&mut state);
            assert!(scan("",lang,&mut state).is_empty());
            assert_eq!(scan(inner,lang,&mut state),[(0..inner.len(),Comment)]);
            let keyword=if lang==Lang::Lua { "local" } else { "return" };
            assert_eq!(scan(&format!("{close} {keyword}"),lang,&mut state),[(0..close.len(),Comment),(close.len()+1..close.len()+1+keyword.len(),Keyword)]);
            assert_eq!(state,Open::None);
        }
    }

    #[test]
    fn long_strings_keep_their_color_on_every_line() {
        for (lang,open,inner,close) in [(Lang::Python,"x = \"\"\"if","for 1 in","done\"\"\""),(Lang::Script,"const s=`if","return ${1}","end`"),(Lang::Lua,"local s=[[if","for 1","end]]"),(Lang::Rust,"let s=r#\"if","\"for\"","end\"#")] {
            let mut state=Open::None;
            assert!(lang.opens(open));
            scan(open,lang,&mut state);
            assert_eq!(scan(inner,lang,&mut state),[(0..inner.chars().count(),Text)],"{lang:?}");
            assert_eq!(scan(close,lang,&mut state),[(0..close.chars().count(),Text)]);
            assert_eq!(state,Open::None);
        }
    }

    #[test]
    fn each_language_marks_types_calls_fields_and_constants() {
        has("pub fn draw(&mut self,p:&Paint)->Result<()> { p.fill(MIN,0.5,\"边\"); vec![1] }",Lang::Rust,
            &[("pub",Keyword),("fn",Keyword),("draw",Call),("self",Constant),("Paint",Type),("Result",Type),("fill",Call),("MIN",Constant),("0.5",Number),("\"边\"",Text),("vec",Call)]);
        has("fn f<'a>(x:&'a str)->char { 'x' }",Lang::Rust,&[("'a",Constant),("str",Type),("'x'",Text)]);
        has("local hp: number = self.Config.MaxHp + math.floor(v) -- 生命",Lang::Lua,
            &[("local",Keyword),("number",Type),("self",Constant),("Config",Field),("MaxHp",Field),("floor",Call),("-- 生命",Comment)]);
        has("export const useUser = async (id: string) => await api.get(`/u/${id}`)",Lang::Script,&[("export",Keyword),("string",Type),("get",Call),("`/u/${id}`",Text)]);
        has("@cached\n".trim(),Lang::Python,&[("cached",Call)]);
        has("def load(path): return None  # 空",Lang::Python,&[("def",Keyword),("load",Call),("None",Constant),("# 空",Comment)]);
        has("SELECT id FROM users WHERE n = 'a' -- 全部",Lang::Sql,&[("SELECT",Keyword),("FROM",Keyword),("'a'",Text),("-- 全部",Comment)]);
        has("  \"name\": \"deckline\", \"n\": 3, \"ok\": true",Lang::Json,&[("\"name\"",Field),("\"deckline\"",Text),("3",Number),("true",Constant)]);
        has("opt-level = 3 # 体积",Lang::Config,&[("opt-level",Field),("3",Number),("# 体积",Comment)]);
        has("[profile.release]",Lang::Config,&[("profile",Type),("release",Type)]);
        has("<div class=\"row\">it's</div>",Lang::Markup,&[("div",Keyword),("class",Field),("\"row\"",Text)]);
        has("  color: #ff8800;",Lang::Css,&[("color",Field),("#ff8800",Number)]);
        has(".row { margin: calc(4px + 1em); }",Lang::Css,&[("row",Type),("calc",Call),("4px",Number)]);
        has("echo $HOME # 家目录",Lang::Shell,&[("HOME",Field),("# 家目录",Comment)]);
        has("## 标题",Lang::Markdown,&[("## 标题",Keyword)]);
        has("- 用 `cargo` 编译，**不要** 看 [文档](a.md)",Lang::Markdown,&[("-",Constant),("`cargo`",Text),("**不要**",Type),("a.md",Field)]);
    }

    #[test]
    fn comments_and_strings_keep_the_words_inside_plain() {
        let s=r#"    let s = "fn if 12"; // return 3 fn"#;
        assert_eq!(words(s,Lang::Rust),[("let".into(),Keyword),("\"fn if 12\"".into(),Text),("// return 3 fn".into(),Comment)]);
        assert_eq!(words("x = 'if' # for while",Lang::Loose),[("'if'".into(),Text),("# for while".into(),Comment)]);
        assert_eq!(words("local a=1--if in for",Lang::Lua),[("local".into(),Keyword),("1".into(),Number),("--if in for".into(),Comment)]);
        assert_eq!(words("a = b // 2  # half",Lang::Python),[("2".into(),Number),("# half".into(),Comment)]);
        assert!(words("don't return",Lang::Loose).iter().any(|t|t.0=="return"));
        assert!(words("#[derive(Debug)] fn f(){}",Lang::Rust).iter().all(|t|t.1!=Comment));
        assert!(words("a--b",Lang::Loose).iter().all(|t|t.1!=Comment));
    }

    #[test]
    fn plain_text_and_unlabelled_fences_stay_uncolored() {
        for label in ["","代码","Code","text","txt","md","Markdown","log","plaintext","diff"] {
            assert!(words("if you look in for loops, 3 times",Lang::of_label(label)).is_empty(),"{label:?}");
        }
        assert_eq!(Lang::of_label("rust ignore"),Lang::of_label("rs"));
        assert_eq!(Lang::of_label("unknown-lang"),Lang::Loose);
        assert_eq!((Lang::of_path("a/b.RS"),Lang::of_path("src\\Main.luau"),Lang::of_path("LICENSE"),Lang::of_path("Dockerfile")),(Lang::Rust,Lang::Lua,Lang::Plain,Lang::Shell));
        assert!(words("New line in readme for you",Lang::of_path("README.md")).is_empty());
    }

    #[test]
    fn a_hunk_that_starts_inside_a_comment_is_recognized() {
        assert_eq!(Lang::C.starts_inside(["still note","end */","int x;"].into_iter()),Open::Block(1));
        assert_eq!(Lang::C.starts_inside(["int x; /* a */"].into_iter()),Open::None);
        assert_eq!(Lang::Python.starts_inside(["*/"].into_iter()),Open::None);
    }

    #[test]
    fn utf16_positions_follow_wide_characters() {
        let line="🙂 let 中 = 1";
        assert_eq!(utf16(line,scan(line,Lang::Loose,&mut Open::None)),[(3,3,Keyword),(11,1,Number)]);
    }

    #[test]
    fn every_tone_is_readable_on_code_backgrounds_in_all_themes() {
        use crate::style::{Theme,contrast};
        for theme in [Theme::Warm,Theme::Ink,Theme::Paper] {
            let p=theme.palette();
            for bg in [p.code,p.surface,p.output,p.plus,p.minus] {
                for (i,fg) in p.syntax.iter().enumerate() { assert!(contrast(*fg,bg)>=4.5,"{theme:?} {i} {fg:06X}/{bg:06X} = {}",contrast(*fg,bg)); }
            }
        }
    }
}
