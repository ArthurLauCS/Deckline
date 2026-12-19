//! 改动行的轻量着色与词级差异。都按整行的字符下标计算，绘制时再换算到横向滚动后的可见片段。
use std::ops::Range;

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Tone { Comment, Text, Number, Keyword }

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(super) enum Lang { Rust, Slash, Hash, Dash, Plain }

impl Lang {
    pub(super) fn of(path:&str)->Self {
        let ext=path.rsplit_once('.').map_or("",|(_,e)|e).to_ascii_lowercase();
        match ext.as_str() {
            "rs"=>Self::Rust,
            "js"|"jsx"|"ts"|"tsx"|"c"|"h"|"cpp"|"hpp"|"cc"|"cs"|"java"|"kt"|"go"|"css"|"scss"|"jsonc"|"swift"|"dart"=>Self::Slash,
            "py"|"sh"|"bash"|"toml"|"yaml"|"yml"|"ps1"|"rb"|"ini"|"cfg"|"conf"|"r"=>Self::Hash,
            "lua"|"luau"|"sql"|"hs"=>Self::Dash,
            _=>Self::Plain,
        }
    }
}

const KEYWORDS:&[&str]=&["fn","let","mut","pub","use","mod","impl","struct","enum","trait","match","if","else","elif","elseif","for","while","loop",
    "return","break","continue","as","in","ref","self","Self","crate","super","where","type","const","static","unsafe","async","await","move","dyn",
    "true","false","None","Some","Ok","Err","function","var","class","import","export","from","new","this","null","undefined","typeof","interface",
    "extends","implements","def","with","try","except","finally","catch","throw","lambda","True","False","and","or","not","is","pass","yield",
    "local","end","then","do","nil","repeat","until","func","package","defer","go","switch","case","default","void","int","bool","char","string"];

fn word(c:char)->bool { c.is_alphanumeric() || c=='_' }

/// 返回按字符下标的着色区间。注释、字符串内部不再染关键字和数字。
pub(super) fn highlight(text:&str,lang:Lang)->Vec<(Range<usize>,Tone)> {
    let chars:Vec<char>=text.chars().take(4096).collect();
    let n=chars.len();
    let mut out=Vec::new();
    let at=|i:usize,s:&str|s.chars().enumerate().all(|(k,c)|chars.get(i+k)==Some(&c));
    let trimmed=chars.iter().position(|c|!c.is_whitespace()).unwrap_or(n);
    if matches!(lang,Lang::Rust|Lang::Slash) && (at(trimmed,"* ") || at(trimmed,"*/") || trimmed+1==n && chars[trimmed]=='*') {
        return vec![(trimmed..n,Tone::Comment)];
    }
    let mut i=0;
    while i<n {
        let c=chars[i];
        let line_comment=match lang {
            Lang::Rust|Lang::Slash=>at(i,"//"),
            Lang::Hash=>c=='#',
            Lang::Dash=>at(i,"--"),
            Lang::Plain=>false,
        };
        if line_comment { out.push((i..n,Tone::Comment)); break }
        if matches!(lang,Lang::Rust|Lang::Slash) && at(i,"/*") {
            let end=(i+2..n.saturating_sub(1)).find(|&k|at(k,"*/")).map_or(n,|k|k+2);
            out.push((i..end,Tone::Comment));
            i=end;
            continue
        }
        let quote=c=='"' || c=='`' && lang==Lang::Slash || c=='\'' && lang!=Lang::Rust;
        let char_literal=c=='\'' && lang==Lang::Rust && {
            let close=if chars.get(i+1)==Some(&'\\') { (i+3..n.min(i+12)).find(|&k|chars[k]=='\'') } else { (chars.get(i+2)==Some(&'\'')).then_some(i+2) };
            close.is_some()
        };
        if quote || char_literal {
            let mut k=i+1;
            while k<n && chars[k]!=c { k+=if chars[k]=='\\' { 2 } else { 1 }; }
            let end=(k+1).min(n);
            out.push((i..end,Tone::Text));
            i=end;
            continue
        }
        if word(c) {
            let start=i;
            while i<n && (word(chars[i]) || chars[i]=='.' && chars[start].is_ascii_digit() && chars.get(i+1).is_some_and(char::is_ascii_digit)) { i+=1; }
            if chars[start].is_ascii_digit() { out.push((start..i,Tone::Number)); }
            // 文档和未知类型只标数字：英文正文里的 in / for / if 不是关键字。
            else if lang!=Lang::Plain && KEYWORDS.contains(&chars[start..i].iter().collect::<String>().as_str()) { out.push((start..i,Tone::Keyword)); }
            continue
        }
        i+=1;
    }
    out
}

