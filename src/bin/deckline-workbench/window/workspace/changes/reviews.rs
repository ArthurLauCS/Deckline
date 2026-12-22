use super::*;
use crate::json::{Json,quote};

#[derive(Clone,Default)]
pub(in crate::window) struct Reviews(Rc<RefCell<[Page;2]>>);

#[derive(Clone,Default)]
pub(super) struct Page {
    pub notes:Vec<Note>,
    pub positions:Vec<(File,usize,usize)>,
    pub closed:std::collections::HashSet<String>,
    pub flat:bool,
    pub unified:bool,
    pub first:usize,
    pub patch:Arc<str>,
}

#[derive(Clone)]
pub(super) struct Note {
    pub file:File,
    pub(super) lane:Lane,
    pub(super) range:String,
    code:String,
    pub(super) anchor:Vec<(u32,u32)>,
    body:String,
    pub(super) editing:bool,
}

fn file_json(file:&File)->String { format!("[{},{}]",quote(&file.path),quote(file.kind)) }
fn file(v:&Json)->Option<File> {
    let [path,kind]=v.arr() else { return None };
    let kind=["本轮","已暂存","未跟踪","未暂存","冲突"].into_iter().find(|s|Some(*s)==kind.str())?;
    Some(File { path:path.str()?.into(),kind })
}
impl Note {
    pub(super) fn new(file:File,rows:&[Line],lane:Lane,body:String)->Self {
        let selected=||rows.iter().filter(|l|lane.accepts(l));
        Self { file,lane,range:data::location(rows,lane),body,editing:true,
            anchor:selected().map(|l|(l.old.unwrap_or(0),l.new.unwrap_or(0))).collect(),
            code:selected().map(|l|l.text.as_str()).collect::<Vec<_>>().join("\r\n") }
    }
    pub(super) fn body_line(&self)->&str { self.body.lines().next().unwrap_or("") }
    pub(super) fn render(&self)->std::result::Result<String,&'static str> {
        if self.body.trim().is_empty() { return Err(crate::language::tr("先写一句评论","Write a comment first")) }
        if self.anchor.is_empty() { return Err(crate::language::tr("请先选择代码行","Select code first")) }
        if self.anchor.len()>100 || self.code.len().saturating_sub(2*self.anchor.len().saturating_sub(1))>16_384 { return Err(crate::language::tr("请分段评论","Comment on smaller sections")) }
        let note=format!("{} · {} {}\r\n```diff\r\n{}\r\n```\r\n{}",self.file.path,self.file.label(),self.range,self.code,self.body.trim());
        if note.contains('\0') || note.contains(attachments::PREFIX) { return Err(crate::language::tr("选区含特殊字符","Selection contains special characters")) }
        Ok(note)
    }

    // 行号和片段必须同时吻合。找不到或出现多个候选时不选中任何代码。
    pub(super) fn locate(&self,lines:&[Line])->Option<(usize,usize)> {
        let coords=|l:&Line|(l.old.unwrap_or(0),l.new.unwrap_or(0));
        let first=*self.anchor.first()?;
        let mut found=None;
        for (i,line) in lines.iter().enumerate().filter(|(_,l)|coords(l)==first) {
            if !self.lane.accepts(line) { continue }
            let mut rows=lines[i..].iter().enumerate().filter(|(_,l)|self.lane.accepts(l)).take(self.anchor.len());
            let mut last=i;
            let mut text=Vec::new();
            for (offset,l) in &mut rows { last=i+offset; text.push(l.text.as_str()); }
            if text.join("\r\n")==self.code && lines[i..=last].iter().filter(|l|self.lane.accepts(l)).map(coords).eq(self.anchor.iter().copied()) {
                if found.is_some() { return None }
                found=Some((i,last));
            }
        }
        found
    }

    fn json(&self)->String {
        let anchors=self.anchor.iter().map(|(a,b)|format!("[{a},{b}]")).collect::<Vec<_>>().join(",");
        format!("[{},{},{},{},[{}],{},{}]",file_json(&self.file),self.lane as u8,quote(&self.range),quote(&self.code),anchors,quote(&self.body),self.editing)
    }
    fn load(v:&Json)->Option<Self> {
        let [f,l,r,c,a,b,e]=v.arr() else { return None };
        if !a.arr().iter().any(|v|matches!(v.arr(),[x,y] if x.u64()>0 || y.u64()>0)) { return None }
        Some(Self { file:file(f)?,lane:match l.u64() {1=>Lane::Old,2=>Lane::New,_=>Lane::Both},range:r.str()?.into(),code:c.str()?.into(),
            anchor:a.arr().iter().filter_map(|v|match v.arr() { [x,y]=>Some((x.u64() as u32,y.u64() as u32)),_=>None }).collect(),
            body:b.str()?.into(),editing:e.bool() })
    }
}

