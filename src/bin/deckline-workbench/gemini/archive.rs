//! 直连会话的展示信息与发给模型的输入分开。图片只随加密现场保存，旧图超限时仍保留名称。
use super::*;
use std::collections::BTreeMap;
const LOCAL_LIMIT:usize=2*1024*1024;

thread_local! {
    /// 自动保存时操作详情只记个位置，由写文件的线程再填进去。这些密文有十几兆，在界面线程上反复搬动会让输入卡一下。
    static HELD:std::cell::RefCell<Option<Vec<Arc<str>>>>=const { std::cell::RefCell::new(None) };
}

/// 做一次快照，返回留了空位的文字和要填进去的详情。
pub fn hold<T>(snapshot:impl FnOnce()->T)->(T,Vec<Arc<str>>) {
    HELD.set(Some(Vec::new()));
    let text=snapshot();
    (text,HELD.take().unwrap_or_default())
}

/// 把详情填回空位。
pub fn fill(text:&str,held:&[Arc<str>])->String {
    let mut out=String::with_capacity(text.len()+held.iter().map(|s|s.len()).sum::<usize>());
    // 空位写作「分隔符 编号 分隔符」。正文里的控制字符都已转义，不会和内容相混。
    for (i,part) in text.split('\u{1}').enumerate() {
        out.push_str(if i%2==0 { part } else { part.parse::<usize>().ok().and_then(|n|held.get(n)).map_or("",|s|s) });
    }
    out
}

#[derive(Default)]
pub(super) struct Archive {
    pub(super) staged:Vec<Arc<str>>,
    images:BTreeMap<usize,Vec<Arc<str>>>,
    notes:BTreeMap<usize,String>,
    details:BTreeMap<(usize,usize),Arc<str>>,
    detail_bytes:usize,
    omitted:std::collections::BTreeSet<usize>,
}

impl Archive {
    // 只随 DPAPI 加密的工作现场保存，不进入对话输入、回执或接力。
    pub(super) fn detail(&mut self,key:(usize,usize),text:String) {
        if text.is_empty() || text.len()>LOCAL_LIMIT { return }
        self.detail_bytes+=text.len();
        if let Some(old)=self.details.insert(key,text.into()) { self.detail_bytes-=old.len(); }
        while self.detail_bytes>LOCAL_LIMIT {
            if let Some((_,removed))=self.details.pop_first() { self.detail_bytes-=removed.len(); }
        }
    }

    pub(super) fn submitted(&mut self,i:usize) {
        let images=std::mem::take(&mut self.staged);
        if images.is_empty() { return }
        let size=images.iter().map(|s|s.len()).sum::<usize>();
        if size>LOCAL_LIMIT { self.omitted.insert(i); return }
        let mut bytes=size+self.images.values().flatten().map(|s|s.len()).sum::<usize>();
        while bytes>LOCAL_LIMIT {
            let Some((old,removed))=self.images.pop_first() else { break };
            self.omitted.insert(old);
            bytes-=removed.iter().map(|s|s.len()).sum::<usize>();
        }
        self.images.insert(i,images);
    }

    pub(super) fn save(&self,budget:&mut [usize;2])->String {
        let mut omitted=self.omitted.clone();
        let notes=self.notes.iter().map(|(i,s)|format!("[{i},{}]",quote(s))).collect::<Vec<_>>().join(",");
        let mut pics=vec![];
        for (i,images) in self.images.iter().rev() {
            let size=images.iter().map(|s|s.len()).sum::<usize>();
            if size>budget[0] { omitted.insert(*i); continue }
            budget[0]-=size;
            let data=images.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
            pics.push(format!("[{i},[{data}]]"));
        }
        let mut details=Vec::new();
        for ((i,n),text) in self.details.iter().rev() {
            if text.len()>budget[1] { continue }
            budget[1]-=text.len();
            let slot=HELD.with_borrow_mut(|h|h.as_mut().map(|h|{ h.push(text.clone()); h.len()-1 }));
            details.push(slot.map_or_else(||format!("[{i},{n},{}]",quote(text)),|k|format!("[{i},{n},\"\u{1}{k}\u{1}\"]")));
        }
        let skipped=omitted.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
        format!(r#","notes":[{notes}],"pictures":[{}],"details":[{}],"omitted":[{skipped}]"#,pics.join(","),details.join(","))
    }

    pub(super) fn load(&mut self,j:&Json,len:usize) {
        self.omitted.extend(j.get("omitted").arr().iter().map(|i|i.u64() as usize).filter(|&i|i<len));
        for row in j.get("details").arr() {
            if let [i,n,Json::Str(data)]=row.arr() {
                self.detail((i.u64() as usize,n.u64() as usize),data.clone());
            }
        }
        for row in j.get("notes").arr() {
            if let [i,s]=row.arr() && (i.u64() as usize)<len && let Some(text)=s.str() {
                self.notes.insert(i.u64() as usize,text.into());
            }
        }
        for row in j.get("pictures").arr().iter().rev() {
            if let [i,Json::Arr(images)]=row.arr() && (i.u64() as usize)<len && images.len()<=32 {
                self.staged=images.iter().filter_map(|v|v.str()).filter(|s|s.starts_with("data:image/png;base64,") ||
                    s.starts_with("data:image/jpeg;base64,")).map(Arc::from).collect();
                self.submitted(i.u64() as usize);
            }
        }
    }
}

/// 工作台写进存档的固定说明按当前界面语言显示。
pub fn display_note(note:&str)->String {
    if !crate::language::is_en() { return note.into() }
    match note {
        "已导入历史问答，后续消息将新建本机会话。"=>"Imported earlier Q&A. The next message starts a new local session.".into(),
        "上次退出时尚未收到最终结果，未自动重发。"=>"No final result arrived before the last exit. Nothing was resent.".into(),
        "本轮已停止"=>"This turn was stopped".into(),
        _=>note.strip_prefix("本轮未完成 · ").map_or_else(||note.into(),|why|format!("This turn did not finish · {}",english(why).unwrap_or(why))),
    }
}

impl Session {
    pub fn stamp(&mut self,note:&str) {
        if let Some(i)=self.turns.len().checked_sub(1) {
            self.archive.notes.insert(i,note.into());
        }
    }

