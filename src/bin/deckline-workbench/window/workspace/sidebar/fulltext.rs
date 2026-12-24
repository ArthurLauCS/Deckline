//! 搜索只读已登记的会话。在内存里留下命中摘要，不建立明文索引。
use super::*;
use crate::history::{History,Output,Row};
use crate::reader::{occurrences,Matcher};
use std::collections::VecDeque;
use std::sync::mpsc;

#[cfg(test)]
#[test]
#[ignore="本机性能测量"]
fn stage4_long_history() {
    let mut h=History::demo(10000);
    for q in ["没有这样的记录","absentQueryABCD"] {
        let start=Instant::now();
        assert_eq!(scan(&mut h,&mut 0,q,None),None);
        eprintln!("{} rows {q} {:?}",h.rows.len(),start.elapsed());
    }
}

pub(super) const SCAN:usize=81;
type Hit=(String,bool);
type Load=Box<dyn FnOnce(&str)->Option<Hit>+Send>;

#[derive(Default)]
pub(super) struct Search {
    pub hits:HashMap<u64,Hit>,
    pub pending:bool,
    started:bool,
    current:std::sync::Arc<()>,
    open:VecDeque<(Target,usize,Vec<Output>)>,
    disk:Option<mpsc::Receiver<(u64,Option<Hit>)>>,
    queued:Vec<(u64,Load)>,
    worker:Option<std::thread::JoinHandle<()>>,
}

impl Search {
    /// 换了关键词，从头再搜。旧接收端立即丢弃；正在读取的会话允许读完，不再为每次按键多开一条读盘线程。
    pub(super) fn reset(&mut self,pending:bool) {
        *self=Self { worker:self.worker.take(),pending,..Self::default() };
    }

    /// 记下要搜哪些会话：`open` 挑开着的，`listed` 挑已关闭的。
    fn begin(&mut self,q:&str,open:impl Fn(&App,&chat::Chat)->bool,listed:impl Fn(&restore::catalog::Entry)->bool) {
        DESKS.with_borrow(|ds|for d in ds {
            for cell in &d.apps {
                let Ok(a)=cell.try_borrow() else { continue };
                for c in std::iter::once(&a.chat).chain(&a.sessions.others) {
                    if !open(&a,c) { continue }
                    if c.cold {
                        let (dir,id,path,p)=(a.directory.clone(),c.id.clone(),c.path.clone(),c.project().cloned());
                        let notes=restore::turn_notes(c.agent(),p.as_ref().map_or(&id,|v|&v.id));
                        let answer=archived(&c.relay,q);
                        self.queued.push((c.key,Box::new(move |q|{
                            let history=match p {
                                Some(p)=>History::project_noted(&p,notes).ok(),
                                None=>restore::codex_history(&dir,&id,&path,notes)
                            };
                            history.and_then(|mut h|scan(&mut h,&mut 0,q,None)).map(|s|(s,false)).or(answer)
                        })));
                    } else { self.open.push_back((Target::at(a.hwnd,c,None),0,Vec::new())); }
                }
            }
        });
        restore::catalog::each(|e|if listed(e) { self.queued.push((e.key,closed(e))); });
        self.started=true;
    }

    /// 接着搜几毫秒，返回结果有没有变。
    pub(super) fn step(&mut self,q:&str,open:impl Fn(&App,&chat::Chat)->bool,listed:impl Fn(&restore::catalog::Entry)->bool)->bool {
        if !self.pending { return false }
        if !self.started { self.begin(q,open,listed); }
        let end=Instant::now()+std::time::Duration::from_millis(3);
        self.launch(q);
        let old=self.hits.len();
        while let Some((t,mut at,mut outputs))=self.open.pop_front() {
            with_app(t.pane,|a|{
                let Some(i)=(0..=a.sessions.others.len()).find(|&i|a.slot(i).key==t.session) else { return };
                let h=if a.slot(i).active { &mut a.reader.history } else { &mut a.slot_mut(i).parked.history };
                if let Some(text)=scan(h,&mut at,q,Some((end,&mut outputs))) { self.hits.insert(t.session,(text,false)); }
                else if at<h.rows.len() { self.open.push_front((t,at,outputs)); }
                else {
                    let answer=archived(&a.slot(i).relay,q);
                    if !outputs.is_empty() {
                        let current=std::sync::Arc::downgrade(&self.current);
                        self.queued.push((t.session,Box::new(move |q|{
                            let matcher=Matcher::new(q);
                            for out in outputs {
                                if current.strong_count()==0 { return None }
                                if let Ok(rows)=out.load() && let Some(hit)=detail_hit(&rows,q,&matcher) { return Some((hit,false)) }
                            }
                            answer
                        })));
                    } else if let Some(hit)=answer { self.hits.insert(t.session,hit); }
                }
            });
            if Instant::now()>=end { break }
        }
        while let Some(rx)=&self.disk {
            match rx.try_recv() {
                Ok((k,Some(text)))=>{ self.hits.insert(k,text); }
                Ok((_,None))=>{}
                Err(mpsc::TryRecvError::Empty)=>break,
                Err(_)=>self.disk=None,
            }
        }
        self.launch(q);
        self.pending=!self.open.is_empty() || !self.queued.is_empty() || self.disk.is_some();
        !self.pending || self.hits.len()!=old
    }