impl Reviews {
    pub(super) fn page(&self,turn:bool)->Page { self.0.borrow()[turn as usize].clone() }
    fn sync(&self) { access(|m|if Rc::ptr_eq(&self.0,&m.reviews.0) { m.checkpoint(); }); }
    pub(in crate::window) fn pending(&self)->bool {
        let live=access(|m|Rc::ptr_eq(&self.0,&m.reviews.0).then(||(m.source.is_some() as usize,
            !m.notes.is_empty() || unsafe { GetWindowTextLengthW(m.edit.hwnd)>0 }))).flatten();
        self.0.borrow().iter().enumerate().any(|(i,p)|match live {
            Some((active,pending)) if i==active=>pending,
            _=>!p.notes.is_empty(),
        })
    }
    /// 测试用：加一条未提交的批注。
    #[cfg(test)]
    pub(in crate::window) fn sample_note(&self) {
        let v=Json::parse(r#"[["a.rs","本轮"],0,"L1","x",[[1,1]],"改这里",false]"#).unwrap();
        self.0.borrow_mut()[0].notes.push(Note::load(&v).unwrap());
    }
    pub(in crate::window) fn has_turn(&self)->bool { !self.0.borrow()[1].patch.is_empty() }
    pub(in crate::window) fn turn(&self)->Option<Arc<str>> {
        self.sync();
        let pages=self.0.borrow();
        (!pages[1].notes.is_empty()).then(||pages[1].patch.clone()).filter(|s|!s.is_empty())
    }
    pub(in crate::window) fn snapshot(&self,remaining:&mut usize)->std::io::Result<String> {
        self.sync();
        let bytes=self.0.borrow().iter().map(|p|p.patch.len()).sum::<usize>();
        *remaining=remaining.checked_sub(bytes).ok_or_else(||std::io::Error::new(std::io::ErrorKind::FileTooLarge,
            crate::language::tr("未完成审阅的补丁合计超过 12 MiB，请先处理部分评论再保存","Pending review patches exceed 12 MiB. Resolve some comments before saving.")))?;
        let pages=self.0.borrow().iter().map(|p|{
            let notes=p.notes.iter().map(Note::json).collect::<Vec<_>>().join(",");
            let pos=p.positions.iter().map(|(f,y,x)|format!("[{},{y},{x}]",file_json(f))).collect::<Vec<_>>().join(",");
            let closed=p.closed.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
            format!(r#"{{"notes":[{notes}],"pos":[{pos}],"closed":[{closed}],"flat":{},"unified":{},"first":{},"patch":{}}}"#,p.flat,p.unified,p.first,quote(&p.patch))
        }).collect::<Vec<_>>().join(",");
        Ok(format!("[{pages}]"))
    }
    pub(in crate::window) fn load(v:&Json)->Self {
        let result=Self::default();
        for (p,v) in result.0.borrow_mut().iter_mut().zip(v.arr()) {
            p.notes=v.get("notes").arr().iter().filter_map(Note::load).collect();
            p.positions=v.get("pos").arr().iter().filter_map(|v|match v.arr() {
                [f,y,x]=>Some((file(f)?,y.u64() as usize,x.u64() as usize)),_=>None }).collect();
            p.closed=v.get("closed").arr().iter().filter_map(|v|v.str().map(String::from)).collect();
            p.flat=v.get("flat").bool();
            p.unified=v.get("unified").bool();
            p.first=v.get("first").u64() as usize;
            p.patch=v.get("patch").str().unwrap_or("").into();
        }
        result
    }
}

#[test]
fn review_budget_is_shared_across_sessions_and_never_truncates() {
    let reviews=Reviews::default();
    let patch:Arc<str>="改".into();
    reviews.0.borrow_mut()[1].patch=patch.clone();
    let mut budget=5;
    assert!(reviews.snapshot(&mut budget).unwrap().contains("改"));
    assert_eq!(budget,2);
    assert_eq!(reviews.snapshot(&mut budget).unwrap_err().kind(),std::io::ErrorKind::FileTooLarge);
    assert!(Arc::ptr_eq(&patch,&reviews.page(true).patch));
}

impl Panel {
    pub(super) fn checkpoint(&self) {
        let mut notes=self.notes.clone();
        if let Some(n)=self.current_note() {
            if let Some(i)=self.editing { notes[i]=n; } else { notes.push(n); }
        }
        let patch=if notes.is_empty() { Arc::default() } else { self.patch.clone() };
        let mut positions=self.positions.clone();
        if let Some(f)=self.files.get(self.index) && !self.lines.is_empty() {
            positions.retain(|(file,..)|file!=f);
            let raw=if self.is_split() { self.pairs.get(self.top).and_then(|r|r[0].or(r[1])).unwrap_or(0) } else { self.top };
            positions.push((f.clone(),raw,self.column));
        }
        self.reviews.0.borrow_mut()[self.source.is_some() as usize]=Page {
            positions,notes,patch,first:self.first,flat:self.flat,unified:!self.split,closed:self.closed.clone()
        };
    }

    pub(super) fn current_note(&self)->Option<Note> {
        let body=self.edit.text();
        if body.trim().is_empty() { return None }
        if let Some(i)=self.editing && !self.notes[i].anchor.is_empty() {
            return Some(Note { body,editing:true,..self.notes[i].clone() })
        }
        let file=self.files.get(self.index)?.clone();
        let note=Note::new(file,self.selected(),self.lane,body);
        (!note.anchor.is_empty()).then_some(note)
    }

    pub(super) fn park_edit(&mut self) {
        self.checkpoint();
        let pages=self.reviews.0.borrow();
        let saved=&pages[self.source.is_some() as usize];
        self.notes.clone_from(&saved.notes);
        self.positions.clone_from(&saved.positions);
        self.editing=None;
        self.edit.clear();
        self.selection=None;
    }

    pub(super) fn revisit(&mut self,i:usize,jump:bool) {
        let n=&self.notes[i];
        self.editing=Some(i);
        self.edit.replace(&n.body);
        self.lane=n.lane;
        self.selection=n.locate(&self.lines);
        if let Some((a,_))=self.selection {
            if jump { self.top=self.visual(a); }
            self.hint=n.range.clone();
        } else if !n.anchor.is_empty() {
            self.hint=crate::language::tr("原行已变","Original lines changed").into();
        }
    }

    pub(super) fn visual(&self,raw:usize)->usize {
        if self.is_split() { self.pairs.iter().position(|r|r.contains(&Some(raw))).unwrap_or_default() }
        else { raw.min(self.lines.len().saturating_sub(1)) }
    }

    pub(super) fn resume_file(&mut self) {
        let Some(f)=self.files.get(self.index) else { return };
        if let Some((_,y,x))=self.positions.iter().find(|(file,..)|file==f) {
            self.top=self.visual(*y);
            self.column=(*x).min(self.max_column());
        }
        if let Some(i)=self.jump.take().filter(|&i|self.notes.get(i).is_some_and(|n|n.file==*f)) {
            self.revisit(i,true);
        } else if let Some(i)=self.notes.iter().rposition(|n|n.editing && n.file==*f) { self.revisit(i,false); }
    }

    // 列表打开前已把未保存的编辑收进 notes。按评论索引操作，不取最后一条。
    pub(super) fn comment_action(&mut self,index:usize,i:usize,action:usize)->bool {
        if self.notes.get(i).is_none_or(|n|self.files.get(index)!=Some(&n.file)) { self.resume_file(); return false }
        match action {
            0=>if index==self.index && !self.lines.is_empty() { self.revisit(i,true); }
                else { self.jump=Some(i); self.choose(index); },
            1=>{
                self.editing=Some(i);
                match self.draft(false) {
                    Ok(())=>return true,
                    Err(e)=>{ self.editing=None; self.resume_file(); self.hint=e.into(); return false }
                }
            }
            _=>{
                self.notes.remove(i);
                self.refresh_markers();
                self.resume_file();
                self.checkpoint();
                restore::changed();
            }
        }
        false
    }
}
