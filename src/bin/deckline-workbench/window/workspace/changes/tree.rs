use super::File;
use std::collections::{BTreeMap,HashSet};

pub(super) struct Row {
    pub depth:usize,
    pub name:String,
    pub folder:String,
    pub file:Option<usize>,
}

#[derive(Default)]
struct Dir<'a> {
    dirs:BTreeMap<&'a str,Dir<'a>>,
    files:Vec<(&'a str,usize)>,
}

impl Dir<'_> {
    fn rows(self,depth:usize,prefix:&str,closed:&HashSet<String>,out:&mut Vec<Row>) {
        for (part,mut dir) in self.dirs {
            let mut name=part.to_owned();
            while dir.files.is_empty() && dir.dirs.len()==1 {
                let (child,next)=dir.dirs.pop_first().unwrap();
                name.push('/');
                name.push_str(child);
                dir=next;
            }
            let folder=format!("{prefix}{name}");
            if closed.contains(&folder) {
                out.push(Row {depth,name,folder,file:None});
            } else {
                let path=format!("{folder}/");
                out.push(Row {depth,name,folder,file:None});
                dir.rows(depth+1,&path,closed,out);
            }
        }
        let mut files=self.files;
        files.sort_by_key(|&(name,_)|name);
        for (name,i) in files { out.push(Row {depth,name:name.into(),folder:String::new(),file:Some(i)}); }
    }
}

// 文件行指向原清单下标，同一路径的暂存、未暂存和多次修改各自保留。
pub(super) fn rows(files:&[File],closed:&HashSet<String>)->Vec<Row> {
    let mut root=Dir::default();
    for (i,file) in files.iter().enumerate() {
        let mut dir=&mut root;
        let mut parts=file.path.splitn(128,'/').peekable();
        while let Some(part)=parts.next() {
            if parts.peek().is_none() { dir.files.push((part,i)); break }
            dir=dir.dirs.entry(part).or_default();
        }
    }
    let mut out=Vec::new();
    root.rows(0,"",closed,&mut out);
    out
}

#[test]
fn folders_merge_and_keep_distinct_file_ids() {
    let files=["a.rs","src/bin/app/z.rs","src/bin/app/a.rs","src/bin/app/a.rs","src/bin/app/x/b.rs"]
        .map(|path|File {path:path.into(),kind:"本轮"});
    let all=rows(&files,&HashSet::new());
    assert_eq!(all[0].name,"src/bin/app");
    assert_eq!(all[2].depth,2);
    assert_eq!(all.iter().filter_map(|r|r.file).collect::<Vec<_>>(),[4,2,3,1,0]);
    assert_eq!(rows(&files,&HashSet::from(["src/bin/app".into()])).len(),2);
}
