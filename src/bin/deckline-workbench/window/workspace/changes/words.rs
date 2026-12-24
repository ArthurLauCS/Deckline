//! 一行里哪些词改了。按整行的字符下标计算，绘制时再换算到可见片段。
use std::ops::Range;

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
}