fn tokens(chars:&[char])->Vec<Range<usize>> {
    let mut out=Vec::new();
    let mut i=0;
    while i<chars.len() {
        let start=i;
        let class=|c:char|if c.is_whitespace() { 0 } else if c.is_ascii_alphanumeric() || c=='_' { 1 } else if c.is_alphanumeric() { 3 } else { 2 };
        let k=class(chars[i]);
        i+=1;
        if k!=2 { while i<chars.len() && class(chars[i])==k { i+=1; } }
        out.push(start..i);
    }
    out
}

/// 词级差异：按词元求最长公共子序列，返回本行中改动的字符区间。互不相邻的改动各自成段。
/// 首字符是 +/- 标记时跳过。两行几乎完全不同或过长时不标，避免整行涂满和卡顿。
pub(super) fn word_changes(line:&str,other:&str)->Vec<Range<usize>> {
    let marked=|s:&str|s.starts_with(['+','-']);
    let skip=usize::from(marked(line) && marked(other));
    let a:Vec<char>=line.chars().skip(skip).take(2048).collect();
    let b:Vec<char>=other.chars().skip(skip).take(2048).collect();
    let (ta,tb)=(tokens(&a),tokens(&b));
    if ta.is_empty() || tb.is_empty() || ta.len()*tb.len()>60_000 { return Vec::new() }
    let same=|x:&Range<usize>,y:&Range<usize>|a[x.clone()]==b[y.clone()];
    let (n,m)=(ta.len(),tb.len());
    let mut table=vec![0u16;(n+1)*(m+1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i*(m+1)+j]=if same(&ta[i],&tb[j]) { table[(i+1)*(m+1)+j+1]+1 } else { table[(i+1)*(m+1)+j].max(table[i*(m+1)+j+1]) };
        }
    }
    let mut kept=vec![false;n];
    let (mut i,mut j)=(0,0);
    while i<n && j<m {
        if same(&ta[i],&tb[j]) { kept[i]=true; i+=1; j+=1; }
        else if table[(i+1)*(m+1)+j]>=table[i*(m+1)+j+1] { i+=1; } else { j+=1; }
    }
    let solid=|r:&Range<usize>|a[r.clone()].iter().filter(|c|!c.is_whitespace()).count();
    let common:usize=ta.iter().zip(&kept).filter(|(_,k)|**k).map(|(r,_)|solid(r)).sum();
    let total:usize=ta.iter().map(solid).sum();
    if total==0 || common*5<total { return Vec::new() }
    let mut out:Vec<Range<usize>>=Vec::new();
    for (r,k) in ta.iter().zip(&kept) {
        if *k || solid(r)==0 { continue }
        let r=r.start+skip..r.end+skip;
        match out.last_mut() {
            Some(last) if last.end==r.start=>last.end=r.end,
            _=>out.push(r),
        }
    }
    out
}

/// 把整行字符区间换成可见片段里的 UTF-16 位置。片段从第 column 个字符开始，制表符按 4 个空格显示。
#[cfg(test)]
pub(super) fn visible(chars:impl Iterator<Item=char>,limit:usize,ranges:&[Range<usize>],column:usize)->Vec<Range<u32>> {
    spans(&stops(chars,limit),ranges,column)
}

/// 可见片段里每个字符起点的 UTF-16 位置表，一格排版只建一次。
pub(super) fn stops(chars:impl Iterator<Item=char>,limit:usize)->Vec<u32> {
    let mut stops=Vec::with_capacity(limit+1);
    let mut pos=0u32;
    stops.push(0);
    for c in chars.take(limit) {
        pos+=if c=='\t' { 4 } else { c.len_utf16() as u32 };
        stops.push(pos);
    }
    stops
}