    fn launch(&mut self,query:&str) {
        if self.disk.is_some() || self.queued.is_empty() || self.worker.as_ref().is_some_and(|w|!w.is_finished()) { return }
        let jobs=std::mem::take(&mut self.queued);
        let q=query.to_owned();
        let (tx,rx)=mpsc::channel();
        self.disk=Some(rx);
        let current=std::sync::Arc::downgrade(&self.current);
        self.worker=Some(std::thread::spawn(move ||{
            for (k,load) in jobs {
                if current.strong_count()==0 || tx.send((k,load(&q))).is_err() { break }
            }
        }));
    }
}

fn excerpt(line:&str,matcher:&Matcher)->Option<String> {
    let (start,_)=matcher.first(line)?;
    let before=line[..start].char_indices().rev().nth(5).map_or(0,|(i,_)|i);
    Some(line[before..].chars().take(72).map(|c|if c.is_control() { ' ' } else { c }).collect())
}

fn detail_hit(rows:&[Row],q:&str,matcher:&Matcher)->Option<String> {
    let mut line=String::new();
    for r in rows {
        if !r.continued { line.clear(); }
        line+=&r.text;
        if let Some(s)=excerpt(&line,matcher) { return Some(s) }
        if line.len()>q.len() { line.drain(..line.floor_char_boundary(line.len()-q.len())); }
    }
    None
}

// 和会话内查找一样拼接拆分的长行，并搜索折叠的工具详情。
fn scan(h:&mut History,at:&mut usize,q:&str,mut slice:Option<(Instant,&mut Vec<Output>)>)->Option<String> {
    let matcher=Matcher::new(q);
    if *at==0 { *at=h.questions.first().map_or(0,|v|v.0); }
    while *at<h.rows.len() {
        let i=*at;
        *at+=1;
        if let Some(s)=excerpt(h.text(i),&matcher) { return Some(s) }
        if h.rows.get(*at).is_some_and(|r|r.continued) {
            let mut line=h.text(i).to_owned();
            while h.rows.get(*at).is_some_and(|r|r.continued) {
                line.push_str(h.text(*at));
                *at+=1;
            }
            if let Some(s)=excerpt(&line,&matcher) { return Some(s) }
        }
        if let Some(out)=h.outputs.get(&i) && out.large() && let Some((_,queue))=&mut slice {
            // 已打开会话的大段折叠输出也走单独的读盘线程，避免在一帧内解压并拆分整份日志。
            queue.push(out.clone());
        } else {
            let loaded=h.outputs.get(&i).and_then(|out|out.load().ok());
            if let Some(rows)=loaded.as_ref().or(h.rows[i].details.as_ref())
                && let Some(hit)=detail_hit(rows,q,&matcher) { return Some(hit) }
        }
        if slice.as_ref().is_some_and(|(end,_)|Instant::now()>=*end) { break }
    }
    None
}

fn archived(ticket:&relay::Ticket,q:&str)->Option<Hit> {
    let matcher=Matcher::new(q);
    ticket.find_answer(|_,text|text.lines().find_map(|s|excerpt(s,&matcher))).map(|s|(s,true))
}