    #[cfg(test)]
    pub fn notes(&self)->Vec<String> { self.archive.notes.values().cloned().collect() }
    /// 测试用：再加一轮并写下它的标记。
    #[cfg(test)]
    pub fn stamp_another(&mut self,note:&str) {
        self.append("问".into(),"答".into(),vec![]);
        self.stamp(note);
    }
    #[cfg(test)]
    pub fn stamped(note:&str)->Self {
        let mut s=Self::direct();
        s.append("问".into(),"答".into(),vec![]);
        s.stamp(note);
        s
    }

    /// 按改写规则改存档里的轮次标记。会话休眠或已关闭、正文没有载入时也能让存档与真实结果一致。
    /// 只有恰好一条命中时才改；同一会话反复参与相同步号、有多条候选时无法确定是哪一轮，不改另一轮。
    pub fn retouch(&mut self,change:impl Fn(&str)->Option<String>)->bool {
        let hits=self.archive.notes.iter().filter_map(|(k,n)|change(n).map(|t|(*k,t))).collect::<Vec<_>>();
        let [(key,text)]=hits.as_slice() else { return false };
        if let Some(note)=self.archive.notes.get_mut(key) { *note=text.clone(); }
        true
    }

    pub(super) fn replay_turn(&self,emit:&mut impl FnMut(Record),i:usize,q:&str,a:&str,tools:&[Tool]) {
        emit(self.receipts.get(&i).and_then(|r|r.record(q)).unwrap_or_else(||Record::Gemini {
            question:q.into(),
            images:self.archive.images.get(&i).into_iter().flatten().map(|s|s.to_string()).collect(),
        }));
        let mut pos=0;
        for (n,tool) in tools.iter().enumerate() {
            let mut tool=tool.clone();
            if let Some(data)=self.archive.details.get(&(i,n)) {
                tool.detail=crate::protected::read(data).unwrap_or_else(||format!(r#"["",{},""]"#,quote(tr("本轮操作详情无法解密","The details of this turn can't be decrypted"))));
            }
            if let Some(end)=tool.at && let Some(chunk)=a.get(pos..end) {
                if !chunk.is_empty() { emit(Record::Text(chunk.into())); }
                pos=end;
            }
            emit(Record::Tool(tool.operation(&self.link.tree)));
        }
        emit(Record::Text(a[pos..].into()));
        emit(Record::End);
        if self.archive.omitted.contains(&i) { emit(Record::Note(crate::language::tr("图片超过 2 MB 或本地保存预算，只保留了名称","Image exceeded the 2 MB or workspace budget. Name retained.").into())); }
        if let Some(note)=self.archive.notes.get(&i) { emit(Record::Note(display_note(note))); }
    }
}

#[cfg(test)]
#[test]
fn held_details_are_filled_back_even_when_a_chat_is_skipped() {
    let chat=|body:&str|{ let mut s=Session::direct(); s.append("问\u{1}".into(),"答".into(),vec![]); s.archive.detail((0,0),body.into()); s };
    let (a,b,c)=(chat("aa"),chat("bb"),chat("cc"));
    let plain=format!("{}{}",a.snapshot(),c.snapshot());
    let (text,held)=hold(||{ let first=a.snapshot(); b.snapshot(); first+&c.snapshot() });
    assert!(held.len()==3 && !text.contains("aa"));
    assert_eq!(fill(&text,&held),plain);
    assert_eq!(a.snapshot(),fill(&a.snapshot(),&[]));
}

#[cfg(test)]
#[test]
fn archived_tool_keeps_its_position_and_local_identity() {
    let mut s=Session::direct();
    let mut tool=Tool::read("read_file","completed");
    tool.at=Some("先检查".len());
    s.link.tree=r"c:\project".into();
    tool.target=r"C:\Project\code.txt".into();
    s.append("检查".into(),"先检查读取完毕".into(),vec![tool]);
    s.archive.detail((0,0),crate::protected::seal(r#"["code.txt","已恢复原始输出",""]"#).unwrap());
    s.stamp("完成  09:12:10");
    let copy=Session::load(&Json::parse(&s.snapshot()).unwrap()).unwrap();
    let h=crate::history::History::gemini(&copy,Path::new("."));
    let index=|text:&str|h.rows.iter().position(|r|r.text.contains(text)).unwrap();
    assert!(index("先检查")<index("读取文件") && index("读取文件")<index("读取完毕"));
    assert!(index("读取完毕")<index("09:12:10"));
    assert!(h.rows[index("读取文件")].text.contains("code.txt") && !h.rows[index("读取文件")].text.contains("Project"));
    assert!(h.outputs[&index("读取文件")].load().unwrap().iter().any(|r|r.text=="已恢复原始输出"));
}