/// 用现成的位置表把整行字符区间换成可见片段里的 UTF-16 区间。
pub(super) fn spans(stops:&[u32],ranges:&[Range<usize>],column:usize)->Vec<Range<u32>> {
    let last=stops.len()-1;
    ranges.iter().filter_map(|r|{
        let a=r.start.saturating_sub(column).min(last);
        let b=r.end.saturating_sub(column).min(last);
        (b>a).then(||stops[a]..stops[b])
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s:&str,r:&Range<usize>)->String { s.chars().skip(r.start).take(r.len()).collect() }

    #[test]
    fn each_changed_word_is_highlighted_on_its_own() {
        let (old,new)=("-let a = foo(1, 2, name);","+let b = foo(3, 2, name);");
        let changed=word_changes(new,old);
        assert_eq!(changed.iter().map(|r|text(new,r)).collect::<Vec<_>>(),["b","3"]);
        assert_eq!(word_changes(old,new).iter().map(|r|text(old,r)).collect::<Vec<_>>(),["a","1"]);
        assert!(word_changes("+same","-same").is_empty());
        assert!(word_changes("+完全不同的一行内容","-something else entirely").is_empty());
        let long="x ".repeat(2000);
        assert!(word_changes(&format!("+{long}"),&format!("-{long}y")).is_empty());
        let cjk=word_changes("+显示 示例 名称","-显示 样例 名称");
        assert_eq!(cjk.iter().map(|r|text("+显示 示例 名称",r)).collect::<Vec<_>>(),["示例"]);
    }

    #[test]
    fn horizontal_scroll_keeps_highlights_on_the_same_characters() {
        let line="+\tlet 示例 = first_name + other_name;";
        let peer="-\tlet 示例 = first_id + other_id;";
        let changed=word_changes(line,peer);
        assert_eq!(changed.len(),2);
        for column in [0,1,3,8,20] {
            let slice:String=line.chars().skip(column).take(40).collect::<String>().replace('\t',"    ");
            let wide:Vec<u16>=slice.encode_utf16().collect();
            let spans=visible(line.chars().skip(column),40,&changed,column);
            for (span,r) in spans.iter().zip(changed.iter().filter(|r|r.end>column)) {
                let shown=String::from_utf16(&wide[span.start as usize..span.end as usize]).unwrap();
                let full=text(line,&(r.start.max(column)..r.end));
                assert_eq!(shown,full,"column {column}");
            }
        }
        assert!(visible("abc".chars(),3,&[5..7],0).is_empty());
    }

    #[test]
    fn comments_and_strings_are_not_painted_as_keywords() {
        let s=r#"    let s = "fn if 12"; // return 3 fn"#;
        let tones=highlight(s,Lang::Rust);
        let pick=|t:Tone|tones.iter().filter(|(_,k)|*k==t).map(|(r,_)|text(s,r)).collect::<Vec<_>>();
        assert_eq!(pick(Tone::Keyword),["let"]);
        assert_eq!(pick(Tone::Text),[r#""fn if 12""#]);
        assert_eq!(pick(Tone::Comment),["// return 3 fn"]);
        assert!(pick(Tone::Number).is_empty());
        let life="fn f<'a>(x:&'a str)->char { 'x' }";
        let tones=highlight(life,Lang::Rust);
        assert_eq!(tones.iter().filter(|(_,k)|*k==Tone::Text).map(|(r,_)|text(life,r)).collect::<Vec<_>>(),["'x'"]);
        let py="x = 'it''s' # if 1";
        let tones=highlight(py,Lang::Hash);
        assert!(tones.iter().any(|(r,k)|*k==Tone::Comment && text(py,r)=="# if 1"));
        assert!(!tones.iter().any(|(_,k)|*k==Tone::Keyword));
        assert_eq!(highlight(" * return note",Lang::Slash),[(1..14,Tone::Comment)]);
        assert!(!highlight("New line in readme for you",Lang::Plain).iter().any(|(_,k)|*k==Tone::Keyword));
        assert_eq!(Lang::of("README.md"),Lang::Plain);
        let n=highlight("v = 3.14 + x2",Lang::Plain);
        assert_eq!(n.iter().map(|(r,_)|text("v = 3.14 + x2",r)).collect::<Vec<_>>(),["3.14"]);
        assert_eq!(Lang::of("a/b.RS"),Lang::Rust);
    }
}