fn closed(e:&restore::catalog::Entry)->Load {
    let data=restore::catalog::search_source(e);
    let dir=projects::real(&e.space).to_owned();
    let notes=restore::turn_notes(&e.agent,&e.id);
    let agent=e.agent.clone();
    let id=e.id.clone();
    Box::new(move |q|{
        let v=crate::json::Json::parse(&data()?)?;
        let history=(||match agent.as_str() {
            "Gemini"=>{
                let mut s=crate::gemini::Session::direct();
                s.load_turns(v.get("gemini"))?;
                Some(History::gemini(&s,&dir))
            }
            "Claude"=>{
                let p=crate::claude::project::Project::reopen(&dir,&id,Permission::Read)?;
                History::project_noted(&p,notes).ok()
            }
            "Codex"=>restore::codex_history(&dir,&id,Path::new(v.get("path").str()?),notes),
            _=>None
        })();
        history.and_then(|mut h|scan(&mut h,&mut 0,q,None)).map(|s|(s,false))
            .or_else(||archived(&relay::Ticket::load(v.get("relay")),q))
    })
}

impl Sidebar {
    pub(super) fn queue_search(&mut self) {
        let pending=!self.feed.search.is_empty();
        self.feed.body.reset(pending);
        unsafe {
            let _=KillTimer(Some(self.hwnd),SCAN);
            if pending { SetTimer(Some(self.hwnd),SCAN,16,None); }
        }
    }

    pub(super) fn scan_text(&mut self) {
        if !self.feed.body.pending { return }
        let mut body=std::mem::take(&mut self.feed.body);
        let changed=body.step(&self.feed.search,|a,c|!c.temporary && self.in_scope(&a.space).0 && (c.relay.background() || c.marks.archived==self.feed.archived && a.conversed(c)),
            |e|e.marks.archived==self.feed.archived && self.in_scope(&e.space).0);
        self.feed.body=body;
        if !self.feed.body.pending { unsafe { let _=KillTimer(Some(self.hwnd),SCAN); } }
        if changed {
            self.feed.shown.clear();
            unsafe { let _=InvalidateRect(Some(self.hwnd),None,false); }
        }
    }
}

#[test]
fn stage4_only_latest_search_waits_for_the_previous_read() {
    let mut s=Search::default();
    let (release,wait)=mpsc::channel();
    let (begun,start)=mpsc::channel();
    s.queued.push((1,Box::new(move |_|{ begun.send(()).unwrap(); wait.recv().unwrap(); Some(("旧结果".into(),false)) })));
    s.launch("旧");
    start.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    s.reset(true);
    s.queued.push((2,Box::new(|_|panic!("不应读取中途被替换的关键词"))));
    s.launch("中");
    assert!(s.disk.is_none());
    s.reset(true);
    s.queued.push((3,Box::new(|q|Some((q.to_owned(),false)))));
    release.send(()).unwrap();
    s.worker.take().unwrap().join().unwrap();
    s.launch("新");
    assert_eq!(s.disk.take().unwrap().recv().unwrap(),(3,Some(("新".into(),false))));
}

pub(super) fn locate(t:Target,key:u64) {
    if t.request.is_some() { return }
    let Some(query)=access(|b|{
        if b.tab()!=Tab::Chats { return None }
        let hit=b.feed.body.hits.get(&key)?.clone();
        let reply=hit.1;
        if key!=t.session {
            b.feed.body.hits.remove(&key);
            b.feed.body.hits.insert(t.session,hit);
            b.feed.shown.clear();
        }
        Some((b.feed.search.clone(),reply))
    }).flatten() else { return };
    with_app(t.pane,|a|if a.chat.key==t.session {
        if a.chat.loading || a.chat.cold && !a.chat.disconnected { a.chat.locate_text=Some(query); }
        else { a.locate_body(query); }
    });
}

impl App {
    pub(in crate::window) fn locate_body(&mut self,(query,reply):(String,bool)) {
        if reply {
            self.hide_search();
            let reader=&mut self.reader;
            if self.chat.relay.find_answer(|seat,text|{
                text.lines().any(|line|occurrences(line,&query).next().is_some()).then(||reader.show_reply_match(seat,text,query.clone()))
            }).is_some() { return }
        }
        self.show_search();
        self.search.replace(&query);
        self.reader.start_search(String::new());
        self.reader.start_search(query);
        self.follow=false;
    }
}
