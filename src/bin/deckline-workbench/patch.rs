//! 只比较同一个工具调用给出的前后正文。不扫描工作区，也不会把其他会话改的文件算进来。
pub(crate) fn file_patch(name:&str,before:Option<&str>,new:&str)->Option<String> {
    if name.trim().is_empty() || name.chars().any(char::is_control) || before==Some(new) { return None }
    let source=if before.is_some() { format!("a/{name}") } else { "/dev/null".into() };
    let mut diff=format!("diff --git a/{name} b/{name}\n--- {source}\n+++ b/{name}\n");
    let (mut a,mut b)=(before.unwrap_or("").split_inclusive('\n'),new.split_inclusive('\n'));
    let prefix=a.clone().zip(b.clone()).take_while(|(x,y)|x==y).count();
    for _ in 0..prefix { a.next(); b.next(); }
    let suffix=a.clone().rev().zip(b.clone().rev()).take_while(|(x,y)|x==y).count();
    let (removed,added)=(a.clone().count()-suffix,b.clone().count()-suffix);
    let start=|len:usize|prefix+usize::from(len!=0);
    diff.push_str(&format!("@@ -{},{removed} +{},{added} @@\n",start(removed),start(added)));
    let mut line=|mark:char,s:&str| {
        diff.push(mark);
        diff.push_str(s);
        if !s.ends_with('\n') { diff.push_str("\n\\ No newline at end of file\n"); }
    };
    if removed==added {
        for (x,y) in a.zip(b).take(removed) {
            if x==y { line(' ',x); } else { line('-',x); line('+',y); }
        }
    } else {
        for x in a.take(removed) { line('-',x); }
        for y in b.take(added) { line('+',y); }
    }
    Some(diff)
}
