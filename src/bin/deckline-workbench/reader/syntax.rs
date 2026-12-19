//! 代码块只做四类轻量着色。先认注释和字符串，里面的词不会再当成关键字或数字。
//! 结果写进行布局的绘制效果，随行缓存，滚动时不重算。

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Token { Comment, Text, Number, Keyword }

const KEYWORDS:&[&str]=&["if","else","fn","let","mut","pub","struct","enum","trait","impl","class","def","function","async","await","local","const","static",
    "var","true","false","null","None","nil","return","for","in","while","loop","break","continue","import","from","use","mod","end","match","type","self",
    "Self","where","new","try","catch","finally","throw","yield","lambda","elif","then","do","switch","case","default","interface","package","func","go","defer"];

fn ident(c:char)->bool { c.is_alphanumeric() || c=='_' }

/// 注释记号的认法：Off 不认，Spaced 只认前后有空白的（语言不明时避免误伤），Always 紧贴也认。
#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Mark { Off, Spaced, Always }

/// 代码块的着色方式，由围栏语言决定。纯文本、Markdown、日志与无语言围栏保持原色。
#[derive(Clone,Copy,PartialEq,Eq,Debug,Default)]
pub(super) enum Lang { #[default] Plain, Lua, Rust, Code { slash:bool, hash:Mark, dash:Mark } }

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(super) enum Block { #[default] None, Slash(usize), Lua(usize) }

/// 围栏标签（```rust 中的 rust）对应的着色方式。无语言时标签是本地化的「代码 / Code」。
pub(super) fn lang(label:&str)->Lang {
    let label=label.trim().to_ascii_lowercase();
    let name=label.split(|c:char|c.is_whitespace() || c==',' || c=='{').next().unwrap_or_default().trim_start_matches('.');
    use Mark::*;
    match name {
        ""|"代码"|"code"|"text"|"txt"|"plain"|"plaintext"|"md"|"markdown"|"mdx"|"log"|"logs"|"output"|"out"|"csv"|"tsv"|"diff"|"patch"|"prompt"|"quote"=>Lang::Plain,
        "python"|"py"|"python3"|"sh"|"bash"|"zsh"|"shell"|"fish"|"ruby"|"rb"|"perl"|"pl"|"yaml"|"yml"|"toml"|"r"|"powershell"|"ps1"|"pwsh"|"dockerfile"|"makefile"|"make"|"cmake"|"nim"|"elixir"|"ex"|"exs"|"nix"|"gitignore"|"conf"|"ini"
            =>Lang::Code { slash:false,hash:Always,dash:Off },
        "lua"|"luau"=>Lang::Lua,
        "sql"|"haskell"|"hs"|"elm"|"ada"|"plsql"|"psql"|"mysql"=>Lang::Code { slash:false,hash:Off,dash:Always },
        "rust"|"rs"=>Lang::Rust,
        "c"|"h"|"cpp"|"c++"|"cc"|"hpp"|"cs"|"csharp"|"c#"|"java"|"kotlin"|"kt"|"swift"|"go"|"golang"|"js"|"javascript"|"mjs"|"cjs"|"ts"|"typescript"
            |"jsx"|"tsx"|"json"|"jsonc"|"json5"|"dart"|"scala"|"zig"|"css"|"scss"|"less"|"groovy"|"gradle"|"objc"|"proto"|"glsl"|"hlsl"|"wgsl"|"v"|"d"|"vue"|"svelte"
            =>Lang::Code { slash:true,hash:Off,dash:Off },
        "php"=>Lang::Code { slash:true,hash:Always,dash:Off },
        _=>Lang::Code { slash:true,hash:Spaced,dash:Spaced },
    }
}

/// 返回 (UTF-16 起点, UTF-16 长度, 类别)，只把未闭合的块注释带到下一行。
pub(super) fn scan(line:&str,lang:Lang,block:&mut Block)->Vec<(u32,u32,Token)> {
    let (slash,hash,dash)=match lang {
        Lang::Plain=>return Vec::new(),
        Lang::Rust=>(true,Mark::Off,Mark::Off),
        Lang::Lua=>(false,Mark::Off,Mark::Always),
        Lang::Code { slash,hash,dash }=>(slash,hash,dash),
    };
    let chars:Vec<char>=line.chars().collect();
    let mut at=Vec::with_capacity(chars.len()+1);
    let mut sum=0u32;
    for c in &chars { at.push(sum); sum+=c.len_utf16() as u32; }
    at.push(sum);
    let n=chars.len();
    let mut out=Vec::new();
    let mut push=|from:usize,to:usize,kind:Token|if to>from { out.push((at[from],at[to]-at[from],kind)); };
    let closing=|from:usize,quote:char|->Option<usize> {
        let mut j=from;
        while j<n {
            if chars[j]=='\\' { j+=2; continue }
            if chars[j]==quote { return Some(j) }
            j+=1;
        }
        None
    };
    let mut i=0;
    while i<n {
        let c=chars[i];
        let next=chars.get(i+1).copied();
        let prev=i.checked_sub(1).map(|p|chars[p]);
        let spaced=prev.is_none_or(char::is_whitespace);
        let hashed=c=='#' && match hash { Mark::Off=>false,Mark::Always=>true,Mark::Spaced=>spaced && next.is_none_or(|q|q==' ') };
        let dashed=c=='-' && next==Some('-') && match dash { Mark::Off=>false,Mark::Always=>true,Mark::Spaced=>spaced && chars.get(i+2).is_none_or(|q|*q==' ') };
        let from=i;
        if *block==Block::None {
            if slash && c=='/' && next==Some('*') {
                *block=Block::Slash(1);
                i+=2;
            } else if lang==Lang::Lua && dashed && chars.get(i+2)==Some(&'[') {
                let eq=chars[i+3..].iter().take_while(|&&c|c=='=').count();
                if chars.get(i+3+eq)==Some(&'[') { *block=Block::Lua(eq); i+=4+eq; }
            }
        }
        if *block!=Block::None {
            while i<n {
                match *block {
                    Block::Slash(depth) if chars[i..].starts_with(&['*','/'])=>{
                        i+=2;
                        if depth==1 { *block=Block::None; break }
                        *block=Block::Slash(depth-1);
                    }
                    Block::Slash(depth) if lang==Lang::Rust && chars[i..].starts_with(&['/','*'])=>{
                        *block=Block::Slash(depth+1);
                        i+=2;
                    }
                    Block::Lua(eq) if chars[i]==']' && chars.get(i+1+eq)==Some(&']') && chars[i+1..i+1+eq].iter().all(|&c|c=='=')=>{
                        *block=Block::None;
                        i+=eq+2;
                        break
                    }
                    _=>i+=1,
                }
            }
            push(from,i,Token::Comment);
            continue
        }
        if slash && c=='/' && next==Some('/') || hashed || dashed {
            push(i,n,Token::Comment);
            break
        }
        if c=='"' || c=='`' {
            let end=closing(i+1,c).map_or(n,|j|j+1);
            push(i,end,Token::Text);
            i=end;
            continue
        }
        if c=='\'' {
            // 字符字面量或带闭合的单引号串算字符串；Rust 生命周期和英文撇号不着色。
            let run=(i+1..n).find(|&j|!ident(chars[j])).unwrap_or(n);
            let literal=if next==Some('\\') { closing(i+1,'\'') }
                else if run>i+1 && run<n && chars[run]=='\'' { Some(run) }
                else if prev.is_some_and(|p|ident(p) || p=='&' || p=='<') { None }
                else { closing(i+1,'\'') };
            if let Some(end)=literal { push(i,end+1,Token::Text); i=end+1; } else { i+=1; }
            continue
        }
        if c.is_ascii_digit() && !prev.is_some_and(ident) {
            let mut end=i+1;
            while end<n && (ident(chars[end]) || chars[end]=='.' && chars.get(end+1).is_some_and(char::is_ascii_digit)) { end+=1; }
            push(i,end,Token::Number);
            i=end;
            continue
        }
        if ident(c) {
            let end=(i..n).find(|&j|!ident(chars[j])).unwrap_or(n);
            let word:String=chars[i..end].iter().collect();
            if KEYWORDS.contains(&word.as_str()) { push(i,end,Token::Keyword); }
            i=end;
            continue
        }
        i+=1;
    }
    out
}

/// 表格列宽按内容比例分配：每列至少 min，多列时单列不超过六成，超出部分匀给其他列。
pub(super) fn spans(width:f32,weights:&[usize])->Vec<f32> {
    let n=weights.len();
    if n==0 { return Vec::new() }
    if n==1 { return vec![width] }
    let min=(width/n as f32).min(72.);
    let max=(width*0.6).max(min);
    let mut spans=vec![min;n];
    let mut capped=vec![false;n];
    let mut free=width-min*n as f32;
    while free>0.01 {
        let total:usize=weights.iter().zip(&capped).filter(|(_,c)|!**c).map(|(w,_)|(*w).max(1)).sum();
        if total==0 { break }
        let mut spill=0.;
        for i in 0..n {
            if capped[i] { continue }
            let next=spans[i]+free*weights[i].max(1) as f32/total as f32;
            if next>max { spill+=next-max; spans[i]=max; capped[i]=true; } else { spans[i]=next; }
        }
        free=spill;
        if capped.iter().all(|c|*c) { break }
    }
    spans
}

#[test]
fn block_comments_resume_only_after_the_matching_close() {
    for (name,open,inner,close) in [("rust","/*","/* if */ return","*/"),("c","/*","if for in","*/"),("luau","--[=[","if ]] for","]=]")] {
        let mut block=Block::None;
        let l=lang(name);
        scan(&format!("\"{open}\""),l,&mut block);
        assert_eq!(block,Block::None);
        scan(open,l,&mut block);
        assert!(scan("",l,&mut block).is_empty());
        assert_eq!(scan(inner,l,&mut block),[(0,inner.len() as u32,Token::Comment)]);
        assert_eq!(scan(&format!("{close} let"),l,&mut block),[(0,close.len() as u32,Token::Comment),(close.len() as u32+1,3,Token::Keyword)]);
        assert_eq!(block,Block::None);
    }
}

#[cfg(test)]
fn tokens(line:&str,lang:Lang)->Vec<(u32,u32,Token)> { scan(line,lang,&mut Block::None) }

#[test]
fn comments_and_strings_keep_keywords_inside_them_plain() {
    let kinds=|s:&str|tokens(s,lang("unknown-lang")).into_iter().map(|(a,l,k)|(s.encode_utf16().skip(a as usize).take(l as usize).collect::<Vec<_>>(),k))
        .map(|(w,k)|(String::from_utf16(&w).unwrap(),k)).collect::<Vec<_>>();
    assert_eq!(kinds(r#"let s = "if let 12"; // return 3"#),[("let".into(),Token::Keyword),("\"if let 12\"".into(),Token::Text),("// return 3".into(),Token::Comment)]);
    assert_eq!(kinds("fn f<'a>(x:&'a str)->u8 { 0x1f }"),[("fn".into(),Token::Keyword),("0x1f".into(),Token::Number)]);
    assert_eq!(kinds("x = 'if' # for while"),[("'if'".into(),Token::Text),("# for while".into(),Token::Comment)]);
    assert_eq!(kinds("#[derive(Debug)] v2 = 3.5 /* match */ end"),[("3.5".into(),Token::Number),("/* match */".into(),Token::Comment),("end".into(),Token::Keyword)]);
    assert_eq!(kinds("print('中文 if 字')"),[("'中文 if 字'".into(),Token::Text)]);
    assert!(kinds("don't return").iter().any(|t|t.0=="return"));
}

#[test]
fn plain_text_markdown_and_unlabelled_fences_stay_uncolored() {
    let words=|s:&str,l:&str|tokens(s,lang(l)).into_iter().map(|(a,n,k)|(String::from_utf16(&s.encode_utf16().skip(a as usize).take(n as usize).collect::<Vec<_>>()).unwrap(),k)).collect::<Vec<_>>();
    let prose="if you look in for loops, 3 times";
    for label in ["","代码","Code","text","txt","md","Markdown","log","plaintext","diff"] { assert!(words(prose,label).is_empty(),"{label:?}"); }
    assert_eq!(lang("rust ignore"),lang("rs"));
    // 真代码照常着色。
    assert!(words("for x in xs { if x { return 1 } }","rust").iter().filter(|t|t.1==Token::Keyword).count()==4);
    // Python 紧贴的井号注释、Lua 紧贴的双短横注释也认得出，注释里的关键字不着色。
    assert_eq!(words("x = 1 #if in for","python"),[("1".into(),Token::Number),("#if in for".into(),Token::Comment)]);
    assert_eq!(words("local a=1 --if in","lua"),[("local".into(),Token::Keyword),("1".into(),Token::Number),("--if in".into(),Token::Comment)]);
    assert_eq!(words("local a=1--if in for","Luau"),[("local".into(),Token::Keyword),("1".into(),Token::Number),("--if in for".into(),Token::Comment)]);
    // Rust 属性不是注释，Python 的 // 是整除不是注释。
    assert!(words("#[derive(Debug)] fn f(){}","rust").iter().all(|t|t.1!=Token::Comment));
    assert_eq!(words("a = b // 2  # half","py"),[("2".into(),Token::Number),("# half".into(),Token::Comment)]);
}

#[test]
fn table_columns_follow_content_with_minimum_and_maximum_widths() {
    let s=spans(600.,&[4,48,4]);
    assert!((s.iter().sum::<f32>()-600.).abs()<0.5);
    assert!(s[1]>s[0]*2.5 && s[1]<=360.5 && s[0]>=72. && (s[0]-s[2]).abs()<0.5);
    let s=spans(300.,&[200,4,4,4]);
    assert!(s.iter().all(|w|*w>=72.-0.01) && (s.iter().sum::<f32>()-300.).abs()<0.5);
    let even=spans(400.,&[10,10]);
    assert!((even[0]-even[1]).abs()<0.5);
}
