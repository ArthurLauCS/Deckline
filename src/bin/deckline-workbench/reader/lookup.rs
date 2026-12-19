//! 大段工具输出按需解压和匹配。窗口只轮询自己的查询，过期任务不持有历史记录。
use super::{Matcher,Row};
use crate::history::Output;
use std::sync::{Arc,LazyLock,Weak,mpsc};

struct Input { output:Output,query:String }
type Reply=Option<Vec<Row>>;
type Job=(Weak<Input>,mpsc::Sender<Reply>);

static WORKER:LazyLock<Option<mpsc::Sender<Job>>>=LazyLock::new(||{
    let (tx,rx)=mpsc::channel::<Job>();
    std::thread::Builder::new().name("search-output".into()).spawn(move ||{
        while let Ok((input,reply))=rx.recv() {
            let Some(input)=input.upgrade() else { continue };
            let rows=input.output.load().ok().filter(|rows|matches(rows,&input.query));
            let _=reply.send(rows);
        }
    }).ok()?;
    Some(tx)
});

pub(super) struct Pending {
    input:Arc<Input>,
    pub reply:mpsc::Receiver<Reply>,
}

impl Pending {
    pub fn start(output:&Output,query:&str)->Option<Self> {
        let input=Arc::new(Input { output:output.clone(),query:query.to_owned() });
        let (tx,reply)=mpsc::channel();
        WORKER.as_ref()?.send((Arc::downgrade(&input),tx)).ok()?;
        Some(Self {input,reply})
    }

    pub fn current(&self,output:&Output)->bool { self.input.output.same_version(output) }
}

pub(super) fn matches(rows:&[Row],query:&str)->bool {
    let matcher=Matcher::new(query);
    let mut line=String::new();
    for r in rows {
        if !r.continued { line.clear(); }
        line+=&r.text;
        if matcher.first(&line).is_some() { return true }
        if line.len()>query.len() { line.drain(..line.floor_char_boundary(line.len()-query.len())); }
    }
    false
}
